//! Server groups over a real SQLite file (SDD §6.10, §13): the repository, `servers.group_id`,
//! the projections (`rm_server_groups`, `rm_servers.group_id`), their rebuild, the group
//! filters of the readers and the transaction of `DeleteServerGroup`.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::sync::Arc;

use arka_application::bus::CommandBus;
use arka_application::commands::DeleteServerGroup;
use arka_application::dto::{ActivityCategory, ActivityDto};
use arka_application::ports::{
    ActivityFilter, ActivityPageRequest, ActivityReader, CatalogReader, PageRequest, RepoError,
    SchematicReader, ServerGroupRepository, ServerRepository, VersionFilter,
};
use arka_application::testing::{FixedClock, mysql_access};
use arka_application::{AppContext, AppError};
use arka_domain::inventory::{
    Host, Server, ServerGroup, ServerGroupName, ServerName, compact_positions, reorder_groups,
};
use arka_domain::services::NextFireCalculator;
use arka_domain::shared::{IdentityColor, PaletteColor, ServerGroupId, ServerId};
use arka_infrastructure::persistence::{Database, Persistence};
use arka_time::Timestamp;
use pretty_assertions::assert_eq;
use tempfile::TempDir;

fn now() -> Timestamp {
    arka_time::utc_at(2026, 11, 26, 3, 15, 0).unwrap()
}

async fn persistence() -> (TempDir, Persistence) {
    let dir = tempfile::tempdir().unwrap();
    let db = Database::open(dir.path().join("arka.db")).await.unwrap();
    let p = Persistence::new(
        db,
        dir.path().join("ArkaBackups"),
        Arc::new(NextFireCalculator::utc()),
        Arc::new(FixedClock::at(now())),
    );
    (dir, p)
}

fn group(name: &str, color: PaletteColor, position: u32) -> ServerGroup {
    ServerGroup::create(
        ServerGroupId::new(),
        ServerGroupName::new(name).unwrap(),
        Some(IdentityColor::Palette(color)),
        position,
        now(),
    )
}

fn server(name: &str) -> Server {
    Server::register(
        ServerId::new(),
        ServerName::new(name).unwrap(),
        Host::parse("10.0.0.12").unwrap(),
        vec![mysql_access()],
        vec![],
        now(),
    )
    .unwrap()
}

#[tokio::test]
async fn group_round_trip_names_and_concurrency() {
    let (_dir, p) = persistence().await;
    let mut prod = group("Producción", PaletteColor::Identity2, 0);
    p.server_groups.save(&mut prod).await.unwrap();
    let stored = p.server_groups.get(prod.id()).await.unwrap().unwrap();
    assert_eq!(stored.name().as_str(), "Producción");
    assert_eq!(
        stored.color(),
        Some(IdentityColor::Palette(PaletteColor::Identity2))
    );
    assert_eq!(stored.version(), 1);
    let found = p
        .server_groups
        .find_by_name(&ServerGroupName::new("PRODUCCIÓN").unwrap())
        .await
        .unwrap();
    assert_eq!(found.map(|g| g.id()), Some(prod.id()));

    // Unique name ignoring case.
    let mut clash = group("producción", PaletteColor::Identity1, 1);
    assert!(matches!(
        p.server_groups.save(&mut clash).await,
        Err(RepoError::Conflict { .. })
    ));
    // Stale copy.
    let mut stale = stored.clone();
    prod.rename(ServerGroupName::new("Prod").unwrap(), now());
    p.server_groups.save(&mut prod).await.unwrap();
    stale.recolor(Some(IdentityColor::Palette(PaletteColor::Identity5)), now());
    assert!(matches!(
        p.server_groups.save(&mut stale).await,
        Err(RepoError::Conflict { .. })
    ));
}

#[tokio::test]
async fn list_is_by_position_and_servers_keep_their_group() {
    let (_dir, p) = persistence().await;
    let mut a = group("Producción", PaletteColor::Identity1, 0);
    let mut b = group("Clientes", PaletteColor::Identity2, 1);
    p.server_groups.save(&mut a).await.unwrap();
    p.server_groups.save(&mut b).await.unwrap();
    let mut groups = p.server_groups.list().await.unwrap();
    reorder_groups(&mut groups, &[b.id(), a.id()], now()).unwrap();
    for g in &mut groups {
        p.server_groups.save(g).await.unwrap();
    }
    let names: Vec<_> = p
        .server_groups
        .list()
        .await
        .unwrap()
        .iter()
        .map(|g| g.name().as_str().to_owned())
        .collect();
    assert_eq!(names, vec!["Clientes", "Producción"]);

    let mut web = server("web-01");
    web.move_to_group(Some(a.id()), now());
    p.servers.save(&mut web).await.unwrap();
    assert_eq!(
        p.servers.get(web.id()).await.unwrap().unwrap().group(),
        Some(a.id())
    );
    // The foreign key refuses to delete a group that still has servers.
    let mut doomed = p.server_groups.get(a.id()).await.unwrap().unwrap();
    doomed.delete(now());
    assert!(p.server_groups.delete(&mut doomed).await.is_err());
}

#[tokio::test]
async fn projections_feed_the_readers_and_rebuild_identically() {
    let (_dir, p) = persistence().await;
    let mut prod = group("Producción", PaletteColor::Identity3, 0);
    let mut clients = group("Clientes", PaletteColor::Identity4, 1);
    p.server_groups.save(&mut prod).await.unwrap();
    p.server_groups.save(&mut clients).await.unwrap();
    let mut web = server("web-01");
    web.move_to_group(Some(prod.id()), now());
    p.servers.save(&mut web).await.unwrap();
    let mut nas = server("nas");
    p.servers.save(&mut nas).await.unwrap();
    clients.recolor(Some(IdentityColor::Palette(PaletteColor::Identity7)), now());
    p.server_groups.save(&mut clients).await.unwrap();
    p.projections.catch_up().await.unwrap();

    let groups = p.schematic.server_groups().await.unwrap();
    assert_eq!(
        groups
            .iter()
            .map(|g| (g.name.as_str(), g.appearance.color, g.position))
            .collect::<Vec<_>>(),
        vec![
            (
                "Producción",
                Some(IdentityColor::Palette(PaletteColor::Identity3)),
                0
            ),
            (
                "Clientes",
                Some(IdentityColor::Palette(PaletteColor::Identity7)),
                1
            )
        ]
    );
    let rows = p.schematic.servers().await.unwrap();
    let web_row = rows.iter().find(|s| s.id == web.id()).unwrap();
    assert_eq!(web_row.group_id, Some(prod.id()));
    assert_eq!(
        rows.iter().find(|s| s.id == nas.id()).unwrap().group_id,
        None
    );

    let messages: Vec<String> = activity(&p).await.into_iter().map(|a| a.message).collect();
    assert!(messages.contains(&"Grupo Producción creado".to_owned()));
    assert!(messages.contains(&"Servidor web-01 movido al grupo Producción".to_owned()));
    assert!(messages.contains(&"Color del grupo Clientes cambiado".to_owned()));

    let before = (
        p.schematic.server_groups().await.unwrap(),
        p.schematic.servers().await.unwrap(),
    );
    p.projections.rebuild().await.unwrap();
    let after = (
        p.schematic.server_groups().await.unwrap(),
        p.schematic.servers().await.unwrap(),
    );
    assert_eq!(before, after);
}

async fn activity(p: &Persistence) -> Vec<ActivityDto> {
    p.activity
        .list_activity(
            &ActivityFilter {
                categories: vec![ActivityCategory::Config],
                ..ActivityFilter::default()
            },
            ActivityPageRequest::first(500),
        )
        .await
        .unwrap()
        .items
}

#[tokio::test]
async fn readers_filter_by_a_list_of_servers() {
    let (_dir, p) = persistence().await;
    let mut web = server("web-01");
    let mut nas = server("nas");
    p.servers.save(&mut web).await.unwrap();
    p.servers.save(&mut nas).await.unwrap();
    p.projections.catch_up().await.unwrap();
    let only_web = ActivityFilter {
        server_ids: Some(vec![web.id()]),
        ..ActivityFilter::default()
    };
    let page = p
        .activity
        .list_activity(&only_web, ActivityPageRequest::first(50))
        .await
        .unwrap();
    assert_eq!(page.items.len(), 1);
    assert_eq!(page.items[0].server_id, Some(web.id().to_string()));
    let nobody = ActivityFilter {
        server_ids: Some(vec![]),
        ..ActivityFilter::default()
    };
    assert!(
        p.activity
            .list_activity(&nobody, ActivityPageRequest::first(50))
            .await
            .unwrap()
            .items
            .is_empty()
    );
    let versions = VersionFilter {
        server_ids: Some(vec![]),
        ..VersionFilter::default()
    };
    assert_eq!(
        p.catalog
            .list_versions(&versions, PageRequest::first(50))
            .await
            .unwrap()
            .total,
        0
    );
}

#[tokio::test]
async fn delete_group_moves_its_servers_in_one_transaction() {
    let (_dir, p) = persistence().await;
    let mut prod = group("Producción", PaletteColor::Identity1, 0);
    let mut clients = group("Clientes", PaletteColor::Identity2, 1);
    p.server_groups.save(&mut prod).await.unwrap();
    p.server_groups.save(&mut clients).await.unwrap();
    let mut web = server("web-01");
    web.move_to_group(Some(prod.id()), now());
    p.servers.save(&mut web).await.unwrap();

    let ctx = context(&p);
    let bus = arka_application::commands::register_all(CommandBus::builder(p.scope.clone()), &ctx)
        .build();
    let missing = bus
        .dispatch(DeleteServerGroup {
            group_id: ServerGroupId::new().to_string(),
        })
        .await
        .unwrap_err();
    assert!(matches!(missing, AppError::NotFound { .. }));
    bus.dispatch(DeleteServerGroup {
        group_id: prod.id().to_string(),
    })
    .await
    .unwrap();
    assert_eq!(
        p.servers.get(web.id()).await.unwrap().unwrap().group(),
        None
    );
    let rest = p.server_groups.list().await.unwrap();
    assert_eq!(rest.len(), 1);
    assert_eq!(rest[0].position(), 0, "the gap is closed");

    p.projections.catch_up().await.unwrap();
    let groups = p.schematic.server_groups().await.unwrap();
    assert_eq!(groups.len(), 1);
    assert_eq!(groups[0].position, 0);
    let mut copy = rest;
    assert!(compact_positions(&mut copy).is_empty());
}

fn context(p: &Persistence) -> AppContext {
    use arka_application::testing::{
        FakeSystemInfo, MemoryRunLogs, MemorySecretStore, MemoryStorage, RecordingExecutor,
    };
    AppContext {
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
        connectors: Arc::new(arka_application::ports::ConnectorRegistry::new()),
        staging: Arc::new(MemoryStorage::default()),
        destination: Arc::new(MemoryStorage::default()),
        secrets: Arc::new(MemorySecretStore::default()),
        clock: Arc::new(FixedClock::at(now())),
        system: Arc::new(FakeSystemInfo),
        executor: Arc::new(RecordingExecutor::default()),
        run_logs: Arc::new(MemoryRunLogs::default()),
        calendar: Arc::new(NextFireCalculator::utc()),
        images: p.images.clone(),
        image_normalizer: Arc::new(arka_infrastructure::images::PngImageNormalizer),
        restores: p.restores.clone(),
    }
}
