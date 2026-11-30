//! Errors of the tool and their exit codes (documented in `--help`).

use std::fmt;

/// Everything went well.
pub const EXIT_OK: i32 = 0;
/// Any other error (a file that cannot be read or written, an unknown version…).
pub const EXIT_ERROR: i32 = 1;
/// Wrong usage: unknown command or option, missing argument.
pub const EXIT_USAGE: i32 = 2;
/// The password, the recovery key or the identity does not open the repository.
pub const EXIT_PASSWORD: i32 = 3;
/// The repository is damaged: an object or a restored file does not match its checksum.
pub const EXIT_DAMAGED: i32 = 4;

/// An error, with the message the user reads (in Spanish).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CliError {
    Usage(String),
    Password(String),
    Damaged(String),
    Other(String),
}

impl CliError {
    /// The exit code of the process.
    #[must_use]
    pub const fn code(&self) -> i32 {
        match self {
            Self::Usage(_) => EXIT_USAGE,
            Self::Password(_) => EXIT_PASSWORD,
            Self::Damaged(_) => EXIT_DAMAGED,
            Self::Other(_) => EXIT_ERROR,
        }
    }

    pub(crate) fn usage(m: impl Into<String>) -> Self {
        Self::Usage(m.into())
    }

    pub(crate) fn other(m: impl Into<String>) -> Self {
        Self::Other(m.into())
    }

    pub(crate) fn damaged(m: impl Into<String>) -> Self {
        Self::Damaged(m.into())
    }
}

impl fmt::Display for CliError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Usage(m) | Self::Password(m) | Self::Damaged(m) | Self::Other(m) => {
                f.write_str(m)
            }
        }
    }
}

/// An I/O error on `what` (a path).
pub(crate) fn io(what: impl fmt::Display, e: &std::io::Error) -> CliError {
    CliError::other(format!("{what}: {e}"))
}

/// An error of the format crate on `what`: a corrupt object is a damaged repository.
pub(crate) fn dedup(what: impl fmt::Display, e: arka_dedup::DedupError) -> CliError {
    use arka_dedup::DedupError as E;
    match e {
        E::Corrupt { .. } => CliError::damaged(format!("{what} está dañado: {e}")),
        E::Decrypt(_) => CliError::damaged(format!(
            "no se ha podido descifrar {what} (dañado, o de otra clave): {e}"
        )),
        E::Unsupported { .. } => CliError::other(format!(
            "{what} usa un formato más nuevo que esta versión de arka-restore: {e}"
        )),
        other => CliError::other(format!("{what}: {other}")),
    }
}

/// Result of the tool.
pub type Result<T, E = CliError> = std::result::Result<T, E>;
