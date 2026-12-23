//! Everything about one encrypted file but its input and output: the header, the
//! cipher, and the checks of format 2.

use std::sync::{Condvar, Mutex, MutexGuard};

use argon2::{Algorithm, Argon2, Block, Params, Version};
use getrandom::SysRng;
use chacha20::ChaCha20;
use chacha20::cipher::{KeyIvInit, StreamCipher};
use getrandom::rand_core::TryRng;
use zeroize::{Zeroize, Zeroizing};

use crate::block::Scratch;
use crate::cipher::{Unlock, thread_count};
use crate::header::{Hardening, TAG, V2};
use crate::{BLOCK_SIZE, Cipher, Direction, Error, Format, Header, Info, PublicKey, Result, Secret, Workspace};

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
            return Ok(Self::new(Direction::Encrypt, engine, header, plain_size, plain_size.div_ceil(BLOCK_SIZE as u64)));
        }
        let hardening = keyring.hardening();
        let (master, wrapped) = match rsa {
            None => (keyring.harden(key, &hardening), None),
            Some(rsa) => {
                let master = random()?;
                let wrapped = rsa.wrap_random(&master)?;
                (master, Some(wrapped))
            }
        };
        Ok(Self::encrypt_v2(plain_size, &master, *random()?, hardening, wrapped))
    }

    fn encrypt_v2(
        plain_size: u64,
        master: &Key,
        nonce: [u8; 16],
        hardening: Hardening,
        wrapped_key: Option<Vec<u8>>,
    ) -> Self {
        let keys = FileKeys::new(master, &nonce);
        let tag = |content: &[u8]| keys.header_tag(content);
        let v2 = V2::new(plain_size, nonce, hardening, wrapped_key.as_deref(), keys.check, tag);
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

    fn sample(len: usize) -> Vec<u8> {
        (0..len).map(|i| ((i * 31) >> 7) as u8).collect()
    }

    /// A file as this version writes it, but for the random parts.
    fn fixed(data: Vec<u8>, wrapped_key: Option<Vec<u8>>) -> Vec<u8> {
        let keyring = Keyring { salt: *b"0123456789abcdef", ..Keyring::single().unwrap() };
        let size = data.len() as u64;
        let file =
            FileCipher::encrypt_as(size, b"key 2", wrapped_key, Format::V2, &keyring, *b"fedcba9876543210", None);
        let file = file.unwrap();
        let mut data = file.frame(data);
        file.process_parallel(&mut data[file.header.len()..], 0).unwrap();
        data
    }

    /// Files must open in every later version, so this may never change.
    #[test]
    fn format_2_stays_the_same() {
        for (len, expected) in include_str!("../tests/fixtures/format2.txt").lines().map(|l| l.split_once(' ').unwrap())
        {
            let file = fixed(sample(len.parse().unwrap()), None);
            assert_eq!(blake3::hash(&file).to_hex().as_str(), expected, "{len} bytes");
        }
    }

    fn open(file: Vec<u8>) -> Result<Vec<u8>> {
        decrypt_bytes(file, Secret::Key(b"key 2"), 0)
    }

    #[test]
    fn every_change_is_noticed() {
        let (plain, header) = (sample(2 * BLOCK_SIZE + 5), 85);
        let good = fixed(plain.clone(), None);
        assert!(open(good.clone()).unwrap() == plain);
        assert!(matches!(decrypt_bytes(good.clone(), Secret::Key(b"key 3"), 0), Err(Error::WrongPassword)));

        for at in 0..header {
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
        let stored = BLOCK_SIZE + TAG;
        for (at, block) in [(0, 1), (stored - 1, 1), (stored, 2), (2 * stored + 99, 3), (3 * stored - 17, 3)] {
            let mut bad = good.clone();
            bad[header + at] ^= 1;
            assert!(matches!(open(bad), Err(Error::Damaged { block: Some(b) }) if b == block), "byte {at}");
        }
        for len in [4, 40, header - 1, header, header + 1, header + stored, good.len() - 1] {
            assert!(matches!(open(good[..len].to_vec()), Err(Error::Damaged { block: None })), "cut to {len}");
        }
        assert!(matches!(open([&good[..], &[0]].concat()), Err(Error::Damaged { block: None })));
        assert!(matches!(open([&good[..], &good[header..][..stored]].concat()), Err(Error::Damaged { block: None })));

        let mut swapped = good.clone();
        swapped.copy_within(header..header + stored, header + stored);
        swapped[header..][..stored].copy_from_slice(&good[header + stored..][..stored]);
        assert!(matches!(open(swapped), Err(Error::Damaged { block: Some(1 | 2) })));
        // The same block of another file with the same password.
        let other = Keyring { salt: *b"0123456789abcdef", ..Keyring::single().unwrap() };
        let other = FileCipher::encrypt_with(plain.len() as u64, b"key 2", None, Format::V2, &other, None).unwrap();
        let mut framed = other.frame(plain);
        other.process_parallel(&mut framed[header..], 0).unwrap();
        let mut mixed = good;
        mixed[header..][..stored].copy_from_slice(&framed[header..][..stored]);
        assert!(matches!(open(mixed), Err(Error::Damaged { block: Some(1) })));
    }

    /// Someone who changes the file on purpose can fix the checksum, but not the tag.
    #[test]
    fn a_forged_header_is_refused() {
        let mut forged = fixed(sample(BLOCK_SIZE), None);
        forged[5..13].copy_from_slice(&(BLOCK_SIZE as u64 - 9).to_le_bytes());
        let sum = *blake3::hash(&forged[..77]).as_bytes();
        forged[77..85].copy_from_slice(&sum[..8]);
        assert!(matches!(open(forged.clone()), Err(Error::Damaged { block: None })));
        // The same for a flag of some later version.
        forged[4] = 2;
        let sum = *blake3::hash(&forged[..77]).as_bytes();
        forged[77..85].copy_from_slice(&sum[..8]);
        assert!(matches!(open(forged), Err(Error::NeedsNewerVersion)));
    }

    #[test]
    fn damage_with_rsa_never_blames_the_password() {
        let public = PublicKey::from_pem(include_str!("../tests/fixtures/TEST_ONLY_public.pem")).unwrap();
        let private = PrivateKey::from_pem(include_str!("../tests/fixtures/TEST_ONLY_private.pem")).unwrap();
        let good = fixed(sample(9), Some(public.wrap(b"key 2").unwrap()));
        let open = |file| decrypt_bytes(file, Secret::PrivateKey(&private), 0);
        assert!(open(good.clone()).unwrap() == sample(9));
        for at in (4..45).chain([46, 47, 100, 302, 310, 330, 342]) {
            let mut bad = good.clone();
            bad[at] ^= 1;
            // Bit 0 of byte 4 says that there is a wrapped key.
            assert!(matches!(open(bad), Err(Error::Damaged { block: None })), "byte {at}");
        }
    }

    #[test]
    fn format_1_finds_most_wrong_keys() {
        for (len, found) in [(1, true), (BLOCK_SIZE - 16, true), (BLOCK_SIZE - 15, false), (BLOCK_SIZE, false)] {
            let file = FileCipher::encrypt(len as u64, b"key 1", None, Format::V1).unwrap();
            let mut data = file.frame(sample(len));
            file.process_parallel(&mut data[9..], 0).unwrap();
            assert!(decrypt_bytes(data.clone(), Secret::Key(b"key 1"), 0).unwrap() == sample(len));
            let wrong = decrypt_bytes(data, Secret::Key(b"key 2"), 0);
            assert_eq!(matches!(wrong, Err(Error::WrongPasswordOrDamaged)), found, "{len} bytes");
        }
    }
}
