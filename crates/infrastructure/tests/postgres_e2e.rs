//! PostgreSQL 16 end to end with the REAL pipelines: backup (`pg_dump`) → restore into a new
//! database with the same rows and checksums per table, `ReplaceExisting`, `Only(tables)`,
//! and errors (credentials rejected, a database that does not exist).
//!
//! `cargo test -p arka-infrastructure --test postgres_e2e -- --include-ignored`
//! (Docker and `pg_dump`/`psql` on this computer, e.g. `brew install libpq`).
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::too_many_lines
)]

mod phase2;

use arka_application::commands::{RestoreItemInput, RestoreTargetInput};
use arka_application::dto::{AccessKindDto, DbRestoreModeDto};
use arka_domain::catalog::BackupVersion;
use arka_domain::execution::RunState;
use arka_domain::inventory::{Access, AccessKind, Port, SecretRef, Server, TlsMode, Username};
use arka_domain::restore::RestoreState;
use arka_domain::tasks::{DbName, Source, TableSelection};
use arka_infrastructure::connectors::{default_registry, default_restore_registry};
use phase2::{PG_PASSWORD, PG_SEED, assert_succeeded, exec_until_ok, harness, pg_checksums, psql};
use testcontainers::core::{IntoContainerPort, WaitFor};
use testcontainers::runners::AsyncRunner;
use testcontainers::{GenericImage, ImageExt};

fn pg(port: u16, secret: &str) -> Access {
    Access::Postgres {
        port: Port::new(port).unwrap(),
        user: Username::new("postgres").unwrap(),
        secret: SecretRef::new(secret).unwrap(),
        tls: TlsMode::Preferred,
        tunnel: None,
        certificate: None,
    }
}

fn db_item(
    server: &Server,
    version: &BackupVersion,
    db: &str,
    replace: bool,
    tables: Option<Vec<&str>>,
) -> RestoreItemInput {
    RestoreItemInput {
        version_id: version.id().to_string(),
        target: RestoreTargetInput::Database {
            server_id: server.id().to_string(),
            access: Some(AccessKindDto::Postgres),
            database: db.into(),
            mode: if replace {
                DbRestoreModeDto::ReplaceExisting
            } else {
                DbRestoreModeDto::CreateNew
            },
            confirmed_name: replace.then(|| db.to_owned()),
            tables: tables.map(|t| t.into_iter().map(str::to_owned).collect()),
            file: None,
        },
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires Docker (postgres:16) and pg_dump/psql"]
async fn postgres_backup_and_restores() {
    let container = GenericImage::new("postgres", "16")
        .with_exposed_port(5432.tcp())
        .with_wait_for(WaitFor::Nothing)
        .with_env_var("POSTGRES_PASSWORD", PG_PASSWORD)
        .start()
        .await
        .unwrap();
    let port = container.get_host_port_ipv4(5432).await.unwrap();
    exec_until_ok(&container, "psql -U postgres -h 127.0.0.1 -c 'select 1'").await;
    psql(&container, "postgres", "CREATE DATABASE shop").await;
    psql(&container, "shop", PG_SEED).await;

    let h = harness(default_registry(), default_restore_registry());
    h.env.secrets.insert("arka/test/pg", PG_PASSWORD);
    h.env.secrets.insert("arka/test/pg-wrong", "nope");
    let server = h
        .server("pg-01", "127.0.0.1", vec![pg(port, "arka/test/pg")])
        .await;
    let source = |db: &str| Source::Database {
        access: AccessKind::Postgres,
        database: DbName::new(db).unwrap(),
        selection: TableSelection::all(),
        container: None,
        file: None,
    };
    let plan = h.env.seed_source_plan(&server, "shop", source("shop"));
    let version = h.backup(&plan).await;
    let original = pg_checksums(&container, "shop").await;

    // A new database: same rows and checksums.
    let job = h
        .restore(
            vec![db_item(&server, &version, "shop_copy", false, None)],
            false,
        )
        .await;
    assert_succeeded(&job);
    assert_eq!(pg_checksums(&container, "shop_copy").await, original);
    let views = psql(&container, "shop_copy", "SELECT count(*) FROM order_totals").await;
    assert_eq!(views, "40");

    // ReplaceExisting after changes.
    psql(
        &container,
        "shop_copy",
        "UPDATE orders SET total = 0; DELETE FROM logs WHERE id > 5",
    )
    .await;
    assert_ne!(pg_checksums(&container, "shop_copy").await, original);
    let job = h
        .restore(
            vec![db_item(&server, &version, "shop_copy", true, None)],
            false,
        )
        .await;
    assert_succeeded(&job);
    assert_eq!(pg_checksums(&container, "shop_copy").await, original);

    // Only(orders): orders comes back, logs keeps its change.
    psql(
        &container,
        "shop_copy",
        "UPDATE orders SET total = 0; DELETE FROM logs WHERE id > 5",
    )
    .await;
    let job = h
        .restore(
            vec![db_item(
                &server,
                &version,
                "shop_copy",
                true,
                Some(vec!["orders"]),
            )],
            false,
        )
        .await;
    assert_succeeded(&job);
    let now = pg_checksums(&container, "shop_copy").await;
    assert_eq!(now[1], original[1], "orders restored");
    assert!(now[2].starts_with("5|"), "logs untouched: {}", now[2]);

    // Errors: a database that does not exist (ReplaceExisting) and rejected credentials.
    let job = h
        .restore(vec![db_item(&server, &version, "nope", true, None)], false)
        .await;
    assert_eq!(job.state(), RestoreState::Failed);
    let missing = h.env.seed_source_plan(&server, "nope", source("nope"));
    let run = h.run(&missing).await;
    assert_eq!(run.state(), RunState::Failed);
    assert!(
        format!("{:?}", run.error()).contains("NotFound"),
        "{:?}",
        run.error()
    );
    let wrong = h
        .server("pg-02", "127.0.0.1", vec![pg(port, "arka/test/pg-wrong")])
        .await;
    let plan = h.env.seed_source_plan(&wrong, "shop", source("shop"));
    let run = h.run(&plan).await;
    assert_eq!(run.state(), RunState::Failed);
    assert!(
        format!("{:?}", run.error()).contains("AuthFailed"),
        "{:?}",
        run.error()
    );
    assert!(h.staging_is_empty());
}
