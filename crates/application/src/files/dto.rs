//! Contract of the server file explorer (SDD §14.12, §15): what its queries return, what the
//! UI sends and the payload of `files://transfers`. Names start with `Fs` (the generated
//! bindings share one namespace).

use arka_domain::inventory::AccessKind;

use crate::dto::TransitDto;

macro_rules! fs_struct {
    ($(#[$meta:meta])* pub struct $name:ident { $($body:tt)* }) => {
        $(#[$meta])*
        #[derive(Debug, Clone, PartialEq, Eq)]
        #[cfg_attr(
            feature = "ipc",
            derive(serde::Serialize, serde::Deserialize, specta::Type),
            serde(rename_all = "camelCase")
        )]
        pub struct $name { $($body)* }
    };
}

macro_rules! fs_enum {
    ($(#[$meta:meta])* $name:ident { $($variant:ident),+ $(,)? }) => {
        $(#[$meta])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        #[cfg_attr(
            feature = "ipc",
            derive(serde::Serialize, serde::Deserialize, specta::Type),
            serde(rename_all = "camelCase")
        )]
        pub enum $name { $($variant),+ }
    };
}

fs_enum!(
    /// `'sftp' | 'ftp' | 'local'`: the accesses the explorer browses with.
    FsAccessDto { Sftp, Ftp, Local }
);

impl FsAccessDto {
    #[must_use]
    pub const fn kind(self) -> AccessKind {
        match self {
            Self::Sftp => AccessKind::Sftp,
            Self::Ftp => AccessKind::Ftp,
            Self::Local => AccessKind::Local,
        }
    }

    /// `None` for the accesses the explorer does not browse (databases, Docker).
    #[must_use]
    pub const fn of(kind: AccessKind) -> Option<Self> {
        match kind {
            AccessKind::Sftp => Some(Self::Sftp),
            AccessKind::Ftp => Some(Self::Ftp),
            AccessKind::Local => Some(Self::Local),
            _ => None,
        }
    }

    /// Order of preference: SFTP, FTP, local folders.
    pub const PREFERENCE: [Self; 3] = [Self::Sftp, Self::Ftp, Self::Local];
}

fs_enum!(
    /// `'file' | 'directory' | 'symlink'`.
    FsEntryKindDto {
        File,
        Directory,
        Symlink
    }
);

fs_struct!(
    /// An entry of a folder.
    pub struct FsEntryDto {
        pub name: String,
        /// Absolute path on the server.
        pub path: String,
        pub kind: FsEntryKindDto,
        pub size: u64,
        pub modified_at: Option<String>,
        pub mode: Option<u32>,
        pub owner: Option<String>,
        pub group: Option<String>,
        pub symlink_target: Option<String>,
    }
);

fs_enum!(
    /// Kind of a quick place of the sidebar (`Folder`: the folder of the `Local` access).
    FsPlaceKindDto {
        Root,
        Home,
        Web,
        Plan,
        Repository,
        Folder
    }
);

fs_struct!(
    /// A quick place: a task root, the home folder, `/var/www`…
    pub struct FsPlaceDto {
        pub kind: FsPlaceKindDto,
        pub label: String,
        pub path: String,
        pub plan_id: Option<String>,
    }
);

fs_struct!(
    /// An access the explorer can use, with its transit lock.
    pub struct FsAccessInfoDto {
        pub kind: FsAccessDto,
        pub transit: Option<TransitDto>,
    }
);

fs_struct!(
    /// `GetFileExplorer`.
    pub struct FsExplorerDto {
        pub server_id: String,
        pub server_name: String,
        pub accesses: Vec<FsAccessInfoDto>,
        pub default_access: FsAccessDto,
        pub start_path: String,
        pub places: Vec<FsPlaceDto>,
    }
);

fs_struct!(
    /// `ListRemoteDir`: one level, folders first, then by name.
    pub struct FsListingDto {
        pub server_id: String,
        pub access: FsAccessDto,
        pub path: String,
        pub parent: Option<String>,
        pub entries: Vec<FsEntryDto>,
    }
);

fs_enum!(
    /// `'utf8' | 'latin1'`.
    FsEncodingDto { Utf8, Latin1 }
);

fs_enum!(
    /// `'lf' | 'crlf'`.
    FsLineEndingDto { Lf, Crlf }
);

fs_struct!(
    /// What a save compares against (`Precondition::Unchanged`).
    pub struct FsStampDto {
        pub size: u64,
        pub modified_at: Option<String>,
        /// SHA-256 (hex) of the bytes as read.
        pub sha256: String,
    }
);

/// `OpenTextFile` / `ReadVersionFile`: the editor, or why it cannot edit the file.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(
        tag = "kind",
        rename_all = "camelCase",
        rename_all_fields = "camelCase"
    )
)]
pub enum FsTextFileDto {
    Text {
        path: String,
        name: String,
        /// With `\n` line endings.
        content: String,
        encoding: FsEncodingDto,
        line_ending: FsLineEndingDto,
        bom: bool,
        stamp: FsStampDto,
        secret_like: bool,
    },
    Binary {
        path: String,
        name: String,
        size: u64,
        secret_like: bool,
    },
    TooLarge {
        path: String,
        name: String,
        size: u64,
        limit: u64,
    },
}

/// `SaveTextFile`.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(
        tag = "outcome",
        rename_all = "camelCase",
        rename_all_fields = "camelCase"
    )
)]
pub enum FsSaveOutcomeDto {
    Saved {
        stamp: FsStampDto,
    },
    /// Someone changed (or removed) the file since it was opened: nothing was written.
    Conflict {
        current: Option<FsStampDto>,
    },
}

fs_struct!(
    /// A files task whose root covers a path, with its latest available version.
    pub struct FsCoverDto {
        pub plan_id: String,
        pub plan_name: String,
        pub root: String,
        pub version_id: Option<String>,
        pub version_at: Option<String>,
    }
);

fs_struct!(
    /// `PreviewDelete`.
    pub struct FsDeletePreviewDto {
        pub files: u64,
        pub dirs: u64,
        pub bytes: u64,
        /// The count stopped at the limit.
        pub truncated: bool,
        pub covered: Vec<FsCoverDto>,
    }
);

fs_enum!(
    /// What to do when an uploaded name already exists.
    FsConflictChoiceDto {
        Overwrite,
        Skip,
        KeepBoth
    }
);

fs_struct!(
    /// A dropped item.
    pub struct FsUploadItemDto {
        pub local_path: String,
        pub name: String,
        pub is_dir: bool,
        pub size: u64,
        pub files: u64,
        /// Its name is taken in the folder.
        pub exists: bool,
    }
);

fs_struct!(
    /// `PreviewUpload`.
    pub struct FsUploadPreviewDto {
        pub remote_dir: String,
        pub items: Vec<FsUploadItemDto>,
    }
);

fs_struct!(
    /// One item of `EnqueueUpload`.
    pub struct FsUploadChoiceDto {
        pub local_path: String,
        pub conflict: FsConflictChoiceDto,
    }
);

fs_enum!(
    /// `'upload' | 'download' | 'delete'`.
    FsTransferKindDto {
        Upload,
        Download,
        Delete
    }
);

fs_enum!(
    /// State of a job of the queue.
    FsTransferStateDto {
        Queued,
        Running,
        Succeeded,
        Failed,
        Cancelled
    }
);

impl FsTransferStateDto {
    #[must_use]
    pub const fn is_finished(self) -> bool {
        matches!(self, Self::Succeeded | Self::Failed | Self::Cancelled)
    }
}

fs_struct!(
    /// A job of the transfer queue (also the payload of `files://transfers`).
    pub struct FsTransferDto {
        pub id: String,
        pub server_id: String,
        pub server_name: String,
        pub kind: FsTransferKindDto,
        pub label: String,
        pub from: String,
        pub to: String,
        pub state: FsTransferStateDto,
        pub bytes_done: u64,
        pub bytes_total: Option<u64>,
        pub items_done: u64,
        pub items_total: Option<u64>,
        pub throughput_bps: u64,
        pub eta_s: Option<u64>,
        pub current_item: Option<String>,
        pub error: Option<String>,
        pub transient: bool,
        pub attempts: u32,
        pub created_at: String,
        pub finished_at: Option<String>,
    }
);

/// Short names used by the ports.
pub type TransferDto = FsTransferDto;
pub type ConflictChoiceDto = FsConflictChoiceDto;

fs_struct!(
    /// One version of the backups where a file appears.
    pub struct FsFileVersionDto {
        pub version_id: String,
        pub plan_id: String,
        pub plan_name: String,
        pub created_at: String,
        pub size: u64,
        pub sha256: Option<String>,
        pub modified_at: Option<String>,
        /// Differs from the next older one (or it is the oldest).
        pub changed: bool,
    }
);

fs_struct!(
    /// `GetFileVersions`.
    pub struct FsFileVersionsDto {
        pub path: String,
        pub plans: Vec<FsCoverDto>,
        /// Newest first.
        pub versions: Vec<FsFileVersionDto>,
        pub without_index: u32,
    }
);
