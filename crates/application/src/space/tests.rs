//! The space watch end to end over fakes: what is measured, how, when nothing is measured
//! (watch off, server offline, slot held) and the overview.

use arka_domain::inventory::{Access, FtpSecurity, Port, SecretRef, ServerHealth, Username};
use arka_domain::ops::{SpaceLevel, SpaceSubject};
use arka_domain::shared::ByteSize;
use arka_time::SignedDuration;
use futures::executor::block_on;
use pretty_assertions::assert_eq;

use super::commands::{CheckSpaceNow, SetSpaceWatch};
use super::dto::{SpaceLevelDto, SpaceSubjectRefDto};
use super::measure::SpaceMeasurer;
use super::ports::SpaceGauge;
use super::queries::GetSpaceOverview;
use super::testing::{ProbeAnswer, SpaceEnv};
use crate::ports::ConnectorErrorKind;
use crate::testing::{mysql_access, resource_row, server_row};

const GB: u64 = 1_000_000_000;

fn check(
    env: &SpaceEnv,
    subject: SpaceSubject,
) -> Result<super::dto::SpaceSubjectDto, crate::AppError> {
    block_on(env.commands().dispatch(CheckSpaceNow {
        subject: SpaceSubjectRefDto::of(subject),
    }))
}

fn with_roots(env: &SpaceEnv, server: &arka_domain::inventory::Server, roots: &[&str]) {
    for root in roots {
        env.base.seed_files_plan(server, root);
    }
}

#[test]
fn an_ssh_server_is_measured_with_df_or_the_sftp_extension() {
    let env = SpaceEnv::new();
    let server = env.sftp_server("web-01");
    with_roots(&env, &server, &["/var/www"]);
    // Without exec: the SFTP extension.
    let dto = check(&env, SpaceSubject::Server(server.id())).unwrap();
    let paths: Vec<_> = dto.paths.iter().map(|p| p.path.as_str()).collect();
    assert_eq!(paths, ["/var/www", "~"]);
    assert_eq!(env.statvfs.calls(), 2);
    assert_eq!(env.df.calls(), 0);
    assert_eq!(dto.level, SpaceLevelDto::Ok);
    // With exec: df, and a path df cannot measure falls back to the extension.
    env.can_exec(server.id());
    env.df.answer("~", ProbeAnswer::Unsupported);
    env.df.answer(
        "/var/www",
        ProbeAnswer::Free {
            total: Some(100 * GB),
            free: 4 * GB,
        },
    );
    let dto = check(&env, SpaceSubject::Server(server.id())).unwrap();
    assert_eq!(env.df.calls(), 2);
    assert_eq!(env.statvfs.calls(), 3);
    assert_eq!(dto.level, SpaceLevelDto::Critical);
    assert_eq!(dto.paths[0].free, Some(4 * GB));
    assert_eq!(dto.paths[0].free_permille, Some(40));
    assert_eq!(env.events_named("SpaceLevelChanged"), 1);
    // An SFTP server without the extension and without exec: "no disponible".
    env.statvfs.answer_all(ProbeAnswer::Unsupported);
    env.df.answer_all(ProbeAnswer::Unsupported);
    let dto = check(&env, SpaceSubject::Server(server.id())).unwrap();
    let reason = dto.paths[1].unavailable.as_ref().unwrap();
    assert_eq!(reason.code, "sftpNotReported");
}

#[test]
fn ftp_uses_avbl_and_a_database_only_server_says_why() {
    let env = SpaceEnv::new();
    let ftp = Access::Ftp {
        port: Port::new(21).unwrap(),
        user: Username::new("deploy").unwrap(),
        secret: SecretRef::new("arka/ftp/pw").unwrap(),
        security: FtpSecurity::ExplicitTls,
        certificate: None,
    };
    env.secret("arka/ftp/pw");
    let server = env.base.seed_server("ftp-01", vec![ftp]);
    env.avbl.answer_all(ProbeAnswer::Free {
        total: None,
        free: 3 * GB,
    });
    let dto = check(&env, SpaceSubject::Server(server.id())).unwrap();
    assert_eq!(dto.paths[0].total, None, "AVBL only reports the free bytes");
    assert_eq!(dto.level, SpaceLevelDto::Low, "below 5 GB");
    env.avbl.answer_all(ProbeAnswer::Unsupported);
    let dto = check(&env, SpaceSubject::Server(server.id())).unwrap();
    assert_eq!(
        dto.paths[0].unavailable.as_ref().unwrap().code,
        "ftpNotReported"
    );
    assert_eq!(dto.level, SpaceLevelDto::Low, "the last measure is kept");

    let db = env.base.seed_server("db-01", vec![mysql_access()]);
    let dto = check(&env, SpaceSubject::Server(db.id())).unwrap();
    assert_eq!(
        dto.paths[0].unavailable.as_ref().unwrap().code,
        "databaseOnly"
    );
}

#[test]
fn the_data_folder_is_measured_when_the_database_is_on_the_same_host() {
    let env = SpaceEnv::new();
    let server = env.base.seed_server(
        "web-01",
        vec![
            crate::testing::sftp_access(Some(crate::testing::FINGERPRINT)),
            mysql_access(),
        ],
    );
    env.secret("arka/web-01/sftp");
    env.secret("arka/web-01/mysql");
    *crate::testing::lock(&env.data_dir.dir) = Some("/var/lib/mysql".into());
    let dto = check(&env, SpaceSubject::Server(server.id())).unwrap();
    let paths: Vec<_> = dto.paths.iter().map(|p| p.path.as_str()).collect();
    assert_eq!(paths, ["~", "/var/lib/mysql"]);
}

#[test]
fn nothing_connects_when_the_watch_is_off_the_server_offline_or_busy() {
    let env = SpaceEnv::new();
    let server = env.sftp_server("web-01");
    block_on(env.commands().dispatch(SetSpaceWatch {
        subject: SpaceSubjectRefDto::of(SpaceSubject::Server(server.id())),
        enabled: false,
        policy: None,
    }))
    .unwrap();
    let err = check(&env, SpaceSubject::Server(server.id())).unwrap_err();
    assert_eq!(err.code(), "validation");
    let gauge = SpaceMeasurer::new(env.ctx.clone());
    assert_eq!(block_on(gauge.free_at(Some(&server), "/var/www")), None);
    assert_eq!(env.statvfs.calls() + env.df.calls(), 0, "no connection");
    assert_eq!(env.slots.acquired(), 0);

    // On again, but offline.
    block_on(env.commands().dispatch(SetSpaceWatch {
        subject: SpaceSubjectRefDto::of(SpaceSubject::Server(server.id())),
        enabled: true,
        policy: None,
    }))
    .unwrap();
    env.base
        .set_server_health(server.id(), ServerHealth::Offline);
    let err = check(&env, SpaceSubject::Server(server.id())).unwrap_err();
    assert_eq!(err.code(), "server_offline");
    assert_eq!(env.statvfs.calls(), 0);

    // Online, but a backup holds its slot.
    env.base
        .set_server_health(server.id(), ServerHealth::Online);
    env.slots.hold(server.id());
    let err = check(&env, SpaceSubject::Server(server.id())).unwrap_err();
    assert_eq!(err.code(), "server_busy");
    assert_eq!(env.statvfs.calls(), 0);
    env.slots.release(server.id());
    check(&env, SpaceSubject::Server(server.id())).unwrap();
    assert!(env.statvfs.calls() > 0);
}

#[test]
fn this_mac_knows_whether_the_next_copies_fit() {
    let env = SpaceEnv::new();
    env.base.store.set_free(200 * GB);
    let server = server_row("web-01", ServerHealth::Online);
    let mut shop = resource_row(&server, "/var/www");
    shop.next_run_at = Some(env.base.clock.now() + SignedDuration::from_hours(3));
    shop.versions_kept = 2;
    shop.stored_bytes = ByteSize::new(400 * GB);
    env.base.reader.set(vec![server], vec![shop]);
    let dto = check(&env, SpaceSubject::ThisMac).unwrap();
    assert_eq!(dto.level, SpaceLevelDto::Low);
    let shortfall = dto.paths[0].shortfall.as_ref().unwrap();
    assert_eq!(shortfall.plan_name, "/var/www");
    assert_eq!(shortfall.needed, 240 * GB);
    // An unmounted repository keeps its last measure.
    env.base.store.unmount();
    let dto = check(&env, SpaceSubject::ThisMac).unwrap();
    assert_eq!(
        dto.paths[0].unavailable.as_ref().unwrap().code,
        "disconnected"
    );
    assert_eq!(dto.level, SpaceLevelDto::Low);
    let watch = env.watch(SpaceSubject::ThisMac).unwrap();
    assert_eq!(watch.worst(), SpaceLevel::Low);
}

#[test]
fn the_overview_lists_every_server_and_this_mac() {
    let env = SpaceEnv::new();
    let server = env.sftp_server("web-01");
    let row = crate::ports::ServerRow {
        id: server.id(),
        ..server_row("web-01", ServerHealth::Online)
    };
    env.base.reader.set(vec![row], vec![]);
    env.statvfs.answer_all(ProbeAnswer::Free {
        total: Some(100 * GB),
        free: 8 * GB,
    });
    check(&env, SpaceSubject::Server(server.id())).unwrap();
    let overview = block_on(env.queries().ask(GetSpaceOverview::default())).unwrap();
    assert_eq!(overview.defaults.low_percent, 10);
    assert_eq!(overview.subjects.len(), 2);
    let web = &overview.subjects[0];
    assert_eq!(web.name.as_deref(), Some("web-01"));
    assert_eq!(web.level, SpaceLevelDto::Low);
    assert_eq!(
        overview.subjects[1].level,
        SpaceLevelDto::Unknown,
        "never measured"
    );
    let only = block_on(env.queries().ask(GetSpaceOverview {
        subject: Some(SpaceSubjectRefDto::of(SpaceSubject::ThisMac)),
    }))
    .unwrap();
    assert_eq!(only.subjects.len(), 1);
}

#[test]
fn the_gauge_measures_the_nearest_existing_folder() {
    let env = SpaceEnv::new();
    let server = env.sftp_server("web-01");
    env.statvfs.answer(
        "/var/www/new",
        ProbeAnswer::Fail(ConnectorErrorKind::NotFound),
    );
    let gauge = SpaceMeasurer::new(env.ctx.clone());
    let (path, reading) = block_on(gauge.free_at(Some(&server), "/var/www/new")).unwrap();
    assert_eq!(path.as_str(), "/var/www");
    assert_eq!(reading.free(), ByteSize::new(50 * GB));
    let (path, _) = block_on(gauge.free_at(None, "/Users/me/restored")).unwrap();
    assert_eq!(path.as_str(), "/Users/me/restored");
    assert_eq!(env.slots.acquired(), 0, "the gauge never takes the slot");
}

#[test]
fn a_destination_is_measured_where_its_volume_is_mounted() {
    use crate::storage::testing::StorageFakes;
    let mut env = SpaceEnv::new();
    let fakes = StorageFakes::new(&env.base);
    let (usb, _) = fakes.seed_usb(&env.base, "Pendrive azul", "1234-ABCD");
    env.ctx.storage = Some(super::SpaceDestinations {
        destinations: fakes.destinations.clone(),
        stores: fakes.stores.clone(),
        versions: env.base.versions.clone(),
        repositories: std::sync::Arc::new(crate::storage::dedup::NoDedupRepositories),
    });
    let dto = check(&env, SpaceSubject::Destination(usb.id())).unwrap();
    assert_eq!(dto.paths.len(), 1);
    assert_eq!(dto.paths[0].path, "/Volumes/Pendrive azul/Arka");
    assert!(env.local.calls() > 0, "statvfs of the volume");
}
