//! The real application wiring (command/query buses with every MVP handler, the backup
//! pipeline and the transaction middleware) over the SQLite adapters instead of the
//! in-memory repository fakes. Connectors, store, archiver, keychain and clock stay fakes.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::path::PathBuf;
use std::sync::Arc;

use arka_application::bus::{CommandBus, QueryBus};
use arka_application::commands::inputs::{AccessInput, RetentionInput, ScheduleInput, SourceInput};
use arka_application::commands::{
    ChangeRetention, CreatePlan, DeletePlan, DeleteVersion, DisablePlan, PinVersion,
    RegisterServer, RemoveServer, RunPlanNow, UnpinVersion, UpdateSettings,
};
use arka_application::dto::{
    AccessKindDto, ActivityCategory, LineState, RunStateDto, VersionStatusDto,
};
use arka_application::execution::{BackoffPolicy, BackupPipeline, PipelineDeps, RunOutcome};
use arka_application::ports::{ActivityPageRequest, PageRequest};
use arka_application::queries::{
    ActivityFilterInput, GetPlanDetail, GetRunDetail, GetSchematic, GetServer, GetSettings,
    ListActivity, ListPlans, ListServers, ListVersions, PreviewRetention, VersionFilterInput,
};
use arka_application::testing::TestEnv;
use arka_application::{AppContext, AppError};
use arka_domain::services::NextFireCalculator;
use arka_domain::shared::{PlanId, RunId, ServerId};
use arka_infrastructure::events::{EventBus, OutboxRelay};
use arka_infrastructure::persistence::{Database, Persistence};
use arka_time::SignedDuration;
use pretty_assertions::assert_eq;
use secrecy::SecretString;
use tokio_util::sync::CancellationToken;

struct App {
    _dir: tempfile::TempDir,
    env: TestEnv,
    p: Persistence,
    commands: CommandBus,
    queries: QueryBus,
    pipeline: BackupPipeline,
    relay: OutboxRelay,
    bus: EventBus,
}

async fn app() -> App {
    let dir = tempfile::tempdir().unwrap();
    let db = Database::open(dir.path().join("arka.db")).await.unwrap();
    let env = TestEnv::new();
    let p = Persistence::new(
        db.clone(),
        PathBuf::from("/Users/test/ArkaBackups"),
        Arc::new(NextFireCalculator::utc()),
        env.clock.clone(),
    );
    let ctx = AppContext {
        servers: p.servers.clone(),
        server_groups: p.server_groups.clone(),
        plans: p.plans.clone(),
        destinations: p.destinations.clone(),
        runs: p.runs.clone(),
        versions: p.versions.clone(),
        settings: p.settings.clone(),
        outbox: p.outbox.clone(),
        schematic: p.schematic.clone(),
        catalog: p.catalog.clone(),
        activity: p.activity.clone(),
        images: p.images.clone(),
        ..env.ctx.clone()
    };
    let commands =
        arka_application::commands::register_all(CommandBus::builder(p.scope.clone()), &ctx)
            .build();
    let queries = arka_application::queries::register_all(QueryBus::builder(), &ctx).build();
    let pipeline = BackupPipeline::new(PipelineDeps {
        runs: p.runs.clone(),
        versions: p.versions.clone(),
        outbox: p.outbox.clone(),
        secrets: env.secrets.clone(),
        connectors: ctx.connectors.clone(),
        archiver: env.archiver.clone(),
        staging: env.store.clone(),
        destination: env.store.clone(),
        clock: env.clock.clone(),
        sleeper: env.sleeper.clone(),
        calendar: ctx.calendar.clone(),
        progress: env.progress.clone(),
        power: env.power.clone(),
        backoff: BackoffPolicy::default(),
    });
    let bus = EventBus::default();
    let relay = OutboxRelay::new(db, bus.clone()).with_projections(p.projections.clone());
    App {
        _dir: dir,
        env,
        p,
        commands,
        queries,
        pipeline,
        relay,
        bus,
    }
}

fn keep_last(n: u32) -> RetentionInput {
    RetentionInput {
        keep_last: Some(n),
        ..RetentionInput::default()
    }
}

impl App {
    async fn register_server(&self, name: &str) -> ServerId {
        self.commands
            .dispatch(RegisterServer {
                name: name.into(),
                host: "10.0.0.12".into(),
                tags: vec!["prod".into()],
                group_id: None,
                accesses: vec![AccessInput::Mysql {
                    login_from: None,
                    port: None,
                    user: "backup".into(),
                    password: Some(SecretString::from("s3cret")),
                    tls: None,
                    tunnel: None,
                }],
            })
            .await
            .unwrap()
    }

    async fn create_plan(&self, server: ServerId, name: &str) -> Result<PlanId, AppError> {
        self.commands
            .dispatch(CreatePlan {
                server_id: server.to_string(),
                name: name.into(),
                source: SourceInput::Database {
                    access: AccessKindDto::Mysql,
                    database: "shop".into(),
                    tables: None,
                    exclude_data: vec![],
                    container: None,
                    file: None,
                },
                schedule: ScheduleInput::Cron {
                    expr: "15 3 * * *".into(),
                },
                misfire: None,
                retention: keep_last(2),
                options: None,
                enabled: None,
            })
            .await
    }

    /// `RunPlanNow` through the bus, then the pipeline (what the executor would do).
    async fn backup(&self, plan: PlanId) -> (RunId, RunOutcome) {
        let run = self
            .commands
            .dispatch(RunPlanNow::manual(plan))
            .await
            .unwrap();
        assert!(self.env.executor.submitted().contains(&run));
        let outcome = self
            .pipeline
            .execute(run, CancellationToken::new())
            .await
            .unwrap();
        self.env.clock.advance(SignedDuration::from_hours(24));
        (run, outcome)
    }
}

#[tokio::test]
async fn the_handlers_and_the_pipeline_work_against_sqlite() {
    let app = app().await;
    let mut events = app.bus.subscribe();

    // --- Inventory and tasks ---
    let server = app.register_server("web-01").await;
    let plan = app.create_plan(server, "shop").await.unwrap();
    let dup = app.create_plan(server, "SHOP").await.unwrap_err();
    assert_eq!(dup.code(), "name_taken", "{dup:?}");
    assert_eq!(
        app.env.secrets.len(),
        1,
        "password in the keychain, not in SQLite"
    );

    // --- Three backups: retention ("last 2") deletes the first version ---
    let mut runs = Vec::new();
    for _ in 0..3 {
        let (run, outcome) = app.backup(plan).await;
        assert!(
            matches!(outcome, RunOutcome::Succeeded { .. }),
            "{outcome:?}"
        );
        runs.push(run);
    }
    let published = app.relay.run_once().await.unwrap();
    assert!(published > 30, "{published}");
    let mut names = Vec::new();
    while let Ok(env) = events.try_recv() {
        names.push(env.event.name());
    }
    assert_eq!(names.first(), Some(&"ServerRegistered"));
    assert_eq!(names.iter().filter(|n| **n == "RunSucceeded").count(), 3);
    assert_eq!(names.iter().filter(|n| **n == "VersionDeleted").count(), 1);

    // --- Main screen ---
    let schematic = app.queries.ask(GetSchematic).await.unwrap();
    assert_eq!(schematic.servers.len(), 1);
    assert_eq!(schematic.servers[0].name, "web-01");
    assert_eq!(schematic.local_node.version_count, 2);
    assert_eq!(schematic.local_node.active_runs, 0);
    let resource = &schematic.resources[0];
    assert_eq!(resource.id, plan.to_string());
    assert_eq!(resource.title, "shop");
    assert_eq!(resource.versions_kept, 2);
    assert_eq!(resource.versions_max, Some(2));
    assert_eq!(resource.schedule_label, "Cada día a las 03:15");
    assert!(resource.size_bytes.is_some());
    assert!(resource.next_run_at.is_some());
    assert_eq!(resource.line_state, LineState::Healthy);
    assert!(resource.last_run.is_some());

    // --- Registry of copies (absolute paths filled by the handler) ---
    let versions = app
        .queries
        .ask(ListVersions {
            filter: VersionFilterInput {
                plan_id: Some(plan.to_string()),
                ..VersionFilterInput::default()
            },
            page: PageRequest::default(),
        })
        .await
        .unwrap();
    assert_eq!(versions.total, 3);
    let statuses: Vec<_> = versions.items.iter().map(|v| v.status).collect();
    assert_eq!(
        statuses,
        vec![
            VersionStatusDto::Available,
            VersionStatusDto::Available,
            VersionStatusDto::Deleted
        ]
    );
    let newest = versions.items[0].clone();
    // Joined with the separator of this system (a backslash on Windows).
    assert!(
        std::path::Path::new(&newest.absolute_path).starts_with(
            std::path::Path::new("/Users/test/ArkaBackups")
                .join("web-01")
                .join("db-shop")
        ),
        "{}",
        newest.absolute_path
    );
    assert_eq!(newest.server_name, "web-01");
    assert_eq!(
        versions.items[2].deleted_reason.as_deref(),
        Some("retention:keep_rules")
    );

    // --- Side panel, lists, run detail, preview ---
    let detail = app
        .queries
        .ask(GetPlanDetail {
            plan_id: plan.to_string(),
        })
        .await
        .unwrap();
    assert_eq!(detail.versions.len(), 3);
    assert_eq!(detail.retention_label, "Últimas 2 copias");
    let plans = app.queries.ask(ListPlans::default()).await.unwrap();
    assert_eq!(plans.len(), 1);
    assert_eq!(plans[0].server_name, "web-01");
    let servers = app.queries.ask(ListServers::default()).await.unwrap();
    assert_eq!(servers[0].plan_count, 1);
    let server_detail = app
        .queries
        .ask(GetServer {
            server_id: server.to_string(),
        })
        .await
        .unwrap();
    assert_eq!(server_detail.summary.name, "web-01");
    let run = app
        .queries
        .ask(GetRunDetail {
            run_id: runs[2].to_string(),
        })
        .await
        .unwrap();
    assert_eq!(run.state, RunStateDto::Succeeded);
    assert_eq!(
        run.phases.len(),
        arka_domain::execution::RunPhase::ALL.len()
    );
    let preview = app
        .queries
        .ask(PreviewRetention {
            plan_id: plan.to_string(),
            retention: keep_last(1),
        })
        .await
        .unwrap();
    assert_eq!((preview.kept_count, preview.deleted_count), (1, 1));

    // --- Activity log ---
    let activity = app
        .queries
        .ask(ListActivity {
            filter: ActivityFilterInput {
                categories: vec![ActivityCategory::Retention],
                ..ActivityFilterInput::default()
            },
            page: ActivityPageRequest::default(),
        })
        .await
        .unwrap();
    assert_eq!(activity.items.len(), 1);
    assert!(
        activity.items[0].message.ends_with("· regla: últimas 2"),
        "{}",
        activity.items[0].message
    );

    // --- Catalog commands ---
    app.commands
        .dispatch(PinVersion {
            version_id: newest.id.clone(),
        })
        .await
        .unwrap();
    let refused = app
        .commands
        .dispatch(DeleteVersion {
            version_id: newest.id.clone(),
        })
        .await
        .unwrap_err();
    assert_ne!(refused.code(), "repository", "{refused:?}");
    app.commands
        .dispatch(UnpinVersion {
            version_id: newest.id.clone(),
        })
        .await
        .unwrap();
    app.commands
        .dispatch(DeleteVersion {
            version_id: versions.items[1].id.clone(),
        })
        .await
        .unwrap();
    app.commands
        .dispatch(ChangeRetention {
            plan_id: plan.to_string(),
            retention: keep_last(5),
        })
        .await
        .unwrap();
    app.commands
        .dispatch(DisablePlan {
            plan_id: plan.to_string(),
        })
        .await
        .unwrap();
    let disabled = app
        .commands
        .dispatch(RunPlanNow::manual(plan))
        .await
        .unwrap_err();
    assert_eq!(disabled.code(), "plan_disabled", "{disabled:?}");
    app.relay.run_once().await.unwrap();
    let schematic = app.queries.ask(GetSchematic).await.unwrap();
    assert_eq!(schematic.resources[0].line_state, LineState::Disabled);
    assert_eq!(schematic.resources[0].versions_kept, 1);
    assert_eq!(schematic.resources[0].versions_max, Some(5));
    let messages: Vec<String> = app
        .queries
        .ask(ListActivity::default())
        .await
        .unwrap()
        .items
        .into_iter()
        .map(|a| a.message)
        .collect();
    for expected in [
        "Tarea shop desactivada",
        "Retención de shop: Últimas 2 copias → Últimas 5 copias",
    ] {
        assert!(messages.iter().any(|m| m == expected), "{messages:#?}");
    }
    assert!(messages.iter().any(|m| m.ends_with("manualmente")));
    assert!(messages.iter().any(|m| m.ends_with("protegida")));

    // --- Settings ---
    app.commands
        .dispatch(UpdateSettings {
            max_concurrent_runs: Some(6),
            ..UpdateSettings::default()
        })
        .await
        .unwrap();
    let settings = app.queries.ask(GetSettings).await.unwrap();
    assert_eq!(settings.max_concurrent_runs, 6);
    assert_eq!(settings.repository_root, "/Users/test/ArkaBackups");

    // --- Removing the server requires deleting its task first ---
    let blocked = app
        .commands
        .dispatch(RemoveServer {
            server_id: server.to_string(),
        })
        .await
        .unwrap_err();
    assert_ne!(blocked.code(), "repository", "{blocked:?}");
    app.commands
        .dispatch(DeletePlan {
            plan_id: plan.to_string(),
        })
        .await
        .unwrap();
    app.commands
        .dispatch(RemoveServer {
            server_id: server.to_string(),
        })
        .await
        .unwrap();
    app.relay.run_once().await.unwrap();
    let schematic = app.queries.ask(GetSchematic).await.unwrap();
    assert!(schematic.servers.is_empty());
    assert!(schematic.resources.is_empty());
    let history = app.queries.ask(ListVersions::default()).await.unwrap();
    assert_eq!(history.total, 3, "the registry keeps the history");
    assert!(history.items.iter().all(|v| v.server_name == "web-01"));

    // The read models rebuild from the outbox to the same state.
    let before = app.queries.ask(ListVersions::default()).await.unwrap();
    app.p.projections.rebuild().await.unwrap();
    assert_eq!(
        app.queries.ask(ListVersions::default()).await.unwrap(),
        before
    );
}

#[tokio::test]
async fn a_second_run_while_one_is_active_is_skipped() {
    let app = app().await;
    let server = app.register_server("web-01").await;
    let plan = app.create_plan(server, "shop").await.unwrap();
    let first = app
        .commands
        .dispatch(RunPlanNow::manual(plan))
        .await
        .unwrap();
    let busy = app
        .commands
        .dispatch(RunPlanNow::manual(plan))
        .await
        .unwrap_err();
    assert_eq!(busy.code(), "already_running", "{busy:?}");
    app.relay.run_once().await.unwrap();
    let schematic = app.queries.ask(GetSchematic).await.unwrap();
    assert_eq!(
        schematic.resources[0].active_run_id,
        Some(first.to_string())
    );
    assert_eq!(schematic.resources[0].line_state, LineState::Pending);
    let outcome = app
        .pipeline
        .execute(first, CancellationToken::new())
        .await
        .unwrap();
    assert!(matches!(outcome, RunOutcome::Succeeded { .. }));
    app.relay.run_once().await.unwrap();
    let schematic = app.queries.ask(GetSchematic).await.unwrap();
    assert_eq!(schematic.resources[0].active_run_id, None);
    let skipped = app
        .queries
        .ask(ListActivity {
            filter: ActivityFilterInput {
                search: Some("omitida".into()),
                ..ActivityFilterInput::default()
            },
            page: ActivityPageRequest::default(),
        })
        .await
        .unwrap();
    assert_eq!(skipped.items.len(), 1);
}

/// A keychain call can block for a long time (macOS asks the user for permission). The
/// handler must not hold the only write connection meanwhile: a running backup that saves
/// its run at that moment would time out and fail.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_slow_keychain_does_not_block_other_writers() {
    use std::time::Duration;

    use arka_application::ports::{SecretError, SecretStore, SettingsRepository};
    use arka_domain::inventory::SecretRef;
    use async_trait::async_trait;

    struct SlowKeychain;

    #[async_trait]
    impl SecretStore for SlowKeychain {
        async fn put(&self, _: &SecretRef, _: &SecretString) -> Result<(), SecretError> {
            tokio::time::sleep(Duration::from_millis(1500)).await;
            Ok(())
        }
        async fn get(&self, r: &SecretRef) -> Result<SecretString, SecretError> {
            Err(SecretError::NotFound(r.to_string()))
        }
        async fn delete(&self, _: &SecretRef) -> Result<(), SecretError> {
            Ok(())
        }
    }

    let dir = tempfile::tempdir().unwrap();
    let db = Database::open_with(
        dir.path().join("arka.db"),
        arka_infrastructure::persistence::DatabaseOptions {
            write_timeout: Duration::from_millis(500),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    let env = TestEnv::new();
    let p = Persistence::new(
        db.clone(),
        PathBuf::from("/Users/test/ArkaBackups"),
        Arc::new(NextFireCalculator::utc()),
        env.clock.clone(),
    );
    let ctx = AppContext {
        servers: p.servers.clone(),
        server_groups: p.server_groups.clone(),
        plans: p.plans.clone(),
        destinations: p.destinations.clone(),
        runs: p.runs.clone(),
        versions: p.versions.clone(),
        settings: p.settings.clone(),
        outbox: p.outbox.clone(),
        secrets: Arc::new(SlowKeychain),
        ..env.ctx.clone()
    };
    let commands = Arc::new(
        arka_application::commands::register_all(CommandBus::builder(p.scope.clone()), &ctx)
            .build(),
    );
    let register = {
        let commands = commands.clone();
        tokio::spawn(async move {
            commands
                .dispatch(RegisterServer {
                    name: "db-01".into(),
                    host: "10.0.0.20".into(),
                    tags: vec![],
                    group_id: None,
                    accesses: vec![AccessInput::Mysql {
                        login_from: None,
                        port: None,
                        user: "backup".into(),
                        password: Some(SecretString::from("pw")),
                        tls: None,
                        tunnel: None,
                    }],
                })
                .await
        })
    };
    tokio::time::sleep(Duration::from_millis(200)).await;
    // Another writer (here: the settings; in real life, a run saving its phase).
    let mut settings = p.settings.get().await.unwrap();
    settings.max_concurrent_runs = 3;
    let other = p.settings.save(&settings).await;
    assert!(
        other.is_ok(),
        "writer blocked by the keychain call: {other:?}"
    );
    register.await.unwrap().unwrap();
}
