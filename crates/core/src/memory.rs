//! Encrypting and decrypting buffers, reusing the caller's allocation.

use crate::{FileCipher, Format, Header, Info, PublicKey, Result, Secret};

/// Encrypt a buffer into the contents of an encrypted file.
pub fn encrypt_bytes(data: Vec<u8>, key: &[u8], rsa: Option<&PublicKey>, threads: usize) -> Result<Vec<u8>> {
    encrypt_bytes_as(Format::default(), data, key, rsa, threads)
}

/// Like [`encrypt_bytes`] in the format of your choice.
pub fn encrypt_bytes_as(
    format: Format,
    data: Vec<u8>,
    key: &[u8],
    rsa: Option<&PublicKey>,
    threads: usize,
) -> Result<Vec<u8>> {
    let file = FileCipher::encrypt(data.len() as u64, key, rsa, format)?;
    let mut data = file.frame(data);
    file.process_parallel(&mut data[file.header().len()..], threads)?;
    Ok(data)
}

/// Decrypt a buffer holding a whole encrypted file. Fails if the key is wrong or the
/// data damaged, as far as the file can tell; see [`Format`].
pub fn decrypt_bytes(mut data: Vec<u8>, secret: Secret<'_>, threads: usize) -> Result<Vec<u8>> {
    let info = Info::new(Header::read(&mut data.as_slice())?, data.len() as u64)?;
    let file = FileCipher::decrypt(&info, secret)?;
    if file.last_block_tells() {
        file.check_last_block(&mut data[file.offset(file.blocks() - 1) as usize..].to_vec())?;
    }
    file.process_parallel(&mut data[file.header().len()..], threads)?;
    file.unframe(&mut data);
    Ok(data)
}
