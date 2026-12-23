//! Everything about one encrypted file but its input and output: the header, the
//! cipher, and the checks of format 2.

use std::sync::{Condvar, Mutex, MutexGuard};

use argon2::{Algorithm, Argon2, Block, Params, Version};
use getrandom::SysRng;
use getrandom::rand_core::TryRng;
use zeroize::{Zeroize, Zeroizing};

use crate::block::Scratch;
use crate::cipher::thread_count;
use crate::header::{TAG, V2};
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
/// [`Format::stored_block`] bytes long there.
pub struct FileCipher {
    cipher: Cipher,
    direction: Direction,
    header: Header,
    blocks: u64,
    plain_size: u64,
    tag_key: Option<Key>,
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
    state: Mutex<Hardening>,
    done: Condvar,
}

#[derive(Default)]
struct Hardening {
    known: Vec<(Id, Key)>,
    busy: Vec<Id>,
    /// Memory to use again. The system would take its time to get back what is freed.
    spare: Vec<Zeroizing<Vec<Block>>>,
    keep_spare: bool,
}

/// Tells a password and salt from others.
type Id = Zeroizing<[u8; 32]>;

impl Keyring {
    pub(crate) fn new(most: usize) -> Result<Self> {
        let state = Hardening { keep_spare: most > 0, ..Hardening::default() };
        Ok(Keyring { salt: random()?, most: most.max(1), state: state.into(), done: Condvar::new() })
    }

    /// For a single file.
    fn single() -> Result<Self> {
        Self::new(0)
    }

    fn lock(&self) -> MutexGuard<'_, Hardening> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Give memory back, as no other files are expected.
    pub(crate) fn last_file(&self) {
        let mut state = self.lock();
        state.keep_spare = false;
        state.spare.clear();
    }

    fn harden(&self, password: &[u8], salt: &[u8; 16]) -> Key {
        const REMEMBERED: usize = 16;
        let id = Id::new(*blake3::Hasher::new().update(salt).update(password).finalize().as_bytes());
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

        let mut memory = memory.unwrap_or_else(|| vec![Block::new(); HARDENING_KIB as usize].into());
        let mut key = Key::default();
        let params = Params::new(HARDENING_KIB, HARDENING_PASSES, 1, Some(32)).expect("valid parameters");
        Argon2::new(Algorithm::Argon2id, Version::V0x13, params)
            .hash_password_into_with_memory(password, salt, &mut *key, &mut memory[..])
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

fn random() -> Result<[u8; 16]> {
    let mut bytes = [0; 16];
    SysRng.try_fill_bytes(&mut bytes).map_err(std::io::Error::other)?;
    Ok(bytes)
}

/// The keys of one file in format 2.
struct FileKeys {
    cipher: Key,
    blocks: Key,
    header: Key,
    check: [u8; TAG],
}

impl FileKeys {
    fn new(hardened: &Key, nonce: &[u8; 16]) -> Self {
        let derive = |context| {
            let mut hasher = blake3::Hasher::new_derive_key(context);
            let key = Key::new(*hasher.update(&**hardened).update(nonce).finalize().as_bytes());
            hasher.zeroize();
            key
        };
        FileKeys {
            cipher: derive("Enigmatrix file format 2, cipher key"),
            blocks: derive("Enigmatrix file format 2, block tags"),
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

impl FileCipher {
    /// For a new file of `plain_size` bytes. With `rsa`, the key is stored in the file
    /// for the holder of the private key.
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
        let nonce = random()?;
        Self::encrypt_as(plain_size, key, rsa.map(|r| r.wrap(key)).transpose()?, format, keyring, nonce, lanes)
    }

    fn encrypt_as(
        plain_size: u64,
        key: &[u8],
        wrapped_key: Option<Vec<u8>>,
        format: Format,
        keyring: &Keyring,
        nonce: [u8; 16],
        lanes: Option<usize>,
    ) -> Result<Self> {
        let (header, cipher, tag_key) = match format {
            Format::V1 => (Header::v1(plain_size, wrapped_key), cipher(key, lanes), None),
            Format::V2 => {
                let keys = FileKeys::new(&keyring.harden(key, &keyring.salt), &nonce);
                let tag = |content: &[u8]| keys.header_tag(content);
                let v2 = V2::new(plain_size, keyring.salt, nonce, wrapped_key.as_deref(), keys.check, tag);
                let header = Header { wrapped_key, last_block: plain_size % BLOCK_SIZE as u64, v2: Some(v2) };
                (header, cipher(&*keys.cipher, lanes), Some(keys.blocks))
            }
        };
        let (direction, blocks) = (Direction::Encrypt, plain_size.div_ceil(BLOCK_SIZE as u64));
        Ok(FileCipher { cipher, direction, header, blocks, plain_size, tag_key, force: false, trusted: true })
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
        let key = secret.key(&info.header)?;
        let mut trusted = info.intact();
        let (cipher, tag_key) = match &info.header.v2 {
            None => (cipher(&key, lanes), None),
            Some(v2) => {
                let keys = FileKeys::new(&keyring.harden(&key, &v2.salt), &v2.nonce);
                let (tag, content) = v2.tag();
                let right_key = same(&keys.check, v2.key_check());
                trusted &= right_key && same(&keys.header_tag(content), tag);
                // With a private key that fits, the password in the file is right. And in
                // a damaged header, it may be the check that is wrong.
                if !right_key && info.header.wrapped_key.is_none() && v2.intact() {
                    return Err(Error::WrongPassword); // no use forcing it
                }
                if !trusted && !force {
                    return Err(Error::Damaged { block: None });
                }
                (cipher(&*keys.cipher, lanes), Some(keys.blocks))
            }
        };
        let Info { header, blocks, plain_size, .. } = info.clone();
        Ok(FileCipher { cipher, direction: Direction::Decrypt, header, blocks, plain_size, tag_key, force, trusted })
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

    /// Bytes each block takes in the encrypted file.
    pub fn stored_block(&self) -> usize {
        self.header.format().stored_block()
    }

    /// Where a block starts in the encrypted file.
    pub fn offset(&self, block: u64) -> u64 {
        self.header.len() as u64 + block * self.stored_block() as u64
    }

    /// The header and the size of the file passed every check. False for format 1.
    pub fn trusted(&self) -> bool {
        self.trusted
    }

    /// Blocks worth handing to [`FileCipher::process`] in one call.
    pub fn batch(&self) -> usize {
        self.cipher.batch()
    }

    /// Buffers for processing up to `blocks` blocks per call without slowing down.
    pub fn workspace(&self, blocks: usize) -> Workspace {
        self.cipher.workspace(blocks)
    }

    /// Encrypt or decrypt whole blocks in place, each [`FileCipher::stored_block`] bytes
    /// apart. `first` is the index of `data`'s first block. In format 2, a tag follows
    /// each encrypted block; when decrypting, it is checked before the block is touched.
    ///
    /// # Panics
    /// If `data` isn't a multiple of [`FileCipher::stored_block`].
    pub fn process(&self, first: u64, data: &mut [u8], work: &mut Workspace) -> Result<()> {
        assert!(data.len().is_multiple_of(self.stored_block()), "data must be whole blocks");
        let count = data.len() / self.stored_block();
        let mut blocks = data.chunks_exact_mut(self.stored_block()).zip(first..);
        self.each_subkey(first, count, work, |key, scratch| {
            let (block, index) = blocks.next().unwrap();
            self.block(index, block, key, scratch).map(drop)
        })
    }

    /// Like [`FileCipher::process`] for the whole file, on up to `threads` threads (0 uses
    /// every core).
    pub fn process_parallel(&self, data: &mut [u8], threads: usize) -> Result<()> {
        let batch = self.batch() * self.stored_block();
        let batches = data.len().div_ceil(batch);
        let threads = thread_count(threads).min(batches).max(1);
        let share = batches.div_ceil(threads).max(1) * batch;
        std::thread::scope(|s| {
            let work = |(i, part): (usize, &mut [u8])| {
                let first = (i * share / self.stored_block()) as u64;
                self.process(first, part, &mut self.workspace(part.len() / self.stored_block()))
            };
            if threads == 1 {
                return data.chunks_mut(share).enumerate().try_for_each(work);
            }
            let parts: Vec<_> = data.chunks_mut(share).enumerate().map(|part| s.spawn(move || work(part))).collect();
            parts.into_iter().try_for_each(|part| part.join().unwrap_or_else(|e| std::panic::resume_unwind(e)))
        })
    }

    pub(crate) fn each_subkey(
        &self,
        first: u64,
        count: usize,
        work: &mut Workspace,
        use_key: impl FnMut(&[u8], &mut Scratch) -> Result<()>,
    ) -> Result<()> {
        self.cipher.each_subkey(first, count, work, use_key)
    }

    /// One stored block. False if it was damaged but had to be decrypted anyway.
    pub(crate) fn block(&self, index: u64, stored: &mut [u8], key: &[u8], scratch: &mut Scratch) -> Result<bool> {
        let (data, tag) = stored.split_at_mut(BLOCK_SIZE);
        let transform = self.cipher.transform(self.direction);
        let Some(tag_key) = &self.tag_key else {
            transform.apply(data, key, scratch);
            return Ok(true);
        };
        let tag_of = |data: &[u8]| {
            let mut hasher = blake3::Hasher::new_keyed(tag_key);
            *hasher.update(&index.to_le_bytes()).update(data).finalize().as_bytes()
        };
        if self.direction == Direction::Encrypt {
            transform.apply(data, key, scratch);
            tag[..TAG].copy_from_slice(&tag_of(data)[..TAG]);
            return Ok(true);
        }
        let intact = same(&tag_of(data)[..TAG], &tag[..TAG]);
        if !intact && !self.force {
            return Err(Error::Damaged { block: Some(index + 1) });
        }
        transform.apply(data, key, scratch);
        Ok(intact)
    }

    /// Whether [`FileCipher::check_last_block`] can tell anything about this file.
    pub fn last_block_tells(&self) -> bool {
        let padding = self.header.last_block as usize..BLOCK_SIZE;
        self.tag_key.is_none() && self.blocks > 0 && padding.start > 0 && padding.len() >= MIN_PADDING
    }

    /// Find a wrong key in a file of format 1, which has no real checks, from its last
    /// block. The end of that is filled with zeros, which only the right key brings back.
    /// Leaves `block` decrypted.
    pub fn check_last_block(&self, block: &mut [u8]) -> Result<()> {
        if !self.last_block_tells() {
            return Ok(());
        }
        self.process(self.blocks - 1, block, &mut self.workspace(1))?;
        if block[self.header.last_block as usize..].iter().all(|b| *b == 0) {
            return Ok(());
        }
        Err(match self.header.wrapped_key {
            // The private key fitted, so the password in the file is right.
            Some(_) => Error::Damaged { block: Some(self.blocks) },
            None => Error::WrongPasswordOrDamaged,
        })
    }

    /// Lay plaintext out as the encrypted file, header first and blocks padded, but not
    /// encrypted yet. The blocks start at `offset(0)`.
    pub fn frame(&self, mut data: Vec<u8>) -> Vec<u8> {
        let (size, stored) = (data.len(), self.stored_block());
        assert!(size as u64 == self.plain_size, "the size this was made for");
        let total = self.offset(self.blocks) as usize;
        data.reserve_exact(total - size);
        data.resize(total, 0);
        for i in (0..self.blocks as usize).rev() {
            let from = i * BLOCK_SIZE..size.min((i + 1) * BLOCK_SIZE);
            let (to, len) = (self.offset(i as u64) as usize, from.len());
            data.copy_within(from, to);
            data[to + len..to + stored].fill(0);
        }
        data[..self.header.len()].copy_from_slice(&self.header.to_bytes());
        data
    }

    /// Reduce an encrypted file whose blocks have been decrypted to its plaintext.
    pub fn unframe(&self, data: &mut Vec<u8>) {
        for i in 0..self.blocks as usize {
            let from = self.offset(i as u64) as usize;
            data.copy_within(from..from + BLOCK_SIZE, i * BLOCK_SIZE);
        }
        data.truncate(self.plain_size as usize);
    }
}

fn cipher(key: &[u8], lanes: Option<usize>) -> Cipher {
    lanes.map_or_else(|| Cipher::new(key), |lanes| Cipher::with_lanes(key, lanes))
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
