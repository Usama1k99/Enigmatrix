//! RSA wrapping of file keys, interchangeable with PyCryptodome's `PKCS1_OAEP`.

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};

use getrandom::SysRng;
use getrandom::rand_core::UnwrapErr;
use rsa::Oaep;
use rsa::pkcs1::{DecodeRsaPrivateKey, DecodeRsaPublicKey, EncodeRsaPrivateKey, LineEnding};
use rsa::pkcs8::{DecodePrivateKey, DecodePublicKey, EncodePublicKey};
use rsa::traits::PublicKeyParts;
use sha1::Sha1;
use sha2::Sha256;
use zeroize::Zeroizing;

use crate::{Error, Result};

pub const RSA_KEY_BITS: usize = 4096;

/// What OAEP with SHA-1 or SHA-256 takes away from the space for the message.
const OAEP_OVERHEAD: [usize; 2] = [2 * 20 + 2, 2 * 32 + 2];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyKind {
    Public,
    Private,
}

/// Tell a public PEM from a private one without parsing the key.
pub fn key_kind(pem: &str) -> Option<KeyKind> {
    if pem.contains("PRIVATE KEY-----") {
        Some(KeyKind::Private)
    } else if pem.contains("PUBLIC KEY-----") {
        Some(KeyKind::Public)
    } else {
        None
    }
}

#[derive(Clone)]
pub struct PublicKey(rsa::PublicKey);

#[derive(Clone)]
pub struct PrivateKey(rsa::PrivateKey);

/// A new key pair as PEM text, in the formats PyCryptodome exports.
pub struct KeyPair {
    pub private_pem: Zeroizing<String>,
    pub public_pem: String,
}

impl KeyPair {
    pub fn generate(bits: usize) -> Result<Self> {
        let failed = |_| Error::BadRsaKey("Couldn't generate an RSA key of that size");
        let key = rsa::PrivateKey::new(&mut UnwrapErr(SysRng), bits).map_err(failed)?;
        let public_pem = key
            .to_public_key()
            .to_public_key_pem(LineEnding::LF)
            .map_err(|_| Error::BadRsaKey("Couldn't write the public key"))?;
        let private_pem =
            key.to_pkcs1_pem(LineEnding::LF).map_err(|_| Error::BadRsaKey("Couldn't write the private key"))?;
        Ok(KeyPair { private_pem, public_pem })
    }

    /// Write `<name>_private.pem` and `<name>_public.pem`, returning their paths.
    pub fn save(&self, folder: &Path, name: &str) -> Result<[PathBuf; 2]> {
        let [private, public] = ["private", "public"].map(|kind| folder.join(format!("{name}_{kind}.pem")));
        let mut options = OpenOptions::new();
        options.write(true).create(true).truncate(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        options.open(&private)?.write_all(self.private_pem.as_bytes())?;
        fs::write(&public, &self.public_pem)?;
        Ok([private, public])
    }
}

impl PublicKey {
    pub fn from_pem(pem: &str) -> Result<Self> {
        let pem = pem.trim();
        rsa::PublicKey::from_public_key_pem(pem)
            .ok()
            .or_else(|| rsa::PublicKey::from_pkcs1_pem(pem).ok())
            .map(PublicKey)
            .ok_or(Error::BadRsaKey("This isn't a public RSA key in PEM format"))
    }

    /// Wrap a password for format 1.
    pub fn wrap(&self, key: &[u8]) -> Result<Vec<u8>> {
        let max = self.0.size().saturating_sub(OAEP_OVERHEAD[0]);
        self.0.encrypt(&mut UnwrapErr(SysRng), Oaep::<Sha1>::new(), key).map_err(|_| Error::KeyTooLongForRsa { max })
    }

    /// Wrap the random key of a file for format 2.
    pub(crate) fn wrap_random(&self, key: &[u8; 32]) -> Result<Vec<u8>> {
        if self.0.size() < OAEP_OVERHEAD[1] + key.len() {
            return Err(Error::BadRsaKey("This RSA key is too short"));
        }
        let wrapped = self.0.encrypt(&mut UnwrapErr(SysRng), Oaep::<Sha256>::new(), key);
        wrapped.map_err(|_| Error::BadRsaKey("This RSA key doesn't work"))
    }
}

impl PrivateKey {
    pub fn from_pem(pem: &str) -> Result<Self> {
        let pem = pem.trim();
        rsa::PrivateKey::from_pkcs1_pem(pem)
            .ok()
            .or_else(|| rsa::PrivateKey::from_pkcs8_pem(pem).ok())
            .map(PrivateKey)
            .ok_or(Error::BadRsaKey("This isn't an unencrypted private RSA key in PEM format"))
    }

    /// The password in a file of format 1.
    pub fn unwrap(&self, wrapped: &[u8]) -> Result<Zeroizing<Vec<u8>>> {
        self.0.decrypt(Oaep::<Sha1>::new(), wrapped).map(Zeroizing::new).map_err(|_| Error::WrongPrivateKey)
    }

    pub(crate) fn unwrap_random(&self, wrapped: &[u8]) -> Result<Zeroizing<Vec<u8>>> {
        self.0.decrypt(Oaep::<Sha256>::new(), wrapped).map(Zeroizing::new).map_err(|_| Error::WrongPrivateKey)
    }
}
