//! Export → import with the fakes (the real XML, age and SQLite round trip is in
//! `app/tests/config_roundtrip.rs`): selection, secrets, conflicts and decisions, invalid
//! items, wrong password and all-or-nothing.

use arka_domain::inventory::{
    Access, FtpSecurity, Host, HostKeyFingerprint, KeyFilePath, Port, SecretRef, ServerName,
    SftpJump, SshAuth, SshTunnel, TlsMode, Username,
};
use arka_domain::shared::{Appearance, IconRef, IdentityColor, PaletteColor};
use futures::executor::block_on;
use pretty_assertions::assert_eq;
use secrecy::SecretString;

use crate::ops::commands::ImportConfig;
use crate::ops::config::ConfigDocument;
use crate::ops::dto::{
    ConfigSelectionInput, ImportActionDto, ImportDecisionInput, ImportItemKindDto, ImportStatusDto,
};
use crate::ops::queries::{ExportConfig, PreviewImport, SecretsModeInput};
use crate::ops::testing::OpsFakes;
use crate::ports::{PlanRepository, ServerGroupRepository, ServerRepository};
use crate::testing::{FINGERPRINT, TestEnv, mysql_access};

fn plans(env: &TestEnv) -> Vec<arka_domain::tasks::BackupPlan> {
    block_on(env.plans.list()).unwrap()
}

fn pw(p: &str) -> SecretString {
    SecretString::from(p.to_owned())
}

/// A server with a tunnelled PostgreSQL and an FTPS access, in a group with an image.
fn seed(env: &TestEnv) {
    let group = env.seed_group("Producción");
    let image = env.seed_image(b"\x89PNG\r\n\x1a\n fake image");
    let mut g = env.group(group.id()).unwrap();
    g.set_appearance(
        Appearance::new(
            Some(IdentityColor::Palette(PaletteColor::Identity3)),
            Some(IconRef::Image(image)),
        ),
        env.clock.now(),
    );
    g.pull_events();
    block_on(env.server_groups.save(&mut g)).unwrap();
    let mut web = env.seed_server("web-01", vec![mysql_access()]);
    env.seed_membership(&mut web, Some(group.id()));
    env.secrets.insert("arka/web-01/mysql", "mysql-pw");
    env.seed_db_plan(&web, "shop");
    let pg = Access::Postgres {
        port: Port::POSTGRES,
        user: Username::new("pg").unwrap(),
        secret: SecretRef::new("k/pg").unwrap(),
        tls: TlsMode::Required,
        tunnel: Some(SshTunnel::new(
            arka_domain::inventory::Host::parse("bastion.example.com").unwrap(),
            Port::SSH,
            Username::new("jump").unwrap(),
            SshAuth::PrivateKey {
                path: KeyFilePath::new("~/.ssh/id_ed25519").unwrap(),
                passphrase: Some(SecretRef::new("k/tunnel").unwrap()),
            },
            Some(HostKeyFingerprint::new(FINGERPRINT).unwrap()),
        )),
        certificate: None,
    };
    let ftp = Access::Ftp {
        port: Port::new(990).unwrap(),
        user: Username::new("web").unwrap(),
        secret: SecretRef::new("k/ftp").unwrap(),
        security: FtpSecurity::ImplicitTls,
        certificate: Some(HostKeyFingerprint::new(FINGERPRINT).unwrap()),
    };
    env.seed_server("db-01", vec![pg, ftp]);
    env.secrets.insert("k/pg", "pg-pw");
    env.secrets.insert("k/tunnel", "tunnel-phrase");
    env.secrets.insert("k/ftp", "ftp-pw");
}

fn export(env: &TestEnv, ops: &OpsFakes, secrets: SecretsModeInput) -> String {
    block_on(ops.queries(env).ask(ExportConfig {
        selection: ConfigSelectionInput::everything(),
        secrets,
    }))
    .unwrap()
    .xml
}

fn import(
    env: &TestEnv,
    ops: &OpsFakes,
    xml: &str,
    password: Option<&str>,
    default: ImportActionDto,
) -> Result<crate::ops::dto::ImportResultDto, crate::AppError> {
    block_on(ops.commands(env).dispatch(ImportConfig {
        xml: xml.to_owned(),
        password: password.map(pw),
        decisions: vec![],
        default_action: default,
    }))
}

/// The document without what changes from one Arka to another (ids, dates, paused tasks).
fn normalise(mut doc: ConfigDocument) -> ConfigDocument {
    let groups: std::collections::HashMap<String, String> = doc
        .groups
        .iter()
        .map(|g| (g.id.clone(), g.name.clone()))
        .collect();
    let servers: std::collections::HashMap<String, String> = doc
        .servers
        .iter()
        .map(|s| (s.id.clone(), s.name.clone()))
        .collect();
    doc.exported_at = None;
    for g in &mut doc.groups {
        g.id = g.name.clone();
    }
    for s in &mut doc.servers {
        s.id = s.name.clone();
        s.group = s.group.as_ref().map(|g| groups[g].clone());
    }
    for t in &mut doc.tasks {
        t.server = servers[&t.server].clone();
        t.id = format!("{}/{}", t.server, t.name);
        t.enabled = None;
    }
    if let Some(s) = &mut doc.settings {
        for (server, _) in &mut s.server_limits {
            *server = servers[server.as_str()].clone();
        }
    }
    doc
}

#[test]
fn roundtrip_into_an_empty_arka_with_secrets() {
    let (a, b) = (TestEnv::new(), TestEnv::new());
    let ops = OpsFakes::new();
    seed(&a);
    let xml = export(
        &a,
        &ops,
        SecretsModeInput::Encrypt {
            password: pw("correct horse battery staple"),
        },
    );
    let original = ops.codec.last().unwrap();
    assert!(original.sealed_key.is_some());
    assert_eq!(
        original.images.len(),
        1,
        "the image of the group is embedded"
    );

    let preview = block_on(ops.queries(&b).ask(PreviewImport {
        xml: xml.clone(),
        password: None,
    }))
    .unwrap();
    assert!(preview.encrypted && preview.needs_password);
    assert_eq!(preview.counts.new, 4, "group, 2 servers and the task");
    assert_eq!(preview.counts.conflicts, 1, "the settings always exist");
    assert_eq!(preview.counts.invalid, 0);

    let err = import(&b, &ops, &xml, None, ImportActionDto::Replace).unwrap_err();
    assert_eq!(err.code(), "password_required");
    let err = import(&b, &ops, &xml, Some("wrong"), ImportActionDto::Replace).unwrap_err();
    assert_eq!(err.code(), "wrong_password");
    assert!(b.servers.all().is_empty(), "nothing imported");

    let result = import(
        &b,
        &ops,
        &xml,
        Some("correct horse battery staple"),
        ImportActionDto::Replace,
    )
    .unwrap();
    assert_eq!(result.servers.created, 2);
    assert_eq!(result.tasks.created, 1, "shop (db-01 has no task)");
    assert_eq!(result.paused_tasks, 1);
    assert_eq!(result.images, 1);
    assert!(result.settings);
    assert!(result.missing_secrets.is_empty());
    assert!(
        plans(&b).iter().all(|p| !p.is_enabled()),
        "imported tasks are paused"
    );
    // The secrets are in the keychain of the new Arka, under the new ids.
    let db = block_on(b.servers.find_by_name(&ServerName::new("db-01").unwrap()))
        .unwrap()
        .unwrap();
    assert_eq!(
        b.secrets
            .get_sync(&format!("arka/{}/postgres/tunnel-passphrase", db.id()))
            .as_deref(),
        Some("tunnel-phrase")
    );
    assert_eq!(
        b.secrets
            .get_sync(&format!("arka/{}/ftp/password", db.id()))
            .as_deref(),
        Some("ftp-pw")
    );

    // Export again from B: identical but for ids, dates and the paused state.
    let _ = export(
        &b,
        &ops,
        SecretsModeInput::Encrypt {
            password: pw("correct horse battery staple"),
        },
    );
    let again = ops.codec.last().unwrap();
    let mut left = normalise(original);
    let mut right = normalise(again);
    // The references of the secrets differ (new ids): compare what is sealed, not where.
    for doc in [&mut left, &mut right] {
        for s in &mut doc.servers {
            for a in &mut s.accesses {
                for secret in &mut a.secrets {
                    secret.value = secret
                        .value
                        .as_ref()
                        .map(|v| v.rsplit(':').next().unwrap().to_owned());
                }
            }
        }
    }
    assert_eq!(left, right);
    assert_eq!(ops.activity.keys(), vec!["config.imported"]);
}

#[test]
fn without_secrets_the_accesses_lack_their_password() {
    let (a, b) = (TestEnv::new(), TestEnv::new());
    let ops = OpsFakes::new();
    seed(&a);
    let xml = export(&a, &ops, SecretsModeInput::Exclude);
    let doc = ops.codec.last().unwrap();
    assert!(doc.sealed_key.is_none());
    assert!(
        doc.servers
            .iter()
            .flat_map(|s| &s.accesses)
            .flat_map(|a| &a.secrets)
            .all(|s| s.value.is_none()),
        "no secret travels"
    );
    let result = import(&b, &ops, &xml, None, ImportActionDto::Skip).unwrap();
    assert!(!result.settings, "skip leaves the settings as they are");
    let missing: Vec<_> = result
        .missing_secrets
        .iter()
        .map(|m| format!("{}:{:?}", m.server, m.access))
        .collect();
    assert_eq!(missing, vec!["web-01:Mysql", "db-01:Postgres", "db-01:Ftp"]);
    assert!(b.secrets.is_empty());
}

#[test]
fn conflicts_follow_the_decisions() {
    let env = TestEnv::new();
    let ops = OpsFakes::new();
    seed(&env);
    let xml = export(&env, &ops, SecretsModeInput::Exclude);
    let preview = block_on(ops.queries(&env).ask(PreviewImport {
        xml: xml.clone(),
        password: None,
    }))
    .unwrap();
    assert_eq!(preview.counts.new, 0);
    assert_eq!(preview.counts.conflicts, 5);
    let web = preview
        .items
        .iter()
        .find(|i| i.kind == ImportItemKindDto::Server && i.name == "web-01")
        .unwrap();
    assert_eq!(web.status, ImportStatusDto::Conflict);
    assert_eq!(web.existing.as_deref(), Some("web-01"));
    assert_eq!(web.parent.as_deref(), Some("Producción"));

    // web-01 as a copy, the rest skipped.
    let result = block_on(ops.commands(&env).dispatch(ImportConfig {
        xml: xml.clone(),
        password: None,
        decisions: vec![ImportDecisionInput {
            key: web.key.clone(),
            action: ImportActionDto::Copy,
        }],
        default_action: ImportActionDto::Skip,
    }))
    .unwrap();
    assert_eq!(result.servers.copied, 1);
    assert_eq!(result.servers.skipped, 1);
    assert_eq!(result.groups.skipped, 1);
    // The task follows its (copied) server: a new task there, paused.
    assert_eq!(result.tasks.created, 1);
    let copy = block_on(
        env.servers
            .find_by_name(&ServerName::new("web-01 (2)").unwrap()),
    )
    .unwrap()
    .expect("the copy");
    assert_eq!(
        block_on(env.plans.list_by_server(copy.id())).unwrap().len(),
        1
    );
    assert_eq!(
        copy.group(),
        env.servers
            .all()
            .iter()
            .find(|s| s.name().as_str() == "web-01")
            .unwrap()
            .group()
    );

    // Replace keeps the ids and the state of the existing items.
    let before = plans(&env).len();
    let result = import(&env, &ops, &xml, None, ImportActionDto::Replace).unwrap();
    assert_eq!(result.servers.replaced, 2);
    assert_eq!(result.tasks.replaced, 1);
    assert_eq!(plans(&env).len(), before, "nothing new");

    // An unknown key is refused.
    let err = block_on(ops.commands(&env).dispatch(ImportConfig {
        xml,
        password: None,
        decisions: vec![ImportDecisionInput {
            key: "server:nope".into(),
            action: ImportActionDto::Copy,
        }],
        default_action: ImportActionDto::Skip,
    }))
    .unwrap_err();
    assert_eq!(err.code(), "not_found");
}

#[test]
fn invalid_items_are_reported_and_skipped() {
    let (a, b) = (TestEnv::new(), TestEnv::new());
    let ops = OpsFakes::new();
    seed(&a);
    let _ = export(&a, &ops, SecretsModeInput::Exclude);
    let mut doc = ops.codec.last().unwrap();
    // A hand-edited file: a bad port and a task whose server is not in the file.
    doc.servers[1].accesses[0].port = Some("99999".into());
    doc.tasks[0].server = "unknown".into();
    let xml = ops.codec.put(doc);
    let preview = block_on(ops.queries(&b).ask(PreviewImport {
        xml: xml.clone(),
        password: None,
    }))
    .unwrap();
    let invalid: Vec<_> = preview
        .items
        .iter()
        .filter(|i| i.status == ImportStatusDto::Invalid)
        .map(|i| (i.name.clone(), i.reason.clone().unwrap()))
        .collect();
    assert_eq!(invalid.len(), 2, "{invalid:?}");
    assert!(invalid[0].1.contains("port"), "{}", invalid[0].1);
    let result = import(&b, &ops, &xml, None, ImportActionDto::Skip).unwrap();
    assert_eq!(result.servers.created, 1);
    assert_eq!(result.servers.skipped, 1);
    assert_eq!(result.tasks.skipped, 1);

    // Not a document at all.
    let err = import(&b, &ops, "<nope/>", None, ImportActionDto::Skip).unwrap_err();
    assert_eq!(err.code(), "config_malformed");
}

#[test]
fn a_selection_brings_what_it_needs() {
    let env = TestEnv::new();
    let ops = OpsFakes::new();
    seed(&env);
    let shop = plans(&env).into_iter().next().unwrap();
    let dto = block_on(ops.queries(&env).ask(ExportConfig {
        selection: ConfigSelectionInput {
            all: false,
            group_ids: vec![],
            server_ids: vec![],
            plan_ids: vec![shop.id().to_string()],
            destination_ids: vec![],
            settings: false,
        },
        secrets: SecretsModeInput::Exclude,
    }))
    .unwrap();
    assert_eq!(dto.counts.tasks, 1);
    assert_eq!(dto.counts.servers, 1, "its server");
    assert_eq!(dto.counts.groups, 1, "and its group");
    assert_eq!(dto.counts.destinations, 1, "and its destination (Este Mac)");
    assert!(!dto.counts.settings);
    assert!(dto.file_name.starts_with("arka-config-") && dto.file_name.ends_with(".xml"));
    let err = block_on(ops.queries(&env).ask(ExportConfig {
        selection: ConfigSelectionInput::everything(),
        secrets: SecretsModeInput::Encrypt {
            password: pw("short"),
        },
    }))
    .unwrap_err();
    assert_eq!(err.code(), "validation");
    // The policy of the destinations: 12 characters and strength 3.
    for weak in ["correct horse", "abcdefghijkl", "aaaaaaaaaaaaaaaa"] {
        let err = block_on(ops.queries(&env).ask(ExportConfig {
            selection: ConfigSelectionInput::everything(),
            secrets: SecretsModeInput::Encrypt { password: pw(weak) },
        }))
        .unwrap_err();
        assert_eq!(
            err.message_key(),
            "errors.validation.weakPassword",
            "{weak}"
        );
    }
    assert!(
        block_on(ops.queries(&env).ask(ExportConfig {
            selection: ConfigSelectionInput::everything(),
            secrets: SecretsModeInput::Encrypt {
                password: pw("Tr0mbón-azul-42")
            },
        }))
        .is_ok()
    );
}

#[test]
fn a_tunnel_through_the_server_with_the_sftp_login_survives_the_roundtrip() {
    let (a, b) = (TestEnv::new(), TestEnv::new());
    let ops = OpsFakes::new();
    let tunnel = SshTunnel::build(
        arka_domain::inventory::TunnelHost::SameServer,
        arka_domain::inventory::TunnelLogin::SftpCredentials,
        Some(arka_domain::inventory::Host::parse("10.0.0.5").unwrap()),
    )
    .unwrap();
    let mysql = Access::MySql {
        port: Port::MYSQL,
        user: Username::new("backup").unwrap(),
        secret: SecretRef::new("k/mysql").unwrap(),
        tls: TlsMode::Preferred,
        tunnel: Some(tunnel.clone()),
        certificate: None,
    };
    a.seed_server("web-01", vec![mysql, crate::testing::sftp_access(None)]);
    let xml = export(&a, &ops, SecretsModeInput::Exclude);
    let doc = ops.codec.last().unwrap();
    let node = doc.servers[0]
        .accesses
        .iter()
        .find(|n| n.kind == "mysql")
        .unwrap();
    let t = node.tunnel.as_ref().unwrap();
    assert_eq!(t.via.as_deref(), Some("server"));
    assert_eq!(t.credentials.as_deref(), Some("sftp"));
    assert_eq!((t.host.as_deref(), t.user.as_deref()), (None, None));
    import(&b, &ops, &xml, None, ImportActionDto::Replace).unwrap();
    let imported = b.servers.all();
    let stored = imported[0]
        .access(arka_domain::inventory::AccessKind::MySql)
        .unwrap();
    assert_eq!(stored.tunnel(), Some(&tunnel));
}

// --- Destinations, scripts and run conditions ------------------------------------------------

mod storage {
    use std::collections::HashMap;
    use std::num::NonZeroU32;
    use std::time::Duration;

    use arka_domain::inventory::{
        Access, AccessKind, Host, HostKeyFingerprint, Port, SecretRef, SshAuth, Username,
    };
    use arka_domain::shared::{ByteSize, DestinationId};
    use arka_domain::storage::{
        AccessKeyId, AgeRecipient, BucketName, Destination, DestinationKind, DestinationLocation,
        DestinationName, DestinationQuota, HttpsUrl, KeyId, QuotaPolicy, RelativePath, S3Provider,
        S3Region, THIS_MAC_DESTINATION, VolumeUuid,
    };
    use arka_domain::tasks::{
        BackupOptions, HookCommand, HookFailurePolicy, HookStage, MisfirePolicy, NewPlan,
        PlanHooks, PlanName, PlanTarget, PlanTargets, RemotePath, RetentionPolicy, RunConditions,
        Schedule, ScheduleInterval, Source, VolumeRef,
    };
    use arka_time::Timestamp;
    use futures::executor::block_on;
    use pretty_assertions::assert_eq;

    use super::{export, import, normalise, pw};
    use crate::daily::ports::DailyStore;
    use crate::ops::config::ConfigDocument;
    use crate::ops::dto::{ImportActionDto, ImportItemKindDto, ImportStatusDto};
    use crate::ops::queries::{PreviewImport, SecretsModeInput};
    use crate::ops::testing::OpsFakes;
    use crate::ports::PlanRepository;
    use crate::storage::ports::DestinationRepository;
    use crate::testing::{FINGERPRINT, TestEnv, sftp_access};

    const RECIPIENT: &str = "age1qyqszqgpqyqszqgpqyqszqgpqyqszqgpqyqszqgpqyqszqgpqyqs3290gq";

    /// Another Arka: its own destinations and settings, the same fake codec and cipher.
    fn other(ops: &OpsFakes) -> OpsFakes {
        OpsFakes {
            codec: ops.codec.clone(),
            cipher: ops.cipher.clone(),
            ..OpsFakes::new()
        }
    }

    fn encrypt() -> SecretsModeInput {
        SecretsModeInput::Encrypt {
            password: pw("correct horse battery staple"),
        }
    }

    fn usb_location(uuid: &str) -> DestinationLocation {
        DestinationLocation::Volume {
            volume: VolumeUuid::new(uuid).unwrap(),
            root: RelativePath::new("Arka").unwrap(),
            share: None,
        }
    }

    /// A pen drive that encrypts and has a quota, an SFTP server and a disabled S3 bucket,
    /// with their secrets in the keychain.
    fn seed_destinations(env: &TestEnv, ops: &OpsFakes) -> (DestinationId, DestinationId) {
        let now = env.clock.now();
        let usb_id = DestinationId::new();
        let mut usb = Destination::add(
            usb_id,
            DestinationName::new("Pendrive azul").unwrap(),
            DestinationKind::UsbStick,
            usb_location("1234-ABCD"),
            now,
        )
        .unwrap();
        usb.enable_encryption(
            AgeRecipient::new(RECIPIENT).unwrap(),
            KeyId::new("ab12cd34ef56ab78").unwrap(),
            vec![(
                KeyId::new("0011223344556677").unwrap(),
                AgeRecipient::new(RECIPIENT.replace("qyqs3", "qyqs4")).unwrap(),
            )],
            now,
        )
        .unwrap();
        usb.set_quota(
            Some(
                DestinationQuota::new(ByteSize::new(500_000_000_000), QuotaPolicy::StopAndWarn, 80)
                    .unwrap(),
            ),
            now,
        )
        .unwrap();
        ops.destinations.insert(usb);

        let nas_id = DestinationId::new();
        let nas_ref = format!("arka/{nas_id}/sftp/password");
        let nas = Destination::add(
            nas_id,
            DestinationName::new("NAS oficina").unwrap(),
            DestinationKind::Sftp,
            DestinationLocation::Remote {
                host: Host::parse("nas.example.com").unwrap(),
                access: Access::Sftp {
                    port: Port::new(2222).unwrap(),
                    user: Username::new("arka").unwrap(),
                    auth: SshAuth::Password(SecretRef::new(&nas_ref).unwrap()),
                    host_key: Some(HostKeyFingerprint::new(FINGERPRINT).unwrap()),
                    jump: None,
                },
                root: RemotePath::new("/backups/arka").unwrap(),
            },
            now,
        )
        .unwrap();
        env.secrets.insert(&nas_ref, "nas-pw");
        ops.destinations.insert(nas);

        let s3_id = DestinationId::new();
        let s3_ref = format!("arka/{s3_id}/s3/secret");
        let mut s3 = Destination::add(
            s3_id,
            DestinationName::new("R2 offsite").unwrap(),
            DestinationKind::S3Compatible,
            DestinationLocation::S3 {
                provider: S3Provider::CloudflareR2,
                endpoint: Some(HttpsUrl::new("https://acc.r2.cloudflarestorage.com").unwrap()),
                region: S3Region::new("auto").unwrap(),
                bucket: BucketName::new("arka-backups").unwrap(),
                prefix: RelativePath::new("copias").unwrap(),
                path_style: false,
                access_key: AccessKeyId::new("AKIAEXAMPLE").unwrap(),
                secret: SecretRef::new(&s3_ref).unwrap(),
            },
            now,
        )
        .unwrap();
        s3.set_enabled(false, now).unwrap();
        env.secrets.insert(&s3_ref, "s3-secret");
        ops.destinations.insert(s3);
        (usb_id, nas_id)
    }

    /// A files task with destinations, scripts and its own conditions; a task «Al
    /// conectarlo» of a pen drive; and the general conditions.
    fn seed(env: &TestEnv, ops: &OpsFakes) {
        let (usb, nas) = seed_destinations(env, ops);
        let now = env.clock.now();
        let web = env.seed_server("web-01", vec![sftp_access(Some(FINGERPRINT))]);
        let mut www = env.seed_files_plan(&web, "/var/www");
        let hooks = PlanHooks {
            before: Some(
                HookCommand::new(
                    HookStage::Before,
                    "/usr/local/bin/maintenance",
                    vec!["on".into(), "{plan} now".into()],
                    Duration::from_secs(90),
                    HookFailurePolicy::AbortRun,
                )
                .unwrap(),
            ),
            after: Some(
                HookCommand::new(
                    HookStage::After,
                    "/usr/local/bin/maintenance",
                    vec!["off".into(), "{outcome}".into()],
                    Duration::from_secs(60),
                    HookFailurePolicy::WarnAndContinue,
                )
                .unwrap(),
            ),
        };
        let conditions =
            RunConditions::new(true, false, vec!["Oficina".into(), "Casa 5G".into()]).unwrap();
        www.change_options(
            BackupOptions::default()
                .with_hooks(hooks)
                .with_conditions(Some(conditions)),
            now,
        )
        .unwrap();
        www.change_targets(
            PlanTargets::new(vec![
                PlanTarget::primary(nas),
                PlanTarget::copy(usb).with_retention(Some(RetentionPolicy::keep_last_n(
                    NonZeroU32::new(3).unwrap(),
                ))),
                PlanTarget::copy(THIS_MAC_DESTINATION),
            ])
            .unwrap(),
            now,
        )
        .unwrap();
        www.pull_events();
        block_on(env.plans.save(&mut www)).unwrap();

        let mac = env.seed_server("este-mac", vec![Access::local()]);
        let taken = block_on(env.plans.taken_subdirs()).unwrap();
        let mut photos = arka_domain::tasks::BackupPlan::create(
            NewPlan {
                id: arka_domain::shared::PlanId::new(),
                name: PlanName::new("fotos").unwrap(),
                source: Source::Files {
                    access: AccessKind::Local,
                    root: RemotePath::new("/Volumes/FOTOS/Fotos").unwrap(),
                    include: vec![],
                    exclude: vec![],
                    follow_symlinks: false,
                    preserve_metadata: true,
                    volume: Some(
                        VolumeRef::new(
                            VolumeUuid::new("5A1B-22CD").unwrap(),
                            RelativePath::new("Fotos").unwrap(),
                            "FOTOS",
                        )
                        .unwrap(),
                    ),
                    selection: arka_domain::tasks::FileSelectionOptions::default(),
                    docker_volume: None,
                },
                schedule: Schedule::WhenConnected {
                    min_interval: ScheduleInterval::new(Duration::from_secs(6 * 3600)).unwrap(),
                },
                misfire: MisfirePolicy::RunOnce,
                retention: RetentionPolicy::basic(),
                options: BackupOptions::default(),
            },
            &mac,
            &taken,
            now,
        )
        .unwrap();
        photos.pull_events();
        block_on(env.plans.save(&mut photos)).unwrap();

        let mut daily = block_on(ops.daily.settings()).unwrap();
        daily.conditions = RunConditions::new(false, true, vec![]).unwrap();
        daily.wake_for_copies = true;
        block_on(ops.daily.save_settings(&daily)).unwrap();
    }

    /// The document with the ids of the destinations replaced by their names, and the sealed
    /// secrets by what they seal (the fake cipher keeps the value after the last `:`).
    fn meaning(doc: ConfigDocument) -> ConfigDocument {
        let names: HashMap<String, String> = doc
            .destinations
            .iter()
            .map(|d| (d.id.clone(), d.name.clone()))
            .collect();
        let mut doc = normalise(doc);
        let open = |v: &mut Option<String>| {
            *v = v.as_ref().map(|v| v.rsplit(':').next().unwrap().to_owned());
        };
        for d in &mut doc.destinations {
            d.id = d.name.clone();
            if let Some(r) = &mut d.remote {
                for s in &mut r.access.secrets {
                    open(&mut s.value);
                }
            }
            if let Some(s) = d.s3.as_mut().and_then(|s| s.secret.as_mut()) {
                open(&mut s.value);
            }
        }
        for s in &mut doc.servers {
            for a in &mut s.accesses {
                for secret in &mut a.secrets {
                    open(&mut secret.value);
                }
            }
        }
        for t in &mut doc.tasks {
            for target in &mut t.targets {
                target.destination = names[&target.destination].clone();
            }
        }
        doc.destinations.sort_by(|a, b| a.name.cmp(&b.name));
        doc.tasks.sort_by(|a, b| a.id.cmp(&b.id));
        doc
    }

    #[test]
    fn destinations_scripts_and_conditions_roundtrip_into_an_empty_arka() {
        let (a, b) = (TestEnv::new(), TestEnv::new());
        let ops_a = OpsFakes::new();
        let ops_b = other(&ops_a);
        seed(&a, &ops_a);
        let xml = export(&a, &ops_a, encrypt());
        let original = ops_a.codec.last().unwrap();
        assert_eq!(
            original.destinations.len(),
            4,
            "Este Mac and the other three"
        );
        let www = original
            .tasks
            .iter()
            .find(|t| t.name == "/var/www")
            .unwrap();
        assert_eq!(www.targets.len(), 3);
        assert!(www.hook_before.is_some() && www.hook_after.is_some());
        assert!(www.conditions.is_some());
        let photos = original.tasks.iter().find(|t| t.name == "fotos").unwrap();
        assert_eq!(
            photos.schedule.kind, "manual",
            "older readers see a manual task"
        );
        assert_eq!(
            photos.schedule.when_connected_min_secs.as_deref(),
            Some("21600")
        );
        assert!(photos.source.volume.is_some());

        let preview = block_on(ops_b.queries(&b).ask(PreviewImport {
            xml: xml.clone(),
            password: None,
        }))
        .unwrap();
        assert_eq!(preview.counts.invalid, 0, "{:?}", preview.items);
        let destinations: Vec<_> = preview
            .items
            .iter()
            .filter(|i| i.kind == ImportItemKindDto::Destination)
            .collect();
        assert_eq!(destinations.len(), 3, "Este Mac is not an item");
        assert!(
            destinations
                .iter()
                .all(|i| i.status == ImportStatusDto::New)
        );
        let nas = destinations
            .iter()
            .find(|i| i.name == "NAS oficina")
            .unwrap();
        assert_eq!(nas.secrets, 1, "its password travels sealed");

        let result = import(
            &b,
            &ops_b,
            &xml,
            Some("correct horse battery staple"),
            ImportActionDto::Replace,
        )
        .unwrap();
        assert_eq!(result.destinations.created, 3);
        assert_eq!(result.tasks.created, 2);
        assert!(result.missing_destination_secrets.is_empty());

        // The destinations of B: the public data of the encryption, the quota, the state.
        let here = block_on(ops_b.destinations.list()).unwrap();
        assert_eq!(here.len(), 4);
        let usb = here
            .iter()
            .find(|d| d.name().as_str() == "Pendrive azul")
            .unwrap();
        let encryption = usb.encryption().unwrap();
        assert_eq!(encryption.recipient.as_str(), RECIPIENT);
        assert_eq!(encryption.previous.len(), 1);
        assert_eq!(usb.quota().unwrap().when_full(), QuotaPolicy::StopAndWarn);
        let r2 = here
            .iter()
            .find(|d| d.name().as_str() == "R2 offsite")
            .unwrap();
        assert!(!r2.is_enabled());
        let nas = here
            .iter()
            .find(|d| d.name().as_str() == "NAS oficina")
            .unwrap();
        // Its secret is in the keychain of B, under its new id.
        assert_eq!(
            b.secrets
                .get_sync(&format!("arka/{}/sftp/password", nas.id()))
                .as_deref(),
            Some("nas-pw")
        );
        assert_eq!(
            b.secrets
                .get_sync(&format!("arka/{}/s3/secret", r2.id()))
                .as_deref(),
            Some("s3-secret")
        );
        // The task points at the destinations of B.
        let plans = super::plans(&b);
        let www = plans
            .iter()
            .find(|p| p.name().as_str() == "/var/www")
            .unwrap();
        assert_eq!(www.targets().primary().destination(), nas.id());
        assert!(www.targets().contains(usb.id()));
        assert!(www.targets().contains(THIS_MAC_DESTINATION));
        assert_eq!(
            www.options().hooks().before.as_ref().unwrap().args()[1],
            "{plan} now"
        );
        assert_eq!(
            www.options().conditions().unwrap().ssids(),
            ["Oficina", "Casa 5G"]
        );
        let photos = plans.iter().find(|p| p.name().as_str() == "fotos").unwrap();
        assert!(photos.schedule().is_when_connected());
        assert_eq!(
            photos.source().volume().unwrap().uuid().as_str(),
            "5A1B-22CD"
        );
        let daily = block_on(ops_b.daily.settings()).unwrap();
        assert!(daily.conditions.avoid_metered() && daily.wake_for_copies);

        // Export again from B: the same configuration.
        let _ = export(&b, &ops_b, encrypt());
        let again = ops_b.codec.last().unwrap();
        assert_eq!(meaning(again), meaning(original));
    }

    /// The name of the default destination says the system ("Este Mac"): a configuration of
    /// another one does not bring it, unless the user chose a name.
    #[test]
    fn the_default_name_of_another_system_stays_there() {
        let rename = |ops: &OpsFakes, name: &str| {
            let mut mac = ops.destinations.get_now(THIS_MAC_DESTINATION);
            let location = mac.location().clone();
            mac.update(
                DestinationName::new(name).unwrap(),
                DestinationKind::ThisMac,
                location,
                Timestamp::now(),
            )
            .unwrap();
            block_on(ops.destinations.save(&mut mac)).unwrap();
        };
        let (a, b) = (TestEnv::new(), TestEnv::new());
        let ops_a = OpsFakes::new();
        let ops_b = other(&ops_a);
        seed(&a, &ops_a);
        rename(&ops_b, "Este equipo");
        let xml = export(&a, &ops_a, SecretsModeInput::Exclude);
        import(&b, &ops_b, &xml, None, ImportActionDto::Replace).unwrap();
        let name = || {
            ops_b
                .destinations
                .get_now(THIS_MAC_DESTINATION)
                .name()
                .as_str()
                .to_owned()
        };
        assert_eq!(name(), "Este equipo");

        rename(&ops_a, "Servidor de casa");
        let xml = export(&a, &ops_a, SecretsModeInput::Exclude);
        import(&b, &ops_b, &xml, None, ImportActionDto::Replace).unwrap();
        assert_eq!(name(), "Servidor de casa");
    }

    #[test]
    fn without_secrets_the_destinations_lack_their_password() {
        let (a, b) = (TestEnv::new(), TestEnv::new());
        let ops_a = OpsFakes::new();
        let ops_b = other(&ops_a);
        seed(&a, &ops_a);
        let xml = export(&a, &ops_a, SecretsModeInput::Exclude);
        let doc = ops_a.codec.last().unwrap();
        assert!(
            doc.destinations
                .iter()
                .filter_map(|d| d.remote.as_ref())
                .flat_map(|r| &r.access.secrets)
                .all(|s| s.value.is_none()),
            "no secret travels"
        );
        let result = import(&b, &ops_b, &xml, None, ImportActionDto::Replace).unwrap();
        assert_eq!(
            result.missing_destination_secrets,
            vec!["NAS oficina", "R2 offsite"]
        );
        assert_eq!(result.destinations.created, 3);
    }

    #[test]
    fn the_same_place_is_the_same_destination() {
        let (a, b) = (TestEnv::new(), TestEnv::new());
        let ops_a = OpsFakes::new();
        let ops_b = other(&ops_a);
        seed(&a, &ops_a);
        let xml = export(&a, &ops_a, SecretsModeInput::Exclude);
        // B already opened the pen drive ("Recuperar desde mis copias"): another id and name.
        let recovered = DestinationId::new();
        ops_b.destinations.insert(
            Destination::add(
                recovered,
                DestinationName::new("KINGSTON").unwrap(),
                DestinationKind::UsbStick,
                usb_location("1234-abcd"),
                b.clock.now(),
            )
            .unwrap(),
        );
        let preview = block_on(ops_b.queries(&b).ask(PreviewImport {
            xml: xml.clone(),
            password: None,
        }))
        .unwrap();
        let usb = preview
            .items
            .iter()
            .find(|i| i.name == "Pendrive azul")
            .unwrap();
        assert_eq!(usb.status, ImportStatusDto::Conflict);
        assert_eq!(usb.existing.as_deref(), Some("KINGSTON"));
        // The recovery imports "as a copy": the same place is never copied.
        let result = import(&b, &ops_b, &xml, None, ImportActionDto::Copy).unwrap();
        assert_eq!(result.destinations.skipped, 1);
        assert_eq!(result.destinations.created, 2);
        assert_eq!(block_on(ops_b.destinations.list()).unwrap().len(), 4);
        let plans = super::plans(&b);
        let www = plans
            .iter()
            .find(|p| p.name().as_str() == "/var/www")
            .unwrap();
        assert!(
            www.targets().contains(recovered),
            "the task uses the one here"
        );

        // Into the Arka that exported it: replace keeps every id, copy creates nothing.
        let before = block_on(ops_a.destinations.list()).unwrap().len();
        let result = import(&a, &ops_a, &xml, None, ImportActionDto::Copy).unwrap();
        assert_eq!(result.destinations.skipped, 3);
        let result = import(&a, &ops_a, &xml, None, ImportActionDto::Replace).unwrap();
        assert_eq!(result.destinations.replaced, 3);
        assert_eq!(block_on(ops_a.destinations.list()).unwrap().len(), before);
        // Replacing without the secrets keeps the ones in the keychain.
        assert!(result.missing_destination_secrets.is_empty());
    }

    #[test]
    fn a_task_whose_destination_is_not_valid_is_invalid() {
        let (a, b) = (TestEnv::new(), TestEnv::new());
        let ops_a = OpsFakes::new();
        let ops_b = other(&ops_a);
        seed(&a, &ops_a);
        let _ = export(&a, &ops_a, SecretsModeInput::Exclude);
        let mut doc = ops_a.codec.last().unwrap();
        let nas = doc
            .destinations
            .iter_mut()
            .find(|d| d.name == "NAS oficina")
            .unwrap();
        nas.remote.as_mut().unwrap().root = "relative/path".into();
        // A script on a server that cannot run commands.
        let xml = ops_a.codec.put(doc);
        let preview = block_on(ops_b.queries(&b).ask(PreviewImport {
            xml: xml.clone(),
            password: None,
        }))
        .unwrap();
        let invalid: Vec<_> = preview
            .items
            .iter()
            .filter(|i| i.status == ImportStatusDto::Invalid)
            .map(|i| i.name.clone())
            .collect();
        assert_eq!(invalid, vec!["NAS oficina", "/var/www"]);
        let result = import(&b, &ops_b, &xml, None, ImportActionDto::Replace).unwrap();
        assert_eq!(result.destinations.skipped, 1);
        assert_eq!(result.tasks.skipped, 1);
        assert_eq!(result.tasks.created, 1, "fotos");
    }
}

#[test]
fn a_shared_login_is_exported_as_a_reference_and_imported_as_one() {
    let (a, b) = (TestEnv::new(), TestEnv::new());
    let ops = OpsFakes::new();
    let sftp = Access::Sftp {
        port: Port::SSH,
        user: Username::new("deploy").unwrap(),
        auth: SshAuth::Password(SecretRef::new("k/sftp").unwrap()),
        host_key: None,
        jump: None,
    };
    let mysql = mysql_access().sharing_login_of(&sftp).unwrap();
    a.seed_server("web-01", vec![sftp, mysql]);
    a.secrets.insert("k/sftp", "sftp-pw");
    let xml = export(
        &a,
        &ops,
        SecretsModeInput::Encrypt {
            password: pw("una contraseña muy larga"),
        },
    );
    let doc = ops.codec.last().unwrap();
    let node = doc.servers[0]
        .accesses
        .iter()
        .find(|n| n.kind == "mysql")
        .unwrap();
    assert_eq!(node.credentials.as_deref(), Some("sftp"));
    assert!(node.secrets.is_empty(), "no password of its own");
    let result = import(
        &b,
        &ops,
        &xml,
        Some("una contraseña muy larga"),
        ImportActionDto::Replace,
    )
    .unwrap();
    assert!(result.missing_secrets.is_empty());
    let server = &b.servers.all()[0];
    assert_eq!(
        server.login_source(arka_domain::inventory::AccessKind::MySql),
        Some(arka_domain::inventory::AccessKind::Sftp)
    );
    let (user, _) = server
        .access(arka_domain::inventory::AccessKind::MySql)
        .and_then(Access::password_login)
        .unwrap();
    assert_eq!(user.as_str(), "deploy");
}

#[test]
fn an_sftp_jump_round_trips_through_the_xml() {
    let (a, b) = (TestEnv::new(), TestEnv::new());
    let ops = OpsFakes::new();
    let jump = SftpJump::new(
        Host::parse("bastion.example.com").unwrap(),
        Port::new(2222).unwrap(),
        Username::new("jump").unwrap(),
        SshAuth::Password(SecretRef::new("k/jump").unwrap()),
        Some(HostKeyFingerprint::new(FINGERPRINT).unwrap()),
    );
    let sftp = Access::Sftp {
        port: Port::SSH,
        user: Username::new("deploy").unwrap(),
        auth: SshAuth::Password(SecretRef::new("k/sftp").unwrap()),
        host_key: Some(HostKeyFingerprint::new(FINGERPRINT).unwrap()),
        jump: Some(jump),
    };
    a.seed_server("web-01", vec![sftp]);
    a.secrets.insert("k/sftp", "sftp-pw");
    a.secrets.insert("k/jump", "jump-pw");
    let xml = export(
        &a,
        &ops,
        SecretsModeInput::Encrypt {
            password: pw("una contraseña muy larga"),
        },
    );
    let doc = ops.codec.last().unwrap();
    let node = doc.servers[0]
        .accesses
        .iter()
        .find(|n| n.kind == "sftp")
        .unwrap();
    let tunnel = node.tunnel.as_ref().expect("the jump is in the XML");
    assert_eq!(tunnel.host.as_deref(), Some("bastion.example.com"));
    assert_eq!(tunnel.port.as_deref(), Some("2222"));
    assert_eq!(tunnel.user.as_deref(), Some("jump"));
    assert!(node.secrets.iter().any(|s| s.name == "jump-password"));

    let result = import(
        &b,
        &ops,
        &xml,
        Some("una contraseña muy larga"),
        ImportActionDto::Replace,
    )
    .unwrap();
    assert!(result.missing_secrets.is_empty());
    let server = &b.servers.all()[0];
    let jump = server
        .access(arka_domain::inventory::AccessKind::Sftp)
        .and_then(Access::sftp_jump)
        .expect("the imported access jumps");
    let e = jump.endpoint().unwrap();
    assert_eq!(e.host.to_string(), "bastion.example.com");
    assert_eq!(e.port.get(), 2222);
    assert_eq!(e.user.as_str(), "jump");
    assert_eq!(
        e.host_key.map(ToString::to_string),
        Some(FINGERPRINT.to_owned())
    );
}
