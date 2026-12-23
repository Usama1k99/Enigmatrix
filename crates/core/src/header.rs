use std::fs::File;
use std::io::Read;
use std::path::Path;

use crate::{BLOCK_SIZE, Error, Result};

/// Room for an RSA-32768 wrapped key; anything larger isn't a real header.
const MAX_WRAPPED_KEY: usize = 4096;

/// The start of an encrypted file (all integers little-endian):
///
/// ```text
/// u8   1 if the key is stored RSA-encrypted, else 0
/// u32  length of the RSA-encrypted key   (only if the flag is 1)
/// [u8] RSA-encrypted key                 (only if the flag is 1)
/// u64  plaintext length modulo 1 MiB
/// ```
///
/// Zero-padded whole blocks follow.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Header {
    /// The file key, RSA-OAEP encrypted.
    pub wrapped_key: Option<Vec<u8>>,
    /// Plaintext bytes in the last block. 0 means it is full (or there are none).
    pub last_block: u64,
}

/// What the header and size of an encrypted file say about it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Info {
    pub header: Header,
    pub blocks: u64,
    /// Size of the file once decrypted.
    pub plain_size: u64,
}

impl Header {
    pub(crate) fn for_plaintext(size: u64, wrapped_key: Option<Vec<u8>>) -> Self {
        Header { wrapped_key, last_block: size % BLOCK_SIZE as u64 }
    }

    pub fn to_bytes(&self) -> Vec<u8> {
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
        9 + self.wrapped_key.as_ref().map_or(0, |k| 4 + k.len())
    }

    /// Read a header. Anything that can't be one is [`Error::NotEncrypted`].
    pub fn read(from: &mut impl Read) -> Result<Self> {
        fn take<const N: usize>(from: &mut impl Read) -> Result<[u8; N]> {
            let mut buf = [0; N];
            read_exact(from, &mut buf)?;
            Ok(buf)
        }
        let wrapped_key = match take::<1>(from)?[0] {
            0 => None,
            1 => {
                let len = u32::from_le_bytes(take(from)?) as usize;
                if len == 0 || len > MAX_WRAPPED_KEY {
                    return Err(Error::NotEncrypted);
                }
                let mut key = vec![0; len];
                read_exact(from, &mut key)?;
                Some(key)
            }
            _ => return Err(Error::NotEncrypted),
        };
        let last_block = u64::from_le_bytes(take(from)?);
        if last_block >= BLOCK_SIZE as u64 {
            return Err(Error::NotEncrypted);
        }
        Ok(Header { wrapped_key, last_block })
    }
}

fn read_exact(from: &mut impl Read, buf: &mut [u8]) -> Result<()> {
    from.read_exact(buf).map_err(|e| match e.kind() {
        std::io::ErrorKind::UnexpectedEof => Error::NotEncrypted,
        _ => Error::Io(e),
    })
}

impl Info {
    /// Check the header against the total size of the encrypted data.
    pub fn new(header: Header, total_size: u64) -> Result<Self> {
        let block = BLOCK_SIZE as u64;
        let body = total_size.checked_sub(header.len() as u64).ok_or(Error::NotEncrypted)?;
        if body % block != 0 || (body == 0 && header.last_block != 0) {
            return Err(Error::NotEncrypted);
        }
        // A plaintext of exactly N MiB stores 0 here. The Python engine took that
        // literally on decryption and dropped the last, full, block.
        let padding = if header.last_block == 0 { 0 } else { block - header.last_block };
        Ok(Info { blocks: body / block, plain_size: body - padding, header })
    }

    pub fn read(path: &Path) -> Result<Self> {
        Self::of(&File::open(path)?)
    }

    pub(crate) fn of(mut file: &File) -> Result<Self> {
        let header = Header::read(&mut file)?;
        Info::new(header, file.metadata()?.len())
    }

    /// The file key is RSA-encrypted, so decrypting takes the private key.
    pub fn needs_private_key(&self) -> bool {
        self.header.wrapped_key.is_some()
    }
}

/// Size of a file once encrypted, without RSA.
pub fn encrypted_size(plain_size: u64) -> u64 {
    9 + plain_size.next_multiple_of(BLOCK_SIZE as u64)
}
