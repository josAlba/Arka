//! Export → import with the fakes (the real XML, age and SQLite round trip is in
//! `app/tests/config_roundtrip.rs`): selection, secrets, conflicts and decisions, invalid
//! items, wrong password and all-or-nothing.

use arka_domain::inventory::{
    Access, FtpSecurity, HostKeyFingerprint, KeyFilePath, Port, SecretRef, ServerName, SshAuth,
    SshTunnel, TlsMode, Username,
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
            password: pw("correct horse"),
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
        Some("correct horse"),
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
            password: pw("correct horse"),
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
            settings: false,
        },
        secrets: SecretsModeInput::Exclude,
    }))
    .unwrap();
    assert_eq!(dto.counts.tasks, 1);
    assert_eq!(dto.counts.servers, 1, "its server");
    assert_eq!(dto.counts.groups, 1, "and its group");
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

#[test]
fn a_shared_login_is_exported_as_a_reference_and_imported_as_one() {
    let (a, b) = (TestEnv::new(), TestEnv::new());
    let ops = OpsFakes::new();
    let sftp = Access::Sftp {
        port: Port::SSH,
        user: Username::new("deploy").unwrap(),
        auth: SshAuth::Password(SecretRef::new("k/sftp").unwrap()),
        host_key: None,
    };
    let mysql = mysql_access().sharing_login_of(&sftp).unwrap();
    a.seed_server("web-01", vec![sftp, mysql]);
    a.secrets.insert("k/sftp", "sftp-pw");
    let xml = export(
        &a,
        &ops,
        SecretsModeInput::Encrypt {
            password: pw("una contraseña"),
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
        Some("una contraseña"),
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
