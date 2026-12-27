use std::fs::File;
use std::io::Read;
use std::path::Path;

use crate::{BLOCK_SIZE, Error, Result, V2_BLOCK};

/// Room for an RSA-32768 wrapped key; anything larger isn't a real header.
const MAX_WRAPPED_KEY: usize = 4096;
/// Bytes of the tag after each block, and of the other checks but the checksum.
pub(crate) const TAG: usize = 16;
const CHECKSUM: usize = 8;

/// The block sizes a header can hold. Only powers of two.
pub(crate) const BLOCK_SIZES: std::ops::RangeInclusive<usize> = 1 << 12..=1 << 24;

const MAGIC: [u8; 4] = *b"\x02EMX";
const HAS_WRAPPED_KEY: u8 = 1;
/// Everything before what unlocks the file, and after it.
const FIXED: usize = 32;
const CHECKS: usize = 2 * TAG + CHECKSUM;
const PASSWORD_HEADER: usize = FIXED + 24 + CHECKS;

/// How an encrypted file is laid out. "Encryption Algorithm.md" describes both.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Format {
    /// What versions up to 3.2 write. It has no checks: a wrong key or a damaged file
    /// can give garbage.
    V1,
    /// ChaCha20 and BLAKE3. Finds wrong keys and damage.
    #[default]
    V2,
}

impl Format {
    pub fn number(self) -> u8 {
        match self {
            Format::V1 => 1,
            Format::V2 => 2,
        }
    }

    pub fn from_number(number: u64) -> Option<Self> {
        match number {
            1 => Some(Format::V1),
            2 => Some(Format::V2),
            _ => None,
        }
    }

    /// Size of a file once encrypted, without RSA.
    pub fn encrypted_size(self, plain_size: u64) -> u64 {
        match self {
            Format::V1 => 9 + plain_size.div_ceil(BLOCK_SIZE as u64) * BLOCK_SIZE as u64,
            Format::V2 => PASSWORD_HEADER as u64 + v2_body(plain_size, V2_BLOCK).unwrap_or(u64::MAX),
        }
    }
}

/// Bytes that the blocks and tags of format 2 take.
fn v2_body(plain_size: u64, block_size: usize) -> Option<u64> {
    (plain_size.div_ceil(block_size as u64) * TAG as u64).checked_add(plain_size)
}

/// The start of an encrypted file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Header {
    /// What the private RSA key unlocks: the password in format 1, and a random key in
    /// format 2.
    pub wrapped_key: Option<Vec<u8>>,
    /// Plaintext bytes in the last block of format 1. 0 means it is full (or there are
    /// none).
    pub(crate) last_block: usize,
    pub(crate) v2: Option<V2>,
}

/// What format 2 has.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct V2 {
    pub plain_size: u64,
    pub block_size: usize,
    pub nonce: [u8; 16],
    /// Not used if there is a wrapped key.
    pub hardening: Hardening,
    /// The whole header as it is in the file.
    raw: Vec<u8>,
}

/// How a password becomes a key, with Argon2id.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Hardening {
    pub salt: [u8; 16],
    pub memory_kib: u32,
    pub passes: u32,
}

impl Hardening {
    /// Limits what a file made to annoy can ask for.
    fn sensible(&self) -> bool {
        (8..=1 << 18).contains(&self.memory_kib) && (1..=16).contains(&self.passes)
    }
}

impl V2 {
    /// `tag` makes the tag of what comes before it.
    pub(crate) fn new(
        plain_size: u64,
        block_size: usize,
        nonce: [u8; 16],
        hardening: Hardening,
        wrapped_key: Option<&[u8]>,
        key_check: [u8; TAG],
        tag: impl FnOnce(&[u8]) -> [u8; TAG],
    ) -> Self {
        let len = wrapped_key.map_or(PASSWORD_HEADER, |key| FIXED + key.len() + CHECKS);
        let mut raw = MAGIC.to_vec();
        raw.extend((len as u16).to_le_bytes());
        raw.push(if wrapped_key.is_some() { HAS_WRAPPED_KEY } else { 0 });
        raw.push(block_size.ilog2() as u8);
        raw.extend(plain_size.to_le_bytes());
        raw.extend(nonce);
        match wrapped_key {
            Some(key) => raw.extend(key),
            None => {
                raw.extend(hardening.salt);
                raw.extend(hardening.memory_kib.to_le_bytes());
                raw.extend(hardening.passes.to_le_bytes());
            }
        }
        raw.extend(key_check);
        raw.extend(tag(&raw));
        raw.extend(checksum(&raw));
        V2 { plain_size, block_size, nonce, hardening, raw }
    }

    /// Take a header apart. None if it has anything this version doesn't know.
    fn parse(raw: &[u8]) -> Option<(Self, Option<Vec<u8>>)> {
        let (fixed, rest) = raw.split_first_chunk::<FIXED>()?;
        let (lock, _) = rest.split_last_chunk::<CHECKS>()?;
        let number = |bytes: &[u8]| u32::from_le_bytes(bytes.try_into().unwrap());
        let (flags, log) = (fixed[6], fixed[7]);
        let (hardening, wrapped_key) = if flags == HAS_WRAPPED_KEY {
            (Hardening::default(), Some(lock.to_vec()).filter(|key| !key.is_empty())?.into())
        } else {
            let lock: &[u8; 24] = lock.try_into().ok()?;
            let salt = *lock.first_chunk().unwrap();
            let hardening = Hardening { salt, memory_kib: number(&lock[16..20]), passes: number(&lock[20..]) };
            (Some(hardening).filter(Hardening::sensible)?, None)
        };
        if flags & !HAS_WRAPPED_KEY != 0 || !(12..=24).contains(&log) {
            return None;
        }
        let plain_size = u64::from_le_bytes(fixed[8..16].try_into().unwrap());
        let nonce = fixed[16..].try_into().unwrap();
        Some((V2 { plain_size, block_size: 1 << log, nonce, hardening, raw: raw.to_vec() }, wrapped_key))
    }

    /// No byte changed by accident. This needs no key, so it can't catch intent.
    pub(crate) fn intact(&self) -> bool {
        intact(&self.raw)
    }

    pub(crate) fn key_check(&self) -> &[u8] {
        &self.raw[self.raw.len() - CHECKS..][..TAG]
    }

    /// The tag, and what it vouches for.
    pub(crate) fn tag(&self) -> (&[u8], &[u8]) {
        let (content, rest) = self.raw.split_at(self.raw.len() - CHECKSUM - TAG);
        (&rest[..TAG], content)
    }
}

fn checksum(content: &[u8]) -> [u8; CHECKSUM] {
    *blake3::hash(content).as_bytes().first_chunk().unwrap()
}

fn intact(raw: &[u8]) -> bool {
    raw.split_last_chunk().is_some_and(|(content, sum)| checksum(content) == *sum)
}

/// What the header and size of an encrypted file say about it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Info {
    pub header: Header,
    pub blocks: u64,
    /// Size of the file once decrypted.
    pub plain_size: u64,
    /// Blocks that were cut off, or for format 1, cut short. Only [`Info::salvage`] lets
    /// that pass.
    pub missing: u64,
}

impl Header {
    pub(crate) fn v1(size: u64, wrapped_key: Option<Vec<u8>>) -> Self {
        Header { wrapped_key, last_block: (size % BLOCK_SIZE as u64) as usize, v2: None }
    }

    pub fn format(&self) -> Format {
        if self.v2.is_some() { Format::V2 } else { Format::V1 }
    }

    pub fn to_bytes(&self) -> Vec<u8> {
        if let Some(v2) = &self.v2 {
            return v2.raw.clone();
        }
        let mut out = Vec::with_capacity(self.len());
        out.push(self.wrapped_key.is_some() as u8);
        if let Some(key) = &self.wrapped_key {
            out.extend((key.len() as u32).to_le_bytes());
            out.extend(key);
        }
        out.extend((self.last_block as u64).to_le_bytes());
        out
    }

    #[allow(clippy::len_without_is_empty)]
    pub fn len(&self) -> usize {
        match &self.v2 {
            Some(v2) => v2.raw.len(),
            None => 9 + self.wrapped_key.as_ref().map_or(0, |k| 4 + k.len()),
        }
    }

    /// Read a header. Anything that can't be one is [`Error::NotEncrypted`].
    ///
    /// Damage may only show in [`Info::new`].
    pub fn read(from: &mut impl Read) -> Result<Self> {
        let first = take::<1>(from).map_err(short(Error::NotEncrypted))?[0];
        if first > 1 {
            return Self::read_v2(from, first);
        }
        Self::read_v1(from, first == 1).map_err(short(Error::NotEncrypted))
    }

    fn read_v1(from: &mut impl Read, has_key: bool) -> Result<Self> {
        let wrapped_key = if has_key {
            let len = u32::from_le_bytes(take(from)?) as usize;
            if len == 0 || len > MAX_WRAPPED_KEY {
                return Err(Error::NotEncrypted);
            }
            Some(take_vec(from, len)?)
        } else {
            None
        };
        let last_block = u64::from_le_bytes(take(from)?);
        if last_block >= BLOCK_SIZE as u64 {
            return Err(Error::NotEncrypted);
        }
        Ok(Header { wrapped_key, last_block: last_block as usize, v2: None })
    }

    fn read_v2(from: &mut impl Read, first: u8) -> Result<Self> {
        if take::<3>(from).map_err(short(Error::NotEncrypted))? != MAGIC[1..] {
            return Err(Error::NotEncrypted);
        }
        if first != MAGIC[0] {
            return Err(Error::NeedsNewerVersion);
        }
        let damaged = || short(Error::Damaged { block: None });
        let len = take::<2>(from).map_err(damaged())?;
        let mut raw = [&MAGIC[..], &len].concat();
        let len = u16::from_le_bytes(len) as usize;
        if !(FIXED + CHECKS..=FIXED + MAX_WRAPPED_KEY + CHECKS).contains(&len) {
            return Err(Error::Damaged { block: None });
        }
        raw.extend(take_vec(from, len - raw.len()).map_err(damaged())?);
        match V2::parse(&raw) {
            Some((v2, wrapped_key)) => Ok(Header { wrapped_key, last_block: 0, v2: Some(v2) }),
            None if intact(&raw) => Err(Error::NeedsNewerVersion),
            None => Err(Error::Damaged { block: None }),
        }
    }
}

fn take<const N: usize>(from: &mut impl Read) -> Result<[u8; N]> {
    let mut buf = [0; N];
    from.read_exact(&mut buf)?;
    Ok(buf)
}

fn take_vec(from: &mut impl Read, len: usize) -> Result<Vec<u8>> {
    let mut buf = vec![0; len];
    from.read_exact(&mut buf)?;
    Ok(buf)
}

/// Turn "the file ends here" into `error`.
fn short(error: Error) -> impl FnOnce(Error) -> Error {
    move |e| match e {
        Error::Io(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => error,
        e => e,
    }
}

impl Info {
    /// Check the header against the total size of the encrypted data.
    pub fn new(header: Header, total_size: u64) -> Result<Self> {
        let body = total_size.checked_sub(header.len() as u64);
        if let Some(v2) = &header.v2 {
            if !v2.intact() || body.is_none() || v2_body(v2.plain_size, v2.block_size) != body {
                return Err(Error::Damaged { block: None });
            }
            let (blocks, plain_size) = (v2.plain_size.div_ceil(v2.block_size as u64), v2.plain_size);
            return Ok(Info { blocks, plain_size, header, missing: 0 });
        }
        let block = BLOCK_SIZE as u64;
        let body = body.ok_or(Error::NotEncrypted)?;
        if !body.is_multiple_of(block) || (body == 0 && header.last_block != 0) {
            return Err(Error::NotEncrypted);
        }
        // A plaintext of exactly N MiB stores 0 here. The Python engine took that
        // literally on decryption and dropped the last, full, block.
        let padding = if header.last_block == 0 { 0 } else { block - header.last_block as u64 };
        Ok(Info { blocks: body / block, plain_size: body - padding, header, missing: 0 })
    }

    /// Like [`Info::new`], making the most of a damaged header or a file that was cut off.
    pub fn salvage(header: Header, total_size: u64) -> Self {
        if let Ok(info) = Self::new(header.clone(), total_size) {
            return info;
        }
        let body = total_size.saturating_sub(header.len() as u64);
        let Some(v2) = &header.v2 else {
            let blocks = body.div_ceil(BLOCK_SIZE as u64);
            let missing = !body.is_multiple_of(BLOCK_SIZE as u64) as u64;
            return Info { blocks, plain_size: blocks * BLOCK_SIZE as u64, header, missing };
        };
        let (block, tag) = (v2.block_size as u64, TAG as u64);
        let (full, rest) = (body / (block + tag), body % (block + tag));
        let (plain_size, missing) = if v2_body(v2.plain_size, v2.block_size) == Some(body) {
            (v2.plain_size, 0)
        } else if v2.intact() {
            // It's right about the size, so there may be less than that, but not more.
            let there = v2.plain_size.min(full * block + rest.min(block));
            (there, v2.plain_size.div_ceil(block) - there.div_ceil(block))
        } else {
            (full * block + rest.saturating_sub(tag), 0)
        };
        Info { blocks: plain_size.div_ceil(block), plain_size, header, missing }
    }

    pub fn read(path: &Path) -> Result<Self> {
        Self::of(&File::open(path)?, false)
    }

    pub(crate) fn of(mut file: &File, salvage: bool) -> Result<Self> {
        let header = Header::read(&mut file)?;
        let size = file.metadata()?.len();
        if salvage { Ok(Info::salvage(header, size)) } else { Info::new(header, size) }
    }

    pub fn format(&self) -> Format {
        self.header.format()
    }

    /// Bytes of plaintext in every block but the last.
    pub fn block_size(&self) -> usize {
        self.header.v2.as_ref().map_or(BLOCK_SIZE, |v2| v2.block_size)
    }

    /// The file key is RSA-encrypted, so decrypting takes the private key.
    pub fn needs_private_key(&self) -> bool {
        self.header.wrapped_key.is_some()
    }

    pub(crate) fn intact(&self) -> bool {
        self.missing == 0 && self.header.v2.as_ref().is_some_and(|v2| v2.intact() && v2.plain_size == self.plain_size)
    }
}

/// Size of a file once encrypted, without RSA.
pub fn encrypted_size(plain_size: u64) -> u64 {
    Format::default().encrypted_size(plain_size)
}
