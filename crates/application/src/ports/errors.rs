//! Errors returned by the ports. Adapters map their own errors into these.

use arka_domain::inventory::HostKeyFingerprint;
use thiserror::Error;

/// Persistence failure (write repositories, readers, outbox).
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum RepoError {
    /// Optimistic concurrency: the stored version is not the one the aggregate was read at,
    /// or a uniqueness constraint was violated.
    #[error("{entity} '{id}' was modified concurrently")]
    Conflict { entity: &'static str, id: String },
    #[error("{0}")]
    Backend(String),
}

/// What went wrong in a connector, classified (SDD §10.3).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ConnectorErrorKind {
    // Transient: retried with backoff.
    Network,
    Timeout,
    /// Database lock, deadlock or too many connections.
    Lock,
    // Permanent.
    Auth,
    PermissionDenied,
    /// Database, table or path does not exist (a file that vanished during a copy).
    NotFound,
    /// The SSH host key does not match the trusted one.
    HostKeyMismatch,
    /// The SSH host key (or the TLS certificate) is unknown and must be confirmed
    /// (`TrustHostKey`). Nothing secret was sent to the server.
    HostKeyUnknown,
    Tls,
    Protocol,
    InvalidInput,
    DiskFull,
    /// No connector supports the access kind.
    Unsupported,
    /// The target changed or already exists (`RemoteFs` preconditions, a rename over an
    /// existing name): nothing was written.
    Conflict,
    Internal,
    /// The operation observed the cancellation token.
    Cancelled,
}

impl ConnectorErrorKind {
    #[must_use]
    pub const fn is_transient(self) -> bool {
        matches!(self, Self::Network | Self::Timeout | Self::Lock)
    }

    /// Stable code, also used as the `ErrorCode` of a failed run.
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::Network => "Network",
            Self::Timeout => "Timeout",
            Self::Lock => "DatabaseLock",
            Self::Auth => "AuthFailed",
            Self::PermissionDenied => "PermissionDenied",
            Self::NotFound => "NotFound",
            Self::HostKeyMismatch => "HostKeyMismatch",
            Self::HostKeyUnknown => "HostKeyUnknown",
            Self::Tls => "Tls",
            Self::Protocol => "Protocol",
            Self::InvalidInput => "InvalidInput",
            Self::DiskFull => "DiskFull",
            Self::Unsupported => "Unsupported",
            Self::Conflict => "Conflict",
            Self::Internal => "Internal",
            Self::Cancelled => "Cancelled",
        }
    }
}

/// Error of `DatabaseDumper`, `FileSource`, `AccessTester` and readers fed by them.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[error("{kind:?}: {message}")]
pub struct ConnectorError {
    pub kind: ConnectorErrorKind,
    /// Human readable detail (never contains secrets).
    pub message: String,
    /// The SSH host key or TLS certificate the server presented when it was never confirmed
    /// (`HostKeyUnknown` of a first use): the access test reports it for `TrustHostKey`.
    pub presented_key: Option<HostKeyFingerprint>,
}

impl ConnectorError {
    pub fn new(kind: ConnectorErrorKind, message: impl Into<String>) -> Self {
        Self {
            kind,
            message: message.into(),
            presented_key: None,
        }
    }

    /// The server presented a key (or certificate) nobody confirmed: the connection stopped
    /// before any credential was sent (TOFU, SDD §16).
    pub fn unconfirmed_key(key: HostKeyFingerprint, message: impl Into<String>) -> Self {
        Self {
            kind: ConnectorErrorKind::HostKeyUnknown,
            message: message.into(),
            presented_key: Some(key),
        }
    }

    #[must_use]
    pub fn cancelled() -> Self {
        Self::new(ConnectorErrorKind::Cancelled, "cancelled")
    }

    #[must_use]
    pub const fn is_transient(&self) -> bool {
        self.kind.is_transient()
    }

    #[must_use]
    pub fn is_not_found(&self) -> bool {
        self.kind == ConnectorErrorKind::NotFound
    }

    #[must_use]
    pub fn is_cancelled(&self) -> bool {
        self.kind == ConnectorErrorKind::Cancelled
    }
}

/// Error of the [`super::StagingArea`] and the [`super::DestinationStore`]s.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum StoreError {
    /// The destination is not reachable (volume not mounted, not writable…).
    #[error("repository unavailable: {0}")]
    Unavailable(String),
    #[error("not found: {0}")]
    NotFound(String),
    #[error("disk full: {0}")]
    DiskFull(String),
    #[error("i/o error: {0}")]
    Io(String),
    /// The file system cannot hold a file that big (FAT32: 4 GB): permanent.
    #[error("file too large: {0}")]
    TooLarge(String),
    /// The destination rejected the credentials or the fingerprint changed: permanent.
    #[error("access denied: {0}")]
    Denied(String),
    /// The copy is encrypted and its destination is locked (the id of the destination):
    /// the user must unlock it (SDD §16.1).
    #[error("destination locked: {0}")]
    Locked(String),
}

impl StoreError {
    /// Worth retrying later (the destination may come back); the others are permanent.
    #[must_use]
    pub const fn is_transient(&self) -> bool {
        matches!(self, Self::Unavailable(_) | Self::Io(_))
    }

    /// Stable code (the `code` of `VersionCopyFailed` / `DestinationError`).
    #[must_use]
    pub const fn code(&self) -> &'static str {
        match self {
            Self::Unavailable(_) => "DestinationUnavailable",
            Self::NotFound(_) => "StorageNotFound",
            Self::DiskFull(_) => "DiskFull",
            Self::Io(_) => "StorageIo",
            Self::TooLarge(_) => "FileTooLarge",
            Self::Denied(_) => "AccessDenied",
            Self::Locked(_) => "DestinationLocked",
        }
    }
}

/// Error of the [`super::Archiver`] and its writers.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum ArchiveError {
    #[error("cancelled")]
    Cancelled,
    /// The archive is damaged (CRC, headers, compressed data): verification failed.
    #[error("corrupt archive: {0}")]
    Corrupt(String),
    #[error("disk full: {0}")]
    DiskFull(String),
    #[error("i/o error: {0}")]
    Io(String),
    /// Reading the entry source failed. The writer has discarded the partial entry, so the
    /// archive stays consistent and the caller may continue with the next entry.
    #[error("source error: {0}")]
    Source(ConnectorError),
    /// The archive is encrypted and its destination is locked (its id): the password is
    /// needed (`destination_locked`).
    #[error("destination locked: {0}")]
    Locked(String),
}

/// Error of the [`super::SecretStore`].
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum SecretError {
    #[error("secret '{0}' not found")]
    NotFound(String),
    /// Keychain locked or denied.
    #[error("keychain unavailable: {0}")]
    Unavailable(String),
}
