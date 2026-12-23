//! `import enigmatrix`: the engine for Python programs, with no Python in it.
//!
//! Every call releases the GIL. RSA keys are passed as PEM text.

use std::ops::ControlFlow;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, mpsc};
use std::time::Duration;

use enigmatrix_core as core;
use pyo3::create_exception;
use pyo3::exceptions::{PyOSError, PyValueError};
use pyo3::prelude::*;
use pyo3::types::PyBytes;

create_exception!(enigmatrix, WrongPassword, PyValueError, "The file was encrypted with another key.");
create_exception!(enigmatrix, Damaged, PyValueError, "The file changed after it was encrypted, or a part is missing.");

fn error(e: core::Error) -> PyErr {
    match e {
        // Keeps errno, so Python sees FileNotFoundError, PermissionError...
        core::Error::Io(e) => PyErr::from(e),
        core::Error::Cancelled => PyOSError::new_err("Cancelled"),
        core::Error::WrongPassword | core::Error::WrongPasswordOrDamaged => WrongPassword::new_err(e.to_string()),
        core::Error::Damaged { .. } => Damaged::new_err(e.to_string()),
        e => PyValueError::new_err(e.to_string()),
    }
}

fn format(number: u64) -> PyResult<core::Format> {
    core::Format::from_number(number).ok_or_else(|| PyValueError::new_err(format!("There is no format {number}")))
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
    job: impl Send + FnOnce(core::Options<'_>) -> core::Result<core::Outcome>,
) -> PyResult<core::Outcome> {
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

/// The key for a new file. Only one with RSA in format 2 can do without.
fn new_key<'a>(key: &'a Option<Text>, rsa: &Option<core::PublicKey>, format: core::Format) -> PyResult<&'a [u8]> {
    match key {
        Some(key) => Ok(key.bytes()),
        None if rsa.is_some() && format == core::Format::V2 => Ok(&[]),
        None => Err(PyValueError::new_err("A key is needed to encrypt this")),
    }
}

/// Encrypt a file with a key, or for the holder of a private RSA key. With `public_pem`,
/// format 2 uses a random key and `key` can be left out.
///
/// `progress(blocks_done, blocks_total)` runs on the calling
/// thread; raising in it cancels the job. `threads=0` uses every core. `format=1` makes
/// a file that versions up to 3.2 can open.
#[pyfunction]
#[pyo3(signature = (input, output, key=None, public_pem=None, threads=0, progress=None, format=2))]
#[allow(clippy::too_many_arguments)]
fn encrypt_file(
    py: Python<'_>,
    input: PathBuf,
    output: PathBuf,
    key: Option<Text>,
    public_pem: Option<Text>,
    threads: usize,
    progress: Option<Py<PyAny>>,
    format: u64,
) -> PyResult<()> {
    let rsa = public_key(public_pem)?;
    let format = self::format(format)?;
    let key = new_key(&key, &rsa, format)?;
    let task = core::Task::encrypt(&input, &output, key, rsa.as_ref()).format(format);
    with_progress(py, progress, threads, |o| core::run(task, o)).map(drop)
}

/// Decrypt a file with the key, or with the private RSA key it was encrypted for.
///
/// Raises `WrongPassword` or `Damaged`. Returns whether the result is known to be right:
/// False for files of format 1, which have no reliable check. `force=True` saves what it
/// can of a damaged file, and returns False if any of it is wrong.
#[pyfunction]
#[pyo3(signature = (input, output, key=None, private_pem=None, threads=0, progress=None, force=false))]
#[allow(clippy::too_many_arguments)]
fn decrypt_file(
    py: Python<'_>,
    input: PathBuf,
    output: PathBuf,
    key: Option<Text>,
    private_pem: Option<Text>,
    threads: usize,
    progress: Option<Py<PyAny>>,
    force: bool,
) -> PyResult<bool> {
    let rsa = private_key(private_pem)?;
    let header = std::fs::File::open(&input).map_err(Into::into).and_then(|mut f| core::Header::read(&mut f));
    let secret = secret(header.map_err(error)?.wrapped_key.is_some(), &key, &rsa)?;
    let task = core::Task::decrypt(&input, &output, secret);
    let task = if force { task.force() } else { task };
    with_progress(py, progress, threads, |o| core::run(task, o)).map(|outcome| outcome.verified)
}

/// Encrypt bytes into the contents of an encrypted file.
#[pyfunction]
#[pyo3(signature = (data, key=None, public_pem=None, threads=0, format=2))]
fn encrypt_bytes<'py>(
    py: Python<'py>,
    data: Vec<u8>,
    key: Option<Text>,
    public_pem: Option<Text>,
    threads: usize,
    format: u64,
) -> PyResult<Bound<'py, PyBytes>> {
    let rsa = public_key(public_pem)?;
    let format = self::format(format)?;
    let key = new_key(&key, &rsa, format)?;
    let out = py.detach(|| core::encrypt_bytes_as(format, data, key, rsa.as_ref(), threads)).map_err(error)?;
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

/// The password stored in an RSA-protected file of format 1. Format 2 stores none.
#[pyfunction]
fn unwrap_key<'py>(py: Python<'py>, path: PathBuf, private_pem: Text) -> PyResult<Bound<'py, PyBytes>> {
    let rsa = core::PrivateKey::from_pem(private_pem.pem()?).map_err(error)?;
    let info = core::Info::read(&path).map_err(error)?;
    if info.format() != core::Format::V1 {
        return Err(PyValueError::new_err("Only files of format 1 store the password"));
    }
    let wrapped = info.header.wrapped_key.ok_or_else(|| error(core::Error::NeedsKey))?;
    Ok(PyBytes::new(py, &rsa.unwrap(&wrapped).map_err(error)?))
}

#[pymodule]
fn enigmatrix(m: &Bound<'_, PyModule>) -> PyResult<()> {
    m.add("__version__", core::VERSION)?;
    m.add("BLOCK_SIZE", core::BLOCK_SIZE)?;
    m.add("WrongPassword", m.py().get_type::<WrongPassword>())?;
    m.add("Damaged", m.py().get_type::<Damaged>())?;
    m.add_function(wrap_pyfunction!(encrypt_file, m)?)?;
    m.add_function(wrap_pyfunction!(decrypt_file, m)?)?;
    m.add_function(wrap_pyfunction!(encrypt_bytes, m)?)?;
    m.add_function(wrap_pyfunction!(decrypt_bytes, m)?)?;
    m.add_function(wrap_pyfunction!(file_info, m)?)?;
    m.add_function(wrap_pyfunction!(generate_keypair, m)?)?;
    m.add_function(wrap_pyfunction!(unwrap_key, m)?)?;
    Ok(())
}
