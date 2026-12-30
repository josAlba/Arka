//! Reads a [`ConfigDocument`] (SDD §9.5): every element is validated with the constructors
//! of the domain, compared with what this Arka has (by id or by name) and, on import,
//! applied with the decisions of the user — all or nothing, with new ids, the references
//! (group, server, image) re-mapped and the imported tasks paused.

use std::collections::{HashMap, HashSet};
use std::num::NonZeroU32;
use std::time::Duration;

use arka_domain::DomainError;
use arka_domain::inventory::{
    Access, AccessKind, DockerTransport, Host, HostKeyFingerprint, ImageFormat, KeyFilePath,
    LocalFolder, Port, SecretRef, Server, ServerGroup, ServerGroupName, ServerName, SftpJump,
    SocketPath, SshAuth, SshLogin, SshTunnel, Tag, TunnelHost, TunnelLogin, Username,
};
use arka_domain::shared::{
    Appearance, DestinationId, IconRef, IdentityColor, ImageId, PlanId, ServerGroupId, ServerId,
};
use arka_domain::storage::{
    Destination, DestinationKind, DestinationName, RelativePath, THIS_MAC_DESTINATION, VolumeUuid,
};
use arka_domain::tasks::{
    BackupOptions, BackupPlan, CompressionLevel, CronExpr, DbName, Gfs, Glob, HookCommand,
    HookStage, MisfirePolicy, NewPlan, PlanHooks, PlanName, PlanTarget, PlanTargets, RemotePath,
    RepoSubdir, RetentionPolicy, RunConditions, Schedule, ScheduleInterval, Source, TableFilter,
    TableName, TableSelection, TargetRole, VolumeRef, check_source_on_server, check_targets,
    hook_access,
};
use arka_time::Timestamp;
use secrecy::SecretString;

use super::destinations::{
    DestinationDraft, Place, build_location, destination_draft,
    secret_count as destination_secrets, secret_value,
};
use super::document::{
    AccessNode, AppearanceNode, ConditionsNode, ConfigDocument, GroupNode, HookNode, ImageNode,
    RetentionNode, SecretNode, ServerNode, SettingsNode, SourceVolumeNode, TaskNode,
};
use super::values::{
    boolean, invalid, number, parse_access_kind, parse_compression, parse_ftp_security,
    parse_hook_failure, parse_misfire, parse_monitoring, parse_tls, reason, required,
};
use crate::daily::ports::DailyStore;
use crate::dto::{AccessKindDto, ActivityCategory, ActivityLevel};
use crate::error::{AppError, ConfigProblem};
use crate::format::is_default_computer_name;
use crate::ops::dto::{
    ImportActionDto, ImportCountsDto, ImportItemDto, ImportItemKindDto, ImportPreviewDto,
    ImportResultDto, ImportStatusDto, ImportTallyDto, MissingSecretDto,
};
use crate::ops::notifications::{WEBHOOK_SECRET, WebhookUrl};
use crate::ops::ports::{ActivityRecorder, NotificationPrefs, SecretSeal, VerificationSchedule};
use crate::ports::{
    ImageNormalizer, ImageRepository, NormalizedImage, PlanRepository, SecretStore,
    ServerGroupRepository, ServerRepository, Settings, SettingsRepository,
};
use crate::storage::ports::DestinationRepository;

/// Key of the settings item.
pub const SETTINGS_KEY: &str = "settings";

// --- Drafts: the elements of the file, validated -------------------------------------------

#[derive(Debug, Clone)]
enum IconDraft {
    Library(IconRef),
    /// `img:<sha256>` of an embedded image.
    Image(String),
}

#[derive(Debug, Clone, Default)]
struct AppearanceDraft {
    color: Option<IdentityColor>,
    icon: Option<IconDraft>,
}

#[derive(Debug, Clone)]
struct GroupDraft {
    name: ServerGroupName,
    appearance: AppearanceDraft,
}

#[derive(Debug, Clone)]
struct ServerDraft {
    name: ServerName,
    host: Host,
    group: Option<String>,
    tags: Vec<Tag>,
    appearance: AppearanceDraft,
    accesses: Vec<AccessNode>,
    kinds: Vec<AccessKind>,
    bandwidth: Option<arka_domain::inventory::ServerBandwidth>,
}

/// A destination of a task: the id of a `<destination>` of the file, its role and its own
/// retention.
#[derive(Debug, Clone)]
struct TargetDraft {
    destination: String,
    role: TargetRole,
    retention: Option<RetentionPolicy>,
}

#[derive(Debug, Clone)]
struct TaskDraft {
    server: String,
    name: PlanName,
    source: Source,
    schedule: Schedule,
    misfire: MisfirePolicy,
    retention: RetentionPolicy,
    /// With its scripts and run conditions.
    options: BackupOptions,
    folder: Option<RepoSubdir>,
    /// Empty: only *Este Mac*.
    targets: Vec<TargetDraft>,
}

#[derive(Debug, Clone)]
struct SettingsDraft {
    max_concurrent_runs: Option<u8>,
    max_runs_per_server: Option<u8>,
    default_min_keep: Option<NonZeroU32>,
    run_log_retention_days: Option<u16>,
    server_limits: Vec<(String, u8)>,
    notifications: Option<NotificationPrefs>,
    webhook: Option<SecretNode>,
    verification: Option<VerificationSchedule>,
    conditions: Option<RunConditions>,
    wake_for_copies: Option<bool>,
}

/// What this Arka already has with the same id or name.
#[derive(Debug, Clone)]
struct Existing<Id> {
    id: Id,
    name: String,
}

#[derive(Debug, Clone)]
enum State<T, Id> {
    New(T),
    Conflict(T, Existing<Id>),
    Invalid(String),
}

#[derive(Debug, Clone)]
struct Item<T, Id> {
    key: String,
    xml_id: String,
    name: String,
    parent: Option<String>,
    secrets: u32,
    state: State<T, Id>,
}

/// The file, validated and compared with this Arka.
pub(crate) struct Analysis {
    pub format_version: u32,
    pub exported_at: Option<String>,
    pub app_version: Option<String>,
    pub sealed_key: Option<String>,
    groups: Vec<Item<GroupDraft, ServerGroupId>>,
    servers: Vec<Item<ServerDraft, ServerId>>,
    destinations: Vec<Item<DestinationDraft, Match>>,
    /// *Este Mac* of the file: not an item (every Arka has its own); its name and quota go
    /// with the settings.
    this_mac: Option<DestinationDraft>,
    /// Ids of the file that are *Este Mac*.
    this_mac_ids: HashSet<String>,
    tasks: Vec<Item<TaskDraft, PlanId>>,
    settings: Option<Item<SettingsDraft, ()>>,
    images: Vec<ImageNode>,
}

/// The destination of this Arka a destination of the file collides with, and whether it is
/// the same place (then it is the same destination: it is never copied).
#[derive(Debug, Clone, Copy)]
struct Match {
    id: DestinationId,
    same_place: bool,
}

/// The ports the analysis reads.
pub(crate) struct Lookup<'a> {
    pub servers: &'a dyn ServerRepository,
    pub groups: &'a dyn ServerGroupRepository,
    pub plans: &'a dyn PlanRepository,
    pub settings: &'a dyn SettingsRepository,
    pub destinations: &'a dyn DestinationRepository,
}

fn appearance(node: Option<&AppearanceNode>) -> Result<AppearanceDraft, DomainError> {
    let Some(node) = node else {
        return Ok(AppearanceDraft::default());
    };
    let color = node
        .color
        .as_deref()
        .map(str::parse::<IdentityColor>)
        .transpose()?;
    let icon = match node.icon.as_deref().map(str::trim) {
        None | Some("") => None,
        Some(raw) => match raw.strip_prefix("img:") {
            Some(sha) => Some(IconDraft::Image(sha.to_ascii_lowercase())),
            None => Some(IconDraft::Library(raw.parse::<IconRef>()?)),
        },
    };
    Ok(AppearanceDraft { color, icon })
}

fn group_draft(node: &GroupNode) -> Result<GroupDraft, DomainError> {
    Ok(GroupDraft {
        name: ServerGroupName::new(&node.name)?,
        appearance: appearance(node.appearance.as_ref())?,
    })
}

fn port(raw: Option<&String>, default: Port) -> Result<Port, DomainError> {
    number::<u16>("port", raw)?.map_or(Ok(default), Port::new)
}

fn fingerprint(raw: Option<&String>) -> Result<Option<HostKeyFingerprint>, DomainError> {
    raw.filter(|r| !r.trim().is_empty())
        .map(HostKeyFingerprint::new)
        .transpose()
}

fn secret_ref(server: ServerId, kind: AccessKind, purpose: &str) -> Result<SecretRef, DomainError> {
    SecretRef::new(format!("arka/{server}/{kind}/{purpose}"))
}

/// A secret the access needs: where it goes in the keychain and its name in the file.
#[derive(Debug, Clone)]
pub(super) struct NeededSecret {
    pub reference: SecretRef,
    pub name: String,
}

fn ssh_auth(
    method: Option<&String>,
    key_path: Option<&String>,
    has_passphrase: bool,
    server: ServerId,
    kind: AccessKind,
    prefix: &str,
    needed: &mut Vec<NeededSecret>,
) -> Result<SshAuth, DomainError> {
    match method.map(|m| m.trim()) {
        None | Some("password") => {
            let reference = secret_ref(server, kind, &format!("{prefix}password"))?;
            needed.push(NeededSecret {
                reference: reference.clone(),
                name: format!("{prefix}password"),
            });
            Ok(SshAuth::Password(reference))
        }
        Some("privateKey") => {
            let path = KeyFilePath::new(required("key-path", key_path)?)?;
            let passphrase = if has_passphrase {
                let reference = secret_ref(server, kind, &format!("{prefix}passphrase"))?;
                needed.push(NeededSecret {
                    reference: reference.clone(),
                    name: format!("{prefix}passphrase"),
                });
                Some(reference)
            } else {
                None
            };
            Ok(SshAuth::PrivateKey { path, passphrase })
        }
        Some(other) => Err(invalid("auth", format!("unknown method '{other}'"))),
    }
}

/// The starting folder of a `local` access (absent in older files: none).
fn local_folder(node: &AccessNode) -> Result<Option<LocalFolder>, DomainError> {
    let Some(path) = node.folder.as_deref().filter(|p| !p.trim().is_empty()) else {
        return Ok(None);
    };
    let volume = match (&node.volume_uuid, &node.volume_root) {
        (Some(uuid), Some(root)) => Some(VolumeRef::new(
            VolumeUuid::new(uuid)?,
            RelativePath::new(root)?,
            node.volume_label.as_deref().unwrap_or_default(),
        )?),
        _ => None,
    };
    Ok(Some(LocalFolder::new(RemotePath::new(path)?, volume)))
}

/// The domain access of `node` for `server`, and the secrets it needs.
pub(super) fn build_access(
    node: &AccessNode,
    server: ServerId,
) -> Result<(Access, Vec<NeededSecret>), DomainError> {
    let kind = parse_access_kind(&node.kind)?;
    let has = |name: &str| node.secrets.iter().any(|s| s.name == name);
    let mut needed = Vec::new();
    let password = |needed: &mut Vec<NeededSecret>| -> Result<SecretRef, DomainError> {
        let reference = secret_ref(server, kind, "password")?;
        needed.push(NeededSecret {
            reference: reference.clone(),
            name: "password".to_owned(),
        });
        Ok(reference)
    };
    let user = || Username::new(required("user", node.user.as_ref())?);
    let access = match kind {
        AccessKind::MySql | AccessKind::Postgres => {
            let default = if kind == AccessKind::MySql {
                Port::MYSQL
            } else {
                Port::POSTGRES
            };
            let tunnel = node
                .tunnel
                .as_ref()
                .map(|t| -> Result<SshTunnel, DomainError> {
                    // Format 1 before "same server": no `via`, a bastion with its own login.
                    let via = match t.via.as_deref() {
                        Some("server") => TunnelHost::SameServer,
                        None | Some("bastion") => {
                            TunnelHost::Bastion(Host::parse(required("host", t.host.as_ref())?)?)
                        }
                        Some(other) => {
                            return Err(DomainError::InvalidValue {
                                field: "via",
                                reason: format!("unknown '{other}'"),
                            });
                        }
                    };
                    let login = match t.credentials.as_deref() {
                        Some("sftp") => TunnelLogin::SftpCredentials,
                        None => {
                            let auth = ssh_auth(
                                t.auth.as_ref(),
                                t.key_path.as_ref(),
                                has("tunnel-passphrase"),
                                server,
                                kind,
                                "tunnel-",
                                &mut needed,
                            )?;
                            TunnelLogin::Own(SshLogin {
                                port: port(t.port.as_ref(), Port::SSH)?,
                                user: Username::new(required("user", t.user.as_ref())?)?,
                                auth,
                                host_key: fingerprint(t.host_key.as_ref())?,
                            })
                        }
                        Some(other) => {
                            return Err(DomainError::InvalidValue {
                                field: "credentials",
                                reason: format!("unknown '{other}'"),
                            });
                        }
                    };
                    let db_host = t.db_host.as_deref().map(Host::parse).transpose()?;
                    SshTunnel::build(via, login, db_host)
                })
                .transpose()?;
            let (port, user, secret, tls) = (
                port(node.port.as_ref(), default)?,
                user()?,
                password(&mut needed)?,
                parse_tls(node.tls.as_ref())?,
            );
            // The pinned TLS certificate, only for a database reached directly.
            let certificate = fingerprint(node.certificate.as_ref())?.filter(|_| tunnel.is_none());
            if kind == AccessKind::MySql {
                Access::MySql {
                    port,
                    user,
                    secret,
                    tls,
                    tunnel,
                    certificate,
                }
            } else {
                Access::Postgres {
                    port,
                    user,
                    secret,
                    tls,
                    tunnel,
                    certificate,
                }
            }
        }
        AccessKind::Sftp => {
            let auth = ssh_auth(
                node.auth.as_ref(),
                node.key_path.as_ref(),
                has("passphrase"),
                server,
                kind,
                "",
                &mut needed,
            )?;
            let jump = node
                .tunnel
                .as_ref()
                .map(|t| -> Result<SftpJump, DomainError> {
                    match (t.via.as_deref(), t.credentials.as_deref()) {
                        (Some("server"), _) | (_, Some("sftp")) => {
                            return Err(DomainError::InvalidValue {
                                field: "jump",
                                reason: "an SFTP jump must be a bastion with its own login"
                                    .to_owned(),
                            });
                        }
                        _ => {}
                    }
                    let auth = ssh_auth(
                        t.auth.as_ref(),
                        t.key_path.as_ref(),
                        has("jump-passphrase"),
                        server,
                        kind,
                        "jump-",
                        &mut needed,
                    )?;
                    Ok(SftpJump::new(
                        Host::parse(required("host", t.host.as_ref())?)?,
                        port(t.port.as_ref(), Port::SSH)?,
                        Username::new(required("user", t.user.as_ref())?)?,
                        auth,
                        fingerprint(t.host_key.as_ref())?,
                    ))
                })
                .transpose()?;
            Access::Sftp {
                port: port(node.port.as_ref(), Port::SSH)?,
                user: user()?,
                auth,
                host_key: fingerprint(node.host_key.as_ref())?,
                jump,
            }
        }
        AccessKind::Ftp => {
            let security = parse_ftp_security(node.security.as_ref())?;
            let default = if security == arka_domain::inventory::FtpSecurity::ImplicitTls {
                Port::new(990)?
            } else {
                Port::FTP
            };
            Access::Ftp {
                port: port(node.port.as_ref(), default)?,
                user: user()?,
                secret: password(&mut needed)?,
                security,
                certificate: fingerprint(node.certificate.as_ref())?
                    .filter(|_| security != arka_domain::inventory::FtpSecurity::Plain),
            }
        }
        AccessKind::Local => Access::Local {
            folder: local_folder(node)?,
        },
        AccessKind::Mongo => {
            let tunnel = node
                .tunnel
                .as_ref()
                .map(|t| -> Result<SshTunnel, DomainError> {
                    let auth = ssh_auth(
                        t.auth.as_ref(),
                        t.key_path.as_ref(),
                        has("tunnel-passphrase"),
                        server,
                        kind,
                        "tunnel-",
                        &mut needed,
                    )?;
                    Ok(SshTunnel::new(
                        Host::parse(required("host", t.host.as_ref())?)?,
                        port(t.port.as_ref(), Port::SSH)?,
                        Username::new(required("user", t.user.as_ref())?)?,
                        auth,
                        fingerprint(t.host_key.as_ref())?,
                    ))
                })
                .transpose()?;
            let certificate = fingerprint(node.certificate.as_ref())?.filter(|_| tunnel.is_none());
            Access::Mongo {
                port: port(node.port.as_ref(), Port::MONGO)?,
                user: user()?,
                secret: password(&mut needed)?,
                tls: parse_tls(node.tls.as_ref())?,
                certificate,
                tunnel,
                auth_source: DbName::new(
                    node.auth_source
                        .as_deref()
                        .map(str::trim)
                        .filter(|a| !a.is_empty())
                        .unwrap_or("admin"),
                )?,
            }
        }
        AccessKind::Redis => {
            let secret = if has("password") {
                Some(password(&mut needed)?)
            } else {
                None
            };
            Access::Redis {
                port: port(node.port.as_ref(), Port::REDIS)?,
                user: node
                    .user
                    .as_deref()
                    .map(str::trim)
                    .filter(|u| !u.is_empty())
                    .map(Username::new)
                    .transpose()?,
                secret,
                copy: match node.transport.as_deref().map(str::trim) {
                    Some("sftp" | "ssh") => arka_domain::inventory::RedisCopy::SftpCredentials,
                    None | Some("network") => arka_domain::inventory::RedisCopy::Network,
                    Some(other) => {
                        return Err(invalid("transport", format!("unknown transport '{other}'")));
                    }
                },
            }
        }
        AccessKind::Docker => {
            let socket = node
                .socket
                .as_ref()
                .map_or_else(|| Ok(SocketPath::standard()), SocketPath::new)?;
            let transport = match node.transport.as_deref().map(str::trim) {
                Some("ssh") => DockerTransport::Ssh {
                    port: port(node.port.as_ref(), Port::SSH)?,
                    user: user()?,
                    auth: ssh_auth(
                        node.auth.as_ref(),
                        node.key_path.as_ref(),
                        has("passphrase"),
                        server,
                        kind,
                        "",
                        &mut needed,
                    )?,
                    host_key: fingerprint(node.host_key.as_ref())?,
                    socket,
                },
                Some("sftp") => DockerTransport::SftpCredentials { socket },
                None | Some("local") => DockerTransport::Local { socket },
                Some(other) => {
                    return Err(invalid("transport", format!("unknown transport '{other}'")));
                }
            };
            Access::Docker {
                transport,
                monitoring: parse_monitoring(node.monitoring.as_ref())?,
            }
        }
    };
    if node.credentials.is_some() {
        // The password is the one of the access it borrows from (`share_logins`).
        needed.retain(|n| n.name != "password");
    }
    Ok((access, needed))
}

/// The accesses that use the user and password of another access of the server
/// (`credentials="sftp"`, SDD §6.2): a reference to the lender's keychain item.
fn share_logins(nodes: &[AccessNode], accesses: &mut [Access]) -> Result<(), DomainError> {
    for node in nodes {
        let Some(from) = node.credentials.as_deref() else {
            continue;
        };
        let (kind, from) = (parse_access_kind(&node.kind)?, parse_access_kind(from)?);
        let lender = accesses
            .iter()
            .find(|a| a.kind() == from)
            .cloned()
            .ok_or(DomainError::AccessNotFound(from.as_str()))?;
        if let Some(access) = accesses.iter_mut().find(|a| a.kind() == kind) {
            *access = access.sharing_login_of(&lender)?;
        }
    }
    Ok(())
}

fn server_draft(node: &ServerNode, now: Timestamp) -> Result<ServerDraft, DomainError> {
    let name = ServerName::new(&node.name)?;
    let host = Host::parse(&node.host)?;
    let tags = node
        .tags
        .iter()
        .map(Tag::new)
        .collect::<Result<Vec<_>, _>>()?;
    let probe = ServerId::new();
    let mut accesses = node
        .accesses
        .iter()
        .map(|a| build_access(a, probe).map(|(access, _)| access))
        .collect::<Result<Vec<_>, _>>()?;
    share_logins(&node.accesses, &mut accesses)?;
    let kinds = accesses.iter().map(Access::kind).collect();
    // The invariants of the aggregate (at least one access, one per protocol…).
    Server::register(
        probe,
        name.clone(),
        host.clone(),
        accesses,
        tags.clone(),
        now,
    )?;
    Ok(ServerDraft {
        name,
        host,
        group: node.group.clone().filter(|g| !g.trim().is_empty()),
        tags,
        appearance: appearance(node.appearance.as_ref())?,
        accesses: node.accesses.clone(),
        kinds,
        bandwidth: super::bandwidth::server(node.bandwidth.as_ref())?,
    })
}

fn names(field: &'static str, raw: &[String]) -> Result<Vec<TableName>, DomainError> {
    raw.iter()
        .map(|t| TableName::new(t).map_err(|e| invalid(field, reason(&e))))
        .collect()
}

fn volume(node: &SourceVolumeNode) -> Result<VolumeRef, DomainError> {
    VolumeRef::new(
        VolumeUuid::new(&node.uuid)?,
        RelativePath::new(node.root.as_deref().unwrap_or_default())?,
        node.label.as_deref().unwrap_or_default(),
    )
}

fn source(node: &super::document::SourceNode) -> Result<Source, DomainError> {
    let access = parse_access_kind(&node.access)?;
    let removable = node.volume.as_ref().map(volume).transpose()?;
    let source = match node.kind.trim() {
        "database" => Source::Database {
            access,
            database: DbName::new(required("database", node.database.as_ref())?)?,
            selection: TableSelection::new(
                match node.tables_mode.as_deref().map(str::trim) {
                    None | Some("all") => TableFilter::All,
                    Some("only") => TableFilter::Only(names("tables", &node.tables)?),
                    Some(other) => {
                        return Err(invalid("tables", format!("unknown mode '{other}'")));
                    }
                },
                names("exclude-data", &node.exclude_data)?,
            )?,
            container: None,
            file: node
                .file
                .as_deref()
                .map(|path| {
                    arka_domain::tasks::SqliteFile::new(RemotePath::new(path)?, removable.clone())
                })
                .transpose()?,
        },
        "files" => Source::Files {
            access,
            docker_volume: node
                .docker_volume
                .as_deref()
                .map(|name| -> Result<_, DomainError> {
                    Ok(arka_domain::tasks::DockerVolumeSource::new(
                        arka_domain::containers::DockerVolumeName::new(name)?,
                        boolean("pause-containers", node.pause_containers.as_ref())?
                            .unwrap_or(false),
                    ))
                })
                .transpose()?,
            root: RemotePath::new(required("root", node.root.as_ref())?)?,
            include: node
                .include
                .iter()
                .map(Glob::new)
                .collect::<Result<_, _>>()?,
            exclude: node
                .exclude
                .iter()
                .map(Glob::new)
                .collect::<Result<_, _>>()?,
            follow_symlinks: boolean("follow-symlinks", node.follow_symlinks.as_ref())?
                .unwrap_or(false),
            preserve_metadata: boolean("preserve-metadata", node.preserve_metadata.as_ref())?
                .unwrap_or(true),
            volume: removable,
            selection: arka_domain::tasks::FileSelectionOptions::new(
                boolean("respect-arkaignore", node.respect_arkaignore.as_ref())?.unwrap_or(true),
                boolean("respect-gitignore", node.respect_gitignore.as_ref())?.unwrap_or(false),
            ),
        },
        other => return Err(invalid("source", format!("unknown kind '{other}'"))),
    };
    source.check_access_compatibility()?;
    Ok(source)
}

fn non_zero(field: &'static str, raw: Option<&String>) -> Result<Option<NonZeroU32>, DomainError> {
    number::<u32>(field, raw)?
        .map(|n| NonZeroU32::new(n).ok_or_else(|| invalid(field, "must be > 0")))
        .transpose()
}

fn retention_policy(
    r: &RetentionNode,
    default_min_keep: NonZeroU32,
) -> Result<RetentionPolicy, DomainError> {
    let gfs = r
        .gfs
        .as_ref()
        .map(|g| -> Result<Gfs, DomainError> {
            let n = |f: &'static str, v: Option<&String>| -> Result<u32, DomainError> {
                Ok(number::<u32>(f, v)?.unwrap_or(0))
            };
            Gfs::new(
                n("daily", g.daily.as_ref())?,
                n("weekly", g.weekly.as_ref())?,
                n("monthly", g.monthly.as_ref())?,
                n("yearly", g.yearly.as_ref())?,
            )
        })
        .transpose()?;
    RetentionPolicy::new(
        non_zero("keep-last", r.keep_last.as_ref())?,
        non_zero("keep-within-days", r.keep_within_days.as_ref())?,
        gfs,
        number::<u64>("max-total-bytes", r.max_total_bytes.as_ref())?
            .map(arka_domain::shared::ByteSize::new),
        non_zero("min-keep", r.min_keep.as_ref())?.unwrap_or(default_min_keep),
    )
}

fn hook(stage: HookStage, node: &HookNode) -> Result<HookCommand, DomainError> {
    HookCommand::new(
        stage,
        node.program.clone(),
        node.args.clone(),
        number::<u64>("timeout-s", node.timeout_s.as_ref())?
            .map_or(HookCommand::DEFAULT_TIMEOUT, Duration::from_secs),
        parse_hook_failure(node.on_failure.as_ref())?,
    )
}

fn conditions(node: &ConditionsNode) -> Result<RunConditions, DomainError> {
    RunConditions::new(
        boolean("ac-power-only", node.ac_power_only.as_ref())?.unwrap_or(false),
        boolean("avoid-metered", node.avoid_metered.as_ref())?.unwrap_or(false),
        node.ssids.clone(),
    )
}

fn task_draft(node: &TaskNode, default_min_keep: NonZeroU32) -> Result<TaskDraft, DomainError> {
    let schedule = match node.schedule.kind.trim() {
        // «Al conectarlo» (SDD §6.3.1) is written as manual for the older readers.
        _ if node.schedule.when_connected_min_secs.is_some() => {
            let secs = number::<u64>(
                "min-interval-secs",
                node.schedule.when_connected_min_secs.as_ref(),
            )?
            .ok_or_else(|| invalid("min-interval-secs", "is required"))?;
            Schedule::WhenConnected {
                min_interval: ScheduleInterval::new(Duration::from_secs(secs))?,
            }
        }
        "manual" | "" => Schedule::Manual,
        "cron" => Schedule::Cron(CronExpr::new(required(
            "expression",
            node.schedule.expression.as_ref(),
        )?)?),
        "interval" => {
            let secs = number::<u64>("every-secs", node.schedule.every_secs.as_ref())?
                .ok_or_else(|| invalid("every-secs", "is required"))?;
            Schedule::Interval(ScheduleInterval::new(Duration::from_secs(secs))?)
        }
        other => return Err(invalid("schedule", format!("unknown kind '{other}'"))),
    };
    let retention = retention_policy(&node.retention, default_min_keep)?;
    let o = &node.options;
    let defaults = BackupOptions::default();
    let options = BackupOptions::new(
        parse_compression(o.compression.as_ref())?.unwrap_or(defaults.compression()),
        number::<u8>("level", o.level.as_ref())?
            .map(CompressionLevel::new)
            .transpose()?
            .unwrap_or(defaults.level()),
        number::<u64>("connect-timeout-s", o.connect_timeout_s.as_ref())?
            .map_or(defaults.connect_timeout(), Duration::from_secs),
        number::<u64>("run-timeout-s", o.run_timeout_s.as_ref())?
            .map(Duration::from_secs)
            .or(defaults.run_timeout()),
        number::<u8>("retries", o.retries.as_ref())?.unwrap_or(defaults.max_retries()),
    )?
    .with_hooks(PlanHooks {
        before: node
            .hook_before
            .as_ref()
            .map(|h| hook(HookStage::Before, h))
            .transpose()?,
        after: node
            .hook_after
            .as_ref()
            .map(|h| hook(HookStage::After, h))
            .transpose()?,
    })
    .with_conditions(node.conditions.as_ref().map(conditions).transpose()?);
    let targets = node
        .targets
        .iter()
        .map(|t| -> Result<TargetDraft, DomainError> {
            Ok(TargetDraft {
                destination: t.destination.clone(),
                role: TargetRole::parse(t.role.trim())?,
                retention: t
                    .retention
                    .as_ref()
                    .map(|r| retention_policy(r, default_min_keep))
                    .transpose()?,
            })
        })
        .collect::<Result<Vec<_>, _>>()?;
    Ok(TaskDraft {
        server: node.server.clone(),
        name: PlanName::new(&node.name)?,
        source: source(&node.source)?,
        schedule,
        misfire: parse_misfire(node.misfire.as_ref())?,
        retention,
        options,
        folder: node
            .folder
            .as_deref()
            .map(RepoSubdir::parse)
            .transpose()
            .ok()
            .flatten(),
        targets,
    })
}

fn concurrency(field: &'static str, raw: Option<&String>) -> Result<Option<u8>, DomainError> {
    number::<u8>(field, raw)?
        .map(|n| {
            if (1..=Settings::MAX_CONCURRENCY).contains(&n) {
                Ok(n)
            } else {
                Err(invalid(field, "must be between 1 and 16"))
            }
        })
        .transpose()
}

fn settings_draft(node: &SettingsNode) -> Result<SettingsDraft, DomainError> {
    let notifications = node
        .notifications
        .as_ref()
        .map(|n| -> Result<NotificationPrefs, DomainError> {
            let d = NotificationPrefs::default();
            Ok(NotificationPrefs {
                run_failed: boolean("run-failed", n.run_failed.as_ref())?.unwrap_or(d.run_failed),
                restore_failed: boolean("restore-failed", n.restore_failed.as_ref())?
                    .unwrap_or(d.restore_failed),
                low_space: boolean("low-space", n.low_space.as_ref())?.unwrap_or(d.low_space),
                host_key_changed: boolean("host-key-changed", n.host_key_changed.as_ref())?
                    .unwrap_or(d.host_key_changed),
                verification_failed: boolean(
                    "verification-failed",
                    n.verification_failed.as_ref(),
                )?
                .unwrap_or(d.verification_failed),
                run_succeeded: boolean("run-succeeded", n.run_succeeded.as_ref())?
                    .unwrap_or(d.run_succeeded),
            })
        })
        .transpose()?;
    let verification = node
        .verification
        .as_ref()
        .map(|v| -> Result<VerificationSchedule, DomainError> {
            let d = VerificationSchedule::default();
            let every = number::<u16>("every-days", v.every_days.as_ref())?.unwrap_or(d.every_days);
            if !(1..=VerificationSchedule::MAX_EVERY_DAYS).contains(&every) {
                return Err(invalid("every-days", "must be between 1 and 90"));
            }
            let hour = |f: &'static str, raw: Option<&String>, default: u8| {
                let h = number::<u8>(f, raw)?.unwrap_or(default);
                if h > 23 {
                    Err(invalid(f, "must be between 0 and 23"))
                } else {
                    Ok(h)
                }
            };
            Ok(VerificationSchedule {
                enabled: boolean("enabled", v.enabled.as_ref())?.unwrap_or(d.enabled),
                every_days: every,
                window_start_hour: hour(
                    "window-start-hour",
                    v.window_start_hour.as_ref(),
                    d.window_start_hour,
                )?,
                window_end_hour: hour(
                    "window-end-hour",
                    v.window_end_hour.as_ref(),
                    d.window_end_hour,
                )?,
            })
        })
        .transpose()?;
    let days = number::<u16>(
        "run-log-retention-days",
        node.run_log_retention_days.as_ref(),
    )?;
    if days.is_some_and(|d| !(1..=Settings::MAX_RUN_LOG_RETENTION_DAYS).contains(&d)) {
        return Err(invalid(
            "run-log-retention-days",
            "must be between 1 and 3650",
        ));
    }
    let server_limits = node
        .server_limits
        .iter()
        .map(|(server, limit)| {
            concurrency("limit", Some(limit)).map(|l| {
                (
                    server.clone(),
                    l.unwrap_or(Settings::DEFAULT_MAX_RUNS_PER_SERVER),
                )
            })
        })
        .collect::<Result<_, _>>()?;
    Ok(SettingsDraft {
        max_concurrent_runs: concurrency("max-concurrent-runs", node.max_concurrent_runs.as_ref())?,
        max_runs_per_server: concurrency("max-runs-per-server", node.max_runs_per_server.as_ref())?,
        default_min_keep: non_zero("default-min-keep", node.default_min_keep.as_ref())?,
        run_log_retention_days: days,
        server_limits,
        notifications,
        webhook: node.notifications.as_ref().and_then(|n| n.webhook.clone()),
        verification,
        conditions: node.conditions.as_ref().map(conditions).transpose()?,
        wake_for_copies: node
            .conditions
            .as_ref()
            .map(|c| boolean("wake-for-copies", c.wake_for_copies.as_ref()))
            .transpose()?
            .flatten(),
    })
}

fn state<T, Id>(parsed: Result<T, DomainError>, existing: Option<Existing<Id>>) -> State<T, Id> {
    match (parsed, existing) {
        (Err(e), _) => State::Invalid(reason(&e)),
        (Ok(draft), Some(existing)) => State::Conflict(draft, existing),
        (Ok(draft), None) => State::New(draft),
    }
}

fn secret_count(node: &ServerNode) -> u32 {
    let n = node
        .accesses
        .iter()
        .flat_map(|a| a.secrets.iter())
        .filter(|s| s.value.is_some())
        .count();
    u32::try_from(n).unwrap_or(u32::MAX)
}

/// Validates the document and compares it with this Arka.
pub(crate) async fn analyse(
    doc: ConfigDocument,
    lookup: &Lookup<'_>,
    now: Timestamp,
) -> Result<Analysis, AppError> {
    let defaults = lookup.settings.get().await?;
    let mut groups = Vec::with_capacity(doc.groups.len());
    let mut group_names: HashMap<String, String> = HashMap::new();
    for node in &doc.groups {
        let parsed = group_draft(node);
        let mut existing = None;
        if let Ok(id) = node.id.parse::<ServerGroupId>()
            && let Some(g) = lookup.groups.get(id).await?
        {
            existing = Some(Existing {
                id: g.id(),
                name: g.name().as_str().to_owned(),
            });
        }
        if existing.is_none()
            && let Ok(draft) = &parsed
            && let Some(g) = lookup.groups.find_by_name(&draft.name).await?
        {
            existing = Some(Existing {
                id: g.id(),
                name: g.name().as_str().to_owned(),
            });
        }
        group_names.insert(node.id.clone(), node.name.clone());
        groups.push(Item {
            key: format!("group:{}", node.id),
            xml_id: node.id.clone(),
            name: node.name.clone(),
            parent: None,
            secrets: 0,
            state: state(parsed, existing),
        });
    }
    let mut servers = Vec::with_capacity(doc.servers.len());
    for node in &doc.servers {
        let parsed = server_draft(node, now);
        let mut existing = None;
        if let Ok(id) = node.id.parse::<ServerId>()
            && let Some(s) = lookup.servers.get(id).await?
        {
            existing = Some(Existing {
                id: s.id(),
                name: s.name().as_str().to_owned(),
            });
        }
        if existing.is_none()
            && let Ok(draft) = &parsed
            && let Some(s) = lookup.servers.find_by_name(&draft.name).await?
        {
            existing = Some(Existing {
                id: s.id(),
                name: s.name().as_str().to_owned(),
            });
        }
        servers.push(Item {
            key: format!("server:{}", node.id),
            xml_id: node.id.clone(),
            name: node.name.clone(),
            parent: node
                .group
                .as_ref()
                .and_then(|g| group_names.get(g).cloned()),
            secrets: secret_count(node),
            state: state(parsed, existing),
        });
    }
    let (destinations, this_mac) = analyse_destinations(&doc, lookup, now).await?;
    let this_mac_ids: HashSet<String> = doc
        .destinations
        .iter()
        .filter(|d| d.kind.trim() == DestinationKind::ThisMac.as_str())
        .map(|d| d.id.clone())
        .collect();
    let destination_index: HashMap<&str, &Item<DestinationDraft, Match>> = destinations
        .iter()
        .map(|d| (d.xml_id.as_str(), d))
        .collect();
    let server_index: HashMap<&str, &Item<ServerDraft, ServerId>> =
        servers.iter().map(|s| (s.xml_id.as_str(), s)).collect();
    let mut tasks = Vec::with_capacity(doc.tasks.len());
    for node in &doc.tasks {
        let server = server_index.get(node.server.as_str());
        let mut parsed = task_draft(node, defaults.default_min_keep);
        if let Ok(draft) = &parsed {
            match server.map(|s| &s.state) {
                None => {
                    parsed = Err(invalid("server", "its server is not in the file"));
                }
                Some(State::Invalid(_)) => {
                    parsed = Err(invalid("server", "its server is not valid"));
                }
                Some(State::New(s) | State::Conflict(s, _))
                    if !s.kinds.contains(&draft.source.access()) =>
                {
                    parsed = Err(DomainError::AccessNotFound(draft.source.access().as_str()));
                }
                Some(State::New(s) | State::Conflict(s, _))
                    if !draft.options.hooks().is_empty()
                        && !s
                            .kinds
                            .iter()
                            .any(|k| matches!(k, AccessKind::Sftp | AccessKind::Local)) =>
                {
                    parsed = Err(invalid(
                        "hook_access",
                        "the scripts need an SSH (SFTP) or local access on the server",
                    ));
                }
                _ => {}
            }
        }
        if let Ok(draft) = &parsed
            && let Err(e) = check_task_targets(draft, &destination_index, &this_mac_ids)
        {
            parsed = Err(e);
        }
        let mut existing = None;
        if let Ok(id) = node.id.parse::<PlanId>()
            && let Some(p) = lookup.plans.get(id).await?
            && !p.is_deleted()
        {
            existing = Some(Existing {
                id: p.id(),
                name: p.name().as_str().to_owned(),
            });
        }
        if existing.is_none()
            && let Ok(draft) = &parsed
            && let Some(State::Conflict(_, server)) = server.map(|s| &s.state)
            && let Some(p) = lookup.plans.find_by_name(server.id, &draft.name).await?
        {
            existing = Some(Existing {
                id: p.id(),
                name: p.name().as_str().to_owned(),
            });
        }
        tasks.push(Item {
            key: format!("task:{}", node.id),
            xml_id: node.id.clone(),
            name: node.name.clone(),
            parent: server.map(|s| s.name.clone()),
            secrets: 0,
            state: state(parsed, existing),
        });
    }
    let settings = doc.settings.as_ref().map(|node| Item {
        key: SETTINGS_KEY.to_owned(),
        xml_id: SETTINGS_KEY.to_owned(),
        name: "Ajustes".to_owned(),
        parent: None,
        secrets: u32::from(
            node.notifications
                .as_ref()
                .and_then(|n| n.webhook.as_ref())
                .is_some_and(|w| w.value.is_some()),
        ),
        // The settings always exist: importing them replaces the current ones.
        state: state(
            settings_draft(node),
            Some(Existing {
                id: (),
                name: "Ajustes de este Arka".to_owned(),
            }),
        ),
    });
    Ok(Analysis {
        format_version: doc.version,
        exported_at: doc.exported_at,
        app_version: doc.app_version,
        sealed_key: doc.sealed_key,
        groups,
        servers,
        destinations,
        this_mac,
        this_mac_ids,
        tasks,
        settings,
        images: doc.images,
    })
}

/// The destinations of the file, compared with those of this Arka: they collide by id, then
/// by place (the same disk, server or bucket) and then by name. *Este Mac* is always the one
/// here: it is returned apart.
async fn analyse_destinations(
    doc: &ConfigDocument,
    lookup: &Lookup<'_>,
    now: Timestamp,
) -> Result<(Vec<Item<DestinationDraft, Match>>, Option<DestinationDraft>), AppError> {
    let here = lookup.destinations.list().await?;
    let mut out = Vec::with_capacity(doc.destinations.len());
    let mut this_mac = None;
    for node in &doc.destinations {
        if node.kind.trim() == DestinationKind::ThisMac.as_str() {
            match destination_draft(node, now) {
                Ok(draft) => this_mac = Some(draft),
                Err(e) => tracing::info!(reason = %reason(&e), "Este Mac of the file ignored"),
            }
            continue;
        }
        let parsed = destination_draft(node, now);
        let mut existing = None;
        if let Ok(draft) = &parsed {
            let found = {
                let by_id = node
                    .id
                    .parse::<DestinationId>()
                    .ok()
                    .and_then(|id| here.iter().find(|d| d.id() == id && !d.is_default()));
                let by_place = here
                    .iter()
                    .find(|d| !d.is_default() && Some(Place::of(d.location())) == draft.place);
                let by_name = here.iter().find(|d| d.name().key() == draft.name.key());
                by_id
                    .or(by_place)
                    .or(by_name)
                    .map(|d| (d, Some(Place::of(d.location())) == draft.place))
            };
            existing = found.map(|(d, same_place)| Existing {
                id: Match {
                    id: d.id(),
                    same_place,
                },
                name: d.name().as_str().to_owned(),
            });
        }
        out.push(Item {
            key: format!("destination:{}", node.id),
            xml_id: node.id.clone(),
            name: node.name.clone(),
            parent: None,
            secrets: destination_secrets(node),
            state: state(parsed, existing),
        });
    }
    Ok((out, this_mac))
}

/// The destinations of a task point at valid destinations of the file, make one primary
/// and some copies, and none of them is the removable volume of its source.
fn check_task_targets(
    draft: &TaskDraft,
    destinations: &HashMap<&str, &Item<DestinationDraft, Match>>,
    this_mac: &HashSet<String>,
) -> Result<(), DomainError> {
    if draft.targets.is_empty() {
        return Ok(());
    }
    let mut probes: HashMap<&str, DestinationId> = HashMap::new();
    let mut targets = Vec::with_capacity(draft.targets.len());
    for t in &draft.targets {
        if this_mac.contains(&t.destination) {
            targets.push(PlanTarget::new(THIS_MAC_DESTINATION, t.role, t.retention));
            continue;
        }
        let destination = match destinations.get(t.destination.as_str()).map(|d| &d.state) {
            None => return Err(invalid("targets", "a destination is not in the file")),
            Some(State::Invalid(_)) => {
                return Err(invalid("targets", "a destination is not valid"));
            }
            Some(State::New(d) | State::Conflict(d, _)) => d,
        };
        if let (Some(source), Some(volume)) = (draft.source.volume(), &destination.volume)
            && source.uuid() == volume
        {
            return Err(DomainError::SourceVolumeIsDestination);
        }
        let probe = *probes.entry(t.destination.as_str()).or_default();
        targets.push(PlanTarget::new(probe, t.role, t.retention));
    }
    PlanTargets::new(targets).map(drop)
}

fn item_dto<T, Id>(kind: ImportItemKindDto, item: &Item<T, Id>) -> ImportItemDto {
    let (status, existing, reason) = match &item.state {
        State::New(_) => (ImportStatusDto::New, None, None),
        State::Conflict(_, e) => (ImportStatusDto::Conflict, Some(e.name.clone()), None),
        State::Invalid(r) => (ImportStatusDto::Invalid, None, Some(r.clone())),
    };
    ImportItemDto {
        key: item.key.clone(),
        kind,
        name: item.name.clone(),
        parent: item.parent.clone(),
        status,
        existing,
        reason,
        secrets: item.secrets,
    }
}

impl Analysis {
    pub(crate) fn preview(&self, needs_password: bool) -> ImportPreviewDto {
        let mut items: Vec<ImportItemDto> = Vec::new();
        items.extend(
            self.groups
                .iter()
                .map(|g| item_dto(ImportItemKindDto::Group, g)),
        );
        items.extend(
            self.servers
                .iter()
                .map(|s| item_dto(ImportItemKindDto::Server, s)),
        );
        items.extend(
            self.destinations
                .iter()
                .map(|d| item_dto(ImportItemKindDto::Destination, d)),
        );
        items.extend(
            self.tasks
                .iter()
                .map(|t| item_dto(ImportItemKindDto::Task, t)),
        );
        if let Some(s) = &self.settings {
            items.push(item_dto(ImportItemKindDto::Settings, s));
        }
        let count = |status: ImportStatusDto| {
            u32::try_from(items.iter().filter(|i| i.status == status).count()).unwrap_or(u32::MAX)
        };
        let counts = ImportCountsDto {
            new: count(ImportStatusDto::New),
            conflicts: count(ImportStatusDto::Conflict),
            invalid: count(ImportStatusDto::Invalid),
        };
        ImportPreviewDto {
            format_version: self.format_version,
            exported_at: self.exported_at.clone(),
            app_version: self.app_version.clone(),
            encrypted: self.sealed_key.is_some(),
            needs_password,
            items,
            counts,
        }
    }

    /// Whether any element carries a sealed secret.
    pub(crate) fn has_secrets(&self) -> bool {
        self.sealed_key.is_some()
    }

    /// The embedded images.
    pub(crate) fn images(&self) -> &[ImageNode] {
        &self.images
    }
}

// --- Applying -------------------------------------------------------------------------------

/// The ports an import writes through (inside one transaction).
pub(crate) struct Writers<'a> {
    pub servers: &'a dyn ServerRepository,
    pub groups: &'a dyn ServerGroupRepository,
    pub plans: &'a dyn PlanRepository,
    pub settings: &'a dyn SettingsRepository,
    pub destinations: &'a dyn DestinationRepository,
    pub daily: &'a dyn DailyStore,
    pub images: &'a dyn ImageRepository,
    pub secrets: &'a dyn SecretStore,
    pub activity: &'a dyn ActivityRecorder,
}

/// The decisions of the user, by key, and the one for the rest.
pub(crate) struct Decisions {
    pub by_key: HashMap<String, ImportActionDto>,
    pub default: ImportActionDto,
}

impl Decisions {
    fn get(&self, key: &str) -> ImportActionDto {
        self.by_key.get(key).copied().unwrap_or(self.default)
    }
}

/// The images of the file, decoded and normalised (before the transaction).
pub(crate) async fn normalise_images(
    images: &[ImageNode],
    normalizer: &dyn ImageNormalizer,
) -> HashMap<String, NormalizedImage> {
    let mut out = HashMap::new();
    for node in images {
        let Ok(format) = ImageFormat::sniff(&node.bytes) else {
            tracing::warn!(sha256 = node.sha256, "embedded image ignored: not an image");
            continue;
        };
        match normalizer.normalize(node.bytes.clone(), format).await {
            Ok(image) => {
                out.insert(node.sha256.to_ascii_lowercase(), image);
            }
            Err(e) => tracing::warn!(sha256 = node.sha256, error = %e, "embedded image ignored"),
        }
    }
    out
}

/// A unique copy name: `name (2)`, `name (3)`… cut to `max` characters.
fn copy_name(base: &str, n: u32, max: usize) -> String {
    let suffix = format!(" ({n})");
    let keep = max.saturating_sub(suffix.chars().count());
    let stem: String = base.chars().take(keep).collect();
    format!("{}{suffix}", stem.trim_end())
}

/// What happened to a server of the file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Fate {
    /// The existing one was kept as it is.
    Skipped,
    Replaced,
    /// Created, or created as a copy: its tasks are new whatever exists elsewhere.
    New,
}

struct Apply<'a> {
    w: &'a Writers<'a>,
    seal: Option<&'a dyn SecretSeal>,
    now: Timestamp,
    images: HashMap<String, NormalizedImage>,
    image_ids: HashMap<String, ImageId>,
    groups: HashMap<String, ServerGroupId>,
    /// File id → (id here, how it was imported).
    servers: HashMap<String, (ServerId, Fate)>,
    /// File id → the id here.
    destinations: HashMap<String, DestinationId>,
    secrets: Vec<(SecretRef, SecretString)>,
    missing: Vec<MissingSecretDto>,
    missing_destinations: Vec<String>,
    result: ImportResultDto,
}

impl Apply<'_> {
    fn open(&self, sealed: &str) -> Result<SecretString, AppError> {
        let seal = self
            .seal
            .ok_or(AppError::Config(ConfigProblem::PasswordRequired))?;
        seal.open(sealed).map_err(|e| match e {
            crate::ops::ports::CipherError::WrongPassword => {
                AppError::Config(ConfigProblem::WrongPassword)
            }
            other => AppError::Config(ConfigProblem::Malformed(other.to_string())),
        })
    }

    async fn appearance(&mut self, draft: &AppearanceDraft) -> Result<Appearance, AppError> {
        let icon = match &draft.icon {
            None => None,
            Some(IconDraft::Library(icon)) => Some(*icon),
            Some(IconDraft::Image(sha)) => match self.image_ids.get(sha) {
                Some(id) => Some(IconRef::Image(*id)),
                None => match self.images.get(sha) {
                    Some(image) => {
                        let id = self.w.images.store(ImageId::new(), image, self.now).await?;
                        self.image_ids.insert(sha.clone(), id);
                        self.result.images += 1;
                        Some(IconRef::Image(id))
                    }
                    // The image did not travel (or was not valid): the default icon.
                    None => None,
                },
            },
        };
        Ok(Appearance::new(draft.color, icon))
    }

    async fn unique_group_name(&self, base: &ServerGroupName) -> Result<ServerGroupName, AppError> {
        for n in 2..1000 {
            let name = ServerGroupName::new(copy_name(base.as_str(), n, 40))?;
            if self.w.groups.find_by_name(&name).await?.is_none() {
                return Ok(name);
            }
        }
        Err(AppError::Internal("no free group name".into()))
    }

    async fn unique_server_name(&self, base: &ServerName) -> Result<ServerName, AppError> {
        for n in 2..1000 {
            let name = ServerName::new(copy_name(base.as_str(), n, 64))?;
            if self.w.servers.find_by_name(&name).await?.is_none() {
                return Ok(name);
            }
        }
        Err(AppError::Internal("no free server name".into()))
    }

    async fn unique_plan_name(
        &self,
        server: ServerId,
        base: &PlanName,
    ) -> Result<PlanName, AppError> {
        if self.w.plans.find_by_name(server, base).await?.is_none() {
            return Ok(base.clone());
        }
        for n in 2..1000 {
            let name = PlanName::new(copy_name(base.as_str(), n, 80))?;
            if self.w.plans.find_by_name(server, &name).await?.is_none() {
                return Ok(name);
            }
        }
        Err(AppError::Internal("no free task name".into()))
    }

    async fn group(
        &mut self,
        item: &Item<GroupDraft, ServerGroupId>,
        decisions: &Decisions,
    ) -> Result<(), AppError> {
        let (draft, existing) = match &item.state {
            State::Invalid(_) => {
                self.result.groups.skipped += 1;
                return Ok(());
            }
            State::New(d) => (d, None),
            State::Conflict(d, e) => (d, Some(e)),
        };
        let action = existing.map(|_| decisions.get(&item.key));
        match (existing, action) {
            (Some(e), Some(ImportActionDto::Skip)) => {
                self.groups.insert(item.xml_id.clone(), e.id);
                self.result.groups.skipped += 1;
            }
            (Some(e), Some(ImportActionDto::Replace)) => {
                let mut group = self
                    .w
                    .groups
                    .get(e.id)
                    .await?
                    .ok_or_else(|| AppError::not_found("server_group", e.id))?;
                if group.name() != &draft.name
                    && self.w.groups.find_by_name(&draft.name).await?.is_none()
                {
                    group.rename(draft.name.clone(), self.now);
                }
                let appearance = self.appearance(&draft.appearance).await?;
                group.set_appearance(appearance, self.now);
                self.w.groups.save(&mut group).await?;
                self.groups.insert(item.xml_id.clone(), e.id);
                self.result.groups.replaced += 1;
            }
            (existing, _) => {
                let name = if existing.is_some() {
                    self.result.groups.copied += 1;
                    self.unique_group_name(&draft.name).await?
                } else {
                    self.result.groups.created += 1;
                    draft.name.clone()
                };
                let position = u32::try_from(self.w.groups.list().await?.len()).unwrap_or(u32::MAX);
                let id = ServerGroupId::new();
                let mut group =
                    ServerGroup::create(id, name, draft.appearance.color, position, self.now);
                let appearance = self.appearance(&draft.appearance).await?;
                if appearance != group.appearance() {
                    group.set_appearance(appearance, self.now);
                }
                self.w.groups.save(&mut group).await?;
                self.groups.insert(item.xml_id.clone(), id);
            }
        }
        Ok(())
    }

    /// The accesses of `draft` for `server`, queueing their secrets.
    fn accesses(
        &mut self,
        draft: &ServerDraft,
        server: ServerId,
        name: &str,
        keep_existing: bool,
    ) -> Result<Vec<Access>, AppError> {
        let mut accesses = Vec::with_capacity(draft.accesses.len());
        for node in &draft.accesses {
            let (access, needed) = build_access(node, server)?;
            for secret in needed {
                let value = node
                    .secrets
                    .iter()
                    .find(|s| s.name == secret.name)
                    .and_then(|s| s.value.as_deref());
                match value {
                    Some(sealed) => {
                        let plain = self.open(sealed)?;
                        self.secrets.push((secret.reference, plain));
                    }
                    // A replaced server keeps the secret it already has.
                    None if keep_existing => {}
                    None => {
                        let missing = MissingSecretDto {
                            server: name.to_owned(),
                            access: AccessKindDto::from(access.kind()),
                        };
                        if !self.missing.contains(&missing) {
                            self.missing.push(missing);
                        }
                    }
                }
            }
            accesses.push(access);
        }
        share_logins(&draft.accesses, &mut accesses)?;
        Ok(accesses)
    }

    async fn server(
        &mut self,
        item: &Item<ServerDraft, ServerId>,
        decisions: &Decisions,
    ) -> Result<(), AppError> {
        let (draft, existing) = match &item.state {
            State::Invalid(_) => {
                self.result.servers.skipped += 1;
                return Ok(());
            }
            State::New(d) => (d, None),
            State::Conflict(d, e) => (d, Some(e)),
        };
        let group = draft
            .group
            .as_ref()
            .and_then(|g| self.groups.get(g).copied());
        let action = existing.map(|_| decisions.get(&item.key));
        match (existing, action) {
            (Some(e), Some(ImportActionDto::Skip)) => {
                self.servers
                    .insert(item.xml_id.clone(), (e.id, Fate::Skipped));
                self.result.servers.skipped += 1;
            }
            (Some(e), Some(ImportActionDto::Replace)) => {
                let mut server = self
                    .w
                    .servers
                    .get(e.id)
                    .await?
                    .ok_or_else(|| AppError::not_found("server", e.id))?;
                let name = if server.name() == &draft.name
                    || self.w.servers.find_by_name(&draft.name).await?.is_none()
                {
                    draft.name.clone()
                } else {
                    server.name().clone()
                };
                server.update_details(
                    name.clone(),
                    draft.host.clone(),
                    draft.tags.clone(),
                    self.now,
                );
                for access in self.accesses(draft, e.id, name.as_str(), true)? {
                    if server.has_access(access.kind()) {
                        server.update_access(access, self.now)?;
                    } else {
                        server.add_access(access, self.now)?;
                    }
                }
                server.move_to_group(group, self.now);
                let appearance = self.appearance(&draft.appearance).await?;
                server.set_appearance(appearance, self.now);
                if crate::bandwidth::server_is_limitable(&server) {
                    server.set_bandwidth(draft.bandwidth.clone(), self.now);
                }
                self.w.servers.save(&mut server).await?;
                self.servers
                    .insert(item.xml_id.clone(), (e.id, Fate::Replaced));
                self.result.servers.replaced += 1;
            }
            (existing, _) => {
                let name = if existing.is_some() {
                    self.result.servers.copied += 1;
                    self.unique_server_name(&draft.name).await?
                } else {
                    self.result.servers.created += 1;
                    draft.name.clone()
                };
                let id = ServerId::new();
                let accesses = self.accesses(draft, id, name.as_str(), false)?;
                let mut server = Server::register(
                    id,
                    name,
                    draft.host.clone(),
                    accesses,
                    draft.tags.clone(),
                    self.now,
                )?;
                if group.is_some() {
                    server.move_to_group(group, self.now);
                }
                let appearance = self.appearance(&draft.appearance).await?;
                if appearance != Appearance::default() {
                    server.set_appearance(appearance, self.now);
                }
                if crate::bandwidth::server_is_limitable(&server) {
                    server.set_bandwidth(draft.bandwidth.clone(), self.now);
                }
                self.w.servers.save(&mut server).await?;
                self.servers.insert(item.xml_id.clone(), (id, Fate::New));
            }
        }
        Ok(())
    }

    async fn unique_destination_name(
        &self,
        base: &DestinationName,
    ) -> Result<DestinationName, AppError> {
        for n in 2..1000 {
            let name = DestinationName::new(copy_name(base.as_str(), n, 48))?;
            if self.w.destinations.find_by_name(&name).await?.is_none() {
                return Ok(name);
            }
        }
        Err(AppError::Internal("no free destination name".into()))
    }

    /// The location of `draft` for the destination `id`, queueing its secrets.
    fn location(
        &mut self,
        draft: &DestinationDraft,
        id: DestinationId,
        name: &str,
        keep_existing: bool,
    ) -> Result<arka_domain::storage::DestinationLocation, AppError> {
        let (location, needed) = build_location(&draft.node, draft.kind, id)?;
        for secret in needed {
            match secret_value(&draft.node, &secret.name) {
                Some(sealed) => {
                    let plain = self.open(sealed)?;
                    self.secrets.push((secret.reference, plain));
                }
                // A replaced destination keeps the secret it already has.
                None if keep_existing => {}
                None => {
                    if !self.missing_destinations.iter().any(|m| m == name) {
                        self.missing_destinations.push(name.to_owned());
                    }
                }
            }
        }
        Ok(location)
    }

    /// The quota, the state and (if it did not encrypt yet) the encryption of the file.
    /// An encryption that is already there is never changed by an import: its keys live in
    /// the destination itself.
    fn configure(
        &self,
        destination: &mut Destination,
        draft: &DestinationDraft,
    ) -> Result<(), AppError> {
        destination.set_quota(draft.quota, self.now)?;
        destination.set_enabled(draft.enabled, self.now)?;
        if crate::bandwidth::destination_is_limitable(destination) {
            destination.set_bandwidth(draft.bandwidth.clone(), self.now)?;
        }
        if destination.encryption().is_none()
            && let Some(e) = &draft.encryption
        {
            destination.enable_encryption(
                e.recipient.clone(),
                e.key.clone(),
                e.previous.clone(),
                self.now,
            )?;
        }
        Ok(())
    }

    async fn destination(
        &mut self,
        item: &Item<DestinationDraft, Match>,
        decisions: &Decisions,
    ) -> Result<(), AppError> {
        let (draft, existing) = match &item.state {
            State::Invalid(_) => {
                self.result.destinations.skipped += 1;
                return Ok(());
            }
            State::New(d) => (d, None),
            State::Conflict(d, e) => (d, Some(e)),
        };
        let mut action = existing.map(|_| decisions.get(&item.key));
        // The same place is the same destination: a copy would be a second destination
        // writing in the same folder.
        if action == Some(ImportActionDto::Copy) && existing.is_some_and(|e| e.id.same_place) {
            action = Some(ImportActionDto::Skip);
        }
        match (existing, action) {
            (Some(e), Some(ImportActionDto::Skip)) => {
                self.destinations.insert(item.xml_id.clone(), e.id.id);
                self.result.destinations.skipped += 1;
            }
            (Some(e), Some(ImportActionDto::Replace)) => {
                let mut destination = self
                    .w
                    .destinations
                    .get(e.id.id)
                    .await?
                    .ok_or_else(|| AppError::not_found("destination", e.id.id))?;
                let name = if destination.name().key() == draft.name.key()
                    || self
                        .w
                        .destinations
                        .find_by_name(&draft.name)
                        .await?
                        .is_none()
                {
                    draft.name.clone()
                } else {
                    destination.name().clone()
                };
                let location = self.location(draft, destination.id(), name.as_str(), true)?;
                destination.update(name, draft.kind, location, self.now)?;
                self.configure(&mut destination, draft)?;
                self.w.destinations.save(&mut destination).await?;
                self.destinations.insert(item.xml_id.clone(), e.id.id);
                self.result.destinations.replaced += 1;
            }
            (existing, _) => {
                let name = if existing.is_some() {
                    self.result.destinations.copied += 1;
                    self.unique_destination_name(&draft.name).await?
                } else {
                    self.result.destinations.created += 1;
                    draft.name.clone()
                };
                let id = DestinationId::new();
                let location = self.location(draft, id, name.as_str(), false)?;
                let mut destination = Destination::add(id, name, draft.kind, location, self.now)?;
                self.configure(&mut destination, draft)?;
                self.w.destinations.save(&mut destination).await?;
                self.destinations.insert(item.xml_id.clone(), id);
            }
        }
        Ok(())
    }

    /// The destinations of a task with the ids they took here. `None`: one of them was not
    /// imported, or the result does not fit what exists (the task is skipped).
    async fn targets(&self, draft: &TaskDraft) -> Result<Option<PlanTargets>, AppError> {
        if draft.targets.is_empty() {
            return Ok(Some(PlanTargets::this_mac()));
        }
        let mut targets = Vec::with_capacity(draft.targets.len());
        for t in &draft.targets {
            let Some(id) = self.destinations.get(&t.destination) else {
                return Ok(None);
            };
            targets.push(PlanTarget::new(*id, t.role, t.retention));
        }
        let Ok(targets) = PlanTargets::new(targets) else {
            return Ok(None);
        };
        let here = self.w.destinations.list().await?;
        Ok(check_targets(&targets, &draft.source, &here)
            .is_ok()
            .then_some(targets))
    }

    async fn task(
        &mut self,
        item: &Item<TaskDraft, PlanId>,
        decisions: &Decisions,
    ) -> Result<(), AppError> {
        let (draft, existing) = match &item.state {
            State::Invalid(_) => {
                self.result.tasks.skipped += 1;
                return Ok(());
            }
            State::New(d) => (d, None),
            State::Conflict(d, e) => (d, Some(e)),
        };
        let Some((server_id, fate)) = self.servers.get(&draft.server).copied() else {
            // Its server was not imported.
            self.result.tasks.skipped += 1;
            return Ok(());
        };
        let server = self
            .w
            .servers
            .get(server_id)
            .await?
            .ok_or_else(|| AppError::not_found("server", server_id))?;
        if fate == Fate::Skipped
            && (check_source_on_server(&draft.source, &server).is_err()
                || (!draft.options.hooks().is_empty() && hook_access(&server).is_none()))
        {
            // The existing server, kept as it is, cannot run it.
            self.result.tasks.skipped += 1;
            return Ok(());
        }
        let Some(targets) = self.targets(draft).await? else {
            // One of its destinations was not imported.
            self.result.tasks.skipped += 1;
            return Ok(());
        };
        // A task of a new server (or of a copy) is new: nothing of it exists there.
        let existing = existing.filter(|_| fate != Fate::New);
        let action = existing.map(|_| decisions.get(&item.key));
        match (existing, action) {
            (Some(_), Some(ImportActionDto::Skip)) => self.result.tasks.skipped += 1,
            (Some(e), Some(ImportActionDto::Replace)) => {
                let mut plan = self
                    .w
                    .plans
                    .get(e.id)
                    .await?
                    .ok_or_else(|| AppError::not_found("plan", e.id))?;
                if plan.server_id() != server_id {
                    return Err(DomainError::ServerMismatch.into());
                }
                plan.rename(draft.name.clone(), self.now)?;
                plan.update_source(draft.source.clone(), &server, self.now)?;
                plan.reschedule(draft.schedule.clone(), draft.misfire, self.now)?;
                plan.change_options(draft.options.clone(), self.now)?;
                plan.change_retention(draft.retention, self.now)?;
                plan.change_targets(targets, self.now)?;
                self.w.plans.save(&mut plan).await?;
                self.result.tasks.replaced += 1;
            }
            (existing, _) => {
                let name = self.unique_plan_name(server_id, &draft.name).await?;
                if existing.is_some() {
                    self.result.tasks.copied += 1;
                } else {
                    self.result.tasks.created += 1;
                }
                let taken = self.w.plans.taken_subdirs().await?;
                let mut plan = BackupPlan::import(
                    NewPlan {
                        id: PlanId::new(),
                        name,
                        source: draft.source.clone(),
                        schedule: draft.schedule.clone(),
                        misfire: draft.misfire,
                        retention: draft.retention,
                        options: draft.options.clone(),
                    },
                    &server,
                    draft.folder.clone(),
                    &taken,
                    self.now,
                )?;
                plan.change_targets(targets, self.now)?;
                self.w.plans.save(&mut plan).await?;
                self.result.paused_tasks += 1;
            }
        }
        Ok(())
    }

    /// The name and the quota of *Este Mac* in the file (its folder is of each computer).
    async fn this_mac(&self, draft: &DestinationDraft) -> Result<(), AppError> {
        let Some(mut mac) = self.w.destinations.get(THIS_MAC_DESTINATION).await? else {
            return Ok(());
        };
        // A file of another system brings its default name ("Este Mac" on a Windows computer).
        let name = if is_default_computer_name(draft.name.as_str())
            && is_default_computer_name(mac.name().as_str())
        {
            mac.name().clone()
        } else if mac.name().key() == draft.name.key()
            || self
                .w
                .destinations
                .find_by_name(&draft.name)
                .await?
                .is_none()
        {
            draft.name.clone()
        } else {
            mac.name().clone()
        };
        let location = mac.location().clone();
        mac.update(name, DestinationKind::ThisMac, location, self.now)?;
        mac.set_quota(draft.quota, self.now)?;
        self.w.destinations.save(&mut mac).await?;
        Ok(())
    }

    async fn settings(
        &mut self,
        item: &Item<SettingsDraft, ()>,
        this_mac: Option<&DestinationDraft>,
        decisions: &Decisions,
    ) -> Result<(), AppError> {
        let State::Conflict(draft, _) = &item.state else {
            return Ok(());
        };
        if decisions.get(&item.key) == ImportActionDto::Skip {
            return Ok(());
        }
        let mut s = self.w.settings.get().await?;
        if let Some(n) = draft.max_concurrent_runs {
            s.max_concurrent_runs = n;
        }
        if let Some(n) = draft.max_runs_per_server {
            s.max_runs_per_server = n.min(s.max_concurrent_runs);
        }
        if let Some(n) = draft.default_min_keep {
            s.default_min_keep = n;
        }
        if let Some(d) = draft.run_log_retention_days {
            s.run_log_retention_days = d;
        }
        for (xml_server, limit) in &draft.server_limits {
            if let Some((id, _)) = self.servers.get(xml_server) {
                let limit = (*limit).min(s.max_concurrent_runs);
                if limit == s.max_runs_per_server {
                    s.server_concurrency.remove(id);
                } else {
                    s.server_concurrency.insert(*id, limit);
                }
            }
        }
        if let Some(prefs) = draft.notifications {
            s.notifications = prefs;
        }
        if let Some(schedule) = draft.verification {
            s.verification = schedule;
        }
        if let Some(sealed) = draft.webhook.as_ref().and_then(|w| w.value.as_deref()) {
            // One this version does not accept is left out: it must not undo the import of
            // the servers and tasks (the recovery of a whole Arka, SDD §16.2).
            match WebhookUrl::parse(&self.open(sealed)?) {
                Ok(url) => {
                    let reference = SecretRef::new(WEBHOOK_SECRET)?;
                    self.secrets.push((reference.clone(), url.secret().clone()));
                    s.webhook = Some(reference);
                    s.webhook_display = Some(url.display().to_owned());
                }
                Err(e) => tracing::warn!(error = %e, "imported webhook left out"),
            }
        }
        self.w.settings.save(&s).await?;
        if let Some(mac) = this_mac {
            self.this_mac(mac).await?;
        }
        if draft.conditions.is_some() || draft.wake_for_copies.is_some() {
            let mut daily = self.w.daily.settings().await?;
            if let Some(conditions) = &draft.conditions {
                daily.conditions = conditions.clone();
            }
            if let Some(wake) = draft.wake_for_copies {
                daily.wake_for_copies = wake;
            }
            self.w.daily.save_settings(&daily).await?;
        }
        self.result.settings = true;
        Ok(())
    }
}

/// Applies the analysis with the decisions. Call it inside one transaction: on error the
/// caller rolls everything back (the secrets already written are deleted here).
pub(crate) async fn apply(
    analysis: &Analysis,
    decisions: &Decisions,
    seal: Option<&dyn SecretSeal>,
    images: HashMap<String, NormalizedImage>,
    w: &Writers<'_>,
    now: Timestamp,
) -> Result<ImportResultDto, AppError> {
    let mut run = Apply {
        w,
        seal,
        now,
        images,
        image_ids: HashMap::new(),
        groups: HashMap::new(),
        servers: HashMap::new(),
        destinations: analysis
            .this_mac_ids
            .iter()
            .map(|id| (id.clone(), THIS_MAC_DESTINATION))
            .collect(),
        secrets: Vec::new(),
        missing: Vec::new(),
        missing_destinations: Vec::new(),
        result: ImportResultDto {
            groups: ImportTallyDto::zero(),
            servers: ImportTallyDto::zero(),
            destinations: ImportTallyDto::zero(),
            tasks: ImportTallyDto::zero(),
            settings: false,
            images: 0,
            paused_tasks: 0,
            missing_secrets: Vec::new(),
            missing_destination_secrets: Vec::new(),
        },
    };
    for group in &analysis.groups {
        run.group(group, decisions).await?;
    }
    for server in &analysis.servers {
        run.server(server, decisions).await?;
    }
    for destination in &analysis.destinations {
        run.destination(destination, decisions).await?;
    }
    for task in &analysis.tasks {
        run.task(task, decisions).await?;
    }
    if let Some(settings) = &analysis.settings {
        run.settings(settings, analysis.this_mac.as_ref(), decisions)
            .await?;
    }
    // Secrets last: if one cannot be written, the transaction is rolled back and the ones
    // already written are removed.
    let mut written: Vec<SecretRef> = Vec::new();
    for (reference, secret) in &run.secrets {
        if let Err(e) = w.secrets.put(reference, secret).await {
            for done in &written {
                if let Err(cleanup) = w.secrets.delete(done).await {
                    tracing::warn!(reference = done.as_str(), error = %cleanup, "secret not removed");
                }
            }
            return Err(e.into());
        }
        written.push(reference.clone());
    }
    let r = &run.result;
    let imported = |t: &ImportTallyDto| t.created + t.copied + t.replaced;
    w.activity
        .record(
            now,
            ActivityCategory::Config,
            ActivityLevel::Info,
            "config.imported",
            format!(
                "Configuración importada: {} grupos, {} servidores, {} destinos y {} tareas ({} en pausa){}",
                imported(&r.groups),
                imported(&r.servers),
                imported(&r.destinations),
                imported(&r.tasks),
                r.paused_tasks,
                if r.settings { " y los ajustes" } else { "" }
            ),
        )
        .await?;
    run.result.missing_secrets = run.missing;
    run.result.missing_destination_secrets = run.missing_destinations;
    Ok(run.result)
}

/// `true` if `key` is one of the items of the analysis (decisions for unknown keys are
/// refused).
pub(crate) fn knows(analysis: &Analysis, key: &str) -> bool {
    analysis.groups.iter().any(|i| i.key == key)
        || analysis.servers.iter().any(|i| i.key == key)
        || analysis.destinations.iter().any(|i| i.key == key)
        || analysis.tasks.iter().any(|i| i.key == key)
        || analysis.settings.as_ref().is_some_and(|i| i.key == key)
}
