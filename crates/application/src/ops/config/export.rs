//! Builds the [`ConfigDocument`] of a selection (SDD §9.5): groups, servers with their
//! accesses, appearance and embedded images, tasks and, optionally, the settings. Secrets are
//! left out, or sealed with a password.

use std::collections::{BTreeMap, BTreeSet};

use arka_domain::inventory::{
    Access, DockerTransport, SecretRef, Server, ServerGroup, SshAuth, TunnelHost, TunnelLogin,
};
use arka_domain::shared::{
    Appearance, DestinationId, IconRef, ImageId, PlanId, ServerGroupId, ServerId,
};
use arka_domain::storage::{Destination, DestinationLocation};
use arka_domain::tasks::{
    BackupPlan, HookCommand, RetentionPolicy, RunConditions, Schedule, Source, TableFilter,
    VolumeRef,
};
use secrecy::SecretString;

use super::document::{
    AccessNode, AppearanceNode, CONFIG_FORMAT_VERSION, ConditionsNode, ConfigDocument,
    DestinationNode, EncryptionNode, GfsNode, GroupNode, HookNode, ImageNode, NotificationsNode,
    OptionsNode, QuotaNode, RemoteNode, RetentionNode, S3Node, ScheduleNode, SecretNode,
    ServerNode, SettingsNode, SourceNode, SourceVolumeNode, TargetNode, TaskNode, TunnelNode,
    VerificationNode, VolumeNode, WebDavNode,
};
use super::values::{
    access_kind, compression, ftp_security, hook_failure, misfire, source_kind, tls, yes_no,
};
use crate::daily::ports::{DailySettings, DailyStore};
use crate::dto::timestamp;
use crate::error::AppError;
use crate::ops::dto::{ConfigCountsDto, ConfigSelectionInput};
use crate::ops::ports::{ConfigCipher, SecretSeal};
use crate::ports::{
    Clock, ImageRepository, PlanRepository, SecretError, SecretStore, ServerGroupRepository,
    ServerRepository, Settings, SettingsRepository,
};
use crate::storage::ports::DestinationRepository;
use crate::support::parse_id;

/// How the secrets travel.
#[derive(Debug, Clone)]
pub enum SecretsMode {
    /// Not in the file (the default): imported accesses lack their password.
    Exclude,
    /// Sealed with this password (age, scrypt).
    Encrypt(SecretString),
}

/// The ports an export reads.
pub(crate) struct ExportSources<'a> {
    pub servers: &'a dyn ServerRepository,
    pub groups: &'a dyn ServerGroupRepository,
    pub plans: &'a dyn PlanRepository,
    pub images: &'a dyn ImageRepository,
    pub settings: &'a dyn SettingsRepository,
    pub destinations: &'a dyn DestinationRepository,
    /// The general run conditions (SDD §10.13).
    pub daily: &'a dyn DailyStore,
    pub secrets: &'a dyn SecretStore,
    pub cipher: &'a dyn ConfigCipher,
    pub clock: &'a dyn Clock,
}

/// What is exported once the selection is closed (a task brings its server and its
/// destinations, a server its group).
struct Chosen {
    groups: Vec<ServerGroup>,
    servers: Vec<Server>,
    plans: Vec<BackupPlan>,
    destinations: Vec<Destination>,
}

async fn choose(
    src: &ExportSources<'_>,
    selection: &ConfigSelectionInput,
) -> Result<Chosen, AppError> {
    let groups = src.groups.list().await?;
    let servers = src.servers.list().await?;
    let plans = src.plans.list().await?;
    let destinations = src.destinations.list().await?;
    if selection.all {
        return Ok(Chosen {
            groups,
            servers,
            plans,
            destinations,
        });
    }
    let plan_ids: BTreeSet<PlanId> = selection
        .plan_ids
        .iter()
        .map(|id| parse_id(id))
        .collect::<Result<_, _>>()?;
    let mut server_ids: BTreeSet<ServerId> = selection
        .server_ids
        .iter()
        .map(|id| parse_id(id))
        .collect::<Result<_, _>>()?;
    let mut group_ids: BTreeSet<ServerGroupId> = selection
        .group_ids
        .iter()
        .map(|id| parse_id(id))
        .collect::<Result<_, _>>()?;
    let plans: Vec<BackupPlan> = plans
        .into_iter()
        .filter(|p| plan_ids.contains(&p.id()))
        .collect();
    server_ids.extend(plans.iter().map(BackupPlan::server_id));
    let servers: Vec<Server> = servers
        .into_iter()
        .filter(|s| server_ids.contains(&s.id()))
        .collect();
    group_ids.extend(servers.iter().filter_map(Server::group));
    let groups = groups
        .into_iter()
        .filter(|g| group_ids.contains(&g.id()))
        .collect();
    let mut destination_ids: BTreeSet<DestinationId> = selection
        .destination_ids
        .iter()
        .map(|id| parse_id(id))
        .collect::<Result<_, _>>()?;
    destination_ids.extend(
        plans
            .iter()
            .flat_map(|p| p.targets().iter().map(|t| t.destination())),
    );
    let destinations = destinations
        .into_iter()
        .filter(|d| destination_ids.contains(&d.id()))
        .collect();
    Ok(Chosen {
        groups,
        servers,
        plans,
        destinations,
    })
}

/// Collects the secrets of the file (sealed or as empty markers) and the images.
struct Writer<'a> {
    secrets: &'a dyn SecretStore,
    seal: Option<Box<dyn SecretSeal>>,
    sealed: u32,
    images: &'a dyn ImageRepository,
    /// Image id → its SHA-256 (`img:<sha256>` in the file).
    image_keys: BTreeMap<ImageId, String>,
    image_nodes: Vec<ImageNode>,
}

impl Writer<'_> {
    async fn secret(&mut self, name: &str, reference: &SecretRef) -> Result<SecretNode, AppError> {
        let value = match &self.seal {
            None => None,
            Some(seal) => match self.secrets.get(reference).await {
                Ok(secret) => {
                    self.sealed += 1;
                    Some(
                        seal.seal(&secret)
                            .map_err(|e| AppError::Internal(e.to_string()))?,
                    )
                }
                // Never stored (or removed from the keychain): it travels as missing.
                Err(SecretError::NotFound(_)) => None,
                Err(e) => return Err(e.into()),
            },
        };
        Ok(SecretNode {
            name: name.to_owned(),
            value,
        })
    }

    async fn ssh_auth(
        &mut self,
        auth: &SshAuth,
        prefix: &str,
        secrets: &mut Vec<SecretNode>,
    ) -> Result<(String, Option<String>), AppError> {
        Ok(match auth {
            SshAuth::Password(reference) => {
                secrets.push(self.secret(&format!("{prefix}password"), reference).await?);
                ("password".to_owned(), None)
            }
            SshAuth::PrivateKey { path, passphrase } => {
                if let Some(reference) = passphrase {
                    secrets.push(
                        self.secret(&format!("{prefix}passphrase"), reference)
                            .await?,
                    );
                }
                ("privateKey".to_owned(), Some(path.as_str().to_owned()))
            }
        })
    }

    async fn appearance(
        &mut self,
        appearance: Appearance,
    ) -> Result<Option<AppearanceNode>, AppError> {
        let color = appearance.color.map(|c| c.to_string());
        let icon = match appearance.icon {
            None => None,
            Some(IconRef::Library(key)) => Some(format!("lib:{key}")),
            Some(IconRef::Image(id)) => self.image(id).await?.map(|sha| format!("img:{sha}")),
        };
        Ok((color.is_some() || icon.is_some()).then_some(AppearanceNode { color, icon }))
    }

    async fn image(&mut self, id: ImageId) -> Result<Option<String>, AppError> {
        if let Some(sha) = self.image_keys.get(&id) {
            return Ok(Some(sha.clone()));
        }
        let Some(image) = self.images.get(id).await? else {
            return Ok(None);
        };
        let sha = image.sha256.as_str().to_owned();
        self.image_keys.insert(id, sha.clone());
        if !self.image_nodes.iter().any(|n| n.sha256 == sha) {
            self.image_nodes.push(ImageNode {
                sha256: sha.clone(),
                mime: image.mime,
                bytes: image.bytes,
            });
        }
        Ok(Some(sha))
    }

    async fn access(&mut self, access: &Access) -> Result<AccessNode, AppError> {
        let mut node = AccessNode {
            kind: access_kind(access.kind()).to_owned(),
            port: access.port().map(|p| p.get().to_string()),
            ..AccessNode::default()
        };
        match access {
            Access::MySql {
                user,
                secret,
                tls: mode,
                tunnel,
                ..
            }
            | Access::Postgres {
                user,
                secret,
                tls: mode,
                tunnel,
                ..
            }
            | Access::Mongo {
                user,
                secret,
                tls: mode,
                tunnel,
                ..
            } => {
                if let Access::Mongo { auth_source, .. } = access {
                    node.auth_source = Some(auth_source.as_str().to_owned());
                }
                node.user = Some(user.as_str().to_owned());
                node.tls = Some(tls(*mode).to_owned());
                node.certificate = access.database_certificate().map(|c| c.as_str().to_owned());
                node.secrets.push(self.secret("password", secret).await?);
                if let Some(t) = tunnel {
                    let mut out = TunnelNode {
                        via: Some(
                            match t.via() {
                                TunnelHost::SameServer => "server",
                                TunnelHost::Bastion(_) => "bastion",
                            }
                            .to_owned(),
                        ),
                        host: match t.via() {
                            TunnelHost::Bastion(h) => Some(h.to_string()),
                            TunnelHost::SameServer => None,
                        },
                        db_host: t.db_host().map(ToString::to_string),
                        ..TunnelNode::default()
                    };
                    match t.login() {
                        TunnelLogin::SftpCredentials => out.credentials = Some("sftp".to_owned()),
                        TunnelLogin::Own(login) => {
                            let mut secrets = Vec::new();
                            let (auth, key_path) =
                                self.ssh_auth(&login.auth, "tunnel-", &mut secrets).await?;
                            node.secrets.extend(secrets);
                            out.port = Some(login.port.get().to_string());
                            out.user = Some(login.user.as_str().to_owned());
                            out.auth = Some(auth);
                            out.key_path = key_path;
                            out.host_key = login.host_key.as_ref().map(|k| k.as_str().to_owned());
                        }
                    }
                    node.tunnel = Some(out);
                }
            }
            Access::Sftp {
                user,
                auth,
                host_key,
                jump,
                ..
            } => {
                node.user = Some(user.as_str().to_owned());
                let mut secrets = Vec::new();
                let (method, key_path) = self.ssh_auth(auth, "", &mut secrets).await?;
                node.secrets = secrets;
                node.auth = Some(method);
                node.key_path = key_path;
                node.host_key = host_key.as_ref().map(|k| k.as_str().to_owned());
                if let Some(jump) = jump
                    && let Some(e) = jump.endpoint()
                {
                    let mut jump_secrets = Vec::new();
                    let (auth, key_path) =
                        self.ssh_auth(e.auth, "jump-", &mut jump_secrets).await?;
                    node.secrets.extend(jump_secrets);
                    node.tunnel = Some(TunnelNode {
                        via: Some("bastion".to_owned()),
                        host: Some(e.host.to_string()),
                        port: Some(e.port.get().to_string()),
                        user: Some(e.user.as_str().to_owned()),
                        auth: Some(auth),
                        key_path,
                        host_key: e.host_key.map(|k| k.as_str().to_owned()),
                        ..TunnelNode::default()
                    });
                }
            }
            Access::Ftp {
                user,
                secret,
                security,
                certificate,
                ..
            } => {
                node.user = Some(user.as_str().to_owned());
                node.security = Some(ftp_security(*security).to_owned());
                node.certificate = certificate.as_ref().map(|c| c.as_str().to_owned());
                node.secrets.push(self.secret("password", secret).await?);
            }
            Access::Local { folder } => {
                if let Some(folder) = folder {
                    node.folder = Some(folder.path().as_str().to_owned());
                    if let Some(v) = folder.volume() {
                        node.volume_uuid = Some(v.uuid().as_str().to_owned());
                        node.volume_root = Some(v.relative_root().as_str().to_owned());
                        node.volume_label = Some(v.label().to_owned());
                    }
                }
            }
            Access::Redis {
                user, secret, copy, ..
            } => {
                node.user = user.as_ref().map(|u| u.as_str().to_owned());
                node.transport = Some(if copy.is_ssh() { "sftp" } else { "network" }.to_owned());
                if let Some(secret) = secret {
                    node.secrets.push(self.secret("password", secret).await?);
                }
            }
            Access::Docker {
                transport,
                monitoring,
            } => {
                node.monitoring = Some(monitoring.as_str().to_owned());
                node.socket = Some(transport.socket().as_str().to_owned());
                match transport {
                    DockerTransport::Ssh {
                        port,
                        user,
                        auth,
                        host_key,
                        ..
                    } => {
                        node.transport = Some("ssh".to_owned());
                        node.port = Some(port.get().to_string());
                        node.user = Some(user.as_str().to_owned());
                        let mut secrets = Vec::new();
                        let (method, key_path) = self.ssh_auth(auth, "", &mut secrets).await?;
                        node.secrets = secrets;
                        node.auth = Some(method);
                        node.key_path = key_path;
                        node.host_key = host_key.as_ref().map(|k| k.as_str().to_owned());
                    }
                    DockerTransport::SftpCredentials { .. } => {
                        node.transport = Some("sftp".to_owned());
                    }
                    DockerTransport::Local { .. } => {
                        node.transport = Some("local".to_owned());
                    }
                }
            }
        }
        Ok(node)
    }
}

impl Writer<'_> {
    /// A destination: its location (with its secrets, like an access), the public data of
    /// its encryption and its quota. Its status is of this computer and does not travel.
    async fn destination(&mut self, d: &Destination) -> Result<DestinationNode, AppError> {
        let mut node = DestinationNode {
            id: d.id().to_string(),
            name: d.name().as_str().to_owned(),
            kind: d.kind().as_str().to_owned(),
            enabled: Some(yes_no(d.is_enabled()).to_owned()),
            ..DestinationNode::default()
        };
        match d.location() {
            DestinationLocation::ThisMac => {}
            DestinationLocation::Volume {
                volume,
                root,
                share,
            } => {
                node.volume = Some(VolumeNode {
                    uuid: volume.as_str().to_owned(),
                    root: Some(root.as_str().to_owned()).filter(|r| !r.is_empty()),
                    share: share.as_ref().map(|s| s.as_str().to_owned()),
                });
            }
            DestinationLocation::Remote { host, access, root } => {
                node.remote = Some(RemoteNode {
                    host: host.to_string(),
                    root: root.as_str().to_owned(),
                    access: self.access(access).await?,
                });
            }
            DestinationLocation::S3 {
                provider,
                endpoint,
                region,
                bucket,
                prefix,
                path_style,
                access_key,
                secret,
            } => {
                node.s3 = Some(S3Node {
                    provider: provider.as_str().to_owned(),
                    endpoint: endpoint.as_ref().map(ToString::to_string),
                    region: region.as_str().to_owned(),
                    bucket: bucket.as_str().to_owned(),
                    prefix: Some(prefix.as_str().to_owned()).filter(|p| !p.is_empty()),
                    path_style: Some(yes_no(*path_style).to_owned()),
                    access_key: access_key.as_str().to_owned(),
                    secret: Some(self.secret(S3_SECRET, secret).await?),
                });
            }
            DestinationLocation::WebDav {
                url,
                root,
                user,
                secret,
            } => {
                node.webdav = Some(WebDavNode {
                    url: url.to_string(),
                    root: Some(root.as_str().to_owned()).filter(|r| !r.is_empty()),
                    user: user.as_str().to_owned(),
                    secret: Some(self.secret("password", secret).await?),
                });
            }
        }
        node.encryption = d.encryption().map(|e| EncryptionNode {
            recipient: e.recipient.as_str().to_owned(),
            key: e.key.as_str().to_owned(),
            previous: e
                .previous
                .iter()
                .map(|(k, r)| (k.as_str().to_owned(), r.as_str().to_owned()))
                .collect(),
        });
        node.quota = d.quota().map(|q| QuotaNode {
            max_bytes: q.max().bytes().to_string(),
            when_full: Some(q.when_full().as_str().to_owned()),
            warn_at_percent: Some(q.warn_at_percent().to_string()),
        });
        node.bandwidth = d.bandwidth().map(|p| super::bandwidth::node(p, None));
        Ok(node)
    }
}

/// The name of the secret access key of an S3 destination in the file.
pub(crate) const S3_SECRET: &str = "secret-key";

fn retention_node(r: &RetentionPolicy) -> RetentionNode {
    RetentionNode {
        keep_last: r.keep_last().map(|n| n.get().to_string()),
        keep_within_days: r.keep_within_days().map(|n| n.get().to_string()),
        max_total_bytes: r.max_total_size().map(|b| b.bytes().to_string()),
        min_keep: Some(r.min_keep().get().to_string()),
        gfs: r.gfs().map(|g| GfsNode {
            daily: Some(g.daily().to_string()),
            weekly: Some(g.weekly().to_string()),
            monthly: Some(g.monthly().to_string()),
            yearly: Some(g.yearly().to_string()),
        }),
    }
}

fn hook_node(hook: &HookCommand) -> HookNode {
    HookNode {
        program: hook.program().to_owned(),
        args: hook.args().to_vec(),
        timeout_s: Some(hook.timeout().as_secs().to_string()),
        on_failure: Some(hook_failure(hook.on_failure()).to_owned()),
    }
}

fn conditions_node(c: &RunConditions, wake: Option<bool>) -> ConditionsNode {
    ConditionsNode {
        ac_power_only: Some(yes_no(c.ac_power_only()).to_owned()),
        avoid_metered: Some(yes_no(c.avoid_metered()).to_owned()),
        ssids: c.ssids().to_vec(),
        wake_for_copies: wake.map(|w| yes_no(w).to_owned()),
    }
}

fn volume_node(volume: &VolumeRef) -> SourceVolumeNode {
    SourceVolumeNode {
        uuid: volume.uuid().as_str().to_owned(),
        root: Some(volume.relative_root().as_str().to_owned()).filter(|r| !r.is_empty()),
        label: Some(volume.label().to_owned()),
    }
}

fn task(plan: &BackupPlan) -> TaskNode {
    let source = match plan.source() {
        Source::Database {
            access,
            database,
            selection,
            ..
        } => {
            let (mode, tables) = match selection.tables() {
                TableFilter::All => ("all", Vec::new()),
                TableFilter::Only(list) => ("only", list.iter().map(ToString::to_string).collect()),
            };
            SourceNode {
                kind: source_kind(plan.source().kind()).to_owned(),
                access: access_kind(*access).to_owned(),
                database: Some(database.as_str().to_owned()),
                tables_mode: Some(mode.to_owned()),
                tables,
                exclude_data: selection
                    .exclude_data()
                    .iter()
                    .map(ToString::to_string)
                    .collect(),
                file: plan
                    .source()
                    .sqlite_file()
                    .map(|f| f.path().as_str().to_owned()),
                volume: plan.source().volume().map(volume_node),
                ..SourceNode::default()
            }
        }
        Source::Files {
            access,
            root,
            include,
            exclude,
            follow_symlinks,
            preserve_metadata,
            selection,
            ..
        } => SourceNode {
            kind: source_kind(plan.source().kind()).to_owned(),
            access: access_kind(*access).to_owned(),
            root: Some(root.as_str().to_owned()),
            include: include.iter().map(|g| g.as_str().to_owned()).collect(),
            exclude: exclude.iter().map(|g| g.as_str().to_owned()).collect(),
            follow_symlinks: Some(yes_no(*follow_symlinks).to_owned()),
            preserve_metadata: Some(yes_no(*preserve_metadata).to_owned()),
            // Only when they differ from the defaults (older files stay identical).
            respect_arkaignore: (!selection.respect_arkaignore()).then(|| yes_no(false).to_owned()),
            respect_gitignore: selection
                .respect_gitignore()
                .then(|| yes_no(true).to_owned()),
            docker_volume: plan
                .source()
                .docker_volume()
                .map(|v| v.name().as_str().to_owned()),
            pause_containers: plan
                .source()
                .docker_volume()
                .filter(|v| v.pause_containers())
                .map(|_| yes_no(true).to_owned()),
            volume: plan.source().volume().map(volume_node),
            ..SourceNode::default()
        },
    };
    let schedule = match plan.schedule() {
        Schedule::Manual => ScheduleNode {
            kind: "manual".to_owned(),
            ..ScheduleNode::default()
        },
        // «Al conectarlo» is manual plus a `<when-connected>` (an older Arka reads it as
        // manual).
        Schedule::WhenConnected { min_interval } => ScheduleNode {
            kind: "manual".to_owned(),
            when_connected_min_secs: Some(min_interval.get().as_secs().to_string()),
            ..ScheduleNode::default()
        },
        Schedule::Cron(expr) => ScheduleNode {
            kind: "cron".to_owned(),
            expression: Some(expr.as_str().to_owned()),
            ..ScheduleNode::default()
        },
        Schedule::Interval(every) => ScheduleNode {
            kind: "interval".to_owned(),
            every_secs: Some(every.get().as_secs().to_string()),
            ..ScheduleNode::default()
        },
    };
    let retention = retention_node(plan.retention());
    let o = plan.options();
    let options = OptionsNode {
        compression: Some(compression(o.compression()).to_owned()),
        level: Some(o.level().get().to_string()),
        retries: Some(o.max_retries().to_string()),
        connect_timeout_s: Some(o.connect_timeout().as_secs().to_string()),
        run_timeout_s: o.run_timeout().map(|d| d.as_secs().to_string()),
    };
    TaskNode {
        id: plan.id().to_string(),
        server: plan.server_id().to_string(),
        name: plan.name().as_str().to_owned(),
        enabled: Some(yes_no(plan.is_enabled()).to_owned()),
        misfire: Some(misfire(plan.misfire_policy()).to_owned()),
        folder: Some(plan.repo_subdir().as_str().to_owned()),
        source,
        schedule,
        retention,
        options,
        // Only *Este Mac* (the default) is written as no `<targets>`.
        targets: if plan.targets().is_default() {
            Vec::new()
        } else {
            plan.targets()
                .iter()
                .map(|t| TargetNode {
                    destination: t.destination().to_string(),
                    role: t.role().as_str().to_owned(),
                    retention: t.own_retention().map(retention_node),
                })
                .collect()
        },
        hook_before: o.hooks().before.as_ref().map(hook_node),
        hook_after: o.hooks().after.as_ref().map(hook_node),
        conditions: o.conditions().map(|c| conditions_node(c, None)),
    }
}

async fn settings_node(
    settings: &Settings,
    daily: &DailySettings,
    servers: &[Server],
    writer: &mut Writer<'_>,
) -> Result<SettingsNode, AppError> {
    let exported: BTreeSet<ServerId> = servers.iter().map(Server::id).collect();
    let n = settings.notifications;
    let webhook = match &settings.webhook {
        Some(reference) => Some(writer.secret("url", reference).await?),
        None => None,
    };
    let v = settings.verification;
    Ok(SettingsNode {
        max_concurrent_runs: Some(settings.max_concurrent_runs.to_string()),
        max_runs_per_server: Some(settings.max_runs_per_server.to_string()),
        default_min_keep: Some(settings.default_min_keep.get().to_string()),
        run_log_retention_days: Some(settings.run_log_retention_days.to_string()),
        server_limits: settings
            .server_concurrency
            .iter()
            .filter(|(id, _)| exported.contains(id))
            .map(|(id, limit)| (id.to_string(), limit.to_string()))
            .collect(),
        notifications: Some(NotificationsNode {
            run_failed: Some(yes_no(n.run_failed).to_owned()),
            restore_failed: Some(yes_no(n.restore_failed).to_owned()),
            low_space: Some(yes_no(n.low_space).to_owned()),
            host_key_changed: Some(yes_no(n.host_key_changed).to_owned()),
            verification_failed: Some(yes_no(n.verification_failed).to_owned()),
            run_succeeded: Some(yes_no(n.run_succeeded).to_owned()),
            webhook,
        }),
        verification: Some(VerificationNode {
            enabled: Some(yes_no(v.enabled).to_owned()),
            every_days: Some(v.every_days.to_string()),
            window_start_hour: Some(v.window_start_hour.to_string()),
            window_end_hour: Some(v.window_end_hour.to_string()),
        }),
        conditions: Some(conditions_node(
            &daily.conditions,
            Some(daily.wake_for_copies),
        )),
    })
}

fn count(n: usize) -> u32 {
    u32::try_from(n).unwrap_or(u32::MAX)
}

/// The document of a selection, and what it contains.
pub(crate) async fn export_document(
    src: &ExportSources<'_>,
    selection: &ConfigSelectionInput,
    secrets: &SecretsMode,
) -> Result<(ConfigDocument, ConfigCountsDto), AppError> {
    let chosen = choose(src, selection).await?;
    let (seal, sealed_key) = match secrets {
        SecretsMode::Exclude => (None, None),
        SecretsMode::Encrypt(password) => {
            let (seal, key) = src
                .cipher
                .create(password)
                .await
                .map_err(|e| AppError::Internal(e.to_string()))?;
            (Some(seal), Some(key))
        }
    };
    let mut writer = Writer {
        secrets: src.secrets,
        seal,
        sealed: 0,
        images: src.images,
        image_keys: BTreeMap::new(),
        image_nodes: Vec::new(),
    };
    let mut groups = Vec::with_capacity(chosen.groups.len());
    for g in &chosen.groups {
        groups.push(GroupNode {
            id: g.id().to_string(),
            name: g.name().as_str().to_owned(),
            position: Some(g.position().to_string()),
            appearance: writer.appearance(g.appearance()).await?,
        });
    }
    let mut servers = Vec::with_capacity(chosen.servers.len());
    for s in &chosen.servers {
        let mut accesses = Vec::with_capacity(s.accesses().len());
        for access in s.accesses() {
            let mut node = writer.access(access).await?;
            // A shared login is a reference (SDD §6.2): the password is the lender's.
            if let Some(lender) = s.login_source(access.kind()) {
                node.credentials = Some(access_kind(lender).to_owned());
                node.secrets.retain(|secret| secret.name != "password");
            }
            accesses.push(node);
        }
        servers.push(ServerNode {
            id: s.id().to_string(),
            name: s.name().as_str().to_owned(),
            host: s.host().to_string(),
            group: s.group().map(|g| g.to_string()),
            appearance: writer.appearance(s.appearance()).await?,
            tags: s.tags().iter().map(|t| t.as_str().to_owned()).collect(),
            accesses,
            bandwidth: s
                .bandwidth()
                .map(|b| super::bandwidth::node(b.policy(), Some(b.applies_to_databases()))),
        });
    }
    let mut destinations = Vec::with_capacity(chosen.destinations.len());
    for d in &chosen.destinations {
        destinations.push(writer.destination(d).await?);
    }
    let tasks: Vec<TaskNode> = chosen.plans.iter().map(task).collect();
    let settings = if selection.settings {
        let current = src.settings.get().await?;
        let daily = src.daily.settings().await?;
        Some(settings_node(&current, &daily, &chosen.servers, &mut writer).await?)
    } else {
        None
    };
    let counts = ConfigCountsDto {
        groups: count(groups.len()),
        servers: count(servers.len()),
        tasks: count(tasks.len()),
        destinations: count(destinations.len()),
        images: count(writer.image_nodes.len()),
        secrets: writer.sealed,
        settings: settings.is_some(),
    };
    let document = ConfigDocument {
        version: CONFIG_FORMAT_VERSION,
        exported_at: Some(timestamp(src.clock.now())),
        app_version: Some(env!("CARGO_PKG_VERSION").to_owned()),
        sealed_key,
        groups,
        servers,
        tasks,
        destinations,
        settings,
        images: writer.image_nodes,
    };
    Ok((document, counts))
}
