//! The configuration file as a tree of raw values (SDD §9.5). The XML codec only maps this
//! tree to and from XML; every value is a string so that a hand-edited file with a bad value
//! is reported item by item (validated with the domain constructors) instead of failing whole.

/// Namespace of the format, version 1.
pub const CONFIG_NAMESPACE: &str = "https://github.com/josAlba/Arka/config/1";
/// The format version this Arka writes and reads.
pub const CONFIG_FORMAT_VERSION: u32 = 1;
/// Biggest file accepted by the import.
pub const MAX_CONFIG_BYTES: usize = 20 * 1024 * 1024;
/// `scheme` of the `<encryption>` element: a random X25519 key sealed with the password
/// (age, scrypt) and every secret encrypted to that key (age, X25519).
pub const SEAL_SCHEME: &str = "age-scrypt-x25519";

/// The whole file.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ConfigDocument {
    pub version: u32,
    pub exported_at: Option<String>,
    pub app_version: Option<String>,
    /// The sealed key of the secrets (`<encryption>`); `None`: the file has no secret.
    pub sealed_key: Option<String>,
    pub groups: Vec<GroupNode>,
    pub servers: Vec<ServerNode>,
    pub tasks: Vec<TaskNode>,
    /// Where the versions are kept (SDD §6.11); absent in the files written before them.
    pub destinations: Vec<DestinationNode>,
    pub settings: Option<SettingsNode>,
    pub images: Vec<ImageNode>,
}

/// Colour (`identity-N` or `hue:NNN`) and icon (`lib:<key>` or `img:<sha256>`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AppearanceNode {
    pub color: Option<String>,
    pub icon: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GroupNode {
    pub id: String,
    pub name: String,
    pub position: Option<String>,
    pub appearance: Option<AppearanceNode>,
}

/// A secret of an access: `password`, `passphrase`, `tunnel-password`, `tunnel-passphrase`
/// (`url` for the webhook, `secret-key` for an S3 destination). `value` is the sealed secret in
/// base64; `None` means the access has that secret but it was not exported.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SecretNode {
    pub name: String,
    pub value: Option<String>,
}

/// The SSH tunnel of a database access.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TunnelNode {
    /// `server` (the server itself) or `bastion`; absent: `bastion` (format 1 before it).
    pub via: Option<String>,
    /// `sftp`: the login of the SFTP access; absent: its own `user` and `auth`.
    pub credentials: Option<String>,
    /// The database host as seen from the SSH host; absent: the default.
    pub db_host: Option<String>,
    pub host: Option<String>,
    pub port: Option<String>,
    pub user: Option<String>,
    /// `password` | `privateKey`.
    pub auth: Option<String>,
    pub key_path: Option<String>,
    pub host_key: Option<String>,
}

/// An access. Which attributes apply depends on `kind`
/// (`mysql`, `postgres`, `sftp`, `ftp`, `local`, `docker`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AccessNode {
    pub kind: String,
    pub port: Option<String>,
    pub user: Option<String>,
    /// Databases: `disabled` | `preferred` | `required` | `verifyIdentity`.
    pub tls: Option<String>,
    /// FTP: `plain` | `explicitTls` | `implicitTls`.
    pub security: Option<String>,
    /// SFTP and Docker over SSH: `password` | `privateKey`.
    pub auth: Option<String>,
    pub key_path: Option<String>,
    /// SSH host key (`SHA256:…`).
    pub host_key: Option<String>,
    /// FTPS certificate trusted on first use (`SHA256:…`).
    pub certificate: Option<String>,
    /// Docker: `ssh` | `sftp` | `local`.
    pub transport: Option<String>,
    pub socket: Option<String>,
    /// Docker: `off` | `on_demand` | `always`.
    pub monitoring: Option<String>,
    pub tunnel: Option<TunnelNode>,
    pub secrets: Vec<SecretNode>,
    /// MongoDB: `--authenticationDatabase` (absent = `admin`).
    pub auth_source: Option<String>,
    /// Local: the starting folder (absent = none) and, on a removable volume, its UUID, the
    /// path inside it and its name.
    pub folder: Option<String>,
    /// Databases, FTP and Redis: the access whose user and password it uses (`sftp`, `ftp`).
    pub credentials: Option<String>,
    pub volume_uuid: Option<String>,
    pub volume_root: Option<String>,
    pub volume_label: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ServerNode {
    pub id: String,
    pub name: String,
    pub host: String,
    pub group: Option<String>,
    pub appearance: Option<AppearanceNode>,
    pub tags: Vec<String>,
    pub accesses: Vec<AccessNode>,
    /// Its speed limit (SDD §10.17).
    pub bandwidth: Option<BandwidthNode>,
}

/// The resource of a task.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SourceNode {
    /// `database` | `files`.
    pub kind: String,
    pub access: String,
    pub database: Option<String>,
    /// `all` | `only`.
    pub tables_mode: Option<String>,
    pub tables: Vec<String>,
    pub exclude_data: Vec<String>,
    pub root: Option<String>,
    pub include: Vec<String>,
    pub exclude: Vec<String>,
    pub follow_symlinks: Option<String>,
    pub preserve_metadata: Option<String>,
    /// `.arkaignore` / `.gitignore` of the source (SDD §6.3.2); absent = the defaults.
    pub respect_arkaignore: Option<String>,
    pub respect_gitignore: Option<String>,
    /// The path of a SQLite database file (a database source of a `local` / `sftp` access).
    pub file: Option<String>,
    /// A Docker volume (`access="docker"`, RF-58) and whether its containers are paused.
    pub docker_volume: Option<String>,
    pub pause_containers: Option<String>,
    /// The removable volume of a `local` source (SDD §6.3.1).
    pub volume: Option<SourceVolumeNode>,
}

/// A source folder (or SQLite file) on a removable volume: the UUID of the volume, the path
/// relative to its root and the label shown.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SourceVolumeNode {
    pub uuid: String,
    pub root: Option<String>,
    pub label: Option<String>,
}

/// `manual`, `cron` (`expression`) or `interval` (`every-secs`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ScheduleNode {
    pub kind: String,
    pub expression: Option<String>,
    pub every_secs: Option<String>,
    /// «Al conectarlo» (SDD §6.3.1): the minimum interval, in seconds. The schedule is
    /// written as `manual` with a `<when-connected>` child, so an Arka that does not know it
    /// imports the task as manual.
    pub when_connected_min_secs: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GfsNode {
    pub daily: Option<String>,
    pub weekly: Option<String>,
    pub monthly: Option<String>,
    pub yearly: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RetentionNode {
    pub keep_last: Option<String>,
    pub keep_within_days: Option<String>,
    pub max_total_bytes: Option<String>,
    pub min_keep: Option<String>,
    pub gfs: Option<GfsNode>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OptionsNode {
    /// `deflate` | `zstd`.
    pub compression: Option<String>,
    pub level: Option<String>,
    pub retries: Option<String>,
    pub connect_timeout_s: Option<String>,
    pub run_timeout_s: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TaskNode {
    pub id: String,
    pub server: String,
    pub name: String,
    pub enabled: Option<String>,
    /// `runOnce` | `skip`.
    pub misfire: Option<String>,
    /// Repository folder of the plan (`<server>/<resource>`), kept when free.
    pub folder: Option<String>,
    pub source: SourceNode,
    pub schedule: ScheduleNode,
    pub retention: RetentionNode,
    pub options: OptionsNode,
    /// The destinations of the task (SDD §6.3); empty: only *Este Mac* (the default).
    pub targets: Vec<TargetNode>,
    /// Scripts before and after the copy (SDD §10.12).
    pub hook_before: Option<HookNode>,
    pub hook_after: Option<HookNode>,
    /// Run conditions of the task (SDD §10.13); absent: the general ones.
    pub conditions: Option<ConditionsNode>,
}

/// A destination of a task: its role and, if it has one, its own retention.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TargetNode {
    /// Id of a `<destination>` of the file.
    pub destination: String,
    /// `primary` | `copy`.
    pub role: String,
    pub retention: Option<RetentionNode>,
}

/// A script before or after a copy: a program and its arguments, never a shell line.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HookNode {
    pub program: String,
    pub args: Vec<String>,
    pub timeout_s: Option<String>,
    /// `abortRun` | `warnAndContinue`.
    pub on_failure: Option<String>,
}

/// Run conditions (of a task or the general ones of the settings).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ConditionsNode {
    pub ac_power_only: Option<String>,
    pub avoid_metered: Option<String>,
    pub ssids: Vec<String>,
    /// Settings only: wake the computer before the next scheduled copy.
    pub wake_for_copies: Option<String>,
}

/// A destination (SDD §6.11). Exactly one of the locations applies, by `kind`: none for
/// `thisMac` (the repository of the settings, which is a path of the machine), `volume` for
/// the disks, pen drives and NAS, `remote` for SFTP and FTP, `s3` and `webdav`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DestinationNode {
    pub id: String,
    pub name: String,
    /// `thisMac` | `externalDisk` | `usbStick` | `networkShare` | `sftp` | `ftp` |
    /// `s3Compatible` | `webDav`.
    pub kind: String,
    pub enabled: Option<String>,
    pub volume: Option<VolumeNode>,
    pub remote: Option<RemoteNode>,
    pub s3: Option<S3Node>,
    pub webdav: Option<WebDavNode>,
    pub encryption: Option<EncryptionNode>,
    pub quota: Option<QuotaNode>,
    /// Its speed limit (SDD §10.17; network destinations only).
    pub bandwidth: Option<BandwidthNode>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct VolumeNode {
    pub uuid: String,
    pub root: Option<String>,
    pub share: Option<String>,
}

/// A folder of an SFTP or FTP server: the access is written like the one of a server.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RemoteNode {
    pub host: String,
    pub root: String,
    pub access: AccessNode,
}

/// A prefix of an S3 bucket. The secret access key is the secret `secret-key`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct S3Node {
    pub provider: String,
    pub endpoint: Option<String>,
    pub region: String,
    pub bucket: String,
    pub prefix: Option<String>,
    pub path_style: Option<String>,
    pub access_key: String,
    pub secret: Option<SecretNode>,
}

/// A folder of a WebDAV collection. The password is the secret `password`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WebDavNode {
    pub url: String,
    pub root: Option<String>,
    pub user: String,
    pub secret: Option<SecretNode>,
}

/// The **public** data of the encryption of a destination (SDD §16.1): its age recipients
/// and their ids. The identity lives, sealed with the password, inside the destination.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EncryptionNode {
    pub recipient: String,
    pub key: String,
    /// Older keys, newest first: `(key id, recipient)`.
    pub previous: Vec<(String, String)>,
}

/// A speed limit (SDD §10.17): rates in bytes per second and time windows.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BandwidthNode {
    pub upload: Option<String>,
    pub download: Option<String>,
    /// Servers: also the database dumps and restores.
    pub apply_to_databases: Option<String>,
    pub windows: Vec<BandwidthWindowNode>,
}

/// A time window of a speed limit (local time; `to` before `from` crosses midnight).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BandwidthWindowNode {
    /// `mon,tue,wed,thu,fri,sat,sun` (any of them).
    pub days: String,
    pub from: String,
    pub to: String,
    pub upload: Option<String>,
    pub download: Option<String>,
}

/// The maximum space Arka may use in a destination (SDD §6.11.3).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct QuotaNode {
    pub max_bytes: String,
    /// `freeOldest` | `stopAndWarn`.
    pub when_full: Option<String>,
    pub warn_at_percent: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct NotificationsNode {
    pub run_failed: Option<String>,
    pub restore_failed: Option<String>,
    pub low_space: Option<String>,
    pub host_key_changed: Option<String>,
    pub verification_failed: Option<String>,
    pub run_succeeded: Option<String>,
    /// The URL of the webhook, a secret (`<webhook><secret name="url">`).
    pub webhook: Option<SecretNode>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct VerificationNode {
    pub enabled: Option<String>,
    pub every_days: Option<String>,
    pub window_start_hour: Option<String>,
    pub window_end_hour: Option<String>,
}

/// The settings of the app that travel (machine paths do not).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SettingsNode {
    pub max_concurrent_runs: Option<String>,
    pub max_runs_per_server: Option<String>,
    pub default_min_keep: Option<String>,
    pub run_log_retention_days: Option<String>,
    /// `(server id, limit)`.
    pub server_limits: Vec<(String, String)>,
    pub notifications: Option<NotificationsNode>,
    pub verification: Option<VerificationNode>,
    /// The general run conditions and the wake-up (SDD §10.13).
    pub conditions: Option<ConditionsNode>,
}

/// An image of the appearance, embedded (PNG 256 × 256).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ImageNode {
    pub sha256: String,
    pub mime: String,
    pub bytes: Vec<u8>,
}
