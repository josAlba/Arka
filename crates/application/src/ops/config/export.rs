//! Builds the [`ConfigDocument`] of a selection (SDD §9.5): groups, servers with their
//! accesses, appearance and embedded images, tasks and, optionally, the settings. Secrets are
//! left out, or sealed with a password.

use std::collections::{BTreeMap, BTreeSet};

use arka_domain::inventory::{
    Access, DockerTransport, SecretRef, Server, ServerGroup, SshAuth, TunnelHost, TunnelLogin,
};
use arka_domain::shared::{Appearance, IconRef, ImageId, PlanId, ServerGroupId, ServerId};
use arka_domain::tasks::{BackupPlan, Schedule, Source, TableFilter};
use secrecy::SecretString;

use super::document::{
    AccessNode, AppearanceNode, CONFIG_FORMAT_VERSION, ConfigDocument, GfsNode, GroupNode,
    ImageNode, NotificationsNode, OptionsNode, RetentionNode, ScheduleNode, SecretNode, ServerNode,
    SettingsNode, SourceNode, TaskNode, TunnelNode, VerificationNode,
};
use super::values::{access_kind, compression, ftp_security, misfire, source_kind, tls, yes_no};
use crate::dto::timestamp;
use crate::error::AppError;
use crate::ops::dto::{ConfigCountsDto, ConfigSelectionInput};
use crate::ops::ports::{ConfigCipher, SecretSeal};
use crate::ports::{
    Clock, ImageRepository, PlanRepository, SecretError, SecretStore, ServerGroupRepository,
    ServerRepository, Settings, SettingsRepository,
};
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
    pub secrets: &'a dyn SecretStore,
    pub cipher: &'a dyn ConfigCipher,
    pub clock: &'a dyn Clock,
}

/// What is exported once the selection is closed (a task brings its server, a server its
/// group).
struct Chosen {
    groups: Vec<ServerGroup>,
    servers: Vec<Server>,
    plans: Vec<BackupPlan>,
}

async fn choose(
    src: &ExportSources<'_>,
    selection: &ConfigSelectionInput,
) -> Result<Chosen, AppError> {
    let groups = src.groups.list().await?;
    let servers = src.servers.list().await?;
    let plans = src.plans.list().await?;
    if selection.all {
        return Ok(Chosen {
            groups,
            servers,
            plans,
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
    Ok(Chosen {
        groups,
        servers,
        plans,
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
                ..
            } => {
                node.user = Some(user.as_str().to_owned());
                let mut secrets = Vec::new();
                let (method, key_path) = self.ssh_auth(auth, "", &mut secrets).await?;
                node.secrets = secrets;
                node.auth = Some(method);
                node.key_path = key_path;
                node.host_key = host_key.as_ref().map(|k| k.as_str().to_owned());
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
            ..SourceNode::default()
        },
    };
    let schedule = match plan.schedule() {
        // The XML (format 1) has no removable volumes yet: «Al conectarlo» travels as manual.
        Schedule::Manual | Schedule::WhenConnected { .. } => ScheduleNode {
            kind: "manual".to_owned(),
            ..ScheduleNode::default()
        },
        Schedule::Cron(expr) => ScheduleNode {
            kind: "cron".to_owned(),
            expression: Some(expr.as_str().to_owned()),
            every_secs: None,
        },
        Schedule::Interval(every) => ScheduleNode {
            kind: "interval".to_owned(),
            expression: None,
            every_secs: Some(every.get().as_secs().to_string()),
        },
    };
    let r = plan.retention();
    let retention = RetentionNode {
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
    };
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
    }
}

async fn settings_node(
    settings: &Settings,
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
        });
    }
    let tasks: Vec<TaskNode> = chosen.plans.iter().map(task).collect();
    let settings = if selection.settings {
        let current = src.settings.get().await?;
        Some(settings_node(&current, &chosen.servers, &mut writer).await?)
    } else {
        None
    };
    let counts = ConfigCountsDto {
        groups: count(groups.len()),
        servers: count(servers.len()),
        tasks: count(tasks.len()),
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
        settings,
        images: writer.image_nodes,
    };
    Ok((document, counts))
}
