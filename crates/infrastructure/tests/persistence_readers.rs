//! Readers: filters and pagination of the registry of copies and of the activity log.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use arka_application::dto::{
    ActivityCategory, ActivityDto, ActivityLevel, SourceKindDto, VersionStatusDto,
};
use arka_application::ports::{
    ActivityFilter, ActivityPageRequest, ActivityReader, CatalogReader, PageRequest,
    PlanRepository, ServerRepository, VersionFilter, VersionRepository,
};
use arka_application::testing::{mysql_access, sftp_access};
use arka_domain::catalog::{
    BackupVersion, ContentsSummary, DeletionReason, NewVersion, RepositoryPath,
};
use arka_domain::inventory::{AccessKind, Host, Server, ServerName};
use arka_domain::shared::{ByteSize, PlanId, RunId, ServerId, Sha256, VersionId};
use arka_domain::tasks::{
    BackupOptions, BackupPlan, DbName, MisfirePolicy, NewPlan, PlanName, RemotePath,
    RetentionPolicy, Schedule, Source, TableSelection,
};
use arka_infrastructure::persistence::{
    Database, ProjectionRunner, SqliteActivityLog, SqliteActivityReader, SqliteCatalogReader,
    SqlitePlanRepository, SqliteServerRepository, SqliteVersionRepository,
};
use arka_time::{SignedDuration, Timestamp};
use pretty_assertions::assert_eq;

fn t0() -> Timestamp {
    arka_time::utc_at(2026, 11, 1, 3, 15, 0).unwrap()
}

struct Fixture {
    _dir: tempfile::TempDir,
    db: Database,
    catalog: SqliteCatalogReader,
    activity: SqliteActivityReader,
    web: Server,
    crm: Server,
    shop: BackupPlan,
}

fn plan(server: &Server, name: &str, source: Source) -> BackupPlan {
    BackupPlan::create(
        NewPlan {
            id: PlanId::new(),
            name: PlanName::new(name).unwrap(),
            source,
            schedule: Schedule::Manual,
            misfire: MisfirePolicy::RunOnce,
            retention: RetentionPolicy::keep_all(),
            options: BackupOptions::default(),
        },
        server,
        &[],
        t0(),
    )
    .unwrap()
}

fn db_source(name: &str) -> Source {
    Source::Database {
        access: AccessKind::MySql,
        database: DbName::new(name).unwrap(),
        selection: TableSelection::all(),
        container: None,
        file: None,
    }
}

fn version(plan: &BackupPlan, day: i64) -> BackupVersion {
    let at = t0() + SignedDuration::from_hours(24 * (day));
    let files = matches!(plan.source(), Source::Files { .. });
    BackupVersion::record(
        NewVersion {
            id: VersionId::new(),
            plan: plan.id(),
            server: plan.server_id(),
            run: RunId::new(),
            kind: plan.source().kind(),
            created_at: at,
            file: RepositoryPath::in_subdir(
                plan.repo_subdir(),
                &format!("{}.zip", at.strftime("%Y-%m-%d_%H%M%S")),
            )
            .unwrap(),
            original_size: ByteSize::new(1000),
            stored_size: ByteSize::new(100 + u64::try_from(day).unwrap()),
            sha256: Sha256::new("0".repeat(64)).unwrap(),
            contents: if files {
                ContentsSummary::Files {
                    files: 10,
                    directories: 1,
                    breakdown: vec![],
                }
            } else {
                ContentsSummary::Database {
                    tables: 2,
                    rows: 10,
                    excluded_data: vec![],
                    server_version: None,
                    breakdown: vec![],
                }
            },
            warnings: 0,
            dedup: None,
        },
        at,
    )
}

/// web-01: shop (DB, 10 versions) and /var/www (files, 5 versions); crm-db: crm (DB,
/// 3 versions). Some pinned, some deleted.
async fn fixture() -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let db = Database::open(dir.path().join("arka.db")).await.unwrap();
    let servers = SqliteServerRepository::new(db.clone());
    let plans = SqlitePlanRepository::new(db.clone());
    let versions = SqliteVersionRepository::new(db.clone());
    let make_server = |name: &str, accesses| {
        Server::register(
            ServerId::new(),
            ServerName::new(name).unwrap(),
            Host::parse("10.0.0.1").unwrap(),
            accesses,
            vec![],
            t0(),
        )
        .unwrap()
    };
    let mut web = make_server("web-01", vec![mysql_access(), sftp_access(None)]);
    let mut crm = make_server("crm-db", vec![mysql_access()]);
    servers.save(&mut web).await.unwrap();
    servers.save(&mut crm).await.unwrap();
    let mut shop = plan(&web, "shop", db_source("shop"));
    let mut www = plan(
        &web,
        "Web pública",
        Source::Files {
            access: AccessKind::Sftp,
            root: RemotePath::new("/var/www").unwrap(),
            include: vec![],
            exclude: vec![],
            follow_symlinks: false,
            preserve_metadata: true,
            volume: None,
            selection: arka_domain::tasks::FileSelectionOptions::default(),
            docker_volume: None,
        },
    );
    let mut crm_db = plan(&crm, "crm", db_source("crm"));
    for p in [&mut shop, &mut www, &mut crm_db] {
        plans.save(p).await.unwrap();
    }
    for day in 0..10 {
        let mut v = version(&shop, day);
        if day == 3 {
            v.pin(t0()).unwrap();
        }
        if day < 2 {
            v.delete(DeletionReason::Manual, t0()).unwrap();
        }
        versions.save(&mut v).await.unwrap();
    }
    for day in 0..5 {
        versions.save(&mut version(&www, day)).await.unwrap();
    }
    for day in 0..3 {
        versions.save(&mut version(&crm_db, day)).await.unwrap();
    }
    ProjectionRunner::standard(db.clone())
        .catch_up()
        .await
        .unwrap();
    Fixture {
        catalog: SqliteCatalogReader::new(db.clone()),
        activity: SqliteActivityReader::new(db.clone()),
        db,
        _dir: dir,
        web,
        crm,
        shop,
    }
}

impl Fixture {
    async fn versions(&self, filter: VersionFilter) -> (u64, Vec<String>) {
        let page = self
            .catalog
            .list_versions(&filter, PageRequest::first(100))
            .await
            .unwrap();
        (page.total, page.items.into_iter().map(|v| v.file).collect())
    }
}

#[tokio::test]
async fn registry_filters() {
    let f = fixture().await;
    let all = f.versions(VersionFilter::default()).await;
    assert_eq!(all.0, 18);
    let by_plan = f
        .versions(VersionFilter {
            plan_id: Some(f.shop.id()),
            ..VersionFilter::default()
        })
        .await;
    assert_eq!(by_plan.0, 10);
    assert!(
        by_plan
            .1
            .iter()
            .all(|file| file.starts_with("web-01/db-shop/"))
    );
    assert_eq!(
        by_plan.1.first().map(String::as_str),
        Some("web-01/db-shop/2026-11-10_031500.zip"),
        "newest first"
    );
    let by_server = f
        .versions(VersionFilter {
            server_id: Some(f.crm.id()),
            ..VersionFilter::default()
        })
        .await;
    assert_eq!(by_server.0, 3);
    let files = f
        .versions(VersionFilter {
            server_id: Some(f.web.id()),
            kind: Some(SourceKindDto::Files),
            ..VersionFilter::default()
        })
        .await;
    assert_eq!(files.0, 5);
    let deleted = f
        .versions(VersionFilter {
            statuses: vec![VersionStatusDto::Deleted],
            ..VersionFilter::default()
        })
        .await;
    assert_eq!(deleted.0, 2);
    let either = f
        .versions(VersionFilter {
            statuses: vec![VersionStatusDto::Deleted, VersionStatusDto::Available],
            ..VersionFilter::default()
        })
        .await;
    assert_eq!(either.0, 18);
    let pinned = f
        .versions(VersionFilter {
            pinned_only: true,
            ..VersionFilter::default()
        })
        .await;
    assert_eq!(
        pinned.1,
        vec!["web-01/db-shop/2026-11-04_031500.zip".to_owned()]
    );
    let window = f
        .versions(VersionFilter {
            from: Some(t0() + SignedDuration::from_hours(48)),
            to: Some(t0() + SignedDuration::from_hours(72)),
            ..VersionFilter::default()
        })
        .await;
    assert_eq!(
        window.0, 5,
        "days 2 and 3 of shop and www, day 2 of crm (inclusive)"
    );
    // Free text over plan, server and file names (ASCII case-insensitive, literal % and _).
    for (text, expected) in [
        ("WEB Púb", 5),
        ("crm", 3),
        ("11-04", 2),
        ("web-01", 15),
        ("%", 0),
        ("_", 18),
    ] {
        let found = f
            .versions(VersionFilter {
                search: Some(text.into()),
                ..VersionFilter::default()
            })
            .await;
        assert_eq!(found.0, expected, "search «{text}»");
    }
    let combined = f
        .versions(VersionFilter {
            plan_id: Some(f.shop.id()),
            statuses: vec![VersionStatusDto::Available],
            search: Some("2026-11-1".into()),
            ..VersionFilter::default()
        })
        .await;
    assert_eq!(
        combined.1,
        vec!["web-01/db-shop/2026-11-10_031500.zip".to_owned()]
    );
}

#[tokio::test]
async fn registry_pagination() {
    let f = fixture().await;
    let filter = VersionFilter {
        plan_id: Some(f.shop.id()),
        ..VersionFilter::default()
    };
    let mut seen = Vec::new();
    for page in 0..4 {
        let p = f
            .catalog
            .list_versions(&filter, PageRequest { page, page_size: 3 })
            .await
            .unwrap();
        assert_eq!((p.total, p.page, p.page_size), (10, page, 3));
        assert_eq!(p.items.len(), if page < 3 { 3 } else { 1 });
        seen.extend(p.items.into_iter().map(|v| v.created_at));
    }
    let mut sorted = seen.clone();
    sorted.sort_by(|a, b| b.cmp(a));
    sorted.dedup();
    assert_eq!(seen, sorted, "10 distinct versions, newest first");
    let beyond = f
        .catalog
        .list_versions(
            &filter,
            PageRequest {
                page: 9,
                page_size: 3,
            },
        )
        .await
        .unwrap();
    assert!(beyond.items.is_empty());
    assert_eq!(beyond.total, 10);
}

/// Every row that matches `filter`, page by page through the cursor.
async fn collect_activity(
    reader: &SqliteActivityReader,
    filter: &ActivityFilter,
    limit: u32,
) -> Vec<ActivityDto> {
    let mut out = Vec::new();
    let mut cursor = None;
    loop {
        let page = reader
            .list_activity(filter, ActivityPageRequest { limit, cursor })
            .await
            .unwrap();
        assert!(page.items.len() <= usize::try_from(limit).unwrap());
        out.extend(page.items);
        match (page.has_more, page.next_cursor) {
            (false, _) => break,
            (true, Some(next)) => cursor = Some(next),
            (true, None) => panic!("a page with more rows must carry its cursor"),
        }
    }
    out
}

#[tokio::test]
async fn activity_filters_and_pagination() {
    let f = fixture().await;
    let log = SqliteActivityLog::new(f.db.clone());
    for i in 0..3 {
        log.record(
            t0() + SignedDuration::from_hours(24 * (30 + i)),
            ActivityCategory::System,
            if i == 2 {
                ActivityLevel::Error
            } else {
                ActivityLevel::Warn
            },
            "system.disk_low",
            format!("Poco espacio en el repositorio ({i})"),
        )
        .await
        .unwrap();
    }
    let list = |filter: &ActivityFilter| {
        let reader = f.activity.clone();
        let filter = filter.clone();
        async move { collect_activity(&reader, &filter, 50).await }
    };
    let all = list(&ActivityFilter::default()).await;
    // 2 servers + 3 plans + 18 versions recorded + 1 pin + 2 deletions + 3 system entries.
    assert_eq!(all.len(), 29);
    assert_eq!(
        all[0].message, "Poco espacio en el repositorio (2)",
        "newest first"
    );
    let ids: Vec<u64> = all.iter().map(|a| a.id).collect();
    let mut unique = ids.clone();
    unique.dedup();
    assert_eq!(ids.len(), unique.len());

    let system = list(&ActivityFilter {
        categories: vec![ActivityCategory::System],
        ..ActivityFilter::default()
    })
    .await;
    assert_eq!(system.len(), 3);
    let errors = list(&ActivityFilter {
        min_level: Some(ActivityLevel::Error),
        ..ActivityFilter::default()
    })
    .await;
    assert_eq!(errors.len(), 1);
    let warn_or_more = list(&ActivityFilter {
        min_level: Some(ActivityLevel::Warn),
        ..ActivityFilter::default()
    })
    .await;
    assert_eq!(warn_or_more.len(), 3);
    let config = list(&ActivityFilter {
        categories: vec![ActivityCategory::Config, ActivityCategory::Run],
        ..ActivityFilter::default()
    })
    .await;
    assert_eq!(config.len(), 26);
    let crm = list(&ActivityFilter {
        server_id: Some(f.crm.id()),
        ..ActivityFilter::default()
    })
    .await;
    // Registered + plan created + 3 versions.
    assert_eq!(crm.len(), 5);
    let shop = list(&ActivityFilter {
        plan_id: Some(f.shop.id()),
        ..ActivityFilter::default()
    })
    .await;
    assert_eq!(shop.len(), 1 + 10 + 1 + 2);
    let manual = list(&ActivityFilter {
        search: Some("manualmente".into()),
        ..ActivityFilter::default()
    })
    .await;
    assert_eq!(manual.len(), 2);
    let window = list(&ActivityFilter {
        from: Some(t0() + SignedDuration::from_hours(720)),
        to: Some(t0() + SignedDuration::from_hours(744)),
        ..ActivityFilter::default()
    })
    .await;
    assert_eq!(window.len(), 2);
    let run = list(&ActivityFilter {
        run_id: Some(RunId::new()),
        ..ActivityFilter::default()
    })
    .await;
    assert!(run.is_empty());

    // Same order page by page, with a page size that does not divide the total.
    let paged = collect_activity(&f.activity, &ActivityFilter::default(), 10).await;
    assert_eq!(
        paged.iter().map(|a| a.id).collect::<Vec<_>>(),
        ids,
        "cursor pagination returns every row once, in the same order"
    );
}

/// Rows that share a second (the precision of `ActivityDto::ts`) must not be skipped or
/// repeated: the id breaks the tie, page by page.
#[tokio::test]
async fn activity_cursor_handles_duplicate_timestamps() {
    let f = fixture().await;
    let log = SqliteActivityLog::new(f.db.clone());
    let at = t0() + SignedDuration::from_hours(1440);
    for i in 0..7 {
        log.record(
            at,
            ActivityCategory::System,
            ActivityLevel::Info,
            "system.test",
            format!("duplicada {i}"),
        )
        .await
        .unwrap();
    }
    let filter = ActivityFilter {
        search: Some("duplicada".into()),
        ..ActivityFilter::default()
    };
    let all = collect_activity(&f.activity, &filter, 3).await;
    let messages: Vec<&str> = all.iter().map(|a| a.message.as_str()).collect();
    assert_eq!(
        messages,
        vec![
            "duplicada 6",
            "duplicada 5",
            "duplicada 4",
            "duplicada 3",
            "duplicada 2",
            "duplicada 1",
            "duplicada 0",
        ]
    );
    let ids: Vec<u64> = all.iter().map(|a| a.id).collect();
    let mut sorted = ids.clone();
    sorted.sort_unstable_by(|a, b| b.cmp(a));
    assert_eq!(ids, sorted);
    assert_eq!(ids.len(), 7);
    assert!(all.iter().all(|a| a.ts == all[0].ts));
}
