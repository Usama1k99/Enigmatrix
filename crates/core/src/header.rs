use std::fs::File;
use std::io::Read;
use std::path::Path;

use crate::{BLOCK_SIZE, Error, Result};

/// Room for an RSA-32768 wrapped key; anything larger isn't a real header.
const MAX_WRAPPED_KEY: usize = 4096;
const MAGIC: [u8; 4] = *b"\x02ENX";
const HAS_WRAPPED_KEY: u8 = 1;
/// Bytes of the tag after each block, and of the other checks but the checksum.
pub(crate) const TAG: usize = 16;
const CHECKSUM: usize = 8;

/// How an encrypted file is laid out. "Encryption Algorithm.md" describes both.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Format {
    /// What versions up to 3.2 write. It has no checks: a wrong key or a damaged file
    /// can give garbage.
    V1,
    /// Finds wrong keys and damage.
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

    /// Bytes each block takes in the encrypted file.
    pub fn stored_block(self) -> usize {
        match self {
            Format::V1 => BLOCK_SIZE,
            Format::V2 => BLOCK_SIZE + TAG,
        }
    }

    /// Size of a file once encrypted, without RSA.
    pub fn encrypted_size(self, plain_size: u64) -> u64 {
        let header = match self {
            Format::V1 => 9,
            Format::V2 => 85,
        };
        header + plain_size.div_ceil(BLOCK_SIZE as u64) * self.stored_block() as u64
    }
}

/// The start of an encrypted file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Header {
    /// The file key, RSA-OAEP encrypted.
    pub wrapped_key: Option<Vec<u8>>,
    /// Plaintext bytes in the last block. 0 means it is full (or there are none).
    pub last_block: u64,
    pub(crate) v2: Option<V2>,
}

/// What format 2 adds.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct V2 {
    pub plain_size: u64,
    pub salt: [u8; 16],
    pub nonce: [u8; 16],
    /// The whole header as it is in the file.
    raw: Vec<u8>,
}

impl V2 {
    /// The checks for the key and the header follow from what comes before them, which
    /// the two functions get.
    pub(crate) fn new(
        plain_size: u64,
        salt: [u8; 16],
        nonce: [u8; 16],
        wrapped_key: Option<&[u8]>,
        key_check: [u8; TAG],
        tag: impl FnOnce(&[u8]) -> [u8; TAG],
    ) -> Self {
        let mut raw = MAGIC.to_vec();
        raw.push(if wrapped_key.is_some() { HAS_WRAPPED_KEY } else { 0 });
        raw.extend(plain_size.to_le_bytes());
        raw.extend(salt);
        raw.extend(nonce);
        if let Some(key) = wrapped_key {
            raw.extend((key.len() as u16).to_le_bytes());
            raw.extend(key);
        }
        raw.extend(key_check);
        raw.extend(tag(&raw));
        raw.extend(checksum(&raw));
        V2 { plain_size, salt, nonce, raw }
    }

    /// No byte changed by accident. This needs no key, so it can't catch intent.
    pub(crate) fn intact(&self) -> bool {
        let (content, sum) = self.raw.split_at(self.raw.len() - CHECKSUM);
        checksum(content) == *sum
    }

    pub(crate) fn key_check(&self) -> &[u8] {
        &self.raw[self.raw.len() - CHECKSUM - 2 * TAG..][..TAG]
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
        Header { wrapped_key, last_block: size % BLOCK_SIZE as u64, v2: None }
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
        out.extend(self.last_block.to_le_bytes());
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
        Ok(Header { wrapped_key, last_block, v2: None })
    }

    fn read_v2(from: &mut impl Read, first: u8) -> Result<Self> {
        if take::<3>(from).map_err(short(Error::NotEncrypted))? != MAGIC[1..] {
            return Err(Error::NotEncrypted);
        }
        if first != MAGIC[0] {
            return Err(Error::NeedsNewerVersion);
        }
        let damaged = || short(Error::Damaged { block: None });
        // Kept as it is, so that the checks cover what the file really says.
        let mut raw = MAGIC.to_vec();
        raw.extend(take::<41>(from).map_err(damaged())?);
        let field = |at: usize| raw[at..][..16].try_into().unwrap();
        let (flags, salt, nonce) = (raw[4], field(13), field(29));
        let plain_size = u64::from_le_bytes(raw[5..13].try_into().unwrap());
        let mut wrapped_key = None;
        if flags & HAS_WRAPPED_KEY != 0 {
            let len = take::<2>(from).map_err(damaged())?;
            raw.extend(len);
            let len = u16::from_le_bytes(len) as usize;
            if len == 0 || len > MAX_WRAPPED_KEY {
                return Err(Error::Damaged { block: None });
            }
            let key = take_vec(from, len).map_err(damaged())?;
            raw.extend(&key);
            wrapped_key = Some(key);
        }
        raw.extend(take::<{ 2 * TAG + CHECKSUM }>(from).map_err(damaged())?);
        let v2 = V2 { plain_size, salt, nonce, raw };
        if flags & !HAS_WRAPPED_KEY != 0 {
            // A later version means something by it, or it was hit by damage.
            return Err(if v2.intact() { Error::NeedsNewerVersion } else { Error::Damaged { block: None } });
        }
        Ok(Header { wrapped_key, last_block: plain_size % BLOCK_SIZE as u64, v2: Some(v2) })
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
        if let Some(v2) = &header.v2 {
            let info = Self::salvage(header.clone(), total_size)?;
            let expected = v2.plain_size.div_ceil(BLOCK_SIZE as u64);
            let body = total_size.saturating_sub(header.len() as u64);
            let size = expected.checked_mul(Format::V2.stored_block() as u64);
            return if v2.intact() && size == Some(body) { Ok(info) } else { Err(Error::Damaged { block: None }) };
        }
        let block = BLOCK_SIZE as u64;
        let body = total_size.checked_sub(header.len() as u64).ok_or(Error::NotEncrypted)?;
        if body % block != 0 || (body == 0 && header.last_block != 0) {
            return Err(Error::NotEncrypted);
        }
        // A plaintext of exactly N MiB stores 0 here. The Python engine took that
        // literally on decryption and dropped the last, full, block.
        let padding = if header.last_block == 0 { 0 } else { block - header.last_block };
        Ok(Info { blocks: body / block, plain_size: body - padding, header, missing: 0 })
    }

    /// Like [`Info::new`], making the most of a damaged header or a file that was cut off.
    pub fn salvage(header: Header, total_size: u64) -> Result<Self> {
        let block = BLOCK_SIZE as u64;
        let body = total_size.saturating_sub(header.len() as u64);
        let there = body.div_ceil(header.format().stored_block() as u64);
        let all = there.saturating_mul(block);
        let Some(v2) = &header.v2 else {
            let cut = !body.is_multiple_of(block);
            let padding = if header.last_block == 0 || cut || body == 0 { 0 } else { block - header.last_block };
            return Ok(Info { blocks: there, plain_size: all - padding, header, missing: cut as u64 });
        };
        let promised = v2.plain_size.div_ceil(block);
        // An intact header is right about the size. A damaged one may not be.
        let (plain_size, missing) = if v2.intact() || promised == there {
            (v2.plain_size.min(all), promised.saturating_sub(there))
        } else {
            (all, 0)
        };
        Ok(Info { blocks: plain_size.div_ceil(block), plain_size, header, missing })
    }

    pub fn read(path: &Path) -> Result<Self> {
        Self::of(&File::open(path)?, false)
    }

    pub(crate) fn of(mut file: &File, salvage: bool) -> Result<Self> {
        let header = Header::read(&mut file)?;
        let size = file.metadata()?.len();
        if salvage { Info::salvage(header, size) } else { Info::new(header, size) }
    }

    pub fn format(&self) -> Format {
        self.header.format()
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
