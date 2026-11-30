//! Errors of the application layer, mappable to the UI (`IpcError { code, message_key, details }`).

use arka_domain::DomainError;
use thiserror::Error;

use crate::ports::{ArchiveError, ConnectorError, ImageError, RepoError, SecretError, StoreError};

/// Why a command or query was rejected because of the current state of the system.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConflictKind {
    /// A name must be unique in its scope (servers globally, plans per server).
    NameTaken(String),
    /// Optimistic concurrency: the aggregate changed since it was read.
    StaleVersion { entity: &'static str, id: String },
    /// The plan already has a run in progress (code `already_running`).
    AlreadyRunning,
    /// The plan is disabled (code `plan_disabled`).
    PlanDisabled,
    /// The health probe reports the server offline (code `server_offline`).
    ServerOffline,
    /// The change is not allowed while runs are active (code `runs_active`).
    RunsActive,
    /// Not enough free space for a temporary database of the data explorer (code
    /// `insufficient_space`).
    InsufficientSpace { needed: u64, free: u64 },
    /// Another Git operation is running on the same repository (code `git_busy`).
    GitBusy,
    /// A backup or a restore holds the server: a measure of its space waits for it (code
    /// `server_busy`).
    ServerBusy,
    /// Acting on a container needs the monitoring of its server on and not paused (code
    /// `container_monitoring_off`, RF-32).
    ContainerMonitoringOff,
    /// Another transfer is running on one of the two destinations (code `transfer_busy`,
    /// SDD §6.11.2).
    TransferBusy,
    /// Another active restore job writes to the same database or to an overlapping folder
    /// (code `restore_target_busy`, SDD §6.12).
    RestoreTargetBusy,
}

/// Every way a command or query can fail. Each variant has a stable [`AppError::code`] and an
/// i18n [`AppError::message_key`].
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum AppError {
    #[error("{entity} '{id}' not found")]
    NotFound { entity: &'static str, id: String },

    #[error("conflict: {0:?}")]
    Conflict(ConflictKind),

    /// A domain rule or a value object rejected the input.
    #[error(transparent)]
    Validation(#[from] DomainError),

    /// A connector (MySQL, SFTP, local…) failed.
    #[error("connector error {code}: {message}")]
    Connector {
        transient: bool,
        code: &'static str,
        message: String,
    },

    /// The persistence backend failed.
    #[error("repository error: {0}")]
    Repository(String),

    /// The repository volume, the keychain or another dependency is not available.
    #[error("unavailable: {0}")]
    Unavailable(String),

    /// The message has no handler registered in the bus (wiring bug).
    #[error("no handler registered for {0}")]
    NoHandler(&'static str),

    /// A bug or an unexpected state.
    #[error("internal error: {0}")]
    Internal(String),

    /// A configuration file could not be imported (SDD §9.5).
    #[error("configuration: {0}")]
    Config(ConfigProblem),

    /// The encryption of a destination (SDD §16.1).
    #[error("{0}")]
    Crypto(CryptoProblem),
}

/// Why something about the encryption of a destination was refused (SDD §16.1).
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum CryptoProblem {
    /// The password (or recovery key) does not open the keys (code `wrong_password`).
    #[error("wrong password")]
    WrongPassword,
    /// Not a valid recovery key (code `invalid_recovery_key`).
    #[error("invalid recovery key")]
    InvalidRecoveryKey,
    /// The copy is encrypted and the destination is locked: unlock it first (code
    /// `destination_locked`; the details carry only the id of the destination).
    #[error("{0}")]
    Locked(String),
    /// The destination has no keys (code `encryption_keys_missing`).
    #[error("the destination has no encryption keys")]
    KeysMissing,
    /// Copying encrypted copies to a destination that keeps them in clear needs an explicit
    /// confirmation (code `decrypt_not_confirmed`, SDD §6.11.2).
    #[error("the copies would be stored without encryption")]
    DecryptNotConfirmed,
    /// A file sealed to the public key of the destination does not match its MAC: someone
    /// replaced it (code `metadata_tampered`, SDD §16.2; the details carry its name).
    #[error("{0} does not match its MAC")]
    Tampered(String),
}

/// Why a configuration file was refused (SDD §9.5).
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum ConfigProblem {
    /// Bigger than 20 MB (code `config_too_large`).
    #[error("the file is too large ({bytes} bytes)")]
    TooLarge { bytes: usize },
    /// Not XML, a DTD or an entity, another root or namespace (code `config_malformed`).
    #[error("malformed: {0}")]
    Malformed(String),
    /// A newer format (code `config_unsupported_version`).
    #[error("unsupported version {0}")]
    UnsupportedVersion(String),
    /// The secrets are encrypted and no password was given (code `password_required`).
    #[error("the secrets are encrypted: a password is required")]
    PasswordRequired,
    /// The password does not open the secrets (code `wrong_password`).
    #[error("wrong password")]
    WrongPassword,
}

impl AppError {
    pub fn not_found(entity: &'static str, id: impl ToString) -> Self {
        Self::NotFound {
            entity,
            id: id.to_string(),
        }
    }

    /// Stable, machine readable code in snake_case (`not_found`, `already_running`…). The UI
    /// interprets `plan_disabled`, `server_offline` and `already_running`.
    #[must_use]
    pub const fn code(&self) -> &'static str {
        match self {
            Self::NotFound { .. } => "not_found",
            Self::Conflict(ConflictKind::NameTaken(_)) => "name_taken",
            Self::Conflict(ConflictKind::StaleVersion { .. }) => "stale_version",
            Self::Conflict(ConflictKind::AlreadyRunning) => "already_running",
            Self::Conflict(ConflictKind::PlanDisabled) => "plan_disabled",
            Self::Conflict(ConflictKind::ServerOffline) => "server_offline",
            Self::Conflict(ConflictKind::RunsActive) => "runs_active",
            Self::Conflict(ConflictKind::InsufficientSpace { .. }) => "insufficient_space",
            Self::Conflict(ConflictKind::GitBusy) => "git_busy",
            Self::Conflict(ConflictKind::ServerBusy) => "server_busy",
            Self::Conflict(ConflictKind::TransferBusy) => "transfer_busy",
            Self::Conflict(ConflictKind::RestoreTargetBusy) => "restore_target_busy",
            Self::Conflict(ConflictKind::ContainerMonitoringOff) => "container_monitoring_off",
            Self::Validation(_) => "validation",
            Self::Connector { .. } => "connector",
            Self::Repository(_) => "repository",
            Self::Unavailable(_) => "unavailable",
            Self::NoHandler(_) => "no_handler",
            Self::Internal(_) => "internal",
            Self::Config(ConfigProblem::TooLarge { .. }) => "config_too_large",
            Self::Config(ConfigProblem::Malformed(_)) => "config_malformed",
            Self::Config(ConfigProblem::UnsupportedVersion(_)) => "config_unsupported_version",
            Self::Config(ConfigProblem::PasswordRequired) => "password_required",
            Self::Config(ConfigProblem::WrongPassword) => "wrong_password",
            Self::Crypto(CryptoProblem::WrongPassword) => "wrong_password",
            Self::Crypto(CryptoProblem::InvalidRecoveryKey) => "invalid_recovery_key",
            Self::Crypto(CryptoProblem::Locked(_)) => "destination_locked",
            Self::Crypto(CryptoProblem::KeysMissing) => "encryption_keys_missing",
            Self::Crypto(CryptoProblem::DecryptNotConfirmed) => "decrypt_not_confirmed",
            Self::Crypto(CryptoProblem::Tampered(_)) => "metadata_tampered",
        }
    }

    /// i18n key of the message shown to the user (`errors.validation.serverHasPlans`…).
    #[must_use]
    pub const fn message_key(&self) -> &'static str {
        match self {
            Self::NotFound { .. } => "errors.notFound",
            Self::Conflict(ConflictKind::NameTaken(_)) => "errors.conflict.nameTaken",
            Self::Conflict(ConflictKind::StaleVersion { .. }) => "errors.conflict.staleVersion",
            Self::Conflict(ConflictKind::AlreadyRunning) => "errors.conflict.alreadyRunning",
            Self::Conflict(ConflictKind::PlanDisabled) => "errors.conflict.planDisabled",
            Self::Conflict(ConflictKind::ServerOffline) => "errors.conflict.serverOffline",
            Self::Conflict(ConflictKind::RunsActive) => "errors.conflict.runsActive",
            Self::Conflict(ConflictKind::InsufficientSpace { .. }) => {
                "errors.conflict.insufficientSpace"
            }
            Self::Conflict(ConflictKind::GitBusy) => "errors.conflict.gitBusy",
            Self::Conflict(ConflictKind::ServerBusy) => "errors.conflict.serverBusy",
            Self::Conflict(ConflictKind::TransferBusy) => "errors.conflict.transferBusy",
            Self::Conflict(ConflictKind::RestoreTargetBusy) => "errors.conflict.restoreTargetBusy",
            Self::Conflict(ConflictKind::ContainerMonitoringOff) => {
                "errors.conflict.containerMonitoringOff"
            }
            Self::Validation(e) => domain_message_key(e),
            Self::Connector { .. } => "errors.connector",
            Self::Repository(_) => "errors.repository",
            Self::Unavailable(_) => "errors.unavailable",
            Self::NoHandler(_) | Self::Internal(_) => "errors.internal",
            Self::Config(ConfigProblem::TooLarge { .. }) => "errors.config.tooLarge",
            Self::Config(ConfigProblem::Malformed(_)) => "errors.config.malformed",
            Self::Config(ConfigProblem::UnsupportedVersion(_)) => {
                "errors.config.unsupportedVersion"
            }
            Self::Config(ConfigProblem::PasswordRequired) => "errors.config.passwordRequired",
            Self::Config(ConfigProblem::WrongPassword) => "errors.config.wrongPassword",
            Self::Crypto(CryptoProblem::WrongPassword) => "errors.crypto.wrongPassword",
            Self::Crypto(CryptoProblem::InvalidRecoveryKey) => "errors.crypto.invalidRecoveryKey",
            Self::Crypto(CryptoProblem::Locked(_)) => "errors.crypto.locked",
            Self::Crypto(CryptoProblem::KeysMissing) => "errors.crypto.keysMissing",
            Self::Crypto(CryptoProblem::DecryptNotConfirmed) => "errors.crypto.decryptNotConfirmed",
            Self::Crypto(CryptoProblem::Tampered(_)) => "errors.crypto.tampered",
        }
    }

    /// Technical details (never contains secrets).
    #[must_use]
    pub fn details(&self) -> String {
        self.to_string()
    }
}

const fn domain_message_key(error: &DomainError) -> &'static str {
    match error {
        DomainError::InvalidValue { .. } => "errors.validation.invalidValue",
        DomainError::InvalidTransition { .. } => "errors.validation.invalidTransition",
        DomainError::NoAccesses => "errors.validation.noAccesses",
        DomainError::DuplicateAccess(_) => "errors.validation.duplicateAccess",
        DomainError::AccessNotFound(_) => "errors.validation.accessNotFound",
        DomainError::AccessInUse { .. } => "errors.validation.accessInUse",
        DomainError::AccessRequiredBy { .. } => "errors.validation.accessRequiredBy",
        DomainError::LoginNotShareable { .. } => "errors.validation.loginNotShareable",
        DomainError::ServerHasPlans(_) => "errors.validation.serverHasPlans",
        DomainError::IncompatibleAccess { .. } => "errors.validation.incompatibleAccess",
        DomainError::ServerMismatch => "errors.validation.serverMismatch",
        DomainError::ResourceIdentityChanged => "errors.validation.resourceIdentityChanged",
        DomainError::NameAlreadyInUse(_) => "errors.validation.nameAlreadyInUse",
        DomainError::ScheduleTooFrequent { .. } => "errors.validation.scheduleTooFrequent",
        DomainError::PlanDeleted => "errors.validation.planDeleted",
        DomainError::PhaseNotCompleted(_) => "errors.validation.phaseNotCompleted",
        DomainError::InvalidPhase { .. } => "errors.validation.invalidPhase",
        DomainError::RetriesExhausted { .. } => "errors.validation.retriesExhausted",
        DomainError::VersionPinned => "errors.validation.versionPinned",
        DomainError::VersionDeleted => "errors.validation.versionDeleted",
        DomainError::GroupOrderMismatch => "errors.validation.groupOrderMismatch",
        DomainError::ImageTooLarge { .. } => "errors.validation.imageTooLarge",
        DomainError::UnsupportedImage(_) => "errors.validation.unsupportedImage",
        DomainError::VersionNotRestorable { .. } => "errors.validation.versionNotRestorable",
        DomainError::IncompatibleRestoreTarget { .. } => {
            "errors.validation.incompatibleRestoreTarget"
        }
        DomainError::RestoreNotConfirmed(_) => "errors.validation.restoreNotConfirmed",
        DomainError::OverlappingRestoreTargets => "errors.validation.overlappingRestoreTargets",
        DomainError::GitOperationNotConfirmed(_) => "errors.validation.gitNotConfirmed",
        DomainError::GitReadOnly => "errors.validation.gitReadOnly",
        DomainError::InvalidTargets(_) => "errors.validation.invalidTargets",
        DomainError::DestinationInUse { .. } => "errors.validation.destinationInUse",
        DomainError::DefaultDestination => "errors.validation.defaultDestination",
        DomainError::DestinationKindMismatch { .. } => "errors.validation.destinationKindMismatch",
        DomainError::PrimaryHasPendingCopies => "errors.validation.primaryHasPendingCopies",
        DomainError::CopyNotFound => "errors.validation.copyNotFound",
        DomainError::WhenConnectedNeedsVolume => "errors.validation.whenConnectedNeedsVolume",
        DomainError::SourceVolumeIsDestination => "errors.validation.sourceVolumeIsDestination",
        DomainError::ContainerActionNotConfirmed(_) => {
            "errors.validation.containerActionNotConfirmed"
        }
        DomainError::ContainerNotDatabase(_) => "errors.validation.containerNotDatabase",
        DomainError::InvalidTransfer(_) => "errors.validation.invalidTransfer",
        DomainError::CopyNotTransferred => "errors.validation.copyNotTransferred",
        DomainError::EncryptionState(_) => "errors.validation.encryptionState",
        DomainError::WeakPassword => "errors.validation.weakPassword",
        DomainError::FormatNotSupportedBySource { .. } => {
            "errors.validation.formatNotSupportedBySource"
        }
    }
}

impl From<RepoError> for AppError {
    fn from(error: RepoError) -> Self {
        match error {
            RepoError::Conflict { entity, id } => {
                Self::Conflict(ConflictKind::StaleVersion { entity, id })
            }
            RepoError::Backend(message) => Self::Repository(message),
        }
    }
}

impl From<ConnectorError> for AppError {
    fn from(error: ConnectorError) -> Self {
        Self::Connector {
            transient: error.is_transient(),
            code: error.kind.code(),
            message: error.message,
        }
    }
}

impl From<StoreError> for AppError {
    fn from(error: StoreError) -> Self {
        match error {
            StoreError::Unavailable(m) => Self::Unavailable(m),
            StoreError::NotFound(m) => Self::NotFound {
                entity: "file",
                id: m,
            },
            StoreError::Locked(id) => Self::Crypto(CryptoProblem::Locked(id)),
            other => Self::Repository(other.to_string()),
        }
    }
}

impl From<crate::ports::IndexError> for AppError {
    fn from(error: crate::ports::IndexError) -> Self {
        match error {
            crate::ports::IndexError::Unavailable(m) => Self::Unavailable(m),
            other => Self::Repository(other.to_string()),
        }
    }
}

impl From<SecretError> for AppError {
    fn from(error: SecretError) -> Self {
        match error {
            SecretError::NotFound(r) => Self::NotFound {
                entity: "secret",
                id: r,
            },
            SecretError::Unavailable(m) => Self::Unavailable(m),
        }
    }
}

impl From<ImageError> for AppError {
    fn from(error: ImageError) -> Self {
        match error {
            ImageError::Unreadable(_) => {
                Self::Validation(DomainError::UnsupportedImage("unreadable"))
            }
            ImageError::TooManyPixels { .. } => Self::Validation(DomainError::InvalidValue {
                field: "image",
                reason: error.to_string(),
            }),
            ImageError::Internal(m) => Self::Internal(m),
        }
    }
}

impl From<ArchiveError> for AppError {
    fn from(error: ArchiveError) -> Self {
        match error {
            ArchiveError::Source(e) => e.into(),
            ArchiveError::Locked(id) => Self::Crypto(CryptoProblem::Locked(id)),
            other => Self::Internal(other.to_string()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes_and_keys_are_stable() {
        let e = AppError::from(DomainError::ServerHasPlans(2));
        assert_eq!(e.code(), "validation");
        assert_eq!(e.message_key(), "errors.validation.serverHasPlans");
        let e = AppError::Conflict(ConflictKind::NameTaken("web".into()));
        assert_eq!(e.code(), "name_taken");
        let e = AppError::from(RepoError::Conflict {
            entity: "server",
            id: "1".into(),
        });
        assert_eq!(e.code(), "stale_version");
        assert_eq!(
            AppError::Conflict(ConflictKind::AlreadyRunning).code(),
            "already_running"
        );
        assert_eq!(
            AppError::Conflict(ConflictKind::PlanDisabled).code(),
            "plan_disabled"
        );
        assert_eq!(
            AppError::Conflict(ConflictKind::ServerOffline).code(),
            "server_offline"
        );
        assert_eq!(e.message_key(), "errors.conflict.staleVersion");
    }
}
