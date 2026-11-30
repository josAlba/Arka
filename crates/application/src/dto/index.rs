//! The index of a version (SDD §12.3) as the UI sees it: the report, the tree with dates and
//! permissions, the search in every version and the comparison of two versions.

use super::{BreakdownItemDto, Page, SourceKindDto, VersionStatusDto};

macro_rules! ipc_struct {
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

/// What happened to a file of the source (`files.status`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub enum IndexFileStatusDto {
    Stored,
    Skipped,
    Vanished,
    Unreadable,
    Changed,
}

/// `file`, `dir` or `symlink`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub enum IndexFileKindDto {
    File,
    Dir,
    Symlink,
}

/// How a file or a table differs between two versions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub enum FileChangeDto {
    Added,
    Removed,
    Modified,
}

ipc_struct! {
    /// One entry of the `files` table. Dates are RFC 3339; `None` where the source does not
    /// give them (SFTP has no `ctime` nor `btime`).
    pub struct IndexFileDto {
        pub path: String,
        pub kind: IndexFileKindDto,
        pub size: u64,
        #[cfg_attr(feature = "ipc", serde(default, skip_serializing_if = "Option::is_none"), specta(optional))]
        pub mode: Option<u32>,
        #[cfg_attr(feature = "ipc", serde(default, skip_serializing_if = "Option::is_none"), specta(optional))]
        pub uid: Option<u32>,
        #[cfg_attr(feature = "ipc", serde(default, skip_serializing_if = "Option::is_none"), specta(optional))]
        pub gid: Option<u32>,
        #[cfg_attr(feature = "ipc", serde(default, skip_serializing_if = "Option::is_none"), specta(optional))]
        pub owner: Option<String>,
        #[cfg_attr(feature = "ipc", serde(default, skip_serializing_if = "Option::is_none"), specta(optional))]
        pub group: Option<String>,
        #[cfg_attr(feature = "ipc", serde(default, skip_serializing_if = "Option::is_none"), specta(optional))]
        pub mtime: Option<String>,
        #[cfg_attr(feature = "ipc", serde(default, skip_serializing_if = "Option::is_none"), specta(optional))]
        pub ctime: Option<String>,
        #[cfg_attr(feature = "ipc", serde(default, skip_serializing_if = "Option::is_none"), specta(optional))]
        pub btime: Option<String>,
        #[cfg_attr(feature = "ipc", serde(default, skip_serializing_if = "Option::is_none"), specta(optional))]
        pub atime: Option<String>,
        #[cfg_attr(feature = "ipc", serde(default, skip_serializing_if = "Option::is_none"), specta(optional))]
        pub symlink_target: Option<String>,
        #[cfg_attr(feature = "ipc", serde(default, skip_serializing_if = "Option::is_none"), specta(optional))]
        pub sha256: Option<String>,
        #[cfg_attr(feature = "ipc", serde(default, skip_serializing_if = "Option::is_none"), specta(optional))]
        pub stored_size: Option<u64>,
        pub status: IndexFileStatusDto,
        #[cfg_attr(feature = "ipc", serde(default, skip_serializing_if = "Option::is_none"), specta(optional))]
        pub note: Option<String>,
    }
}

ipc_struct! {
    /// Summary of the report (registry data completed with the index).
    pub struct ReportSummaryDto {
        pub version_id: String,
        pub run_id: String,
        pub plan_id: String,
        pub plan_name: String,
        pub server_id: String,
        pub server_name: String,
        pub kind: SourceKindDto,
        pub status: VersionStatusDto,
        pub created_at: String,
        #[cfg_attr(feature = "ipc", serde(default, skip_serializing_if = "Option::is_none"), specta(optional))]
        pub finished_at: Option<String>,
        pub trigger: String,
        /// Relative to the repository root.
        pub file: String,
        #[cfg_attr(feature = "ipc", serde(default, skip_serializing_if = "Option::is_none"), specta(optional))]
        pub app_version: Option<String>,
        #[cfg_attr(feature = "ipc", serde(default, skip_serializing_if = "Option::is_none"), specta(optional))]
        pub compression: Option<String>,
        #[cfg_attr(feature = "ipc", serde(default, skip_serializing_if = "Option::is_none"), specta(optional))]
        pub encryption: Option<String>,
        pub original_bytes: u64,
        pub stored_bytes: u64,
        pub sha256: String,
        #[cfg_attr(feature = "ipc", serde(default, skip_serializing_if = "Option::is_none"), specta(optional))]
        pub sha256_of_content: Option<String>,
        /// `"42 tablas · 1,8 M filas"`.
        pub contents: String,
        pub warnings: u32,
        pub duration_ms: u64,
    }
}

ipc_struct! {
    /// The computer that made the copy.
    pub struct ReportHostDto {
        pub name: String,
        pub os: String,
        #[cfg_attr(feature = "ipc", serde(default, skip_serializing_if = "Option::is_none"), specta(optional))]
        pub os_version: Option<String>,
        #[cfg_attr(feature = "ipc", serde(default, skip_serializing_if = "Option::is_none"), specta(optional))]
        pub model: Option<String>,
    }
}

ipc_struct! {
    /// The server at the time of the copy.
    pub struct ReportServerDto {
        pub name: String,
        pub host: String,
        #[cfg_attr(feature = "ipc", serde(default, skip_serializing_if = "Option::is_none"), specta(optional))]
        pub group_name: Option<String>,
        pub access_kind: String,
        #[cfg_attr(feature = "ipc", serde(default, skip_serializing_if = "Option::is_none"), specta(optional))]
        pub server_version: Option<String>,
        #[cfg_attr(feature = "ipc", serde(default, skip_serializing_if = "Option::is_none"), specta(optional))]
        pub latency_ms: Option<u32>,
    }
}

ipc_struct! {
    /// The task as it was (JSON of each part).
    pub struct ReportPlanDto {
        pub name: String,
        pub source_json: String,
        #[cfg_attr(feature = "ipc", serde(default, skip_serializing_if = "Option::is_none"), specta(optional))]
        pub schedule_json: Option<String>,
        pub retention_json: String,
        pub options_json: String,
    }
}

ipc_struct! {
    pub struct ReportPhaseDto {
        pub phase: String,
        pub attempt: u8,
        pub started_at: String,
        #[cfg_attr(feature = "ipc", serde(default, skip_serializing_if = "Option::is_none"), specta(optional))]
        pub finished_at: Option<String>,
        pub duration_ms: u64,
        pub bytes: u64,
        pub items: u64,
        #[cfg_attr(feature = "ipc", serde(default, skip_serializing_if = "Option::is_none"), specta(optional))]
        pub outcome: Option<String>,
    }
}

ipc_struct! {
    /// A table (or view) of a dump.
    pub struct ReportTableDto {
        pub name: String,
        pub kind: String,
        #[cfg_attr(feature = "ipc", serde(default, skip_serializing_if = "Option::is_none"), specta(optional))]
        pub engine: Option<String>,
        #[cfg_attr(feature = "ipc", serde(default, skip_serializing_if = "Option::is_none"), specta(optional))]
        pub collation: Option<String>,
        #[cfg_attr(feature = "ipc", serde(default, skip_serializing_if = "Option::is_none"), specta(optional))]
        pub rows: Option<u64>,
        #[cfg_attr(feature = "ipc", serde(default, skip_serializing_if = "Option::is_none"), specta(optional))]
        pub data_bytes: Option<u64>,
        #[cfg_attr(feature = "ipc", serde(default, skip_serializing_if = "Option::is_none"), specta(optional))]
        pub index_bytes: Option<u64>,
        #[cfg_attr(feature = "ipc", serde(default, skip_serializing_if = "Option::is_none"), specta(optional))]
        pub dump_bytes: Option<u64>,
        #[cfg_attr(feature = "ipc", serde(default, skip_serializing_if = "Option::is_none"), specta(optional))]
        pub dump_sha256: Option<String>,
        #[cfg_attr(feature = "ipc", serde(default, skip_serializing_if = "Option::is_none"), specta(optional))]
        pub create_sql: Option<String>,
    }
}

ipc_struct! {
    /// A view, routine, trigger or event.
    pub struct ReportObjectDto {
        pub kind: String,
        pub name: String,
        #[cfg_attr(feature = "ipc", serde(default, skip_serializing_if = "Option::is_none"), specta(optional))]
        pub definition_sha256: Option<String>,
        #[cfg_attr(feature = "ipc", serde(default, skip_serializing_if = "Option::is_none"), specta(optional))]
        pub definer: Option<String>,
    }
}

ipc_struct! {
    /// An ignore file applied to the copy (`.arkaignore`, `.gitignore`, SDD §6.3.2).
    pub struct ReportIgnoreFileDto {
        /// Relative to the root of the source.
        pub path: String,
        #[cfg_attr(feature = "ipc", serde(default, skip_serializing_if = "Option::is_none"), specta(optional))]
        pub sha256: Option<String>,
        pub rules: Vec<String>,
    }
}

ipc_struct! {
    /// What the ignore files of the source excluded: «1 240 ficheros (3,4 GB) excluidos por
    /// 3 .arkaignore». A folder counts once (it is not descended).
    pub struct ReportIgnoreDto {
        pub files: Vec<ReportIgnoreFileDto>,
        pub ignored_files: u64,
        pub ignored_bytes: u64,
        pub ignored_dirs: u64,
    }
}

ipc_struct! {
    pub struct ReportWarningDto {
        pub at: String,
        pub code: String,
        #[cfg_attr(feature = "ipc", serde(default, skip_serializing_if = "Option::is_none"), specta(optional))]
        pub path: Option<String>,
        pub message: String,
    }
}

ipc_struct! {
    pub struct ReportLogLineDto {
        pub at: String,
        /// `info`, `warn` or `error`.
        pub level: String,
        pub message: String,
    }
}

ipc_struct! {
    /// Entries of the index by status.
    pub struct ReportStatusCountDto {
        pub status: IndexFileStatusDto,
        pub count: u64,
    }
}

ipc_struct! {
    /// Statistics of the tree of a files version.
    pub struct ReportTreeDto {
        pub files: u64,
        pub directories: u64,
        pub symlinks: u64,
        pub bytes: u64,
        /// Files by extension (`label` = `.php`, `sin extensión`), most bytes first.
        pub by_type: Vec<BreakdownItemDto>,
        pub by_status: Vec<ReportStatusCountDto>,
        pub largest: Vec<IndexFileDto>,
        /// The source gave the change time (`ctime`) / creation time (`btime`).
        pub has_ctime: bool,
        pub has_btime: bool,
    }
}

ipc_struct! {
    /// `GetVersionReport`: everything about a version. `hasIndex = false` for versions made
    /// before the index existed: then only the summary (from the registry) is filled.
    pub struct VersionReportDto {
        pub has_index: bool,
        #[cfg_attr(feature = "ipc", serde(default, skip_serializing_if = "Option::is_none"), specta(optional))]
        pub format_version: Option<u32>,
        pub summary: ReportSummaryDto,
        #[cfg_attr(feature = "ipc", serde(default, skip_serializing_if = "Option::is_none"), specta(optional))]
        pub host: Option<ReportHostDto>,
        #[cfg_attr(feature = "ipc", serde(default, skip_serializing_if = "Option::is_none"), specta(optional))]
        pub server: Option<ReportServerDto>,
        #[cfg_attr(feature = "ipc", serde(default, skip_serializing_if = "Option::is_none"), specta(optional))]
        pub plan: Option<ReportPlanDto>,
        pub phases: Vec<ReportPhaseDto>,
        pub tables: Vec<ReportTableDto>,
        pub objects: Vec<ReportObjectDto>,
        pub warnings: Vec<ReportWarningDto>,
        pub log: Vec<ReportLogLineDto>,
        #[cfg_attr(feature = "ipc", serde(default, skip_serializing_if = "Option::is_none"), specta(optional))]
        pub tree: Option<ReportTreeDto>,
        /// The ignore files applied (none: absent).
        #[cfg_attr(feature = "ipc", serde(default, skip_serializing_if = "Option::is_none"), specta(optional))]
        pub ignore: Option<ReportIgnoreDto>,
        /// An incremental version (ADR-013): what it read, reused and added.
        #[cfg_attr(feature = "ipc", serde(default, skip_serializing_if = "Option::is_none"), specta(optional))]
        pub dedup: Option<super::DedupStatsDto>,
    }
}

ipc_struct! {
    /// One child of a folder of the index (the Files tab of the report).
    pub struct IndexEntryDto {
        pub name: String,
        pub path: String,
        pub is_dir: bool,
        pub size: u64,
        pub files: u64,
        #[cfg_attr(feature = "ipc", serde(default, skip_serializing_if = "Option::is_none"), specta(optional))]
        pub file: Option<IndexFileDto>,
    }
}

ipc_struct! {
    /// `ListVersionFiles`: one folder of the index.
    pub struct VersionFilesDto {
        pub version_id: String,
        pub has_index: bool,
        pub dir: String,
        pub entries: Vec<IndexEntryDto>,
    }
}

ipc_struct! {
    /// A file found in one version.
    pub struct SearchMatchDto {
        pub path: String,
        pub size: u64,
        #[cfg_attr(feature = "ipc", serde(default, skip_serializing_if = "Option::is_none"), specta(optional))]
        pub sha256: Option<String>,
        #[cfg_attr(feature = "ipc", serde(default, skip_serializing_if = "Option::is_none"), specta(optional))]
        pub mtime: Option<String>,
        pub status: IndexFileStatusDto,
        /// Its fingerprint differs from the one in the previous (older) version where it
        /// was found, or it is the oldest appearance.
        pub changed: bool,
    }
}

ipc_struct! {
    /// The matches of one version (newest first).
    pub struct SearchGroupDto {
        pub version_id: String,
        pub plan_id: String,
        pub plan_name: String,
        pub server_name: String,
        pub created_at: String,
        pub matches: Vec<SearchMatchDto>,
    }
}

ipc_struct! {
    /// One point of the timeline of a path.
    pub struct SearchTimelinePointDto {
        pub version_id: String,
        pub created_at: String,
        #[cfg_attr(feature = "ipc", serde(default, skip_serializing_if = "Option::is_none"), specta(optional))]
        pub sha256: Option<String>,
        pub size: u64,
        pub changed: bool,
    }
}

ipc_struct! {
    /// Where the fingerprint of a path changed, oldest first.
    pub struct SearchTimelineDto {
        pub path: String,
        pub points: Vec<SearchTimelinePointDto>,
        /// How many times the fingerprint changed (the first appearance not counted).
        pub changes: u32,
    }
}

ipc_struct! {
    /// `SearchFiles`.
    pub struct SearchFilesDto {
        pub groups: Vec<SearchGroupDto>,
        /// The paths found, each with its timeline (at most 20, the most changed first).
        pub timelines: Vec<SearchTimelineDto>,
        pub total_matches: u64,
        /// The limit was reached: there may be more.
        pub truncated: bool,
        pub versions_scanned: u32,
        /// Versions that could not be searched (no sidecar index: older versions).
        pub versions_without_index: u32,
    }
}

ipc_struct! {
    /// One side of a comparison.
    pub struct CompareSideDto {
        pub version_id: String,
        pub created_at: String,
        pub plan_name: String,
        pub has_index: bool,
    }
}

ipc_struct! {
    pub struct FileDiffDto {
        pub path: String,
        pub change: FileChangeDto,
        #[cfg_attr(feature = "ipc", serde(default, skip_serializing_if = "Option::is_none"), specta(optional))]
        pub size_a: Option<u64>,
        #[cfg_attr(feature = "ipc", serde(default, skip_serializing_if = "Option::is_none"), specta(optional))]
        pub size_b: Option<u64>,
        #[cfg_attr(feature = "ipc", serde(default, skip_serializing_if = "Option::is_none"), specta(optional))]
        pub sha256_a: Option<String>,
        #[cfg_attr(feature = "ipc", serde(default, skip_serializing_if = "Option::is_none"), specta(optional))]
        pub sha256_b: Option<String>,
        #[cfg_attr(feature = "ipc", serde(default, skip_serializing_if = "Option::is_none"), specta(optional))]
        pub mtime_a: Option<String>,
        #[cfg_attr(feature = "ipc", serde(default, skip_serializing_if = "Option::is_none"), specta(optional))]
        pub mtime_b: Option<String>,
    }
}

ipc_struct! {
    pub struct TableDiffDto {
        pub name: String,
        /// Absent = same rows and same content.
        #[cfg_attr(feature = "ipc", serde(default, skip_serializing_if = "Option::is_none"), specta(optional))]
        pub change: Option<FileChangeDto>,
        #[cfg_attr(feature = "ipc", serde(default, skip_serializing_if = "Option::is_none"), specta(optional))]
        pub rows_a: Option<u64>,
        #[cfg_attr(feature = "ipc", serde(default, skip_serializing_if = "Option::is_none"), specta(optional))]
        pub rows_b: Option<u64>,
        /// The content (`dump_sha256`) differs.
        pub content_changed: bool,
    }
}

ipc_struct! {
    /// `CompareVersions`: `a` is the older version.
    pub struct VersionComparisonDto {
        pub a: CompareSideDto,
        pub b: CompareSideDto,
        /// Both versions have an index (otherwise only the sides are filled).
        pub comparable: bool,
        pub added: u64,
        pub removed: u64,
        pub modified: u64,
        pub unchanged: u64,
        pub added_bytes: u64,
        pub removed_bytes: u64,
        pub files: Page<FileDiffDto>,
        pub tables: Vec<TableDiffDto>,
    }
}

ipc_struct! {
    /// `ExportVersionReport`: a self-contained HTML page.
    pub struct ExportedReportDto {
        /// `informe-shop-2026-11-26_031500.html`.
        pub file_name: String,
        pub html: String,
    }
}
