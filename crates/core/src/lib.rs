//! The Enigmatrix engine: file encryption.
//!
//! ```no_run
//! use std::path::Path;
//! use enigmatrix_core::{Options, Secret, decrypt_file, encrypt_file};
//!
//! let options = Options::default();
//! encrypt_file(Path::new("a.mp4"), Path::new("a.emx"), b"my key", None, options)?;
//! decrypt_file(Path::new("a.emx"), Path::new("b.mp4"), Secret::Key(b"my key"), options)?;
//! # Ok::<(), enigmatrix_core::Error>(())
//! ```
//!
//! Files work with [`encrypt_file`] / [`decrypt_file`], buffers with
//! [`encrypt_bytes`] / [`decrypt_bytes`], and [`FileCipher`] transforms any range of
//! blocks for callers that do their own I/O. [`Queue`] runs many files on one pool of
//! threads, with limits that can change while it works.

mod block;
mod cipher;
mod error;
#[cfg(any(unix, windows))]
mod file;
mod file_cipher;
mod header;
mod memory;
#[cfg(any(unix, windows))]
mod output;
mod pyrandom;
#[cfg(any(unix, windows))]
mod queue;
mod rsa;
mod sha512;

pub use cipher::{Cipher, Direction, Secret, Workspace};
pub use error::{Error, Result};
#[cfg(any(unix, windows))]
pub use file::{Options, Progress, decrypt_file, encrypt_file, run};
pub use file_cipher::FileCipher;
pub use header::{Format, Header, Info, encrypted_size};
pub use memory::{decrypt_bytes, encrypt_bytes, encrypt_bytes_as};
#[cfg(any(unix, windows))]
pub use queue::{Event, Id, Limits, Listener, Outcome, Queue, Task};
pub use rsa::{KeyKind, KeyPair, PrivateKey, PublicKey, RSA_KEY_BITS, key_kind};

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
/// Files of format 1 are processed in blocks of this many bytes (1 MiB).
pub const BLOCK_SIZE: usize = MATRIX_SIZE * MATRIX_SIZE;
/// Shortest key the apps accept, in characters. The engine itself takes any key.
pub const MIN_KEY_LEN: usize = 4;

/// Bytes per block in new files of format 2. The header of a file tells its own.
const V2_BLOCK: usize = 1 << 20;

const MATRIX_SIZE: usize = 1024;
