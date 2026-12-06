//! Projections: a realistic sequence of events (server → task → run → version → retention)
//! produces the expected read models, and rebuilding is idempotent.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::sync::Arc;

use arka_application::dto::{
    ActivityCategory, ActivityDto, ActivityLevel, DbEngine, FinishedOutcomeDto, TransitChannelDto,
    TransitDto, TransitSecurityDto, TriggerDto,
};
use arka_application::ports::{
    ActivityFilter, ActivityPageRequest, ActivityReader, CatalogReader, FinishedRunFilter,
    OutboxWriter, PageRequest, PlanRepository, RunRepository, SchematicReader, ServerRepository,
    VersionFilter, VersionRepository,
};
use arka_application::testing::{FixedClock, mysql_access};
use arka_domain::DomainEvent;
use arka_domain::catalog::{
    BackupVersion, ContentsItem, ContentsSummary, DeletionReason, NewVersion, RepositoryPath,
    RetentionRule,
};
use arka_domain::execution::{BackupRun, PlanSnapshot, RunPhase, RunState, RunTrigger};
use arka_domain::inventory::{AccessKind, Host, Server, ServerHealth, ServerName};
use arka_domain::services::NextFireCalculator;
use arka_domain::shared::{ByteSize, PlanId, RunId, ServerId, Sha256, VersionId};
use arka_domain::tasks::{
    BackupOptions, BackupPlan, CronExpr, DbName, MisfirePolicy, NewPlan, PlanName, RetentionPolicy,
    Schedule, Source, SourceKind, TableSelection,
};
use arka_infrastructure::persistence::{
    Database, ProjectionRunner, SqliteActivityReader, SqliteCatalogReader, SqliteOutbox,
    SqlitePlanRepository, SqliteRunRepository, SqliteSchematicReader, SqliteServerRepository,
    SqliteVersionRepository,
};
use arka_time::{SignedDuration, Timestamp};
use pretty_assertions::assert_eq;
use tempfile::TempDir;

fn t0() -> Timestamp {
    arka_time::utc_at(2026, 11, 26, 3, 15, 0).unwrap()
}

struct World {
    _dir: TempDir,
    db: Database,
    servers: SqliteServerRepository,
    plans: SqlitePlanRepository,
    runs: SqliteRunRepository,
    versions: SqliteVersionRepository,
    runner: ProjectionRunner,
    schematic: SqliteSchematicReader,
    catalog: SqliteCatalogReader,
    activity: SqliteActivityReader,
}

async fn world() -> World {
    let dir = tempfile::tempdir().unwrap();
    let db = Database::open(dir.path().join("arka.db")).await.unwrap();
    let clock = Arc::new(FixedClock::at(t0() + SignedDuration::from_hours(1)));
    World {
        servers: SqliteServerRepository::new(db.clone()),
        plans: SqlitePlanRepository::new(db.clone()),
        runs: SqliteRunRepository::new(db.clone()),
        versions: SqliteVersionRepository::new(db.clone()),
        runner: ProjectionRunner::standard(db.clone()),
        schematic: SqliteSchematicReader::new(db.clone())
            .with_calendar(Arc::new(NextFireCalculator::utc()), clock),
        catalog: SqliteCatalogReader::new(db.clone()),
        activity: SqliteActivityReader::new(db.clone()),
        db,
        _dir: dir,
    }
}

impl World {
    async fn messages(&self) -> Vec<String> {
        self.all_activity()
            .await
            .into_iter()
            .map(|a| a.message)
            .collect()
    }

    async fn all_activity(&self) -> Vec<ActivityDto> {
        self.activity
            .list_activity(&ActivityFilter::default(), ActivityPageRequest::first(500))
            .await
            .unwrap()
            .items
    }

    /// Everything the readers return, comparable across rebuilds (activity ids excluded).
    async fn snapshot(&self) -> String {
        let servers = self.schematic.servers().await.unwrap();
        let resources = self.schematic.resources().await.unwrap();
        let usage = self.schematic.repository_usage().await.unwrap();
        let versions = self
            .catalog
            .list_versions(&VersionFilter::default(), PageRequest::first(500))
            .await
            .unwrap();
        let activity: Vec<_> = self
            .all_activity()
            .await
            .into_iter()
            .map(|a| (a.ts, a.category, a.level, a.plan_id, a.message))
            .collect();
        format!("{servers:#?}\n{resources:#?}\n{usage:#?}\n{versions:#?}\n{activity:#?}")
    }
}

/// Server web-01 (MySQL) with task "shop" (last 7 copies).
async fn seed(w: &World) -> (Server, BackupPlan) {
    let mut server = Server::register(
        ServerId::new(),
        ServerName::new("web-01").unwrap(),
        Host::parse("10.0.0.12").unwrap(),
        vec![mysql_access()],
        vec![],
        t0(),
    )
    .unwrap();
    w.servers.save(&mut server).await.unwrap();
    server.change_health(ServerHealth::Online, t0());
    w.servers.save(&mut server).await.unwrap();
    let mut plan = BackupPlan::create(
        NewPlan {
            id: PlanId::new(),
            name: PlanName::new("shop").unwrap(),
            source: Source::Database {
                access: AccessKind::MySql,
                database: DbName::new("shop").unwrap(),
                selection: TableSelection::all(),
                container: None,
                file: None,
            },
            schedule: Schedule::Cron(CronExpr::new("15 3 * * *").unwrap()),
            misfire: MisfirePolicy::RunOnce,
            retention: RetentionPolicy::basic(),
            options: BackupOptions::default(),
        },
        &server,
        &[],
        t0(),
    )
    .unwrap();
    w.plans.save(&mut plan).await.unwrap();
    (server, plan)
}

fn new_version(plan: &BackupPlan, run: RunId, at: Timestamp, file: &str) -> BackupVersion {
    BackupVersion::record(
        NewVersion {
            id: VersionId::new(),
            plan: plan.id(),
            server: plan.server_id(),
            run,
            kind: SourceKind::Database,
            created_at: at,
            file: RepositoryPath::in_subdir(plan.repo_subdir(), file).unwrap(),
            original_size: ByteSize::new(1_381_000_000),
            stored_size: ByteSize::new(212_000_000),
            sha256: Sha256::new("ab".repeat(32)).unwrap(),
            contents: ContentsSummary::Database {
                tables: 42,
                rows: 1_830_211,
                excluded_data: vec![],
                server_version: Some("8.4.3".into()),
                breakdown: vec![
                    ContentsItem::new("orders", ByteSize::new(900_000_000), Some(1_240_000)),
                    ContentsItem::new("customers", ByteSize::new(400_000_000), Some(284_000)),
                    ContentsItem::new("40 más", ByteSize::new(81_000_000), None),
                ],
            },
            warnings: 0,
            dedup: None,
        },
        at,
    )
}

/// A successful run that records a new version and lets retention delete `old`.
async fn successful_run(
    w: &World,
    server: &Server,
    plan: &BackupPlan,
    old: &mut BackupVersion,
) -> (RunId, BackupVersion) {
    let at = t0();
    let mut run = BackupRun::queue(
        RunId::new(),
        PlanSnapshot::capture(plan, server).unwrap(),
        RunTrigger::Manual,
        at,
    );
    w.runs.save(&mut run).await.unwrap();
    run.start(at).unwrap();
    let mut clock = at;
    let mut step = |secs| {
        clock += SignedDuration::from_secs(secs);
        clock
    };
    for (phase, bytes, items, secs) in [
        (RunPhase::Preparing, 1_400_000_000, 0, 2),
        (RunPhase::Extracting, 1_381_000_000, 42, 151),
        (RunPhase::Compressing, 212_000_000, 2, 40),
        (RunPhase::Verifying, 212_000_000, 2, 5),
        (RunPhase::Storing, 212_000_000, 1, 0),
    ] {
        run.begin_phase(phase, step(0)).unwrap();
        w.runs.save(&mut run).await.unwrap();
        run.complete_phase(phase, ByteSize::new(bytes), items, step(secs))
            .unwrap();
        w.runs.save(&mut run).await.unwrap();
    }
    run.begin_phase(RunPhase::Cataloging, step(0)).unwrap();
    w.runs.save(&mut run).await.unwrap();
    let mut version = new_version(plan, run.id(), at, "2026-11-26_031500.zip");
    w.versions.save(&mut version).await.unwrap();
    run.complete_phase(RunPhase::Cataloging, ByteSize::new(212_000_000), 1, step(1))
        .unwrap();
    run.begin_phase(RunPhase::Retention, step(0)).unwrap();
    w.runs.save(&mut run).await.unwrap();
    old.delete(
        DeletionReason::Retention {
            rule: RetentionRule::KeepRules,
        },
        step(1),
    )
    .unwrap();
    w.versions.save(old).await.unwrap();
    run.complete_phase(RunPhase::Retention, old.stored_size(), 1, step(0))
        .unwrap();
    run.begin_phase(RunPhase::Cleanup, step(0)).unwrap();
    run.complete_phase(RunPhase::Cleanup, ByteSize::ZERO, 0, step(1))
        .unwrap();
    run.succeed(version.id(), step(0)).unwrap();
    w.runs.save(&mut run).await.unwrap();
    assert_eq!(run.state(), RunState::Succeeded);
    (run.id(), version)
}

#[tokio::test]
async fn a_realistic_sequence_projects_the_expected_read_models() {
    let w = world().await;
    let (server, plan) = seed(&w).await;
    let mut old = new_version(
        &plan,
        RunId::new(),
        t0() - SignedDuration::from_hours(168),
        "2026-11-19_031500.zip",
    );
    w.versions.save(&mut old).await.unwrap();
    let (run_id, version) = successful_run(&w, &server, &plan, &mut old).await;
    assert!(w.runner.catch_up().await.unwrap() > 0);

    // --- Servers ---
    let servers = w.schematic.servers().await.unwrap();
    assert_eq!(servers.len(), 1);
    let s = &servers[0];
    assert_eq!(
        (s.id, s.name.as_str(), s.host.as_str()),
        (server.id(), "web-01", "10.0.0.12")
    );
    assert_eq!(s.health, ServerHealth::Online);
    assert_eq!(s.accesses, vec![AccessKind::MySql]);
    assert_eq!(s.plan_count, 1);
    assert_eq!(s.offline_since, None);
    assert_eq!(
        w.schematic.server(server.id()).await.unwrap().as_ref(),
        Some(s)
    );

    // --- Resources ---
    let r = w.schematic.resource(plan.id()).await.unwrap().unwrap();
    assert_eq!(r.plan_name, "shop");
    assert_eq!(r.title, "shop");
    assert_eq!(r.kind, SourceKind::Database);
    assert_eq!(r.engine, Some(DbEngine::Mysql));
    assert_eq!(
        (r.size_bytes, r.item_count),
        (Some(1_381_000_000), Some(42))
    );
    assert_eq!(r.schedule, *plan.schedule());
    assert_eq!(r.retention, RetentionPolicy::basic());
    assert!(r.enabled);
    // The transit lock is projected (no server aggregate is loaded by `GetSchematic`).
    assert_eq!(
        r.transit,
        Some(TransitDto {
            encrypted: false,
            security: TransitSecurityDto::Open,
            channel: TransitChannelDto::TlsIfOffered,
        })
    );
    assert!(r.targets.is_empty(), "no targets = Este Mac only");
    assert_eq!(r.source_volume, None);
    let last = r.last_run.clone().unwrap();
    assert_eq!(last.run_id, run_id);
    assert!(last.succeeded);
    assert_eq!(last.duration_ms, 201_000);
    assert_eq!(last.error, None);
    assert_eq!(r.last_success_at, Some(last.finished_at));
    assert_eq!(r.active_run, None);
    assert_eq!(r.versions_kept, 1);
    assert_eq!(r.stored_bytes, ByteSize::new(212_000_000));
    assert!(!r.quota_exceeded);
    assert_eq!(
        r.next_run_at,
        Some(t0() + SignedDuration::from_hours(24)),
        "computed from the calendar"
    );
    let usage = w.schematic.repository_usage().await.unwrap();
    assert_eq!(usage.used_bytes, ByteSize::new(212_000_000));
    assert_eq!(usage.version_count, 1);
    assert_eq!(r.engine_version.as_deref(), Some("8.4.3"));
    let breakdown = w.schematic.breakdown(plan.id()).await.unwrap();
    assert_eq!(
        breakdown
            .iter()
            .map(|b| (b.label.as_str(), b.bytes, b.items))
            .collect::<Vec<_>>(),
        [
            ("orders", 900_000_000, Some(1_240_000)),
            ("customers", 400_000_000, Some(284_000)),
            ("40 más", 81_000_000, None),
        ]
    );

    // --- Registry of copies ---
    let page = w
        .catalog
        .list_versions(&VersionFilter::default(), PageRequest::first(10))
        .await
        .unwrap();
    assert_eq!(page.total, 2);
    let finished = w
        .catalog
        .finished_runs(&FinishedRunFilter {
            from: t0() - SignedDuration::from_hours(24),
            server_ids: vec![],
            plan_ids: vec![plan.id()],
        })
        .await
        .unwrap();
    assert_eq!(finished.len(), 1);
    assert_eq!(finished[0].run_id, run_id.to_string());
    assert_eq!(finished[0].outcome, FinishedOutcomeDto::Succeeded);
    assert!(
        finished[0].started_at.is_some(),
        "the task detail shows when it started"
    );
    assert!(
        finished[0].duration_ms > 0,
        "and how long it took ({} ms)",
        finished[0].duration_ms
    );
    assert_eq!(finished[0].error, None);
    let later = FinishedRunFilter {
        from: t0() + SignedDuration::from_hours(24),
        server_ids: vec![server.id()],
        plan_ids: vec![],
    };
    assert!(w.catalog.finished_runs(&later).await.unwrap().is_empty());
    let newest = &page.items[0];
    assert_eq!(newest.run_id, version.run_id().to_string());
    assert_eq!(newest.id, version.id().to_string());
    assert_eq!(newest.plan_name, "shop");
    assert_eq!(newest.server_name, "web-01");
    assert_eq!(newest.created_at, "2026-11-26T03:15:00Z");
    assert_eq!(newest.file, "web-01/db-shop/2026-11-26_031500.zip");
    assert_eq!(newest.absolute_path, "", "filled by the query handler");
    assert_eq!(newest.contents, "42 tablas · 1,8 M filas");
    assert_eq!(newest.duration_ms, 201_000);
    assert_eq!(newest.trigger, TriggerDto::Manual);
    assert_eq!(newest.deleted_reason, None);
    let oldest = &page.items[1];
    assert_eq!(
        oldest.status,
        arka_application::dto::VersionStatusDto::Deleted
    );
    assert_eq!(
        oldest.deleted_reason.as_deref(),
        Some("retention:keep_rules")
    );

    // --- Activity ---
    let messages = w.messages().await;
    for expected in [
        "Servidor web-01 añadido (10.0.0.12) · accesos: MySQL",
        "web-01 en línea",
        "Tarea shop creada en web-01",
        "Copia de shop iniciada",
        "shop · Extracción completada en 2 min 31 s · 1,4 GB",
        "Nueva versión `2026-11-26_031500.zip` (212 MB)",
        "Eliminada `2026-11-19_031500.zip` (212 MB) · regla: últimas 7",
        "shop · Retención completada: 1 versión eliminada (212 MB liberados) en 1 s",
        "Copia de shop completada en 3 min 21 s · 1,4 GB → 212 MB",
    ] {
        assert!(
            messages.iter().any(|m| m == expected),
            "missing «{expected}» in {messages:#?}"
        );
    }
    let deleted = w
        .all_activity()
        .await
        .into_iter()
        .find(|a| a.message.starts_with("Eliminada"))
        .unwrap();
    assert_eq!(deleted.category, ActivityCategory::Retention);
    assert_eq!(deleted.version_id, Some(old.id().to_string()));
    assert_eq!(deleted.server_id, Some(server.id().to_string()));
    assert!(
        !messages.iter().any(|m| m.contains("en cola")),
        "queued runs are not logged"
    );
}

#[tokio::test]
async fn event_only_facts_health_quota_and_running_state() {
    let w = world().await;
    let (mut server, plan) = seed(&w).await;
    server.change_health(ServerHealth::Offline, t0() + SignedDuration::from_mins(5));
    w.servers.save(&mut server).await.unwrap();
    server.change_health(ServerHealth::Offline, t0() + SignedDuration::from_mins(9));
    w.servers.save(&mut server).await.unwrap();
    let outbox = SqliteOutbox::new(w.db.clone());
    outbox
        .append(vec![DomainEvent::RetentionQuotaExceeded {
            plan_id: plan.id(),
            server_id: server.id(),
            kept_size: ByteSize::from_gib(25),
            limit: ByteSize::from_gib(20),
            occurred_at: t0(),
        }])
        .await
        .unwrap();
    let mut run = BackupRun::queue(
        RunId::new(),
        PlanSnapshot::capture(&plan, &server).unwrap(),
        RunTrigger::Manual,
        t0(),
    );
    run.start(t0()).unwrap();
    w.runs.save(&mut run).await.unwrap();
    w.runner.catch_up().await.unwrap();

    let s = w.schematic.server(server.id()).await.unwrap().unwrap();
    assert_eq!(s.health, ServerHealth::Offline);
    assert_eq!(s.offline_since, Some(t0() + SignedDuration::from_mins(5)));
    let r = w.schematic.resource(plan.id()).await.unwrap().unwrap();
    assert!(r.quota_exceeded);
    assert_eq!(r.active_run.map(|a| a.state), Some(RunState::Running));
    assert_eq!(r.last_run, None);
    let messages = w.messages().await;
    assert!(messages.contains(&"web-01 sin conexión".to_owned()));
    assert!(messages.contains(
        &"shop supera el límite de espacio: ocupa 26,8 GB de 21,5 GB permitidos".to_owned()
    ));
    let warnings = w
        .activity
        .list_activity(
            &ActivityFilter {
                min_level: Some(ActivityLevel::Warn),
                ..ActivityFilter::default()
            },
            ActivityPageRequest::first(50),
        )
        .await
        .unwrap();
    assert_eq!(warnings.items.len(), 2);

    // Back online clears offline_since; a new retention clears the quota flag.
    server.change_health(ServerHealth::Online, t0() + SignedDuration::from_mins(20));
    w.servers.save(&mut server).await.unwrap();
    run.begin_phase(RunPhase::Preparing, t0()).unwrap();
    w.runs.save(&mut run).await.unwrap();
    w.runner.catch_up().await.unwrap();
    assert_eq!(
        w.schematic
            .server(server.id())
            .await
            .unwrap()
            .unwrap()
            .offline_since,
        None
    );
    assert!(
        w.messages()
            .await
            .contains(&"web-01 vuelve a estar en línea".to_owned())
    );
    outbox
        .append(vec![DomainEvent::RunPhaseStarted {
            run_id: run.id(),
            plan_id: plan.id(),
            server_id: server.id(),
            phase: RunPhase::Retention,
            attempt: 1,
            occurred_at: t0(),
        }])
        .await
        .unwrap();
    w.runner.catch_up().await.unwrap();
    assert!(
        !w.schematic
            .resource(plan.id())
            .await
            .unwrap()
            .unwrap()
            .quota_exceeded
    );
}

#[tokio::test]
async fn rebuild_is_idempotent_and_keeps_names_of_removed_servers() {
    let w = world().await;
    let (mut server, mut plan) = seed(&w).await;
    let mut old = new_version(
        &plan,
        RunId::new(),
        t0() - SignedDuration::from_hours(168),
        "2026-11-19_031500.zip",
    );
    w.versions.save(&mut old).await.unwrap();
    successful_run(&w, &server, &plan, &mut old).await;
    plan.rename(PlanName::new("tienda").unwrap(), t0()).unwrap();
    plan.change_retention(RetentionPolicy::recommended(), t0())
        .unwrap();
    w.plans.save(&mut plan).await.unwrap();
    w.runner.catch_up().await.unwrap();
    let before_transit = w
        .schematic
        .resource(plan.id())
        .await
        .unwrap()
        .unwrap()
        .transit;
    assert!(
        before_transit.is_some(),
        "the projector wrote the transit lock"
    );
    let before = w.snapshot().await;
    assert!(before.contains("Retención de tienda: Últimas 7 copias → GFS 7 · 4 · 6 · 1"));

    // Catching up again applies nothing; rebuilding twice gives the same read models.
    assert_eq!(w.runner.catch_up().await.unwrap(), 0);
    let replayed = w.runner.rebuild().await.unwrap();
    assert!(replayed > 20);
    assert_eq!(w.snapshot().await, before);
    // The schematic read model (transit, targets, source volume included) is reconstructible.
    let rebuilt = w.schematic.resource(plan.id()).await.unwrap().unwrap();
    assert_eq!(rebuilt.transit, before_transit);
    w.runner.rebuild().await.unwrap();
    assert_eq!(w.snapshot().await, before);
    assert_eq!(w.runner.catch_up().await.unwrap(), 0);
    let last = SqliteOutbox::new(w.db.clone()).last_id().await.unwrap();
    assert_eq!(w.runner.offset("catalog").await.unwrap(), last);

    // Remove the task and the server: the registry keeps the names, also after a rebuild.
    plan.delete(t0()).unwrap();
    w.plans.save(&mut plan).await.unwrap();
    server.remove(0, t0()).unwrap();
    w.servers.delete(&mut server).await.unwrap();
    w.runner.catch_up().await.unwrap();
    assert!(w.schematic.servers().await.unwrap().is_empty());
    assert!(w.schematic.resources().await.unwrap().is_empty());
    let check = |w: &World| {
        let catalog = w.catalog.clone();
        async move {
            let page = catalog
                .list_versions(&VersionFilter::default(), PageRequest::first(10))
                .await
                .unwrap();
            assert_eq!(page.total, 2, "versions are history");
            assert!(page.items.iter().all(|v| v.server_name == "web-01"));
            assert!(page.items.iter().all(|v| v.plan_name == "tienda"));
        }
    };
    check(&w).await;
    assert!(
        w.messages()
            .await
            .contains(&"Servidor web-01 eliminado".to_owned())
    );
    let after_removal = w.snapshot().await;
    w.runner.rebuild().await.unwrap();
    check(&w).await;
    assert_eq!(w.snapshot().await, after_removal);
    assert!(
        w.plans.get(plan.id()).await.unwrap().is_some(),
        "plans are soft-deleted"
    );
    assert!(w.runs.list_active().await.unwrap().is_empty());
}

#[tokio::test]
async fn system_entries_survive_a_rebuild() {
    use arka_infrastructure::persistence::SqliteActivityLog;
    let w = world().await;
    seed(&w).await;
    SqliteActivityLog::new(w.db.clone())
        .record(
            t0(),
            ActivityCategory::System,
            ActivityLevel::Info,
            "system.started",
            "Arka iniciada",
        )
        .await
        .unwrap();
    w.runner.catch_up().await.unwrap();
    let before = w.messages().await;
    w.runner.rebuild().await.unwrap();
    let mut after = w.messages().await;
    let mut sorted = before.clone();
    sorted.sort();
    after.sort();
    assert_eq!(after, sorted);
    assert!(after.contains(&"Arka iniciada".to_owned()));
}

/// Two passes at once (the relay task and the last pass of `Backend::shutdown`) must not
/// apply the same event twice: the activity log would get duplicated entries.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_catch_ups_apply_each_event_once() {
    let w = world().await;
    seed(&w).await;
    let other = ProjectionRunner::standard(w.db.clone());
    let (a, b) = tokio::join!(w.runner.catch_up(), other.catch_up());
    a.unwrap();
    b.unwrap();
    let messages = w.messages().await;
    let mut unique = messages.clone();
    unique.sort();
    unique.dedup();
    assert_eq!(messages.len(), unique.len(), "{messages:#?}");
}
