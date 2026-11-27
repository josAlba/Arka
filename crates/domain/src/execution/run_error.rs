//! Classified errors of a run (SDD §10.3).

use std::fmt;

use crate::shared::DomainError;

/// How an error affects the run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RunErrorKind {
    /// Network, timeout or database lock: retried with backoff.
    Transient,
    /// Credentials, permissions, missing resource or full disk: not retried.
    Permanent,
    /// The user cancelled the run.
    Cancelled,
}

impl RunErrorKind {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Transient => "transient",
            Self::Permanent => "permanent",
            Self::Cancelled => "cancelled",
        }
    }
}

/// Machine readable error code (`RepositoryUnavailable`, `AuthFailed`…): ASCII letters,
/// digits, `_`, `.` or `-`, 1..=64 chars.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ErrorCode(String);

impl ErrorCode {
    pub fn new(code: impl AsRef<str>) -> Result<Self, DomainError> {
        let code = code.as_ref();
        let valid = !code.is_empty()
            && code.len() <= 64
            && code
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'-'));
        if valid {
            Ok(Self(code.to_owned()))
        } else {
            Err(DomainError::invalid(
                "error_code",
                format!("'{code}' is not a valid code"),
            ))
        }
    }

    /// Builds a code from a literal known to be valid.
    pub(crate) fn from_static(code: &'static str) -> Self {
        Self(code.to_owned())
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for ErrorCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// A classified error with a code and an actionable message for the user.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct RunError {
    kind: RunErrorKind,
    code: ErrorCode,
    message: String,
}

impl RunError {
    pub const CANCELLED_CODE: &'static str = "Cancelled";

    #[must_use]
    pub fn new(kind: RunErrorKind, code: ErrorCode, message: impl Into<String>) -> Self {
        Self {
            kind,
            code,
            message: message.into(),
        }
    }

    #[must_use]
    pub fn transient(code: ErrorCode, message: impl Into<String>) -> Self {
        Self::new(RunErrorKind::Transient, code, message)
    }

    #[must_use]
    pub fn permanent(code: ErrorCode, message: impl Into<String>) -> Self {
        Self::new(RunErrorKind::Permanent, code, message)
    }

    /// The error recorded on a cancelled run.
    #[must_use]
    pub fn cancelled() -> Self {
        Self {
            kind: RunErrorKind::Cancelled,
            code: ErrorCode::from_static(Self::CANCELLED_CODE),
            message: "Cancelada por el usuario".to_owned(),
        }
    }

    #[must_use]
    pub const fn kind(&self) -> RunErrorKind {
        self.kind
    }

    #[must_use]
    pub const fn code(&self) -> &ErrorCode {
        &self.code
    }

    #[must_use]
    pub fn message(&self) -> &str {
        &self.message
    }

    #[must_use]
    pub const fn is_transient(&self) -> bool {
        matches!(self.kind, RunErrorKind::Transient)
    }
}

impl fmt::Display for RunError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} {}: {}", self.kind.as_str(), self.code, self.message)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes_are_validated() {
        assert!(ErrorCode::new("RepositoryUnavailable").is_ok());
        assert!(ErrorCode::new("").is_err());
        assert!(ErrorCode::new("has space").is_err());
    }

    #[test]
    fn constructors_classify() {
        let code = ErrorCode::new("Timeout").unwrap();
        assert!(RunError::transient(code.clone(), "x").is_transient());
        assert!(!RunError::permanent(code, "x").is_transient());
        assert_eq!(RunError::cancelled().kind(), RunErrorKind::Cancelled);
    }
}
