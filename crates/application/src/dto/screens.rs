//! DTOs of the secondary screens: servers, tasks, wizard previews, browser and settings.

use super::{
    AccessKindDto, EntryKind, Health, IdentityDto, LastRunDto, LineState, SourceKindDto, TableKind,
};

// --- Servers -------------------------------------------------------------------------------

/// A card of the Servers screen (`ListServers`).
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct ServerSummaryDto {
    pub id: String,
    pub name: String,
    pub host: String,
    pub tags: Vec<String>,
    pub health: Health,
    #[cfg_attr(
        feature = "ipc",
        serde(default, skip_serializing_if = "Option::is_none"),
        specta(optional)
    )]
    pub latency_ms: Option<u32>,
    #[cfg_attr(
        feature = "ipc",
        serde(default, skip_serializing_if = "Option::is_none"),
        specta(optional)
    )]
    pub offline_since: Option<String>,
    pub accesses: Vec<AccessKindDto>,
    pub plan_count: u32,
    /// Server group (absent = "Sin grupo").
    #[cfg_attr(
        feature = "ipc",
        serde(default, skip_serializing_if = "Option::is_none"),
        specta(optional)
    )]
    pub group_id: Option<String>,
    /// Colour (resolved) and icon.
    pub identity: IdentityDto,
    /// Configuration of every access (without secrets). Filled by `ListServers` so the UI
    /// does not need one `GetServer` per server.
    #[cfg_attr(
        feature = "ipc",
        serde(default, skip_serializing_if = "Option::is_none"),
        specta(optional)
    )]
    pub access_details: Option<Vec<AccessDetailDto>>,
}

/// Configuration of one access, without secrets (`GetServer`, edit form).
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct AccessDetailDto {
    pub kind: AccessKindDto,
    #[cfg_attr(
        feature = "ipc",
        serde(default, skip_serializing_if = "Option::is_none"),
        specta(optional)
    )]
    pub port: Option<u16>,
    #[cfg_attr(
        feature = "ipc",
        serde(default, skip_serializing_if = "Option::is_none"),
        specta(optional)
    )]
    pub user: Option<String>,
    /// `'disabled' | 'preferred' | 'required' | 'verify_identity'` (databases).
    #[cfg_attr(
        feature = "ipc",
        serde(default, skip_serializing_if = "Option::is_none"),
        specta(optional)
    )]
    pub tls: Option<String>,
    /// `'password' | 'privateKey'` (SFTP).
    #[cfg_attr(
        feature = "ipc",
        serde(default, skip_serializing_if = "Option::is_none"),
        specta(optional)
    )]
    pub auth_method: Option<String>,
    #[cfg_attr(
        feature = "ipc",
        serde(default, skip_serializing_if = "Option::is_none"),
        specta(optional)
    )]
    pub key_path: Option<String>,
    /// Trusted fingerprint: the SSH host key (SFTP, Docker) or the TLS certificate (FTPS, or a
    /// database reached directly).
    #[cfg_attr(
        feature = "ipc",
        serde(default, skip_serializing_if = "Option::is_none"),
        specta(optional)
    )]
    pub host_key: Option<String>,
    /// `'plain' | 'explicit_tls' | 'implicit_tls'` (FTP).
    #[cfg_attr(
        feature = "ipc",
        serde(default, skip_serializing_if = "Option::is_none"),
        specta(optional)
    )]
    pub ftp_security: Option<String>,
    /// The SSH tunnel of a database (MySQL / PostgreSQL).
    #[cfg_attr(
        feature = "ipc",
        serde(default, skip_serializing_if = "Option::is_none"),
        specta(optional)
    )]
    pub tunnel: Option<TunnelDetailDto>,
    /// The bastion an SFTP access jumps through (`ProxyJump`, SDD §6.2).
    #[cfg_attr(
        feature = "ipc",
        serde(default, skip_serializing_if = "Option::is_none"),
        specta(optional)
    )]
    pub jump: Option<SftpJumpDetailDto>,
    /// The Docker access: transport, socket and monitoring mode (its SSH login, if it has
    /// its own, fills `port`, `user`, `authMethod`, `keyPath` and `hostKey`).
    #[cfg_attr(
        feature = "ipc",
        serde(default, skip_serializing_if = "Option::is_none"),
        specta(optional)
    )]
    pub docker: Option<crate::containers::dto::DockerDetailDto>,
    /// `--authenticationDatabase` of a MongoDB access.
    #[cfg_attr(
        feature = "ipc",
        serde(default, skip_serializing_if = "Option::is_none"),
        specta(optional)
    )]
    pub auth_source: Option<String>,
    /// How the RDB of a Redis access is copied: `ssh` or `network`.
    #[cfg_attr(
        feature = "ipc",
        serde(default, skip_serializing_if = "Option::is_none"),
        specta(optional)
    )]
    pub redis_copy: Option<String>,
    /// Whether a Redis access has a password in the keychain.
    #[cfg_attr(
        feature = "ipc",
        serde(default, skip_serializing_if = "Option::is_none"),
        specta(optional)
    )]
    pub has_password: Option<bool>,
    /// The starting folder of the `Local` access, if it has one.
    #[cfg_attr(
        feature = "ipc",
        serde(default, skip_serializing_if = "Option::is_none"),
        specta(optional)
    )]
    pub folder: Option<crate::commands::inputs::LocalFolderInput>,
    /// The access whose user and password this one uses (SDD §6.2), if it borrows them.
    #[cfg_attr(
        feature = "ipc",
        serde(default, skip_serializing_if = "Option::is_none"),
        specta(optional)
    )]
    pub login_from: Option<crate::dto::AccessKindDto>,
}

/// The SSH tunnel of a database access, without secrets.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct TunnelDetailDto {
    /// SSH goes to the server itself (otherwise to the bastion `host`).
    pub same_server: bool,
    /// It logs in with the SFTP access of the server (`port`, `user`, auth and `hostKey` are
    /// that access's).
    pub sftp_credentials: bool,
    /// The SSH host it connects to (the server's host when `sameServer`).
    pub host: String,
    pub port: u16,
    pub user: String,
    /// `'password' | 'privateKey'`.
    pub auth_method: String,
    #[cfg_attr(
        feature = "ipc",
        serde(default, skip_serializing_if = "Option::is_none"),
        specta(optional)
    )]
    pub key_path: Option<String>,
    /// Trusted SSH host key of the SSH host.
    #[cfg_attr(
        feature = "ipc",
        serde(default, skip_serializing_if = "Option::is_none"),
        specta(optional)
    )]
    pub host_key: Option<String>,
    /// The database host as seen from the SSH host (`127.0.0.1` through the server itself by
    /// default).
    pub db_host: String,
}

/// The bastion an SFTP access jumps through (`ProxyJump`), without secrets.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct SftpJumpDetailDto {
    pub host: String,
    pub port: u16,
    pub user: String,
    /// `'password' | 'privateKey'`.
    pub auth_method: String,
    #[cfg_attr(
        feature = "ipc",
        serde(default, skip_serializing_if = "Option::is_none"),
        specta(optional)
    )]
    pub key_path: Option<String>,
    /// Trusted SSH host key of the bastion (TOFU).
    #[cfg_attr(
        feature = "ipc",
        serde(default, skip_serializing_if = "Option::is_none"),
        specta(optional)
    )]
    pub host_key: Option<String>,
}

/// Output of `GetServer`.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct ServerDetailDto {
    pub summary: ServerSummaryDto,
    pub accesses: Vec<AccessDetailDto>,
    pub plans: Vec<PlanSummaryDto>,
}

/// Output of `TestAccess` (the "handshake" result).
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct AccessTestDto {
    pub kind: AccessKindDto,
    pub latency_ms: u32,
    #[cfg_attr(
        feature = "ipc",
        serde(default, skip_serializing_if = "Option::is_none"),
        specta(optional)
    )]
    pub server_version: Option<String>,
    /// Key presented by the server, to confirm with `TrustHostKey`: SSH host key (SFTP, or the
    /// bastion of a database tunnel) or TLS certificate (FTPS or a database without a public
    /// CA).
    #[cfg_attr(
        feature = "ipc",
        serde(default, skip_serializing_if = "Option::is_none"),
        specta(optional)
    )]
    pub host_key: Option<String>,
    /// The presented host key equals the trusted one.
    pub host_key_trusted: bool,
    /// Whether the test logged in. `false`: the key was never confirmed, so nothing was sent
    /// to the server (TOFU, SDD §16); trust `host_key` and the test runs again.
    pub authenticated: bool,
    /// `host_key` is the bastion of an SFTP jump (`ProxyJump`), not the target.
    #[cfg_attr(feature = "ipc", serde(default))]
    pub jump: bool,
}

// --- Tasks ---------------------------------------------------------------------------------

/// A row of the Tasks screen (`ListPlans`).
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct PlanSummaryDto {
    pub id: String,
    pub name: String,
    pub server_id: String,
    pub server_name: String,
    /// Server group of its server (absent = "Sin grupo").
    #[cfg_attr(
        feature = "ipc",
        serde(default, skip_serializing_if = "Option::is_none"),
        specta(optional)
    )]
    pub server_group_id: Option<String>,
    /// Identity of its server (resolved colour and icon).
    pub server_identity: IdentityDto,
    pub kind: SourceKindDto,
    pub access: AccessKindDto,
    pub title: String,
    pub schedule_label: String,
    pub retention_label: String,
    pub enabled: bool,
    pub line_state: LineState,
    #[cfg_attr(
        feature = "ipc",
        serde(default, skip_serializing_if = "Option::is_none"),
        specta(optional)
    )]
    pub last_run: Option<LastRunDto>,
    #[cfg_attr(
        feature = "ipc",
        serde(default, skip_serializing_if = "Option::is_none"),
        specta(optional)
    )]
    pub next_run_at: Option<String>,
    pub versions_kept: u32,
    pub stored_bytes: u64,
    #[cfg_attr(
        feature = "ipc",
        serde(default, skip_serializing_if = "Option::is_none"),
        specta(optional)
    )]
    pub active_run_id: Option<String>,
    /// How it stores its versions (ADR-013): the "Incremental" badge of the list.
    #[cfg_attr(feature = "ipc", serde(default))]
    pub format: super::VersionFormatDto,
    /// The full definition (source, schedule, retention, options). Filled by `ListPlans` so
    /// the UI does not need one `GetPlan` per task.
    #[cfg_attr(
        feature = "ipc",
        serde(default, skip_serializing_if = "Option::is_none"),
        specta(optional)
    )]
    pub definition: Option<crate::queries::PlanDefinitionDto>,
}

/// Output of `PreviewSchedule`.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct SchedulePreviewDto {
    pub label: String,
    /// Next fires (RFC 3339, UTC). Empty for manual schedules.
    pub next_runs: Vec<String>,
}

/// One version in `PreviewRetention`.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct RetentionPreviewItemDto {
    pub version_id: String,
    pub created_at: String,
    pub stored_size: u64,
    pub pinned: bool,
    pub keep: bool,
    /// Why it would be deleted (`retention:keep_rules`, `retention:max_total_size`).
    #[cfg_attr(
        feature = "ipc",
        serde(default, skip_serializing_if = "Option::is_none"),
        specta(optional)
    )]
    pub reason: Option<String>,
}

/// Output of `PreviewRetention`.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct RetentionPreviewDto {
    pub label: String,
    /// Available versions, newest first.
    pub items: Vec<RetentionPreviewItemDto>,
    pub kept_count: u32,
    pub deleted_count: u32,
    pub kept_bytes: u64,
    pub deleted_bytes: u64,
    pub quota_exceeded: bool,
}

// --- Source browser ------------------------------------------------------------------------

/// A database of a database access.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct DatabaseEntryDto {
    pub name: String,
    #[cfg_attr(
        feature = "ipc",
        serde(default, skip_serializing_if = "Option::is_none"),
        specta(optional)
    )]
    pub size_bytes: Option<u64>,
    #[cfg_attr(
        feature = "ipc",
        serde(default, skip_serializing_if = "Option::is_none"),
        specta(optional)
    )]
    pub table_count: Option<u32>,
}

/// A table of a database.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct TableEntryDto {
    pub name: String,
    pub kind: TableKind,
    #[cfg_attr(
        feature = "ipc",
        serde(default, skip_serializing_if = "Option::is_none"),
        specta(optional)
    )]
    pub rows: Option<u64>,
    pub size_bytes: u64,
}

/// An entry of a remote directory.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct DirEntryDto {
    pub name: String,
    pub path: String,
    pub kind: EntryKind,
    pub size_bytes: u64,
    #[cfg_attr(
        feature = "ipc",
        serde(default, skip_serializing_if = "Option::is_none"),
        specta(optional)
    )]
    pub modified_at: Option<String>,
}

/// Output of `BrowseSource`.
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
pub enum BrowseDto {
    Databases {
        engine_version: Option<String>,
        items: Vec<DatabaseEntryDto>,
    },
    Tables {
        database: String,
        items: Vec<TableEntryDto>,
    },
    Directory {
        path: String,
        items: Vec<DirEntryDto>,
    },
}

/// Output of `PreviewFileSelection`: what a set of globs selects under a root.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct FileSelectionPreviewDto {
    /// Files and bytes the globs select.
    pub files: u64,
    pub bytes: u64,
    /// Every file under the root (no globs).
    pub total_files: u64,
    pub total_bytes: u64,
    /// Some selected paths, relative to the root.
    pub sample: Vec<String>,
    /// The listing stopped at [`crate::queries::PreviewFileSelection::MAX_ENTRIES`].
    pub truncated: bool,
    /// The ignore files found under the root (SDD §6.3.2), by path.
    pub ignore_files: Vec<IgnoreFileDto>,
    /// What they excluded from the selection: files and bytes, and folders not descended.
    pub ignored_files: u64,
    pub ignored_bytes: u64,
    pub ignored_dirs: u64,
    /// The excluded entries of the first levels, with the rule that excluded each one.
    pub ignored: Vec<IgnoredEntryDto>,
    /// Problems of the ignore files (a rule or a file skipped).
    pub ignore_warnings: Vec<IgnoreWarningDto>,
}

/// An ignore file of the source.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct IgnoreFileDto {
    /// Absolute path on the server.
    pub path: String,
    /// The folder it is in (absolute).
    pub dir: String,
    pub rules: u32,
}

/// An entry an ignore file excluded (`git check-ignore -v`): `/var/www/.arkaignore:3 · cache/`.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct IgnoredEntryDto {
    /// Relative to the root.
    pub path: String,
    pub is_dir: bool,
    pub size: u64,
    /// The ignore file (absolute path), its line and the rule.
    pub file: String,
    pub line: u32,
    pub pattern: String,
}

/// A problem of an ignore file.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct IgnoreWarningDto {
    /// The ignore file (absolute path).
    pub file: String,
    pub line: Option<u32>,
    /// In Spanish.
    pub message: String,
}

// --- Settings ------------------------------------------------------------------------------

/// Output of `GetSettings`.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct SettingsDto {
    pub repository_root: String,
    /// `None`: the default staging folder (`~/Library/Caches/Arka/staging`).
    #[cfg_attr(
        feature = "ipc",
        serde(default, skip_serializing_if = "Option::is_none"),
        specta(optional)
    )]
    pub staging_dir: Option<String>,
    pub max_concurrent_runs: u8,
    pub max_runs_per_server: u8,
    pub default_min_keep: u32,
    pub repository_mounted: bool,
    #[cfg_attr(
        feature = "ipc",
        serde(default, skip_serializing_if = "Option::is_none"),
        specta(optional)
    )]
    pub repository_free_bytes: Option<u64>,
    /// Concurrency overrides per server (`serverId → limit`, SDD §10.8).
    pub server_concurrency: crate::ops::dto::ServerConcurrencyMap,
    /// Days the detailed run logs are kept.
    pub run_log_retention_days: u16,
    pub notifications: crate::ops::dto::NotificationSettingsDto,
    pub verification: crate::ops::dto::VerificationScheduleDto,
    /// The global thresholds of the space watch (SDD §10.9).
    pub space: crate::space::dto::LowSpacePolicyDto,
    /// When the Dock shows Arka (macOS, SDD §14.15).
    pub dock_icon: crate::background::ports::DockIcon,
    /// Started with the session: also open the window (`false`: only the icon).
    pub open_window_at_login: bool,
}
