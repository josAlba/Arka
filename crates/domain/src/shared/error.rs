//! Errors raised when a domain rule is violated.

use thiserror::Error;

/// Every way a domain operation can be rejected.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum DomainError {
    /// A value object could not be built from the given input.
    #[error("invalid {field}: {reason}")]
    InvalidValue { field: &'static str, reason: String },

    /// The requested state transition is not allowed by the state machine.
    #[error("invalid transition: cannot {action} from state {from}")]
    InvalidTransition {
        from: &'static str,
        action: &'static str,
    },

    /// A server must keep at least one access.
    #[error("a server needs at least one access")]
    NoAccesses,

    /// At most one access per protocol.
    #[error("the server already has a {0} access")]
    DuplicateAccess(&'static str),

    /// The access does not exist on the server.
    #[error("the server has no {0} access")]
    AccessNotFound(&'static str),

    /// The access is still used by backup plans.
    #[error("the {access} access is used by {plans} backup plan(s)")]
    AccessInUse { access: &'static str, plans: usize },

    /// Another access of the server depends on this one (Docker with the SFTP credentials).
    #[error("the {access} access is used by the {by} access")]
    AccessRequiredBy {
        access: &'static str,
        by: &'static str,
    },

    /// The access cannot log in with the user and password of that other access.
    #[error("the {access} access cannot use the user and password of the {from} access")]
    LoginNotShareable {
        access: &'static str,
        from: &'static str,
    },

    /// A server with plans cannot be removed.
    #[error("the server still has {0} backup plan(s)")]
    ServerHasPlans(usize),

    /// The access kind does not fit the kind of source.
    #[error("a {source_kind} source cannot use a {access} access")]
    IncompatibleAccess {
        source_kind: &'static str,
        access: &'static str,
    },

    /// The plan does not belong to the given server.
    #[error("the backup plan does not belong to this server")]
    ServerMismatch,

    /// The resource a plan backs up (kind, access, database or root) cannot change.
    #[error("the backed-up resource cannot change; create a new plan instead")]
    ResourceIdentityChanged,

    /// A name must be unique in its scope.
    #[error("the name '{0}' is already in use")]
    NameAlreadyInUse(String),

    /// The cron expression fires more often than allowed.
    #[error("the schedule fires every {gap_secs} s; the minimum is {min_secs} s")]
    ScheduleTooFrequent { gap_secs: i64, min_secs: i64 },

    /// The plan was deleted and cannot change anymore.
    #[error("the backup plan was deleted")]
    PlanDeleted,

    /// A run cannot succeed before the given phase completed.
    #[error("phase {0} has not completed")]
    PhaseNotCompleted(&'static str),

    /// A phase is not in the expected order or state.
    #[error("invalid phase {phase}: {reason}")]
    InvalidPhase { phase: &'static str, reason: String },

    /// No retries are left for the run.
    #[error("no retries left (attempt {attempt} of {max})")]
    RetriesExhausted { attempt: u8, max: u8 },

    /// A pinned version cannot be deleted.
    #[error("the version is pinned; unpin it before deleting")]
    VersionPinned,

    /// A new order of the server groups must list every group exactly once.
    #[error("the new order must list every group exactly once")]
    GroupOrderMismatch,

    /// An uploaded image is bigger than allowed.
    #[error("the image has {bytes} bytes; the maximum is {max}")]
    ImageTooLarge { bytes: usize, max: usize },

    /// An uploaded file is not a PNG, JPEG, WebP or GIF image (`svg` or `unknown`).
    #[error("unsupported image format: {0}")]
    UnsupportedImage(&'static str),

    /// `Deleted` is a final state.
    #[error("the version was deleted")]
    VersionDeleted,

    /// Only an `Available` version can be restored (not `Deleted`, `Missing` or `Corrupt`).
    #[error("a {status} version cannot be restored")]
    VersionNotRestorable { status: &'static str },

    /// The kind of the version does not fit the restore target (a dump goes to a database,
    /// files go to a folder).
    #[error("a {version_kind} version cannot be restored to a {target} target")]
    IncompatibleRestoreTarget {
        version_kind: &'static str,
        target: &'static str,
    },

    /// Replacing a database needs its name typed by the user (`confirmed_name == database`).
    #[error("type the name of the database '{0}' to replace it")]
    RestoreNotConfirmed(String),

    /// Two items of a restore write to the same database or to overlapping folders.
    #[error("two items of the restore write to the same place")]
    OverlappingRestoreTargets,

    /// A destructive Git operation needs the name of the branch typed by the user (SDD §6.14).
    #[error("type '{0}' to confirm the Git operation")]
    GitOperationNotConfirmed(String),

    /// A repository read from its `.git` files only (FTP, or SSH without exec) accepts no
    /// operation.
    #[error("the repository is read-only")]
    GitReadOnly,

    /// The destinations of a plan must have exactly one primary and no repetitions
    /// (SDD §6.3).
    #[error("invalid destinations of the plan: {0}")]
    InvalidTargets(&'static str),

    /// A destination used by plans (as primary or copy) cannot be removed.
    #[error("the destination is used by {plans} backup plan(s)")]
    DestinationInUse { plans: usize },

    /// The default destination (*Este Mac*) cannot be removed.
    #[error("the default destination cannot be removed")]
    DefaultDestination,

    /// The kind of a destination does not fit its location (SDD §6.11).
    #[error("a {kind} destination cannot use a {location} location")]
    DestinationKindMismatch {
        kind: &'static str,
        location: &'static str,
    },

    /// The copy in the primary destination is the source of copies still pending
    /// (SDD §7.4).
    #[error("the version still has pending copies that are delivered from this one")]
    PrimaryHasPendingCopies,

    /// The version has no copy in that destination.
    #[error("the version has no copy in this destination")]
    CopyNotFound,

    /// `WhenConnected` needs a source on a removable volume (SDD §6.3.1).
    #[error("\"when connected\" needs a source on a removable volume")]
    WhenConnectedNeedsVolume,

    /// The source volume of a plan cannot be the volume of one of its destinations.
    #[error("the source volume is also a destination of the plan")]
    SourceVolumeIsDestination,
    /// Restarting, stopping or starting a container needs its name confirmed by the user
    /// (RF-32).
    #[error("type '{0}' to confirm the action on the container")]
    ContainerActionNotConfirmed(String),

    /// A database source in a container needs a database engine image (RF-33).
    #[error("'{0}' is not a database container")]
    ContainerNotDatabase(String),

    /// A transfer between destinations is not valid (SDD §6.11.2): the same destination on
    /// both sides, removing the source of a copy, an empty list of plans…
    #[error("invalid transfer: {0}")]
    InvalidTransfer(&'static str),

    /// A copy of the source of a transfer is only released once the same file is verified
    /// in the new destination (SDD §6.11.2).
    #[error("the copy is not verified in the new destination yet")]
    CopyNotTransferred,

    /// The destination already encrypts its copies, or it does not (SDD §16.1).
    #[error("encryption: {0}")]
    EncryptionState(&'static str),

    /// The encryption password is too weak (SDD §16.1.7): at least 12 characters and a
    /// strength of 3 out of 4.
    #[error("the password is too weak")]
    WeakPassword,

    /// The backup mode does not fit the source (SDD §6.3.3): incremental deduplicated
    /// copies are only for file sources for now.
    #[error("a {source_kind} source cannot use the {format} backup mode")]
    FormatNotSupportedBySource {
        source_kind: &'static str,
        format: &'static str,
    },
}

impl DomainError {
    /// The root folder of a destination changes only with `MoveDestinationRoot`.
    #[must_use]
    pub fn invalid_root() -> Self {
        Self::invalid("root", "the folder moves with \"Mover la carpeta\"")
    }

    pub(crate) fn invalid(field: &'static str, reason: impl Into<String>) -> Self {
        Self::InvalidValue {
            field,
            reason: reason.into(),
        }
    }
}
