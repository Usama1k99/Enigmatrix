//! Everything about one encrypted file but its input and output: the header, the
//! cipher, and the checks of format 2.

use std::sync::{Condvar, Mutex, MutexGuard};

use argon2::{Algorithm, Argon2, Block, Params, Version};
use chacha20::ChaCha20;
use chacha20::cipher::{KeyIvInit, StreamCipher};
use getrandom::SysRng;
use getrandom::rand_core::TryRng;
use zeroize::{Zeroize, Zeroizing};

use crate::block::Scratch;
use crate::cipher::{Unlock, thread_count};
use crate::header::{BLOCK_SIZES, Hardening, TAG, V2};
use crate::{
    BLOCK_SIZE, Cipher, Direction, Error, Format, Header, Info, PublicKey, Result, Secret, V2_BLOCK, Workspace,
};

/// Memory that turning a password into a key takes, in KiB.
pub(crate) const HARDENING_KIB: u32 = 19 * 1024;
const HARDENING_PASSES: u32 = 2;
/// Less padding than this could be zero by chance after decrypting with a wrong key.
const MIN_PADDING: usize = 16;

type Key = Zeroizing<[u8; 32]>;

/// Encrypts or decrypts the blocks of one file.
///
/// Blocks are independent, so any range can be processed on its own, in any order, on
/// any thread. Block `i` is at [`FileCipher::offset`] in the encrypted file, and
/// [`FileCipher::stored_len`] bytes long there.
pub struct FileCipher {
    engine: Engine,
    direction: Direction,
    header: Header,
    block_size: usize,
    blocks: u64,
    plain_size: u64,
    /// Go on after a failed check.
    force: bool,
    /// Every check so far passed.
    trusted: bool,
}

/// Hardened passwords, which take long to make, and the salt for new files. Files
/// encrypted with the same `Keyring` share the salt, so opening several of them is fast.
pub(crate) struct Keyring {
    salt: [u8; 16],
    /// Most passwords to harden at a time.
    most: usize,
    state: Mutex<Hardened>,
    done: Condvar,
}

#[derive(Default)]
struct Hardened {
    known: Vec<(Id, Key)>,
    busy: Vec<Id>,
    /// Memory to use again. The system would take its time to get back what is freed.
    spare: Vec<Zeroizing<Vec<Block>>>,
    keep_spare: bool,
}

/// Tells a password and how it's hardened from others.
type Id = Zeroizing<[u8; 32]>;

impl Keyring {
    pub(crate) fn new(most: usize) -> Result<Self> {
        let state = Hardened { keep_spare: most > 0, ..Hardened::default() };
        Ok(Keyring { salt: *random()?, most: most.max(1), state: state.into(), done: Condvar::new() })
    }

    /// For a single file.
    fn single() -> Result<Self> {
        Self::new(0)
    }

    fn lock(&self) -> MutexGuard<'_, Hardened> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Give memory back, as no other files are expected.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn last_file(&self) {
        let mut state = self.lock();
        state.keep_spare = false;
        state.spare.clear();
    }

    /// For new files.
    fn hardening(&self) -> Hardening {
        Hardening { salt: self.salt, memory_kib: HARDENING_KIB, passes: HARDENING_PASSES }
    }

    fn harden(&self, password: &[u8], how: &Hardening) -> Key {
        const REMEMBERED: usize = 16;
        let mut id = blake3::Hasher::new();
        id.update(&how.salt).update(&how.memory_kib.to_le_bytes()).update(&how.passes.to_le_bytes());
        let id = Id::new(*id.update(password).finalize().as_bytes());
        let mut state = self.lock();
        loop {
            if let Some((_, key)) = state.known.iter().find(|(known, _)| *known == id) {
                return key.clone();
            }
            if state.busy.len() < self.most && !state.busy.contains(&id) {
                break;
            }
            state = self.done.wait(state).unwrap_or_else(|e| e.into_inner());
        }
        state.busy.push(id.clone());
        let memory = state.spare.pop();
        drop(state);

        let mut memory = memory.unwrap_or_default();
        memory.resize(how.memory_kib as usize, Block::new());
        let mut key = Key::default();
        let params = Params::new(how.memory_kib, how.passes, 1, Some(32)).expect("sensible values");
        Argon2::new(Algorithm::Argon2id, Version::V0x13, params)
            .hash_password_into_with_memory(password, &how.salt, &mut *key, &mut memory[..])
            .expect("the lengths are valid");

        let mut state = self.lock();
        state.busy.retain(|busy| *busy != id);
        if state.known.len() == REMEMBERED {
            state.known.remove(0);
        }
        state.known.push((id, key.clone()));
        if state.keep_spare {
            state.spare.push(memory);
        }
        drop(state);
        self.done.notify_all();
        key
    }
}

fn random<const N: usize>() -> Result<Zeroizing<[u8; N]>> {
    let mut bytes = Zeroizing::new([0; N]);
    SysRng.try_fill_bytes(&mut *bytes).map_err(std::io::Error::other)?;
    Ok(bytes)
}

/// The keys of one file in format 2.
struct FileKeys {
    stream: Stream,
    header: Key,
    check: [u8; TAG],
}

impl FileKeys {
    fn new(master: &Key, nonce: &[u8; 16]) -> Self {
        let derive = |context| {
            let mut hasher = blake3::Hasher::new_derive_key(context);
            let key = Key::new(*hasher.update(&**master).update(nonce).finalize().as_bytes());
            hasher.zeroize();
            key
        };
        FileKeys {
            stream: Stream {
                key: derive("Enigmatrix file format 2, cipher key"),
                tag_key: derive("Enigmatrix file format 2, block tags"),
            },
            header: derive("Enigmatrix file format 2, header tag"),
            check: *derive("Enigmatrix file format 2, key check").first_chunk().unwrap(),
        }
    }

    fn header_tag(&self, content: &[u8]) -> [u8; TAG] {
        *blake3::keyed_hash(&self.header, content).as_bytes().first_chunk().unwrap()
    }
}

/// Compare without telling from the time how much matches.
fn same(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && std::hint::black_box(a.iter().zip(b).fold(0, |all, (a, b)| all | (a ^ b))) == 0
}

enum Engine {
    /// Format 1: the matrix cipher.
    Matrix(Box<Cipher>),
    /// Format 2.
    Stream(Stream),
}

/// ChaCha20, and keyed BLAKE3 over what it gives.
struct Stream {
    key: Key,
    tag_key: Key,
}

impl Stream {
    /// Transform a block and return the tag of its encrypted side.
    fn apply(&self, direction: Direction, index: u64, data: &mut [u8]) -> [u8; TAG] {
        /// Small enough to stay in the processor's cache between the two.
        const STEP: usize = 64 << 10;
        let mut nonce = [0; 12];
        nonce[..8].copy_from_slice(&index.to_le_bytes());
        let mut cipher = ChaCha20::new((&*self.key).into(), &nonce.into());
        let mut hasher = blake3::Hasher::new_keyed(&self.tag_key);
        for step in data.chunks_mut(STEP) {
            if direction == Direction::Decrypt {
                hasher.update(step);
            }
            cipher.apply_keystream(step);
            if direction == Direction::Encrypt {
                hasher.update(step);
            }
        }
        let tag = *hasher.update(&index.to_le_bytes()).finalize().as_bytes().first_chunk().unwrap();
        hasher.zeroize();
        tag
    }
}

/// What [`FileCipher::each_subkey`] prepares for a block.
pub(crate) type Subkey<'a> = Option<(&'a [u8], &'a mut Scratch)>;

impl FileCipher {
    /// For a new file of `plain_size` bytes.
    ///
    /// With `rsa`, only the private key opens the file. Format 2 then uses a random key
    /// instead of `key`; format 1 stores `key` in the file.
    pub fn encrypt(plain_size: u64, key: &[u8], rsa: Option<&PublicKey>, format: Format) -> Result<Self> {
        Self::encrypt_with(plain_size, key, rsa, format, &Keyring::single()?, None)
    }

    /// Like [`FileCipher::encrypt`] in format 2, with blocks of `block_size` bytes instead of
    /// 1 MiB. Every version that knows format 2 opens the file.
    ///
    /// A block has to arrive whole before it can be checked. So smaller ones start sooner when
    /// a file is played over a slow connection, for 16 bytes and a little time each.
    ///
    /// # Panics
    /// If `block_size` isn't a power of two from 4 KiB to 16 MiB.
    pub fn encrypt_in_blocks(plain_size: u64, key: &[u8], rsa: Option<&PublicKey>, block_size: usize) -> Result<Self> {
        assert!(BLOCK_SIZES.contains(&block_size) && block_size.is_power_of_two(), "no such block size: {block_size}");
        Self::encrypt_v2_with(plain_size, key, rsa, block_size, &Keyring::single()?)
    }

    pub(crate) fn encrypt_with(
        plain_size: u64,
        key: &[u8],
        rsa: Option<&PublicKey>,
        format: Format,
        keyring: &Keyring,
        lanes: Option<usize>,
    ) -> Result<Self> {
        if format == Format::V1 {
            let header = Header::v1(plain_size, rsa.map(|rsa| rsa.wrap(key)).transpose()?);
            let engine = matrix(key, lanes);
            return Ok(Self::new(
                Direction::Encrypt,
                engine,
                header,
                plain_size,
                plain_size.div_ceil(BLOCK_SIZE as u64),
            ));
        }
        Self::encrypt_v2_with(plain_size, key, rsa, V2_BLOCK, keyring)
    }

    fn encrypt_v2_with(
        plain_size: u64,
        key: &[u8],
        rsa: Option<&PublicKey>,
        block_size: usize,
        keyring: &Keyring,
    ) -> Result<Self> {
        let hardening = keyring.hardening();
        let (master, wrapped) = match rsa {
            None => (keyring.harden(key, &hardening), None),
            Some(rsa) => {
                let master = random()?;
                let wrapped = rsa.wrap_random(&master)?;
                (master, Some(wrapped))
            }
        };
        Ok(Self::encrypt_v2(plain_size, block_size, &master, *random()?, hardening, wrapped))
    }

    fn encrypt_v2(
        plain_size: u64,
        block_size: usize,
        master: &Key,
        nonce: [u8; 16],
        hardening: Hardening,
        wrapped_key: Option<Vec<u8>>,
    ) -> Self {
        let keys = FileKeys::new(master, &nonce);
        let tag = |content: &[u8]| keys.header_tag(content);
        let v2 = V2::new(plain_size, block_size, nonce, hardening, wrapped_key.as_deref(), keys.check, tag);
        let blocks = plain_size.div_ceil(v2.block_size as u64);
        let header = Header { wrapped_key, last_block: 0, v2: Some(v2) };
        Self::new(Direction::Encrypt, Engine::Stream(keys.stream), header, plain_size, blocks)
    }

    fn new(direction: Direction, engine: Engine, header: Header, plain_size: u64, blocks: u64) -> Self {
        let block_size = header.v2.as_ref().map_or(BLOCK_SIZE, |v2| v2.block_size);
        FileCipher { engine, direction, header, block_size, blocks, plain_size, force: false, trusted: true }
    }

    /// For an existing file. Fails if the key is wrong and the file can tell.
    ///
    /// Files of format 1 need [`FileCipher::check_last_block`] for that.
    pub fn decrypt(info: &Info, secret: Secret<'_>) -> Result<Self> {
        Self::decrypt_with(info, secret, false, &Keyring::single()?, None)
    }

    pub(crate) fn decrypt_with(
        info: &Info,
        secret: Secret<'_>,
        force: bool,
        keyring: &Keyring,
        lanes: Option<usize>,
    ) -> Result<Self> {
        let unlock = secret.matching(&info.header)?;
        let mut trusted = info.intact();
        let engine = match &info.header.v2 {
            None => match unlock {
                Unlock::Password(key) => matrix(key, lanes),
                Unlock::Unwrap(rsa, wrapped) => matrix(&rsa.unwrap(wrapped)?, lanes),
            },
            Some(v2) => {
                let by_password = matches!(unlock, Unlock::Password(_));
                let master = match unlock {
                    Unlock::Password(key) => keyring.harden(key, &v2.hardening),
                    Unlock::Unwrap(rsa, wrapped) => {
                        let key = rsa.unwrap_random(wrapped)?;
                        Key::new(key.as_slice().try_into().map_err(|_| Error::Damaged { block: None })?)
                    }
                };
                let keys = FileKeys::new(&master, &v2.nonce);
                let (tag, content) = v2.tag();
                let right_key = same(&keys.check, v2.key_check());
                trusted &= right_key && same(&keys.header_tag(content), tag);
                // A private key that fits gives the right key. And in a damaged header, it
                // may be the check that is wrong.
                if !right_key && by_password && v2.intact() {
                    return Err(Error::WrongPassword); // no use forcing it
                }
                if !trusted && !force {
                    return Err(Error::Damaged { block: None });
                }
                Engine::Stream(keys.stream)
            }
        };
        let new = Self::new(Direction::Decrypt, engine, info.header.clone(), info.plain_size, info.blocks);
        Ok(FileCipher { force, trusted, ..new })
    }

    pub fn header(&self) -> &Header {
        &self.header
    }

    pub fn direction(&self) -> Direction {
        self.direction
    }

    pub fn blocks(&self) -> u64 {
        self.blocks
    }

    pub fn plain_size(&self) -> u64 {
        self.plain_size
    }

    /// Bytes of plaintext in every block but the last, which may have fewer.
    pub fn block_size(&self) -> usize {
        self.block_size
    }

    /// Bytes of plaintext in this block.
    pub fn plain_len(&self, block: u64) -> usize {
        (self.plain_size - block * self.block_size as u64).min(self.block_size as u64) as usize
    }

    /// Bytes this block takes in the encrypted file.
    pub fn stored_len(&self, block: u64) -> usize {
        match self.engine {
            Engine::Matrix(_) => self.block_size,
            Engine::Stream(_) => self.plain_len(block) + TAG,
        }
    }

    /// Where this block starts in the encrypted file. For [`FileCipher::blocks`], where
    /// the file ends.
    pub fn offset(&self, block: u64) -> u64 {
        let header = self.header.len() as u64;
        match self.engine {
            Engine::Matrix(_) => header + block * self.block_size as u64,
            Engine::Stream(_) => header + (block * self.block_size as u64).min(self.plain_size) + block * TAG as u64,
        }
    }

    /// The header and the size of the file passed every check. False for format 1.
    pub fn trusted(&self) -> bool {
        self.trusted
    }

    /// Blocks worth handing to [`FileCipher::process`] in one call.
    pub fn batch(&self) -> usize {
        match &self.engine {
            Engine::Matrix(cipher) => cipher.batch(),
            Engine::Stream(_) => 1,
        }
    }

    /// Encrypt or decrypt whole blocks in place, as they follow each other in the
    /// encrypted file. `first` is the index of `data`'s first block. In format 2, room
    /// for a tag follows each block. When decrypting, it is checked, and `data` is of no
    /// use after an error.
    ///
    /// # Panics
    /// If `data` doesn't end where a block does.
    pub fn process(&self, first: u64, mut data: &mut [u8], work: &mut Workspace) -> Result<()> {
        let mut ends = (first..=self.blocks).map(|i| self.offset(i) - self.offset(first));
        let count = ends.position(|end| end == data.len() as u64).expect("data must be whole blocks");
        let mut blocks = first..;
        self.each_subkey(first, count, work, |subkey| {
            let index = blocks.next().unwrap();
            let (block, rest) = std::mem::take(&mut data).split_at_mut(self.stored_len(index));
            data = rest;
            self.block(index, block, subkey).map(drop)
        })
    }

    /// Like [`FileCipher::process`] for the whole file, on up to `threads` threads (0 uses
    /// every core).
    pub fn process_parallel(&self, data: &mut [u8], threads: usize) -> Result<()> {
        let batch = self.batch() as u64;
        let batches = self.blocks.div_ceil(batch);
        let threads = (thread_count(threads) as u64).min(batches);
        if threads <= 1 {
            return self.process(0, data, &mut Workspace::default());
        }
        let share = batches.div_ceil(threads) * batch;
        std::thread::scope(|s| {
            let len = (self.offset(share) - self.offset(0)) as usize;
            let parts: Vec<_> = (data.chunks_mut(len).enumerate())
                .map(|(i, part)| s.spawn(move || self.process(i as u64 * share, part, &mut Workspace::default())))
                .collect();
            parts.into_iter().try_for_each(|part| part.join().unwrap_or_else(|e| std::panic::resume_unwind(e)))
        })
    }

    /// Call `use_key` for each block in `first..first + count`, in order, with the subkey
    /// that [`FileCipher::block`] needs.
    pub(crate) fn each_subkey(
        &self,
        first: u64,
        count: usize,
        work: &mut Workspace,
        mut use_key: impl FnMut(Subkey<'_>) -> Result<()>,
    ) -> Result<()> {
        match &self.engine {
            Engine::Matrix(cipher) => {
                cipher.each_subkey(first, count, work, |key, scratch| use_key(Some((key, scratch))))
            }
            Engine::Stream(_) => (0..count).try_for_each(|_| use_key(None)),
        }
    }

    /// One stored block. False if it was damaged but had to be decrypted anyway.
    pub(crate) fn block(&self, index: u64, stored: &mut [u8], subkey: Subkey<'_>) -> Result<bool> {
        let stream = match &self.engine {
            Engine::Matrix(cipher) => {
                let (key, scratch) = subkey.expect("format 1 has subkeys");
                cipher.transform(self.direction).apply(stored, key, scratch);
                return Ok(true);
            }
            Engine::Stream(stream) => stream,
        };
        let (data, tag) = stored.split_last_chunk_mut::<TAG>().expect("room for the tag");
        let made = stream.apply(self.direction, index, data);
        if self.direction == Direction::Encrypt {
            *tag = made;
            return Ok(true);
        }
        let intact = same(&made, tag);
        if intact || self.force { Ok(intact) } else { Err(Error::Damaged { block: Some(index + 1) }) }
    }

    /// Whether [`FileCipher::check_last_block`] can tell anything about this file.
    pub fn last_block_tells(&self) -> bool {
        let used = self.header.last_block;
        self.header.v2.is_none() && self.blocks > 0 && used > 0 && BLOCK_SIZE - used >= MIN_PADDING
    }

    /// Find a wrong key in a file of format 1, which has no real checks, from its last
    /// block. The end of that is filled with zeros, which only the right key brings back.
    /// Leaves `block` decrypted.
    pub fn check_last_block(&self, block: &mut [u8]) -> Result<()> {
        if !self.last_block_tells() {
            return Ok(());
        }
        self.process(self.blocks - 1, block, &mut Workspace::default())?;
        if block[self.header.last_block..].iter().all(|b| *b == 0) {
            return Ok(());
        }
        Err(match self.header.wrapped_key {
            // The private key fitted, so the password in the file is right.
            Some(_) => Error::Damaged { block: Some(self.blocks) },
            None => Error::WrongPasswordOrDamaged,
        })
    }

    /// Lay plaintext out as the encrypted file, header first and with room for padding or
    /// tags, but not encrypted yet. The blocks start at `offset(0)`.
    pub fn frame(&self, mut data: Vec<u8>) -> Vec<u8> {
        let size = data.len();
        assert!(size as u64 == self.plain_size, "the size this was made for");
        let total = self.offset(self.blocks) as usize;
        data.reserve_exact(total - size);
        data.resize(total, 0);
        for i in (0..self.blocks).rev() {
            let (from, to, len) = (i as usize * self.block_size, self.offset(i) as usize, self.plain_len(i));
            data.copy_within(from..from + len, to);
            data[to + len..to + self.stored_len(i)].fill(0);
        }
        data[..self.header.len()].copy_from_slice(&self.header.to_bytes());
        data
    }

    /// Reduce an encrypted file whose blocks have been decrypted to its plaintext.
    pub fn unframe(&self, data: &mut Vec<u8>) {
        for i in 0..self.blocks {
            let from = self.offset(i) as usize;
            data.copy_within(from..from + self.plain_len(i), i as usize * self.block_size);
        }
        data[self.plain_size as usize..].zeroize();
        data.truncate(self.plain_size as usize);
    }
}

fn matrix(key: &[u8], lanes: Option<usize>) -> Engine {
    Engine::Matrix(Box::new(lanes.map_or_else(|| Cipher::new(key), |lanes| Cipher::with_lanes(key, lanes))))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{PrivateKey, decrypt_bytes};

    const HEADER: usize = 96;
    const STORED: usize = V2_BLOCK + TAG;

    fn sample(len: usize) -> Vec<u8> {
        (0..len).map(|i| ((i * 31) >> 7) as u8).collect()
    }

    /// A file as this version writes it, but for the random parts and the block size.
    fn fixed(data: &[u8], block_size: usize) -> Vec<u8> {
        let keyring = Keyring { salt: *b"0123456789abcdef", ..Keyring::single().unwrap() };
        let hardening = keyring.hardening();
        let master = keyring.harden(b"key 2", &hardening);
        let size = data.len() as u64;
        let file = FileCipher::encrypt_v2(size, block_size, &master, *b"fedcba9876543210", hardening, None);
        encrypted(&file, data)
    }

    fn encrypted(file: &FileCipher, data: &[u8]) -> Vec<u8> {
        let mut data = file.frame(data.to_vec());
        file.process_parallel(&mut data[file.header.len()..], 0).unwrap();
        data
    }

    fn open(file: Vec<u8>) -> Result<Vec<u8>> {
        decrypt_bytes(file, Secret::Key(b"key 2"), 0)
    }

    fn fix_checksum(file: &mut [u8], header: usize) {
        let sum = *blake3::hash(&file[..header - 8]).as_bytes();
        file[header - 8..header].copy_from_slice(&sum[..8]);
    }

    /// Everything works without it, but slower, so nobody would notice.
    #[test]
    #[cfg(target_arch = "x86_64")]
    fn built_for_avx512_too() {
        assert!(cfg!(chacha20_avx512), "RUSTFLAGS replaces .cargo/config.toml: add `--cfg chacha20_avx512` to it");
    }

    /// Files must open in every later version, so this may never change. The hashes come
    /// from a separate implementation in Python.
    #[test]
    fn format_2_stays_the_same() {
        for line in include_str!("../tests/fixtures/format2.txt").lines() {
            let fields: Vec<_> = line.split(' ').collect();
            let (block_size, plain) = (fields[0].parse().unwrap(), sample(fields[1].parse().unwrap()));
            let file = fixed(&plain, block_size);
            assert_eq!(blake3::hash(&file).to_hex().as_str(), fields[2], "{line}");
            assert!(open(file).unwrap() == plain, "{line}");
        }
    }

    #[test]
    fn other_block_sizes_open_like_any_file() {
        let pair = crate::KeyPair::generate(2048).unwrap();
        let public = crate::PublicKey::from_pem(&pair.public_pem).unwrap();
        let private = PrivateKey::from_pem(&pair.private_pem).unwrap();
        for block_size in [4 << 10, 256 << 10, V2_BLOCK, 16 << 20] {
            for len in [0, 1, block_size - 1, block_size, 2 * block_size + 5] {
                let plain = sample(len);
                let file = FileCipher::encrypt_in_blocks(len as u64, b"key 2", None, block_size).unwrap();
                assert_eq!((file.block_size(), file.blocks()), (block_size, len.div_ceil(block_size) as u64));
                assert!(open(encrypted(&file, &plain)).unwrap() == plain, "{len} in {block_size}");
                let file = FileCipher::encrypt_in_blocks(len as u64, b"", Some(&public), block_size).unwrap();
                let opened = decrypt_bytes(encrypted(&file, &plain), Secret::PrivateKey(&private), 0).unwrap();
                assert!(opened == plain, "{len} in {block_size} with RSA");
            }
        }
        for wrong in [0, 2 << 10, 5000, 32 << 20] {
            let made = std::panic::catch_unwind(|| FileCipher::encrypt_in_blocks(9, b"key 2", None, wrong));
            assert!(made.is_err(), "{wrong}");
        }
    }

    #[test]
    fn every_change_is_noticed() {
        let plain = sample(2 * V2_BLOCK + 5);
        let good = fixed(&plain, V2_BLOCK);
        assert!(open(good.clone()).unwrap() == plain);
        assert!(matches!(decrypt_bytes(good.clone(), Secret::Key(b"key 3"), 0), Err(Error::WrongPassword)));

        for at in 0..HEADER {
            for bit in [1, 128] {
                let mut bad = good.clone();
                bad[at] ^= bit;
                let result = open(bad);
                match at {
                    0 => assert!(matches!(result, Err(Error::NeedsNewerVersion | Error::NotEncrypted)), "{result:?}"),
                    1..4 => assert!(matches!(result, Err(Error::NotEncrypted)), "{at}: {result:?}"),
                    // With the right password, it must never say that it's wrong.
                    _ => assert!(matches!(result, Err(Error::Damaged { block: None })), "{at}: {result:?}"),
                }
            }
        }
        let end = good.len() - HEADER;
        for (at, block) in [(0, 1), (STORED - 1, 1), (STORED, 2), (2 * STORED, 3), (end - TAG - 1, 3), (end - 1, 3)] {
            let mut bad = good.clone();
            bad[HEADER + at] ^= 1;
            assert!(matches!(open(bad), Err(Error::Damaged { block: Some(b) }) if b == block), "byte {at}");
        }
        for len in [4, 5, 40, HEADER - 1, HEADER, HEADER + 1, HEADER + STORED, good.len() - 1] {
            assert!(matches!(open(good[..len].to_vec()), Err(Error::Damaged { block: None })), "cut to {len}");
        }
        let block = &good[HEADER..][..STORED];
        for more in [&[0][..], block, &good] {
            assert!(matches!(open([&good, more].concat()), Err(Error::Damaged { block: None })));
        }

        let mut swapped = good.clone();
        swapped.copy_within(HEADER..HEADER + STORED, HEADER + STORED);
        swapped[HEADER..][..STORED].copy_from_slice(&good[HEADER + STORED..][..STORED]);
        assert!(matches!(open(swapped), Err(Error::Damaged { block: Some(1 | 2) })));
        // The same block of another file with the same password, and even the same salt.
        let keyring = Keyring { salt: *b"0123456789abcdef", ..Keyring::single().unwrap() };
        let other = FileCipher::encrypt_with(plain.len() as u64, b"key 2", None, Format::V2, &keyring, None).unwrap();
        let other = encrypted(&other, &plain);
        assert!(other[HEADER..] != good[HEADER..]);
        let mut mixed = good;
        mixed[HEADER..][..STORED].copy_from_slice(&other[HEADER..][..STORED]);
        assert!(matches!(open(mixed), Err(Error::Damaged { block: Some(1) })));
    }

    /// Someone who changes the file on purpose can fix the checksum, but not the tag.
    #[test]
    fn a_forged_header_is_refused() {
        let good = fixed(&sample(V2_BLOCK), V2_BLOCK);
        let mut forged = good[..good.len() - 9].to_vec();
        forged[8..16].copy_from_slice(&(V2_BLOCK as u64 - 9).to_le_bytes());
        fix_checksum(&mut forged, HEADER);
        assert!(matches!(open(forged), Err(Error::Damaged { block: None })));
        // Less work to guess the password gives another key.
        let mut forged = good;
        forged[52] = 1;
        fix_checksum(&mut forged, HEADER);
        assert!(matches!(open(forged), Err(Error::WrongPassword)));
    }

    #[test]
    fn later_versions_are_recognised() {
        let good = fixed(&sample(9), V2_BLOCK);
        // A flag, a block size, or a cost that is unknown or out of reason; a longer header.
        for (at, value) in [(6, 2), (7, 40), (7, 0), (51, 255), (52, 0), (53, 1)] {
            let mut later = good.clone();
            later[at] = value;
            assert!(matches!(open(later.clone()), Err(Error::Damaged { block: None })));
            fix_checksum(&mut later, HEADER);
            assert!(matches!(open(later), Err(Error::NeedsNewerVersion)), "{at}: {value}");
        }
        let mut longer = [&good[..56], &[0; 4], &good[56..]].concat();
        longer[4] += 4;
        fix_checksum(&mut longer, HEADER + 4);
        assert!(matches!(open(longer), Err(Error::NeedsNewerVersion)));
    }

    #[test]
    fn with_rsa_only_the_private_key_counts() {
        let public = PublicKey::from_pem(include_str!("../tests/fixtures/TEST_ONLY_public.pem")).unwrap();
        let private = PrivateKey::from_pem(include_str!("../tests/fixtures/TEST_ONLY_private.pem")).unwrap();
        let file = FileCipher::encrypt(9, b"not used", Some(&public), Format::V2).unwrap();
        let good = encrypted(&file, &sample(9));
        let open = |file| decrypt_bytes(file, Secret::PrivateKey(&private), 0);
        assert!(open(good.clone()).unwrap() == sample(9));
        assert!(matches!(decrypt_bytes(good.clone(), Secret::Key(b"not used"), 0), Err(Error::NeedsPrivateKey)));
        let other = PrivateKey::from_pem(&crate::KeyPair::generate(1024).unwrap().private_pem).unwrap();
        assert!(matches!(decrypt_bytes(good.clone(), Secret::PrivateKey(&other), 0), Err(Error::WrongPrivateKey)));
        for at in (4..file.header.len()).step_by(3) {
            let mut bad = good.clone();
            bad[at] ^= 1;
            assert!(matches!(open(bad), Err(Error::Damaged { block: None })), "byte {at}");
        }
    }

    #[test]
    fn format_1_finds_most_wrong_keys() {
        for (len, found) in [(1, true), (BLOCK_SIZE - 16, true), (BLOCK_SIZE - 15, false), (BLOCK_SIZE, false)] {
            let data = encrypted(&FileCipher::encrypt(len as u64, b"key 1", None, Format::V1).unwrap(), &sample(len));
            assert!(decrypt_bytes(data.clone(), Secret::Key(b"key 1"), 0).unwrap() == sample(len));
            let wrong = decrypt_bytes(data, Secret::Key(b"key 2"), 0);
            assert_eq!(matches!(wrong, Err(Error::WrongPasswordOrDamaged)), found, "{len} bytes");
        }
    }
}
