//! The file format on in-memory buffers, reusing the caller's allocation.

use crate::header::Info;
use crate::{BLOCK_SIZE, Cipher, Direction, Header, PublicKey, Result, Secret};

/// Lay plaintext out as an encrypted file, header first and blocks padded, but not
/// encrypted yet. Returns the buffer and where the blocks start.
///
/// [`encrypt_bytes`] does this and the encryption; use this to run the blocks
/// yourself, for instance to report progress.
pub fn frame(mut data: Vec<u8>, key: &[u8], rsa: Option<&PublicKey>) -> Result<(Vec<u8>, usize)> {
    let size = data.len();
    let header = Header::for_plaintext(size as u64, rsa.map(|r| r.wrap(key)).transpose()?).to_bytes();
    let total = header.len() + size.next_multiple_of(BLOCK_SIZE);
    data.reserve_exact(total - size);
    data.resize(total, 0);
    data.copy_within(..size, header.len());
    data[..header.len()].copy_from_slice(&header);
    Ok((data, header.len()))
}

/// Strip the header and padding from a buffer whose blocks have been decrypted.
pub fn unframe(data: &mut Vec<u8>, info: &Info) {
    let (start, size) = (info.header.len(), info.plain_size as usize);
    data.copy_within(start..start + size, 0);
    data.truncate(size);
}

/// Encrypt a buffer into the same bytes [`crate::encrypt_file`] would write.
pub fn encrypt_bytes(data: Vec<u8>, key: &[u8], rsa: Option<&PublicKey>, threads: usize) -> Result<Vec<u8>> {
    let (mut data, start) = frame(data, key, rsa)?;
    Cipher::new(key).process_parallel(Direction::Encrypt, 0, &mut data[start..], threads);
    Ok(data)
}

/// Decrypt a buffer holding a whole encrypted file.
pub fn decrypt_bytes(mut data: Vec<u8>, secret: Secret<'_>, threads: usize) -> Result<Vec<u8>> {
    let info = Info::new(Header::read(&mut data.as_slice())?, data.len() as u64)?;
    let start = info.header.len();
    secret.cipher(&info.header)?.process_parallel(Direction::Decrypt, 0, &mut data[start..], threads);
    unframe(&mut data, &info);
    Ok(data)
}
