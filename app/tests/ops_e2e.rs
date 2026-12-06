//! The operations context (SDD §10.8) end to end, headless (`Backend::start` with temporary folders and an in-memory
//! keychain, no Docker):
//!
//! - **Configuration XML** (SDD §9.5): a full configuration (groups, servers with every kind
//!   of access — PostgreSQL, FTP/FTPS and SSH tunnels included —, appearance with an image,
//!   tasks with every schedule and retention, settings) exported and imported into an empty
//!   Arka gives the same configuration, with and without secrets; a wrong password, a
//!   manipulated file (XXE, entities, size, newer version) and the v1 fixture; the exported
//!   file validates against `docs/schema/arka-config-1.xsd` (with `xmllint`, when present).
//! - **RebuildCatalog** (RF-25) from the sidecar indexes and from the manifests, idempotent.
//! - **Verification** (RF-22): one changed byte and a missing file detected, several
//!   verifications at once on the multi-thread runtime, the warning of the schematic and the
//!   notification.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use arka_time::Timestamp;
use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use arka_app::events::{APP_NOTIFICATION, RecordingEmitter, UiEvent};
use arka_app::{Backend, BackendConfig};
use arka_application::commands::{
    CreatePlan, CreateServerGroup, RunPlanNow, SetServerGroupAppearance, UpdateSettings,
    UploadImage,
};
use arka_application::dto::{LineState, RunStateDto, VersionStatusDto};
use arka_application::ops::commands::{ImportConfig, RebuildCatalog, SetWebhook, VerifyVersion};
use arka_application::ops::config::ConfigDocument;
use arka_application::ops::dto::{
    ConfigSelectionInput, ImportActionDto, ImportStatusDto, RebuildSourceDto,
};
use arka_application::ops::ports::{ConfigCipher, ConfigCodec};
use arka_application::ops::queries::{
    ExportConfig, PreviewImport, PreviewRebuildCatalog, SecretsModeInput,
};
use arka_application::ports::{PlanRepository, SecretStore, ServerRepository, SettingsRepository};
use arka_application::queries::{GetRunDetail, GetSchematic, ListVersions, VersionFilterInput};
use arka_domain::inventory::{
    Access, DockerTransport, FtpSecurity, Host, HostKeyFingerprint, KeyFilePath, MonitoringMode,
    Port, SecretRef, Server, ServerName, SocketPath, SshAuth, SshTunnel, Tag, TlsMode, Username,
};
use arka_domain::shared::{Appearance, IconKey, IconRef, IdentityColor, ServerId};
use arka_domain::tasks::{
    BackupOptions, BackupPlan, CompressionLevel, CompressionMethod, CronExpr, DbName, Gfs, Glob,
    MisfirePolicy, NewPlan, PlanName, RemotePath, RetentionPolicy, Schedule, ScheduleInterval,
    Source, TableFilter, TableName, TableSelection,
};
use arka_infrastructure::config_xml::{AgeConfigCipher, XmlConfigCodec};
use arka_infrastructure::secrets::MemorySecretStore;
use secrecy::{ExposeSecret, SecretString};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

const FINGERPRINT: &str = "SHA256:uNiVztksCsDhcc0u9e8BujQXVUpKZIDTMczCvj3tD2s";
const PASSWORD: &str = "correct horse battery staple";
/// A valid 1 × 1 PNG.
const PNG: &[u8] = &[
    0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44, 0x52,
    0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1F, 0x15, 0xC4,
    0x89, 0x00, 0x00, 0x00, 0x0A, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9C, 0x63, 0x00, 0x01, 0x00, 0x00,
    0x05, 0x00, 0x01, 0x0D, 0x0A, 0x2D, 0xB4, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE,
    0x42, 0x60, 0x82,
];

// --- Helpers -------------------------------------------------------------------------------

struct Arka {
    backend: Backend,
    secrets: Arc<MemorySecretStore>,
    emitter: Arc<RecordingEmitter>,
    _dir: Option<tempfile::TempDir>,
}

async fn arka_in(dir: &Path) -> (Backend, Arc<MemorySecretStore>, Arc<RecordingEmitter>) {
    let secrets = Arc::new(MemorySecretStore::new());
    let emitter = Arc::new(RecordingEmitter::new());
    let backend = Backend::start(BackendConfig::in_dir(dir, secrets.clone(), emitter.clone()))
        .await
        .unwrap();
    (backend, secrets, emitter)
}

async fn arka() -> Arka {
    let dir = tempfile::tempdir().unwrap();
    let (backend, secrets, emitter) = arka_in(dir.path()).await;
    Arka {
        backend,
        secrets,
        emitter,
        _dir: Some(dir),
    }
}

fn input<T: DeserializeOwned>(value: Value) -> T {
    serde_json::from_value(value).expect("the UI input deserializes")
}

async fn eventually<T, F, Fut>(what: &str, secs: u64, mut check: F) -> T
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = Option<T>>,
{
    let deadline = Instant::now() + Duration::from_secs(secs);
    loop {
        if let Some(value) = check().await {
            return value;
        }
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

fn r(raw: &str) -> SecretRef {
    SecretRef::new(raw).unwrap()
}

fn user(raw: &str) -> Username {
    Username::new(raw).unwrap()
}

fn fp() -> Option<HostKeyFingerprint> {
    Some(HostKeyFingerprint::new(FINGERPRINT).unwrap())
}

async fn save_server(backend: &Backend, server: &mut Server) {
    backend.persistence().servers.save(server).await.unwrap();
}

/// Every kind of access, on four servers, with their secrets in the keychain.
async fn seed_servers(a: &Arka, group: Option<arka_domain::shared::ServerGroupId>) -> Vec<Server> {
    let now = Timestamp::now();
    let put = |reference: &str, value: &str| {
        a.secrets.insert(reference, value);
    };
    let web = Server::register(
        ServerId::new(),
        ServerName::new("web-01").unwrap(),
        Host::parse("10.0.0.12").unwrap(),
        vec![
            Access::MySql {
                port: Port::new(3307).unwrap(),
                user: user("backup"),
                secret: r("k/web/mysql"),
                tls: TlsMode::VerifyIdentity,
                tunnel: Some(SshTunnel::new(
                    Host::parse("bastion.example.com").unwrap(),
                    Port::SSH,
                    user("jump"),
                    SshAuth::Password(r("k/web/tunnel")),
                    fp(),
                )),
                certificate: None,
            },
            Access::Sftp {
                port: Port::SSH,
                user: user("deploy"),
                auth: SshAuth::PrivateKey {
                    path: KeyFilePath::new("~/.ssh/id_ed25519").unwrap(),
                    passphrase: Some(r("k/web/sftp")),
                },
                host_key: fp(),
                jump: None,
            },
            Access::Docker {
                transport: DockerTransport::SftpCredentials {
                    socket: SocketPath::standard(),
                },
                monitoring: MonitoringMode::Always,
            },
        ],
        vec![Tag::new("tienda").unwrap()],
        now,
    )
    .unwrap();
    put("k/web/mysql", "mysql-pw");
    put("k/web/tunnel", "tunnel-pw");
    put("k/web/sftp", "key-phrase");
    let db = Server::register(
        ServerId::new(),
        ServerName::new("db-01").unwrap(),
        Host::parse("db.example.com").unwrap(),
        vec![
            Access::Postgres {
                port: Port::POSTGRES,
                user: user("pg"),
                secret: r("k/db/pg"),
                tls: TlsMode::Required,
                tunnel: Some(SshTunnel::new(
                    Host::parse("10.0.0.1").unwrap(),
                    Port::new(2222).unwrap(),
                    user("jump"),
                    SshAuth::PrivateKey {
                        path: KeyFilePath::new("/Users/ana/.ssh/bastion").unwrap(),
                        passphrase: Some(r("k/db/tunnel")),
                    },
                    None,
                )),
                certificate: None,
            },
            Access::Ftp {
                port: Port::new(990).unwrap(),
                user: user("web"),
                secret: r("k/db/ftp"),
                security: FtpSecurity::ImplicitTls,
                certificate: fp(),
            },
        ],
        vec![],
        now,
    )
    .unwrap();
    put("k/db/pg", "pg-pw");
    put("k/db/tunnel", "bastion-phrase");
    put("k/db/ftp", "ftp-pw");
    let local = Server::register(
        ServerId::new(),
        ServerName::new("este-mac").unwrap(),
        Host::localhost(),
        vec![
            Access::local(),
            Access::Docker {
                transport: DockerTransport::Local {
                    socket: SocketPath::standard(),
                },
                monitoring: MonitoringMode::Off,
            },
        ],
        vec![],
        now,
    )
    .unwrap();
    let docker = Server::register(
        ServerId::new(),
        ServerName::new("docker-01").unwrap(),
        Host::parse("docker.example.com").unwrap(),
        vec![
            Access::Ftp {
                port: Port::FTP,
                user: user("anon"),
                secret: r("k/docker/ftp"),
                security: FtpSecurity::Plain,
                certificate: None,
            },
            Access::Docker {
                transport: DockerTransport::Ssh {
                    port: Port::new(2200).unwrap(),
                    user: user("root"),
                    auth: SshAuth::Password(r("k/docker/ssh")),
                    host_key: fp(),
                    socket: SocketPath::new("/run/user/1000/docker.sock").unwrap(),
                },
                monitoring: MonitoringMode::OnDemand,
            },
        ],
        vec![],
        now,
    )
    .unwrap();
    put("k/docker/ftp", "ftp-anon");
    put("k/docker/ssh", "root-pw");
    let mut out = Vec::new();
    for mut server in [web, db, local, docker] {
        if server.name().as_str() == "web-01" {
            server.move_to_group(group, now);
            server.set_appearance(
                Appearance::new(
                    Some(IdentityColor::custom(212).unwrap()),
                    Some(IconRef::Library(IconKey::new("store").unwrap())),
                ),
                now,
            );
        }
        save_server(&a.backend, &mut server).await;
        out.push(server);
    }
    out
}

fn plan(
    name: &str,
    source: Source,
    schedule: Schedule,
    retention: RetentionPolicy,
    options: BackupOptions,
) -> NewPlan {
    NewPlan {
        id: arka_domain::shared::PlanId::new(),
        name: PlanName::new(name).unwrap(),
        source,
        schedule,
        misfire: MisfirePolicy::Skip,
        retention,
        options,
    }
}

/// Tasks with every schedule and every retention rule.
async fn seed_plans(a: &Arka, servers: &[Server]) {
    let (web, db, local) = (&servers[0], &servers[1], &servers[2]);
    let plans = [
        (
            web,
            plan(
                "shop (MySQL)",
                Source::Database {
                    access: arka_domain::inventory::AccessKind::MySql,
                    database: DbName::new("shop").unwrap(),
                    selection: TableSelection::new(
                        TableFilter::All,
                        vec![TableName::new("logs").unwrap()],
                    )
                    .unwrap(),
                    container: None,
                    file: None,
                },
                Schedule::Cron(CronExpr::new("15 3 * * *").unwrap()),
                RetentionPolicy::new(
                    Some(std::num::NonZeroU32::new(7).unwrap()),
                    None,
                    Some(Gfs::new(7, 4, 6, 1).unwrap()),
                    None,
                    std::num::NonZeroU32::new(2).unwrap(),
                )
                .unwrap(),
                BackupOptions::new(
                    CompressionMethod::Zstd,
                    CompressionLevel::new(3).unwrap(),
                    Duration::from_secs(20),
                    Some(Duration::from_secs(7200)),
                    4,
                )
                .unwrap(),
            ),
        ),
        (
            web,
            plan(
                "www",
                Source::Files {
                    access: arka_domain::inventory::AccessKind::Sftp,
                    root: RemotePath::new("/var/www").unwrap(),
                    include: vec![Glob::new("**/*.php").unwrap()],
                    exclude: vec![Glob::new("cache/**").unwrap()],
                    follow_symlinks: true,
                    preserve_metadata: false,
                    volume: None,
                    selection: arka_domain::tasks::FileSelectionOptions::default(),
                    docker_volume: None,
                },
                Schedule::Interval(ScheduleInterval::new(Duration::from_secs(6 * 3600)).unwrap()),
                RetentionPolicy::new(
                    None,
                    Some(std::num::NonZeroU32::new(30).unwrap()),
                    None,
                    Some(arka_domain::shared::ByteSize::new(50_000_000_000)),
                    std::num::NonZeroU32::new(1).unwrap(),
                )
                .unwrap(),
                BackupOptions::default(),
            ),
        ),
        (
            db,
            plan(
                "crm",
                Source::Database {
                    access: arka_domain::inventory::AccessKind::Postgres,
                    database: DbName::new("crm").unwrap(),
                    selection: TableSelection::new(
                        TableFilter::Only(vec![
                            TableName::new("customers").unwrap(),
                            TableName::new("invoices").unwrap(),
                        ]),
                        vec![],
                    )
                    .unwrap(),
                    container: None,
                    file: None,
                },
                Schedule::Manual,
                RetentionPolicy::keep_all(),
                BackupOptions::default(),
            ),
        ),
        (
            db,
            plan(
                "ftp files",
                Source::Files {
                    access: arka_domain::inventory::AccessKind::Ftp,
                    root: RemotePath::new("/public_html").unwrap(),
                    include: vec![],
                    exclude: vec![],
                    follow_symlinks: false,
                    preserve_metadata: true,
                    volume: None,
                    selection: arka_domain::tasks::FileSelectionOptions::default(),
                    docker_volume: None,
                },
                Schedule::Cron(CronExpr::new("0 */6 * * *").unwrap()),
                RetentionPolicy::basic(),
                BackupOptions::default(),
            ),
        ),
        (
            local,
            plan(
                "documentos",
                Source::Files {
                    access: arka_domain::inventory::AccessKind::Local,
                    root: RemotePath::new("/Users/ana/Documents").unwrap(),
                    include: vec![],
                    exclude: vec![],
                    follow_symlinks: false,
                    preserve_metadata: true,
                    volume: None,
                    selection: arka_domain::tasks::FileSelectionOptions::default(),
                    docker_volume: None,
                },
                Schedule::Manual,
                RetentionPolicy::keep_last_n(std::num::NonZeroU32::new(3).unwrap()),
                BackupOptions::default(),
            ),
        ),
    ];
    let repo = &a.backend.persistence().plans;
    for (server, new) in plans {
        let taken = repo.taken_subdirs().await.unwrap();
        let mut plan = BackupPlan::create(new, server, &taken, Timestamp::now()).unwrap();
        repo.save(&mut plan).await.unwrap();
    }
}

/// A group with an uploaded image, the servers, the tasks, every setting and a webhook.
async fn seed_everything(a: &Arka) {
    let group = a
        .backend
        .dispatch(input::<CreateServerGroup>(
            json!({ "name": "Producción", "color": { "kind": "palette", "color": "identity-4" } }),
        ))
        .await
        .unwrap();
    let image = a
        .backend
        .dispatch(UploadImage {
            bytes: PNG.to_vec(),
        })
        .await
        .unwrap();
    a.backend
        .dispatch(input::<SetServerGroupAppearance>(json!({
            "groupId": group.to_string(),
            "appearance": {
                "color": { "kind": "palette", "color": "identity-4" },
                "icon": { "kind": "image", "id": image.id },
            },
        })))
        .await
        .unwrap();
    let servers = seed_servers(a, Some(group)).await;
    seed_plans(a, &servers).await;
    // A destination on an SFTP server, with its password in the keychain.
    let nas = arka_domain::shared::DestinationId::new();
    a.secrets
        .insert(&format!("arka/{nas}/sftp/password"), "nas-pw");
    let mut destination = arka_domain::storage::Destination::add(
        nas,
        arka_domain::storage::DestinationName::new("NAS oficina").unwrap(),
        arka_domain::storage::DestinationKind::Sftp,
        arka_domain::storage::DestinationLocation::Remote {
            host: Host::parse("nas.example.com").unwrap(),
            access: Access::Sftp {
                port: Port::new(2222).unwrap(),
                user: user("arka"),
                auth: SshAuth::Password(r(&format!("arka/{nas}/sftp/password"))),
                host_key: fp(),
                jump: None,
            },
            root: RemotePath::new("/backups/arka").unwrap(),
        },
        Timestamp::now(),
    )
    .unwrap();
    arka_application::storage::ports::DestinationRepository::save(
        &*a.backend.persistence().destinations,
        &mut destination,
    )
    .await
    .unwrap();
    a.backend
        .update_settings(input::<UpdateSettings>(json!({
            "maxConcurrentRuns": 6,
            "maxRunsPerServer": 2,
            "defaultMinKeep": 2,
            "serverConcurrency": { servers[1].id().to_string(): 1 },
            "runLogRetentionDays": 45,
            "notifications": {
                "runFailed": true, "restoreFailed": false, "lowSpace": true,
                "hostKeyChanged": true, "verificationFailed": true, "runSucceeded": true,
            },
            "verification": {
                "enabled": true, "everyDays": 14, "windowStartHour": 22, "windowEndHour": 5,
            },
        })))
        .await
        .unwrap();
    a.backend
        .dispatch(SetWebhook {
            url: Some(SecretString::from(
                "https://hooks.example.com/services/T0K3N".to_owned(),
            )),
        })
        .await
        .unwrap();
}

async fn export(a: &Arka, secrets: SecretsModeInput) -> String {
    a.backend
        .ask(ExportConfig {
            selection: ConfigSelectionInput::everything(),
            secrets,
        })
        .await
        .unwrap()
        .xml
}

fn encrypt() -> SecretsModeInput {
    SecretsModeInput::Encrypt {
        password: SecretString::from(PASSWORD.to_owned()),
    }
}

async fn import(
    a: &Arka,
    xml: &str,
    password: Option<&str>,
) -> Result<arka_application::ops::dto::ImportResultDto, arka_application::AppError> {
    a.backend
        .import_config(ImportConfig {
            xml: xml.to_owned(),
            password: password.map(|p| SecretString::from(p.to_owned())),
            decisions: vec![],
            default_action: ImportActionDto::Replace,
        })
        .await
}

/// The document with ids, dates, paused state and ciphertexts replaced by what they mean:
/// names, and the plain secrets (opened with the password).
async fn meaning(xml: &str) -> ConfigDocument {
    let mut doc = XmlConfigCodec.decode(xml).unwrap();
    let seal = match &doc.sealed_key {
        Some(key) => Some(
            AgeConfigCipher::new()
                .open(key, &SecretString::from(PASSWORD.to_owned()))
                .await
                .unwrap(),
        ),
        None => None,
    };
    let open = |value: &mut Option<String>| {
        if let (Some(seal), Some(v)) = (&seal, value.as_ref()) {
            *value = Some(seal.open(v).unwrap().expose_secret().to_owned());
        }
    };
    let groups: HashMap<String, String> = doc
        .groups
        .iter()
        .map(|g| (g.id.clone(), g.name.clone()))
        .collect();
    let servers: HashMap<String, String> = doc
        .servers
        .iter()
        .map(|s| (s.id.clone(), s.name.clone()))
        .collect();
    let destinations: HashMap<String, String> = doc
        .destinations
        .iter()
        .map(|d| (d.id.clone(), d.name.clone()))
        .collect();
    doc.exported_at = None;
    doc.app_version = None;
    doc.sealed_key = doc.sealed_key.map(|_| "sealed".to_owned());
    for d in &mut doc.destinations {
        d.id = d.name.clone();
        if let Some(r) = &mut d.remote {
            for secret in &mut r.access.secrets {
                open(&mut secret.value);
            }
        }
        for secret in [
            d.s3.as_mut().and_then(|s| s.secret.as_mut()),
            d.webdav.as_mut().and_then(|w| w.secret.as_mut()),
        ]
        .into_iter()
        .flatten()
        {
            open(&mut secret.value);
        }
    }
    for g in &mut doc.groups {
        g.id = g.name.clone();
    }
    for s in &mut doc.servers {
        s.id = s.name.clone();
        s.group = s.group.as_ref().map(|g| groups[g].clone());
        for a in &mut s.accesses {
            for secret in &mut a.secrets {
                open(&mut secret.value);
            }
        }
    }
    for t in &mut doc.tasks {
        t.server = servers[&t.server].clone();
        t.id = format!("{}/{}", t.server, t.name);
        t.enabled = None;
        for target in &mut t.targets {
            target.destination = destinations[&target.destination].clone();
        }
    }
    if let Some(settings) = &mut doc.settings {
        for (server, _) in &mut settings.server_limits {
            *server = servers[server.as_str()].clone();
        }
        if let Some(n) = &mut settings.notifications
            && let Some(w) = &mut n.webhook
        {
            open(&mut w.value);
        }
    }
    doc.servers.sort_by(|a, b| a.name.cmp(&b.name));
    doc.destinations.sort_by(|a, b| a.name.cmp(&b.name));
    doc.tasks.sort_by(|a, b| a.id.cmp(&b.id));
    doc
}

/// Validates against the published schema when `xmllint` is installed (macOS has it).
fn validate_with_xsd(xml: &str, what: &str) {
    let Ok(out) = std::process::Command::new("xmllint")
        .arg("--version")
        .output()
    else {
        eprintln!("xmllint not found: the XSD check of {what} is skipped");
        return;
    };
    assert!(out.status.success() || !out.stderr.is_empty());
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("config.xml");
    std::fs::write(&file, xml).unwrap();
    let xsd = Path::new(env!("CARGO_MANIFEST_DIR")).join("../docs/schema/arka-config-1.xsd");
    let check = std::process::Command::new("xmllint")
        .args(["--noout", "--schema"])
        .arg(&xsd)
        .arg(&file)
        .output()
        .unwrap();
    assert!(
        check.status.success(),
        "{what} does not validate against the XSD:\n{}",
        String::from_utf8_lossy(&check.stderr)
    );
}

// --- Configuration XML ---------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_full_configuration_roundtrips_into_an_empty_arka() {
    let a = arka().await;
    seed_everything(&a).await;
    let xml = export(&a, encrypt()).await;
    validate_with_xsd(&xml, "the export with secrets");
    assert!(
        !xml.contains("mysql-pw") && !xml.contains("T0K3N"),
        "secrets travel sealed"
    );
    for kind in ["mysql", "postgres", "sftp", "ftp", "local", "docker"] {
        assert!(xml.contains(&format!("kind=\"{kind}\"")), "{kind}");
    }
    assert!(
        xml.contains("<tunnel ") && xml.contains("<image "),
        "tunnels and the image"
    );

    // Into an empty Arka.
    let b = arka().await;
    let preview = b
        .backend
        .ask(PreviewImport {
            xml: xml.clone(),
            password: None,
        })
        .await
        .unwrap();
    assert!(preview.encrypted && preview.needs_password);
    assert_eq!(preview.counts.invalid, 0, "{:?}", preview.items);
    assert_eq!(preview.counts.new, 1 + 4 + 1 + 5);
    let err = import(&b, &xml, Some("wrong password")).await.unwrap_err();
    assert_eq!(err.code(), "wrong_password");
    let err = b
        .backend
        .ask(PreviewImport {
            xml: xml.clone(),
            password: Some(SecretString::from("wrong password".to_owned())),
        })
        .await
        .unwrap_err();
    assert_eq!(err.code(), "wrong_password");
    assert!(
        b.backend
            .persistence()
            .servers
            .list()
            .await
            .unwrap()
            .is_empty(),
        "nothing yet"
    );

    let result = import(&b, &xml, Some(PASSWORD)).await.unwrap();
    assert_eq!(result.groups.created, 1);
    assert_eq!(result.servers.created, 4);
    assert_eq!(result.tasks.created, 5);
    assert_eq!(result.destinations.created, 1);
    assert_eq!(result.paused_tasks, 5);
    assert_eq!(result.images, 1);
    assert!(result.settings);
    assert!(
        result.missing_secrets.is_empty(),
        "{:?}",
        result.missing_secrets
    );
    let plans = b.backend.persistence().plans.list().await.unwrap();
    assert!(
        plans.iter().all(|p| !p.is_enabled()),
        "imported tasks are paused"
    );
    // The runtime follows the imported settings.
    assert_eq!(b.backend.executor().limits().max_concurrent_runs, 6);
    let settings = b.backend.persistence().settings.get().await.unwrap();
    assert_eq!(
        settings.webhook_display.as_deref(),
        Some("https://hooks.example.com/…")
    );

    // Export again: the same configuration.
    let again = export(&b, encrypt()).await;
    assert_eq!(meaning(&again).await, meaning(&xml).await);
    // And the secrets are in the keychain of B (under the new ids).
    let db = b
        .backend
        .persistence()
        .servers
        .find_by_name(&ServerName::new("db-01").unwrap())
        .await
        .unwrap()
        .unwrap();
    let tunnel = r(&format!("arka/{}/postgres/tunnel-passphrase", db.id()));
    assert_eq!(
        b.secrets.get(&tunnel).await.unwrap().expose_secret(),
        "bastion-phrase"
    );
    let nas = arka_application::storage::ports::DestinationRepository::find_by_name(
        &*b.backend.persistence().destinations,
        &arka_domain::storage::DestinationName::new("NAS oficina").unwrap(),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(
        b.secrets
            .get(&r(&format!("arka/{}/sftp/password", nas.id())))
            .await
            .unwrap()
            .expose_secret(),
        "nas-pw",
        "the password of a destination travels sealed too"
    );

    // An Arka that already has it all: conflicts everywhere, and replace keeps the ids.
    let preview = b
        .backend
        .ask(PreviewImport {
            xml: xml.clone(),
            password: None,
        })
        .await
        .unwrap();
    assert_eq!(preview.counts.new, 0);
    assert!(
        preview
            .items
            .iter()
            .all(|i| i.status == ImportStatusDto::Conflict)
    );
    let replaced = import(&b, &xml, Some(PASSWORD)).await.unwrap();
    assert_eq!(replaced.servers.replaced, 4);
    assert_eq!(replaced.destinations.replaced, 1);
    assert_eq!(b.backend.persistence().plans.list().await.unwrap().len(), 5);
    b.backend.shutdown().await;
    a.backend.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn without_secrets_the_import_reports_what_is_missing() {
    let a = arka().await;
    seed_everything(&a).await;
    let xml = export(&a, SecretsModeInput::Exclude).await;
    validate_with_xsd(&xml, "the export without secrets");
    assert!(!xml.contains("<encryption"));
    let b = arka().await;
    let preview = b
        .backend
        .ask(PreviewImport {
            xml: xml.clone(),
            password: None,
        })
        .await
        .unwrap();
    assert!(!preview.encrypted && !preview.needs_password);
    let result = import(&b, &xml, None).await.unwrap();
    let missing: Vec<String> = result
        .missing_secrets
        .iter()
        .map(|m| format!("{}:{:?}", m.server, m.access))
        .collect();
    assert_eq!(
        missing,
        vec![
            "web-01:Mysql",
            "web-01:Sftp",
            "db-01:Postgres",
            "db-01:Ftp",
            "docker-01:Ftp",
            "docker-01:Docker"
        ]
    );
    assert_eq!(result.missing_destination_secrets, vec!["NAS oficina"]);
    assert!(b.secrets.is_empty(), "nothing in the keychain");
    // Without secrets the meaning is the same but for the secrets themselves.
    let mut left = meaning(&export(&b, SecretsModeInput::Exclude).await).await;
    let mut right = meaning(&xml).await;
    for doc in [&mut left, &mut right] {
        doc.settings
            .as_mut()
            .unwrap()
            .notifications
            .as_mut()
            .unwrap()
            .webhook = None;
    }
    assert_eq!(left, right);
    b.backend.shutdown().await;
    a.backend.shutdown().await;
}

#[tokio::test]
async fn manipulated_files_are_refused() {
    let b = arka().await;
    let ns = "https://github.com/josAlba/Arka/config/1";
    let cases = [
        (
            format!(
                "<?xml version=\"1.0\"?><!DOCTYPE arka-config [<!ENTITY xxe SYSTEM \"file:///etc/passwd\">]>\
                 <arka-config xmlns=\"{ns}\" version=\"1\"><groups><group id=\"g\" name=\"&xxe;\"/></groups>\
                 <servers/><tasks/></arka-config>"
            ),
            "config_malformed",
        ),
        (
            format!(
                "<!DOCTYPE l [<!ENTITY a \"aaaa\"><!ENTITY b \"&a;&a;&a;&a;\">]>\
                 <arka-config xmlns=\"{ns}\" version=\"1\"><groups/><servers/><tasks/></arka-config>"
            ),
            "config_malformed",
        ),
        (
            format!(
                "<arka-config xmlns=\"{ns}\" version=\"1\"><groups><group id=\"g\" name=\"&nope;\"/>\
                 </groups><servers/><tasks/></arka-config>"
            ),
            "config_malformed",
        ),
        (
            format!("<arka-config xmlns=\"{ns}\" version=\"2\"><groups/></arka-config>"),
            "config_unsupported_version",
        ),
        (
            format!(
                "<arka-config xmlns=\"{ns}\" version=\"1\"><!--{}--></arka-config>",
                "x".repeat(21 * 1024 * 1024)
            ),
            "config_too_large",
        ),
        (
            "<html><body>hola</body></html>".to_owned(),
            "config_malformed",
        ),
    ];
    for (xml, code) in cases {
        let err = b
            .backend
            .ask(PreviewImport {
                xml: xml.clone(),
                password: None,
            })
            .await
            .unwrap_err();
        assert_eq!(err.code(), code, "{}", &xml[..xml.len().min(120)]);
        assert_eq!(import(&b, &xml, None).await.unwrap_err().code(), code);
    }
    assert!(
        b.backend
            .persistence()
            .servers
            .list()
            .await
            .unwrap()
            .is_empty()
    );
    b.backend.shutdown().await;
}

/// The file of version 1 kept in the repository: every future Arka imports it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_v1_fixture_still_imports() {
    let xml = include_str!("fixtures/arka-config-1.xml");
    validate_with_xsd(xml, "the v1 fixture");
    let b = arka().await;
    let preview = b
        .backend
        .ask(PreviewImport {
            xml: xml.to_owned(),
            password: None,
        })
        .await
        .unwrap();
    assert_eq!(preview.format_version, 1);
    assert_eq!(preview.counts.invalid, 0, "{:?}", preview.items);
    assert_eq!(preview.counts.new, 2 + 4 + 4);
    let result = import(&b, xml, None).await.unwrap();
    assert_eq!(result.groups.created, 2);
    assert_eq!(result.servers.created, 4);
    assert_eq!(result.tasks.created, 4);
    assert!(result.settings);
    let p = b.backend.persistence();
    let shop = p
        .plans
        .list()
        .await
        .unwrap()
        .into_iter()
        .find(|t| t.name().as_str() == "shop (MySQL)")
        .unwrap();
    assert_eq!(
        shop.repo_subdir().as_str(),
        "web-01/db-shop",
        "the folder of the file"
    );
    assert!(!shop.is_enabled());
    let settings = p.settings.get().await.unwrap();
    assert_eq!(settings.run_log_retention_days, 60);
    assert_eq!(
        settings
            .server_concurrency
            .values()
            .copied()
            .collect::<Vec<_>>(),
        vec![2]
    );
    let web = p
        .servers
        .find_by_name(&ServerName::new("web-01").unwrap())
        .await
        .unwrap()
        .unwrap();
    assert!(
        matches!(
            web.access(arka_domain::inventory::AccessKind::Sftp),
            Some(Access::Sftp {
                host_key: Some(_),
                ..
            })
        ),
        "the trusted host key is kept (TOFU checks it again)"
    );
    assert_eq!(web.tags().len(), 2);
    b.backend.shutdown().await;
}

/// The file with destinations, scripts, conditions and a pen drive «Al conectarlo»: it
/// imports, and what this Arka exports from it imports again into another Arka as the same.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_v1_storage_fixture_imports_and_roundtrips() {
    use arka_application::daily::ports::DailyStore;
    use arka_application::storage::ports::DestinationRepository;
    let xml = include_str!("fixtures/arka-config-1-storage.xml");
    validate_with_xsd(xml, "the v1 storage fixture");
    let b = arka().await;
    let preview = b
        .backend
        .ask(PreviewImport {
            xml: xml.to_owned(),
            password: None,
        })
        .await
        .unwrap();
    assert_eq!(preview.counts.invalid, 0, "{:?}", preview.items);
    assert_eq!(preview.counts.new, 2 + 4 + 2, "Este Mac is not an item");
    let result = import(&b, xml, None).await.unwrap();
    assert_eq!(result.servers.created, 2);
    assert_eq!(result.destinations.created, 4);
    assert_eq!(result.tasks.created, 2);
    assert!(result.settings);
    assert_eq!(
        result.missing_destination_secrets,
        vec!["NAS oficina", "R2 offsite", "Nextcloud"]
    );
    let p = b.backend.persistence();
    let destinations = p.destinations.list().await.unwrap();
    assert_eq!(destinations.len(), 5);
    let mac = destinations.iter().find(|d| d.is_default()).unwrap();
    assert_eq!(mac.name().as_str(), "Mac mini", "its name and quota travel");
    assert!(mac.quota().is_some());
    let usb = destinations
        .iter()
        .find(|d| d.name().as_str() == "Pendrive azul")
        .unwrap();
    assert_eq!(usb.encryption().unwrap().key.as_str(), "ab12cd34ef56ab78");
    assert!(
        !destinations
            .iter()
            .find(|d| d.name().as_str() == "R2 offsite")
            .unwrap()
            .is_enabled()
    );
    let plans = p.plans.list().await.unwrap();
    let www = plans.iter().find(|t| t.name().as_str() == "www").unwrap();
    assert_eq!(www.targets().len(), 4);
    assert!(www.targets().contains(usb.id()));
    assert!(!www.options().hooks().is_empty());
    assert!(www.options().conditions().unwrap().ac_power_only());
    let photos = plans.iter().find(|t| t.name().as_str() == "fotos").unwrap();
    assert!(photos.schedule().is_when_connected());
    assert!(photos.source().volume().is_some());
    let daily = arka_infrastructure::daily::SqliteDailyStore::new(p.db.clone())
        .settings()
        .await
        .unwrap();
    assert!(daily.conditions.avoid_metered() && daily.wake_for_copies);

    // What B exports validates and is the same configuration once imported into C.
    let again = export(&b, SecretsModeInput::Exclude).await;
    validate_with_xsd(&again, "the export with destinations");
    let c = arka().await;
    let result = import(&c, &again, None).await.unwrap();
    assert_eq!(result.destinations.created, 4);
    let third = export(&c, SecretsModeInput::Exclude).await;
    assert_eq!(meaning(&third).await, meaning(&again).await);
    c.backend.shutdown().await;
    b.backend.shutdown().await;
}

// --- RebuildCatalog and verification -------------------------------------------------------

/// A Local server with a files task over `site`, and `copies` successful copies.
async fn local_backups(a: &Arka, site: &Path, copies: usize) -> String {
    let server_id = a
        .backend
        .dispatch(input::<arka_application::commands::RegisterServer>(json!({
            "name": "mac-local", "host": "localhost", "accesses": [{ "kind": "local" }],
        })))
        .await
        .unwrap()
        .to_string();
    let plan_id = a
        .backend
        .dispatch(input::<CreatePlan>(json!({
            "serverId": server_id,
            "name": "site",
            "source": { "kind": "files", "access": "local", "root": site.to_string_lossy() },
            "schedule": { "type": "manual" },
            "retention": { "minKeep": 1 },
        })))
        .await
        .unwrap()
        .to_string();
    for i in 0..copies {
        std::fs::write(site.join(format!("file-{i}.txt")), format!("contenido {i}")).unwrap();
        let run = a
            .backend
            .dispatch(RunPlanNow {
                plan_id: plan_id.clone(),
                trigger: None,
            })
            .await
            .unwrap()
            .to_string();
        let state = eventually("the copy", 60, || async {
            let detail = a
                .backend
                .ask(GetRunDetail {
                    run_id: run.clone(),
                })
                .await
                .ok()?;
            matches!(detail.state, RunStateDto::Succeeded | RunStateDto::Failed)
                .then_some(detail.state)
        })
        .await;
        assert_eq!(state, RunStateDto::Succeeded);
        eventually("the executor to be idle", 30, || async {
            a.backend.executor().active_runs().is_empty().then_some(())
        })
        .await;
        // Version names are timestamps to the second.
        tokio::time::sleep(Duration::from_millis(1100)).await;
    }
    plan_id
}

async fn versions(a: &Arka) -> Vec<arka_application::dto::VersionDto> {
    a.backend
        .ask(ListVersions {
            filter: VersionFilterInput::default(),
            page: arka_application::ports::PageRequest {
                page: 0,
                page_size: 100,
            },
        })
        .await
        .unwrap()
        .items
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_registry_is_rebuilt_from_indexes_and_from_manifests() {
    let site = tempfile::tempdir().unwrap();
    let a = arka().await;
    local_backups(&a, site.path(), 2).await;
    let repo = a.backend.storage().config().root.clone();
    let xml = export(&a, SecretsModeInput::Exclude).await;
    a.backend.shutdown().await;

    // arka.db lost: a new Arka on the same repository.
    let rebuild = |index: bool| {
        let (xml, repo) = (xml.clone(), repo.clone());
        async move {
            let c = arka().await;
            c.backend
                .update_settings(UpdateSettings {
                    repository_root: Some(repo.to_string_lossy().into_owned()),
                    ..Default::default()
                })
                .await
                .unwrap();
            import(&c, &xml, None).await.unwrap();
            let preview = c.backend.ask(PreviewRebuildCatalog).await.unwrap();
            assert_eq!(preview.to_add.len(), 2, "{preview:?}");
            let source = if index {
                RebuildSourceDto::Index
            } else {
                RebuildSourceDto::Manifest
            };
            assert!(
                preview.to_add.iter().all(|e| e.source == source),
                "{preview:?}"
            );
            assert!(preview.unassigned.is_empty() && preview.unreadable.is_empty());
            let done = c.backend.dispatch(RebuildCatalog).await.unwrap();
            assert_eq!(done.added, 2);
            let listed = eventually("the rebuilt versions", 30, || async {
                let v = versions(&c).await;
                (v.len() == 2).then_some(v)
            })
            .await;
            assert!(
                listed
                    .iter()
                    .all(|v| v.status == VersionStatusDto::Available)
            );
            // Idempotent.
            let again = c.backend.dispatch(RebuildCatalog).await.unwrap();
            assert_eq!((again.added, again.marked_missing), (0, 0));
            c
        }
    };
    let c = rebuild(true).await;
    // A file that disappears is marked missing.
    let file = versions(&c).await[0].file.clone();
    let zip = arka_infrastructure::repository::native_join(&repo, &file);
    let bytes = std::fs::read(&zip).unwrap();
    std::fs::remove_file(&zip).unwrap();
    let preview = c.backend.ask(PreviewRebuildCatalog).await.unwrap();
    assert_eq!(preview.to_mark_missing.len(), 1);
    assert_eq!(
        c.backend
            .dispatch(RebuildCatalog)
            .await
            .unwrap()
            .marked_missing,
        1
    );
    // And recovered when it comes back.
    std::fs::write(&zip, bytes).unwrap();
    assert_eq!(
        c.backend.dispatch(RebuildCatalog).await.unwrap().recovered,
        1
    );
    c.backend.shutdown().await;

    // Without the sidecar indexes: from the manifests and the .sha256.
    for entry in walk(&repo) {
        if entry.to_string_lossy().ends_with(".index.sqlite") {
            std::fs::remove_file(entry).unwrap();
        }
    }
    let d = rebuild(false).await;
    d.backend.shutdown().await;
}

fn walk(dir: &Path) -> Vec<std::path::PathBuf> {
    let mut out = Vec::new();
    for entry in std::fs::read_dir(dir).unwrap().flatten() {
        let path = entry.path();
        if path.is_dir() {
            out.extend(walk(&path));
        } else {
            out.push(path);
        }
    }
    out
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn verification_finds_one_changed_byte_and_a_missing_file_at_once() {
    let site = tempfile::tempdir().unwrap();
    let a = arka().await;
    let plan_id = local_backups(&a, site.path(), 3).await;
    let listed = eventually("three versions", 30, || async {
        let v = versions(&a).await;
        (v.len() == 3).then_some(v)
    })
    .await;
    let root = a.backend.storage().config().root.clone();
    // One byte changed in the first, the second deleted, the third intact.
    let corrupt = arka_infrastructure::repository::native_join(&root, &listed[0].file);
    let mut bytes = std::fs::read(&corrupt).unwrap();
    let middle = bytes.len() / 2;
    bytes[middle] ^= 0x01;
    std::fs::write(&corrupt, bytes).unwrap();
    std::fs::remove_file(arka_infrastructure::repository::native_join(
        &root,
        &listed[1].file,
    ))
    .unwrap();
    // Several verifications at once (and twice each) on the multi-thread runtime.
    let backend = Arc::new(a.backend);
    let mut tasks = Vec::new();
    for _ in 0..2 {
        for v in &listed {
            let (backend, id) = (backend.clone(), v.id.clone());
            tasks.push(tokio::spawn(async move {
                backend
                    .dispatch(VerifyVersion {
                        version_id: id.clone(),
                    })
                    .await
                    .map(|r| (id, r.status))
            }));
        }
    }
    let mut results = HashMap::new();
    for task in tasks {
        let (id, status) = task.await.unwrap().unwrap();
        results.insert(id, status);
    }
    assert_eq!(results[&listed[0].id], VersionStatusDto::Corrupt);
    assert_eq!(results[&listed[1].id], VersionStatusDto::Missing);
    assert_eq!(results[&listed[2].id], VersionStatusDto::Available);
    // The registry, the schematic and the notifications show it.
    let resource = eventually("the warning on the line", 30, || async {
        let schematic = backend.ask(GetSchematic).await.ok()?;
        let r = schematic.resources.into_iter().find(|r| r.id == plan_id)?;
        (r.damaged_versions == 2).then_some(r)
    })
    .await;
    assert_eq!(resource.line_state, LineState::Warning);
    eventually("the notifications", 30, || async {
        let shown = a
            .emitter
            .events()
            .into_iter()
            .filter(|e| matches!(e, UiEvent::AppNotification(n) if n.title.starts_with("Versión")))
            .count();
        (shown >= 1).then_some(())
    })
    .await;
    assert!(a.emitter.count(APP_NOTIFICATION) >= 1);
    // "Verificar todo ahora" runs the pass in the background. A previous pass may still
    // be running on a slow runner; in that case the request is refused but the pass will
    // finish and publish the same result.
    if !backend.ops().start_verification() {
        let running = backend
            .ask(arka_application::ops::queries::GetVerificationStatus)
            .await
            .unwrap();
        assert!(
            running.running,
            "verification refused without a pass in flight"
        );
    }
    eventually("the pass", 60, || async {
        let s = backend
            .ask(arka_application::ops::queries::GetVerificationStatus)
            .await
            .ok()?;
        (!s.running && s.last_pass_at.is_some()).then_some(())
    })
    .await;
    backend.shutdown().await;
    let _ = a.secrets;
}
