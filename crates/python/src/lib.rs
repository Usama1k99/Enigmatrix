//! `import enigmatrix`: the engine for Python programs, with no Python in it.
//!
//! Every call releases the GIL. RSA keys are passed as PEM text.

use std::ops::ControlFlow;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, mpsc};
use std::time::Duration;

use enigmatrix_core as core;
use pyo3::exceptions::{PyOSError, PyValueError};
use pyo3::prelude::*;
use pyo3::types::PyBytes;

fn error(e: core::Error) -> PyErr {
    match e {
        // Keeps errno, so Python sees FileNotFoundError, PermissionError...
        core::Error::Io(e) => PyErr::from(e),
        core::Error::Cancelled => PyOSError::new_err("Cancelled"),
        e => PyValueError::new_err(e.to_string()),
    }
}

/// A key given as `str` or `bytes`.
#[derive(FromPyObject)]
enum Text {
    Str(String),
    Bytes(Vec<u8>),
}

impl Text {
    fn bytes(&self) -> &[u8] {
        match self {
            Text::Str(s) => s.as_bytes(),
            Text::Bytes(b) => b,
        }
    }
    fn pem(&self) -> PyResult<&str> {
        std::str::from_utf8(self.bytes()).map_err(|_| PyValueError::new_err("The RSA key isn't PEM text"))
    }
}

/// Run `job` without the GIL. `progress` is called on the calling thread, because
/// callers such as Qt programs may not touch their objects from any other.
fn with_progress(
    py: Python<'_>,
    progress: Option<Py<PyAny>>,
    threads: usize,
    job: impl Send + FnOnce(core::Options<'_>) -> core::Result<()>,
) -> PyResult<()> {
    let Some(progress) = progress else {
        return py.detach(|| job(core::Options { threads, progress: None })).map_err(error);
    };
    let cancelled = AtomicBool::new(false);
    let (sender, receiver) = mpsc::channel();
    let receiver = Mutex::new(receiver);
    std::thread::scope(|scope| {
        let cancelled = &cancelled;
        let job = scope.spawn(move || {
            // Dropping the sender with this closure ends the loop below.
            let report = move |done: u64, total: u64| {
                let _ = sender.send((done, total));
                if cancelled.load(Ordering::Relaxed) { ControlFlow::Break(()) } else { ControlFlow::Continue(()) }
            };
            job(core::Options { threads, progress: Some(&report) })
        });
        let mut raised = None;
        loop {
            let next = py.detach(|| receiver.lock().unwrap().recv_timeout(Duration::from_millis(100)));
            let called = match next {
                Ok(counts) if raised.is_none() => progress.call1(py, counts).map(drop),
                Ok(_) => continue,
                Err(mpsc::RecvTimeoutError::Timeout) => py.check_signals(),
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            };
            if let Err(e) = called {
                raised.get_or_insert(e);
                cancelled.store(true, Ordering::Relaxed);
            }
        }
        let result = py.detach(|| job.join());
        match raised {
            Some(e) => Err(e),
            None => result.unwrap_or_else(|panic| std::panic::resume_unwind(panic)).map_err(error),
        }
    })
}

fn public_key(pem: Option<Text>) -> PyResult<Option<core::PublicKey>> {
    pem.map(|p| core::PublicKey::from_pem(p.pem()?).map_err(error)).transpose()
}

fn private_key(pem: Option<Text>) -> PyResult<Option<core::PrivateKey>> {
    pem.map(|p| core::PrivateKey::from_pem(p.pem()?).map_err(error)).transpose()
}

/// Whichever secret the file needs, or the engine's error for the missing one.
fn secret<'a>(needs_rsa: bool, key: &'a Option<Text>, rsa: &'a Option<core::PrivateKey>) -> PyResult<core::Secret<'a>> {
    match (needs_rsa, key, rsa) {
        (true, _, Some(rsa)) => Ok(core::Secret::PrivateKey(rsa)),
        (true, _, None) => Err(error(core::Error::NeedsPrivateKey)),
        (false, Some(key), _) => Ok(core::Secret::Key(key.bytes())),
        (false, None, _) => Err(error(core::Error::NeedsKey)),
    }
}

/// Encrypt a file. `progress(blocks_done, blocks_total)` runs on the calling
/// thread; raising in it cancels the job. `threads=0` uses every core.
#[pyfunction]
#[pyo3(signature = (input, output, key, public_pem=None, threads=0, progress=None))]
fn encrypt_file(
    py: Python<'_>,
    input: PathBuf,
    output: PathBuf,
    key: Text,
    public_pem: Option<Text>,
    threads: usize,
    progress: Option<Py<PyAny>>,
) -> PyResult<()> {
    let rsa = public_key(public_pem)?;
    with_progress(py, progress, threads, |o| core::encrypt_file(&input, &output, key.bytes(), rsa.as_ref(), o))
}

/// Decrypt a file with the key, or with the private RSA key it was encrypted for.
#[pyfunction]
#[pyo3(signature = (input, output, key=None, private_pem=None, threads=0, progress=None))]
fn decrypt_file(
    py: Python<'_>,
    input: PathBuf,
    output: PathBuf,
    key: Option<Text>,
    private_pem: Option<Text>,
    threads: usize,
    progress: Option<Py<PyAny>>,
) -> PyResult<()> {
    let rsa = private_key(private_pem)?;
    let secret = secret(core::Info::read(&input).map_err(error)?.needs_private_key(), &key, &rsa)?;
    with_progress(py, progress, threads, |o| core::decrypt_file(&input, &output, secret, o))
}

/// Encrypt bytes into the contents of an encrypted file.
#[pyfunction]
#[pyo3(signature = (data, key, public_pem=None, threads=0))]
fn encrypt_bytes<'py>(
    py: Python<'py>,
    data: Vec<u8>,
    key: Text,
    public_pem: Option<Text>,
    threads: usize,
) -> PyResult<Bound<'py, PyBytes>> {
    let rsa = public_key(public_pem)?;
    let out = py.detach(|| core::encrypt_bytes(data, key.bytes(), rsa.as_ref(), threads)).map_err(error)?;
    Ok(PyBytes::new(py, &out))
}

/// Decrypt the contents of an encrypted file.
#[pyfunction]
#[pyo3(signature = (data, key=None, private_pem=None, threads=0))]
fn decrypt_bytes<'py>(
    py: Python<'py>,
    data: Vec<u8>,
    key: Option<Text>,
    private_pem: Option<Text>,
    threads: usize,
) -> PyResult<Bound<'py, PyBytes>> {
    let rsa = private_key(private_pem)?;
    let header = core::Header::read(&mut data.as_slice()).map_err(error)?;
    let secret = secret(header.wrapped_key.is_some(), &key, &rsa)?;
    let out = py.detach(|| core::decrypt_bytes(data, secret, threads)).map_err(error)?;
    Ok(PyBytes::new(py, &out))
}

/// `(needs_private_key, plain_size)` for an encrypted file, or None for any other file.
#[pyfunction]
fn file_info(path: PathBuf) -> PyResult<Option<(bool, u64)>> {
    match core::Info::read(&path) {
        Ok(info) => Ok(Some((info.needs_private_key(), info.plain_size))),
        Err(core::Error::NotEncrypted) => Ok(None),
        Err(e) => Err(error(e)),
    }
}

/// A new RSA key pair as `(private_pem, public_pem)`.
#[pyfunction]
#[pyo3(signature = (bits=core::RSA_KEY_BITS))]
fn generate_keypair(py: Python<'_>, bits: usize) -> PyResult<(String, String)> {
    let pair = py.detach(|| core::KeyPair::generate(bits)).map_err(error)?;
    Ok((pair.private_pem.to_string(), pair.public_pem))
}

/// The key stored in an RSA-protected file.
#[pyfunction]
fn unwrap_key<'py>(py: Python<'py>, path: PathBuf, private_pem: Text) -> PyResult<Bound<'py, PyBytes>> {
    let rsa = core::PrivateKey::from_pem(private_pem.pem()?).map_err(error)?;
    let info = core::Info::read(&path).map_err(error)?;
    let wrapped = info.header.wrapped_key.ok_or_else(|| error(core::Error::NeedsKey))?;
    Ok(PyBytes::new(py, &rsa.unwrap(&wrapped).map_err(error)?))
}

#[pymodule]
fn enigmatrix(m: &Bound<'_, PyModule>) -> PyResult<()> {
    m.add("__version__", core::VERSION)?;
    m.add("BLOCK_SIZE", core::BLOCK_SIZE)?;
    m.add_function(wrap_pyfunction!(encrypt_file, m)?)?;
    m.add_function(wrap_pyfunction!(decrypt_file, m)?)?;
    m.add_function(wrap_pyfunction!(encrypt_bytes, m)?)?;
    m.add_function(wrap_pyfunction!(decrypt_bytes, m)?)?;
    m.add_function(wrap_pyfunction!(file_info, m)?)?;
    m.add_function(wrap_pyfunction!(generate_keypair, m)?)?;
    m.add_function(wrap_pyfunction!(unwrap_key, m)?)?;
    Ok(())
}
