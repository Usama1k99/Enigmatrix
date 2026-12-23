use std::sync::OnceLock;

use sha2::{Digest, Sha512};
use zeroize::{Zeroize, ZeroizeOnDrop};

use crate::block::{Scratch, Transform, transforms};
use crate::sha512::{Backend, MAX_LANES};
use crate::{BLOCK_SIZE, Error, Header, MATRIX_SIZE, PrivateKey, Result};

/// Gap between neighbouring subkeys in a workspace. An exact power of two would
/// make every lane fight over the same cache sets.
const KEY_STRIDE: usize = BLOCK_SIZE + 17 * 64;

/// A key, ready to transform blocks.
///
/// Blocks are independent: block `i` of a file only needs the key and `i`, so
/// any range can be processed on its own, in any order, on any thread.
#[derive(Clone)]
pub struct Cipher {
    /// SHA-512 state after `primary_hash || key`; each block only adds its index.
    prefix: Sha512,
    key: Vec<u8>,
    encrypt: Transform,
    decrypt: Transform,
    backend: Backend,
}

impl Drop for Cipher {
    fn drop(&mut self) {
        self.key.zeroize();
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    Encrypt,
    Decrypt,
}

/// Per-thread buffers: one subkey per SIMD lane. They grow when needed, so reuse it
/// between calls.
#[derive(Default)]
pub struct Workspace {
    keys: Vec<u8>,
    scratch: Option<Box<Scratch>>,
}

impl Drop for Workspace {
    fn drop(&mut self) {
        self.keys.zeroize();
        self.scratch.iter_mut().for_each(|scratch| scratch.zeroize());
    }
}

impl ZeroizeOnDrop for Workspace {}

impl Workspace {
    fn grow(&mut self, lanes: usize) {
        let len = (lanes - 1) * KEY_STRIDE + BLOCK_SIZE;
        if self.keys.len() < len {
            self.keys.zeroize();
            self.keys = Vec::new(); // before taking more
            self.keys = vec![0; len];
        }
        self.scratch.get_or_insert_with(|| vec![0; 64 * MATRIX_SIZE].into_boxed_slice().try_into().unwrap());
    }
}

impl Cipher {
    pub fn new(key: &[u8]) -> Self {
        Self::with_backend(key, Backend::best())
    }

    /// The numbers of blocks this CPU can hash side by side, slowest first. Each lane
    /// takes a subkey's worth of memory per thread.
    #[cfg(any(unix, windows))]
    pub(crate) fn lane_counts() -> impl Iterator<Item = usize> {
        Backend::available().into_iter().map(Backend::lanes)
    }

    /// Like [`Cipher::new`], hashing `lanes` blocks side by side.
    pub(crate) fn with_lanes(key: &[u8], lanes: usize) -> Self {
        let backend = Backend::available().into_iter().find(|b| b.lanes() == lanes);
        Self::with_backend(key, backend.expect("one of `lane_counts`"))
    }

    fn with_backend(key: &[u8], backend: Backend) -> Self {
        let primary = Sha512::digest(key);
        let part = |i: usize| u128::from_be_bytes(primary[i * 16..][..16].try_into().unwrap());
        let (encrypt, decrypt) = transforms(part(0) ^ part(2), part(1) ^ part(3));
        Cipher {
            prefix: Sha512::new().chain_update(primary).chain_update(key),
            key: key.to_vec(),
            encrypt,
            decrypt,
            backend,
        }
    }

    /// Blocks worth handing to [`Cipher::process`] in one call.
    pub fn batch(&self) -> usize {
        self.backend.lanes()
    }

    /// Buffers for processing up to `blocks` blocks per call without slowing down.
    pub fn workspace(&self, blocks: usize) -> Workspace {
        let lanes = if blocks <= 1 { 1 } else { self.backend.lanes() };
        let mut work = Workspace::default();
        work.grow(lanes);
        work
    }

    /// Transform whole blocks in place. `first` is the index of `data`'s first block.
    ///
    /// # Panics
    /// If `data` isn't a multiple of [`BLOCK_SIZE`].
    pub fn process(&self, direction: Direction, first: u64, data: &mut [u8], work: &mut Workspace) {
        assert!(data.len().is_multiple_of(BLOCK_SIZE), "data must be whole blocks");
        let count = data.len() / BLOCK_SIZE;
        let mut blocks = data.chunks_exact_mut(BLOCK_SIZE);
        self.each_subkey(first, count, work, |key, scratch| {
            self.transform(direction).apply(blocks.next().unwrap(), key, scratch);
            Ok(())
        })
        .expect("transforming can't fail");
    }

    /// Like [`Cipher::process`] on up to `threads` threads (0 uses every core).
    pub fn process_parallel(&self, direction: Direction, first: u64, data: &mut [u8], threads: usize) {
        assert!(data.len().is_multiple_of(BLOCK_SIZE), "data must be whole blocks");
        let batch = self.batch() * BLOCK_SIZE;
        let threads = thread_count(threads).min(data.len().div_ceil(batch));
        if threads <= 1 {
            return self.process(direction, first, data, &mut self.workspace(data.len() / BLOCK_SIZE));
        }
        // Hand out equal shares of whole batches.
        let share = data.len().div_ceil(batch).div_ceil(threads) * batch;
        std::thread::scope(|s| {
            for (i, part) in data.chunks_mut(share).enumerate() {
                let first = first + (i * share / BLOCK_SIZE) as u64;
                s.spawn(move || self.process(direction, first, part, &mut self.workspace(usize::MAX)));
            }
        });
    }

    pub(crate) fn transform(&self, direction: Direction) -> &Transform {
        match direction {
            Direction::Encrypt => &self.encrypt,
            Direction::Decrypt => &self.decrypt,
        }
    }

    /// Call `use_key` with the subkey of each block in `first..first + count`, in order.
    pub(crate) fn each_subkey(
        &self,
        first: u64,
        count: usize,
        work: &mut Workspace,
        mut use_key: impl FnMut(&[u8], &mut Scratch) -> Result<()>,
    ) -> Result<()> {
        let backend = if count > 1 { self.backend } else { Backend::Scalar };
        work.grow(backend.lanes());
        let mut done = 0;
        while done < count {
            let n = (count - done).min(backend.lanes());
            let mut starts = [[0u64; 8]; MAX_LANES];
            for (i, start) in starts[..n].iter_mut().enumerate() {
                *start = self.chain_start(first + (done + i) as u64);
            }
            backend.expand(&starts[..n], &mut work.keys, KEY_STRIDE);
            starts.zeroize();
            for i in 0..n {
                use_key(&work.keys[i * KEY_STRIDE..][..BLOCK_SIZE], work.scratch.as_mut().unwrap())?;
            }
            done += n;
        }
        Ok(())
    }

    /// `SHA-512(SHA-512(primary || key || index) || key)`, the first link of a block's chain.
    fn chain_start(&self, index: u64) -> [u64; 8] {
        let seed = self.prefix.clone().chain_update(index.to_be_bytes()).finalize();
        let start = Sha512::new().chain_update(seed).chain_update(&self.key).finalize();
        core::array::from_fn(|i| u64::from_be_bytes(start[i * 8..][..8].try_into().unwrap()))
    }
}

/// What unlocks an encrypted file.
#[derive(Clone, Copy)]
pub enum Secret<'a> {
    Key(&'a [u8]),
    PrivateKey(&'a PrivateKey),
}

impl<'a> Secret<'a> {
    /// The password of a file, or the private key with what it unlocks.
    pub(crate) fn matching<'h>(self, header: &'h Header) -> Result<Unlock<'a, 'h>> {
        match (&header.wrapped_key, self) {
            (None, Secret::Key(key)) => Ok(Unlock::Password(key)),
            (Some(wrapped), Secret::PrivateKey(rsa)) => Ok(Unlock::Unwrap(rsa, wrapped)),
            (None, Secret::PrivateKey(_)) => Err(Error::NeedsKey),
            (Some(_), Secret::Key(_)) => Err(Error::NeedsPrivateKey),
        }
    }
}

pub(crate) enum Unlock<'a, 'h> {
    Password(&'a [u8]),
    Unwrap(&'a PrivateKey, &'h [u8]),
}

/// 0 means every core. More threads than that would only take memory.
pub(crate) fn thread_count(asked: usize) -> usize {
    static CORES: OnceLock<usize> = OnceLock::new();
    let cores = *CORES.get_or_init(|| std::thread::available_parallelism().map_or(1, |n| n.get()));
    if asked > 0 { asked.min(cores) } else { cores }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_backend_and_batch_size_agree() {
        let blocks = 11;
        let plain: Vec<u8> = (0..blocks * BLOCK_SIZE).map(|i| ((i * 31) >> 7) as u8).collect();
        for key in [&b"key-0"[..], b"key-1", b"key-5"] {
            let mut expected = plain.clone();
            let one = Cipher::with_backend(key, Backend::Scalar);
            for (i, b) in expected.chunks_mut(BLOCK_SIZE).enumerate() {
                one.process(Direction::Encrypt, i as u64, b, &mut one.workspace(1));
            }
            for backend in Backend::available() {
                let c = Cipher::with_backend(key, backend);
                let mut data = plain.clone();
                c.process(Direction::Encrypt, 0, &mut data, &mut c.workspace(blocks));
                assert!(data == expected, "{backend:?} encrypt");
                c.process_parallel(Direction::Decrypt, 0, &mut data, 3);
                assert!(data == plain, "{backend:?} decrypt");
            }
        }
    }
}
