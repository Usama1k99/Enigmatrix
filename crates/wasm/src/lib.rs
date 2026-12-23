//! The engine for browsers. Files are `Uint8Array`s, RSA keys are PEM strings, and
//! failures are thrown as `Error`s with a message fit to show.
//!
//! These calls block, so run them in a Web Worker.

use enigmatrix_core as core;
use js_sys::{Error, Function};
use wasm_bindgen::prelude::*;

fn error(e: impl ToString) -> JsValue {
    Error::new(&e.to_string()).into()
}

/// Report after each block as `(percent, block, blocks)`.
fn blocks(
    cipher: &core::Cipher,
    direction: core::Direction,
    data: &mut [u8],
    progress: Option<Function>,
) -> Result<(), JsValue> {
    let mut work = cipher.workspace(1);
    let total = data.len() / core::BLOCK_SIZE;
    for (i, block) in data.chunks_exact_mut(core::BLOCK_SIZE).enumerate() {
        cipher.process(direction, i as u64, block, &mut work);
        if let Some(f) = &progress {
            let done = i + 1;
            f.call3(&JsValue::NULL, &(done as f64 * 100.0 / total as f64).floor().into(), &done.into(), &total.into())?;
        }
    }
    Ok(())
}

/// Encrypt a file's contents, optionally wrapping the key with a public RSA key.
#[wasm_bindgen(js_name = encrypt)]
pub fn encrypt(
    data: Vec<u8>,
    key: &str,
    public_pem: Option<String>,
    progress: Option<Function>,
) -> Result<Vec<u8>, JsValue> {
    if key.chars().count() < core::MIN_KEY_LEN {
        return Err(error(format!("Key must be at least {} characters long", core::MIN_KEY_LEN)));
    }
    let rsa = public_pem.filter(|p| !p.is_empty()).map(|p| core::PublicKey::from_pem(&p)).transpose().map_err(error)?;
    let (mut out, start) = core::frame(data, key.as_bytes(), rsa.as_ref()).map_err(error)?;
    blocks(&core::Cipher::new(key.as_bytes()), core::Direction::Encrypt, &mut out[start..], progress)?;
    Ok(out)
}

/// Decrypt a file's contents with the key, or the private RSA key it was encrypted for.
#[wasm_bindgen(js_name = decrypt)]
pub fn decrypt(
    mut data: Vec<u8>,
    key: Option<String>,
    private_pem: Option<String>,
    progress: Option<Function>,
) -> Result<Vec<u8>, JsValue> {
    let header = core::Header::read(&mut data.as_slice()).map_err(error)?;
    let info = core::Info::new(header, data.len() as u64).map_err(error)?;
    let rsa =
        private_pem.filter(|p| !p.is_empty()).map(|p| core::PrivateKey::from_pem(&p)).transpose().map_err(error)?;
    let secret = match (&rsa, &key) {
        (Some(rsa), _) if info.needs_private_key() => core::Secret::PrivateKey(rsa),
        (_, Some(key)) if !key.is_empty() => core::Secret::Key(key.as_bytes()),
        _ if info.needs_private_key() => return Err(error(core::Error::NeedsPrivateKey)),
        _ => return Err(error(core::Error::NeedsKey)),
    };
    let cipher = secret.cipher(&info.header).map_err(error)?;
    let start = info.header.len();
    blocks(&cipher, core::Direction::Decrypt, &mut data[start..], progress)?;
    core::unframe(&mut data, &info);
    Ok(data)
}

/// Whether encrypted data needs a private RSA key. Throws if it isn't encrypted data.
#[wasm_bindgen(js_name = needsPrivateKey)]
pub fn needs_private_key(data: &[u8]) -> Result<bool, JsValue> {
    let header = core::Header::read(&mut &data[..]).map_err(error)?;
    Ok(core::Info::new(header, data.len() as u64).map_err(error)?.needs_private_key())
}

/// A new RSA key pair as `[privatePem, publicPem]`.
#[wasm_bindgen(js_name = generateKeypair)]
pub fn generate_keypair(bits: Option<usize>) -> Result<Vec<String>, JsValue> {
    let pair = core::KeyPair::generate(bits.unwrap_or(core::RSA_KEY_BITS)).map_err(error)?;
    Ok(vec![pair.private_pem.to_string(), pair.public_pem])
}
