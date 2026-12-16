//! Error type of all readers.

use std::fmt;
use std::path::PathBuf;

pub type Result<T> = std::result::Result<T, Error>;

#[derive(Debug)]
pub enum Error {
    /// A file could not be read.
    Io { path: PathBuf, source: std::io::Error },
    /// SQLite reported an error while reading a catalog.
    Sqlite(rusqlite::Error),
    /// The catalog is being written right now (non-empty `-journal` or `-wal` next to it): the other program must be
    /// closed first.
    CatalogBusy { path: PathBuf },
    /// The catalog changed while it was copied/read, also after a retry.
    ChangedWhileReading { path: PathBuf },
    /// The path is not a catalog or file of the expected kind.
    NotRecognized { path: PathBuf, reason: String },
    /// A required table or column is missing.
    MissingSchema { what: String },
    /// A file is malformed (truncated, wrong syntax, out of bounds).
    Malformed { path: PathBuf, reason: String },
    /// A file exceeds the size limit for its kind.
    TooLarge { path: PathBuf, limit: u64 },
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Io { path, source } => write!(f, "cannot read {}: {source}", path.display()),
            Error::Sqlite(e) => write!(f, "catalog database: {e}"),
            Error::CatalogBusy { path } => write!(f, "catalog is open for writing in another program: {}", path.display()),
            Error::ChangedWhileReading { path } => write!(f, "catalog changed while reading: {}", path.display()),
            Error::NotRecognized { path, reason } => write!(f, "not recognized ({reason}): {}", path.display()),
            Error::MissingSchema { what } => write!(f, "catalog lacks {what}"),
            Error::Malformed { path, reason } => write!(f, "malformed file ({reason}): {}", path.display()),
            Error::TooLarge { path, limit } => write!(f, "file larger than {limit} bytes: {}", path.display()),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Error::Io { source, .. } => Some(source),
            Error::Sqlite(e) => Some(e),
            _ => None,
        }
    }
}

impl From<rusqlite::Error> for Error {
    fn from(e: rusqlite::Error) -> Self {
        Error::Sqlite(e)
    }
}

impl Error {
    pub(crate) fn io(path: impl Into<PathBuf>, source: std::io::Error) -> Self {
        Error::Io { path: path.into(), source }
    }
    pub(crate) fn malformed(path: impl Into<PathBuf>, reason: impl Into<String>) -> Self {
        Error::Malformed { path: path.into(), reason: reason.into() }
    }
}
