use std::io;

/// Errors of the deduplicated repository format.
#[derive(Debug, thiserror::Error)]
pub enum DedupError {
    /// Reading or writing a local file failed.
    #[error("I/O error: {0}")]
    Io(#[from] io::Error),
    /// An object does not follow the format: bad magic, bad table, bad checksum, a chunk whose
    /// id or length does not match… The object must not be trusted.
    #[error("corrupt {what}: {reason}")]
    Corrupt { what: &'static str, reason: String },
    /// A valid object of a newer or unknown format (`format_version`, algorithm…).
    #[error("unsupported {what}: {reason}")]
    Unsupported { what: &'static str, reason: String },
    /// A caller broke a precondition (a chunk too large, a full pack…).
    #[error("invalid input: {0}")]
    Invalid(String),
    /// The local SQLite database (tree or cache) failed.
    #[error("SQLite error: {0}")]
    Sqlite(#[from] rusqlite::Error),
    /// An encrypted object cannot be decrypted: no key of the destination opens it, or it
    /// was tampered with (`age` authenticates every chunk).
    #[error("cannot decrypt: {0}")]
    Decrypt(String),
    /// The cache belongs to another repository.
    #[error("the index cache belongs to another repository")]
    CacheMismatch,
}

impl DedupError {
    pub(crate) fn corrupt(what: &'static str, reason: impl Into<String>) -> Self {
        Self::Corrupt {
            what,
            reason: reason.into(),
        }
    }

    pub(crate) fn unsupported(what: &'static str, reason: impl Into<String>) -> Self {
        Self::Unsupported {
            what,
            reason: reason.into(),
        }
    }
}
