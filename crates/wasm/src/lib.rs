//! The engine for browsers. Files are `Uint8Array`s, RSA keys are PEM strings, and
//! failures are thrown as `Error`s with a message fit to show.
//!
//! These calls block, so run them in a Web Worker.

use enigmatrix_core as core;
use js_sys::{Error, Function};
use wasm_bindgen::prelude::*;

fn error(e: core::Error) -> JsValue {
    let error = Error::new(&e.to_string());
    let set = |name: &str, value: JsValue| js_sys::Reflect::set(&error, &name.into(), &value);
    let _ = set("code", e.code().into());
    if let core::Error::Damaged { block: Some(block) } = e {
        let _ = set("block", (block as f64).into());
    }
    error.into()
}

fn mistake(message: String) -> JsValue {
    Error::new(&message).into()
}

/// Report after each block as `(percent, block, blocks)`.
fn blocks(file: &core::FileCipher, data: &mut [u8], progress: Option<Function>) -> Result<(), JsValue> {
    let mut work = core::Workspace::default();
    let total = file.blocks();
    for i in 0..total {
        let block = file.offset(i) as usize..file.offset(i + 1) as usize;
        file.process(i, &mut data[block], &mut work).map_err(error)?;
        if let Some(f) = &progress {
            let done = (i + 1) as f64;
            f.call3(
                &JsValue::NULL,
                &(done * 100.0 / total as f64).floor().into(),
                &done.into(),
                &(total as f64).into(),
            )?;
        }
    }
    Ok(())
}

/// Encrypt a file's contents with a key, or for the holder of a private RSA key. With
/// `public_pem`, format 2 uses a random key instead of `key`, which can be empty.
///
/// `format` is 2 if left out. 1 is for versions up to 3.2.
#[wasm_bindgen(js_name = encrypt)]
pub fn encrypt(
    data: Vec<u8>,
    key: &str,
    public_pem: Option<String>,
    progress: Option<Function>,
    format: Option<u32>,
) -> Result<Vec<u8>, JsValue> {
    let format = match format {
        Some(n) => core::Format::from_number(n.into()).ok_or_else(|| mistake(format!("There is no format {n}")))?,
        None => core::Format::default(),
    };
    let rsa = public_pem.filter(|p| !p.is_empty()).map(|p| core::PublicKey::from_pem(&p)).transpose().map_err(error)?;
    if key.chars().count() < core::MIN_KEY_LEN && (rsa.is_none() || format == core::Format::V1) {
        return Err(mistake(format!("Key must be at least {} characters long", core::MIN_KEY_LEN)));
    }
    let file = core::FileCipher::encrypt(data.len() as u64, key.as_bytes(), rsa.as_ref(), format).map_err(error)?;
    let mut data = file.frame(data);
    blocks(&file, &mut data, progress)?;
    Ok(data)
}

/// Decrypt a file's contents with the key, or the private RSA key it was encrypted for.
///
/// A wrong key or damaged data throws an error whose `code` is `wrong_password` or
/// `damaged`. Files of format 1 can't always tell.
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
    let file = core::FileCipher::decrypt(&info, secret).map_err(error)?;
    if file.last_block_tells() {
        let last = file.offset(file.blocks() - 1) as usize;
        file.check_last_block(&mut data[last..].to_vec()).map_err(error)?;
    }
    blocks(&file, &mut data, progress)?;
    file.unframe(&mut data);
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
