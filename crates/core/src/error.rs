use std::fmt;
use std::io;

pub type Result<T> = std::result::Result<T, Error>;

#[derive(Debug)]
#[non_exhaustive]
pub enum Error {
    Io(io::Error),
    /// The header or size doesn't fit the Enigmatrix format.
    NotEncrypted,
    /// The file was encrypted with an RSA public key and needs its private key.
    NeedsPrivateKey,
    /// No key was given for a file that isn't RSA-protected.
    NeedsKey,
    /// The private key doesn't belong to this file.
    WrongPrivateKey,
    /// The key is too long for the RSA key to wrap.
    KeyTooLongForRsa {
        max: usize,
    },
    /// The PEM text isn't an RSA key of the expected kind.
    BadRsaKey(&'static str),
    /// A progress callback asked to stop, or the file was cancelled.
    Cancelled,
    /// Another unfinished file in the queue has the same output.
    OutputInUse,
}

impl Error {
    /// A short name for programs to test, which stays the same between versions.
    pub fn code(&self) -> &'static str {
        match self {
            Error::Io(e) if e.kind() == io::ErrorKind::StorageFull => "disk_full",
            Error::Io(_) => "io",
            Error::NotEncrypted => "not_encrypted",
            Error::NeedsPrivateKey => "needs_rsa_key",
            Error::NeedsKey => "needs_password",
            Error::WrongPrivateKey => "wrong_rsa_key",
            Error::KeyTooLongForRsa { .. } => "password_too_long",
            Error::BadRsaKey(_) => "bad_rsa_key",
            Error::Cancelled => "cancelled",
            Error::OutputInUse => "output_in_use",
        }
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Io(e) => e.fmt(f),
            Error::NotEncrypted => f.write_str("This file wasn't encrypted with Enigmatrix, or it's damaged"),
            Error::NeedsPrivateKey => {
                f.write_str("This file was encrypted with an RSA key, so it needs the matching private key")
            }
            Error::NeedsKey => f.write_str("This file needs the key it was encrypted with"),
            Error::WrongPrivateKey => f.write_str("Incorrect RSA key provided"),
            Error::KeyTooLongForRsa { max } => {
                write!(f, "The key is too long for this RSA key, which fits at most {max} bytes")
            }
            Error::BadRsaKey(why) => f.write_str(why),
            Error::Cancelled => f.write_str("Cancelled"),
            Error::OutputInUse => f.write_str("Another file in the queue has the same output"),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Error::Io(e) => Some(e),
            _ => None,
        }
    }
}

impl From<io::Error> for Error {
    fn from(e: io::Error) -> Self {
        Error::Io(e)
    }
}
