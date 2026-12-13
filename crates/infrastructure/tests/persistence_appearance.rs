//! Appearance of servers and groups over a real SQLite file (SDD §6.10.1, §6.13, §13): the
//! `color` / `icon` columns, the identity colour denormalised by the projection (and its
//! rebuild), uploaded images (normalisation, validation, deduplication and deletion) and
//! migration 0004 of the former `group-N` colours.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::io::Cursor;
use std::sync::Arc;

use arka_application::bus::{CommandBus, QueryBus};
use arka_application::commands::{SetServerAppearance, SetServerGroupAppearance, UploadImage};
use arka_application::dto::{
    AppearanceDto, IconRefDto, IdentityColorDto, IdentitySourceDto, PaletteColorDto,
};
use arka_application::ports::{
    ImageNormalizer, ImageRepository, SchematicReader, ServerGroupRepository, ServerRepository,
};
use arka_application::queries::{GetImage, GetSchematic};
use arka_application::testing::{FixedClock, mysql_access};
use arka_application::{AppContext, AppError};
use arka_domain::inventory::{
    Host, ImageFormat, MAX_SOURCE_SIDE, NORMALIZED_SIZE, Server, ServerGroup, ServerGroupName,
    ServerName,
};
use arka_domain::services::NextFireCalculator;
use arka_domain::shared::{
    Appearance, IconKey, IconRef, IdentityColor, ImageId, PaletteColor, ServerGroupId, ServerId,
};
use arka_infrastructure::images::{PngImageNormalizer, normalize};
use arka_infrastructure::persistence::{Database, Persistence};
use arka_time::{SignedDuration, Timestamp};
use image::{DynamicImage, ImageFormat as Codec, Rgba, RgbaImage};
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
        images: p.images.clone(),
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
        image_normalizer: Arc::new(PngImageNormalizer),
        restores: p.restores.clone(),
    }
}

fn buses(p: &Persistence) -> (CommandBus, QueryBus) {
    let ctx = context(p);
    (
        arka_application::commands::register_all(CommandBus::builder(p.scope.clone()), &ctx)
            .build(),
        arka_application::queries::register_all(QueryBus::builder(), &ctx).build(),
    )
}

fn server(name: &str) -> Server {
    let mut s = Server::register(
        ServerId::new(),
        ServerName::new(name).unwrap(),
        Host::parse("10.0.0.12").unwrap(),
        vec![mysql_access()],
        vec![],
        now(),
    )
    .unwrap();
    s.pull_events();
    s
}

fn group(name: &str, color: Option<IdentityColor>) -> ServerGroup {
    ServerGroup::create(
        ServerGroupId::new(),
        ServerGroupName::new(name).unwrap(),
        color,
        0,
        now(),
    )
}

/// A `width × height` picture: left half blue, right half orange (so a centred crop shows).
fn picture(width: u32, height: u32) -> DynamicImage {
    DynamicImage::ImageRgba8(RgbaImage::from_fn(width, height, |x, _| {
        if x < width / 2 {
            Rgba([30, 90, 220, 255])
        } else {
            Rgba([240, 140, 20, 255])
        }
    }))
}

fn encode(image: &DynamicImage, codec: Codec) -> Vec<u8> {
    let mut out = Cursor::new(Vec::new());
    match codec {
        // JPEG has no alpha.
        Codec::Jpeg => DynamicImage::ImageRgb8(image.to_rgb8()).write_to(&mut out, codec),
        _ => image.write_to(&mut out, codec),
    }
    .unwrap();
    out.into_inner()
}

/// The chunk types of a PNG, in order.
fn png_chunks(png: &[u8]) -> Vec<String> {
    assert!(png.starts_with(b"\x89PNG\r\n\x1a\n"));
    let mut chunks = Vec::new();
    let mut at = 8;
    while at + 8 <= png.len() {
        let len = u32::from_be_bytes(png[at..at + 4].try_into().unwrap()) as usize;
        chunks.push(String::from_utf8_lossy(&png[at + 4..at + 8]).into_owned());
        at += 12 + len;
    }
    chunks
}

// --- Normalisation and validation --------------------------------------------------------------

#[test]
fn every_accepted_format_becomes_a_256_png_without_metadata() {
    let source = picture(640, 360);
    for (codec, format) in [
        (Codec::Png, ImageFormat::Png),
        (Codec::Jpeg, ImageFormat::Jpeg),
        (Codec::WebP, ImageFormat::WebP),
        (Codec::Gif, ImageFormat::Gif),
    ] {
        let bytes = encode(&source, codec);
        assert_eq!(ImageFormat::sniff(&bytes).unwrap(), format, "{codec:?}");
        let out = normalize(&bytes, format).unwrap();
        assert_eq!(out.size, NORMALIZED_SIZE);
        let decoded = image::load_from_memory(&out.png).unwrap();
        assert_eq!((decoded.width(), decoded.height()), (256, 256), "{codec:?}");
        // Only the pixels survive: IHDR, IDAT(s) and IEND.
        for chunk in png_chunks(&out.png) {
            assert!(
                ["IHDR", "IDAT", "IEND"].contains(&chunk.as_str()),
                "{codec:?}: {chunk}"
            );
        }
        // Centred crop of a landscape picture: both halves are still there.
        let px = decoded.to_rgba8();
        assert!(
            px.get_pixel(20, 128)[2] > 150,
            "{codec:?}: blue on the left"
        );
        assert!(
            px.get_pixel(235, 128)[0] > 150,
            "{codec:?}: orange on the right"
        );
    }
}

#[test]
fn exif_metadata_is_removed() {
    let jpeg = encode(&picture(300, 300), Codec::Jpeg);
    // Splice an APP1/EXIF segment with a "GPS" secret right after SOI.
    let mut payload = b"Exif\0\0MM\0*\0\0\0\x08".to_vec();
    payload.extend_from_slice(b"SECRET-GPS-40.4168,-3.7038");
    let len = u16::try_from(payload.len() + 2).unwrap().to_be_bytes();
    let mut with_exif = jpeg[..2].to_vec();
    with_exif.extend_from_slice(&[0xFF, 0xE1, len[0], len[1]]);
    with_exif.extend_from_slice(&payload);
    with_exif.extend_from_slice(&jpeg[2..]);
    assert!(contains(&with_exif, b"SECRET-GPS"));

    let out = normalize(&with_exif, ImageFormat::Jpeg).unwrap();
    assert!(!contains(&out.png, b"SECRET-GPS"));
    assert!(!contains(&out.png, b"Exif"));
    assert_eq!(png_chunks(&out.png), vec!["IHDR", "IDAT", "IEND"]);
}

fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    haystack.windows(needle.len()).any(|w| w == needle)
}

#[test]
fn a_file_that_is_not_an_image_is_rejected() {
    // Not even a signature.
    assert!(ImageFormat::sniff(b"%PDF-1.7 hello").is_err());
    // A PNG signature followed by garbage: refused when decoding.
    let mut fake = b"\x89PNG\r\n\x1a\n".to_vec();
    fake.extend_from_slice(&[0x42; 64]);
    assert!(matches!(
        normalize(&fake, ImageFormat::Png),
        Err(arka_application::ports::ImageError::Unreadable(_))
    ));
}

#[test]
fn svg_is_never_accepted() {
    let svg = br#"<?xml version="1.0"?><svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><script>alert(1)</script></svg>"#;
    assert_eq!(
        ImageFormat::sniff(svg).unwrap_err(),
        arka_domain::DomainError::UnsupportedImage("svg")
    );
}

#[test]
fn a_huge_image_is_rejected_before_decoding() {
    // A narrow strip keeps the test light: one side over the limit is enough.
    let huge = encode(&picture(MAX_SOURCE_SIDE + 8, 2), Codec::Png);
    assert!(matches!(
        normalize(&huge, ImageFormat::Png),
        Err(arka_application::ports::ImageError::TooManyPixels { .. })
    ));
}

// --- Storage ---------------------------------------------------------------------------------

#[tokio::test]
async fn images_are_deduplicated_and_deleted_when_unused() {
    let (_dir, p) = persistence().await;
    let normalized = PngImageNormalizer
        .normalize(encode(&picture(64, 64), Codec::Png), ImageFormat::Png)
        .await
        .unwrap();
    let id = p
        .images
        .store(ImageId::new(), &normalized, now())
        .await
        .unwrap();
    let again = p
        .images
        .store(ImageId::new(), &normalized, now())
        .await
        .unwrap();
    assert_eq!(id, again, "same SHA-256, same image");
    let stored = p.images.get(id).await.unwrap().unwrap();
    assert_eq!(stored.mime, "image/png");
    assert_eq!(stored.bytes, normalized.png);
    assert_eq!(stored.sha256, normalized.sha256);

    // A server uses it: it survives.
    let mut web = server("web-01");
    web.set_appearance(Appearance::new(None, Some(IconRef::Image(id))), now());
    p.servers.save(&mut web).await.unwrap();
    assert!(!p.images.delete_if_unreferenced(id).await.unwrap());
    assert_eq!(
        p.images
            .purge_unreferenced(now() + SignedDuration::from_hours(24))
            .await
            .unwrap(),
        0
    );
    // Nobody uses it any more.
    web.set_appearance(Appearance::default(), now());
    p.servers.save(&mut web).await.unwrap();
    assert!(p.images.delete_if_unreferenced(id).await.unwrap());
    assert!(!p.images.exists(id).await.unwrap());
}

// --- Appearance, projections and the application --------------------------------------------

#[tokio::test]
async fn appearance_round_trips_and_the_projection_resolves_the_identity() {
    let (_dir, p) = persistence().await;
    let mut prod = group(
        "Producción",
        Some(IdentityColor::Palette(PaletteColor::Identity5)),
    );
    p.server_groups.save(&mut prod).await.unwrap();
    let mut web = server("web-01");
    web.move_to_group(Some(prod.id()), now());
    p.servers.save(&mut web).await.unwrap();
    let mut api = server("api-02");
    let store = IconRef::Library(IconKey::new("store").unwrap());
    api.move_to_group(Some(prod.id()), now());
    api.set_appearance(
        Appearance::new(IdentityColor::custom(300).ok(), Some(store)),
        now(),
    );
    p.servers.save(&mut api).await.unwrap();

    let loaded = p.servers.get(api.id()).await.unwrap().unwrap();
    assert_eq!(loaded.appearance(), api.appearance());

    let (commands, queries) = buses(&p);
    p.projections.catch_up().await.unwrap();
    let dto = queries.ask(GetSchematic).await.unwrap();
    let identity = |id: ServerId| {
        dto.servers
            .iter()
            .find(|s| s.id == id.to_string())
            .unwrap()
            .identity
            .clone()
    };
    assert_eq!(identity(web.id()).source, IdentitySourceDto::Group);
    assert_eq!(identity(web.id()).hue, PaletteColor::Identity5.hue());
    assert_eq!(identity(api.id()).source, IdentitySourceDto::Own);
    assert_eq!(identity(api.id()).hue, 300);
    assert_eq!(
        identity(api.id()).icon,
        Some(IconRefDto::Library {
            key: "store".into()
        })
    );

    // Recolouring the group repaints the servers that inherit it.
    commands
        .dispatch(SetServerGroupAppearance {
            group_id: prod.id().to_string(),
            appearance: AppearanceDto {
                color: Some(IdentityColorDto::Palette {
                    color: PaletteColorDto::Identity9,
                }),
                icon: None,
            },
        })
        .await
        .unwrap();
    p.projections.catch_up().await.unwrap();
    let rows = p.schematic.servers().await.unwrap();
    let web_row = rows.iter().find(|r| r.id == web.id()).unwrap();
    assert_eq!(
        web_row.group_color,
        Some(IdentityColor::Palette(PaletteColor::Identity9))
    );
    let groups = p.schematic.server_groups().await.unwrap();
    assert_eq!(
        groups[0].appearance.color,
        Some(IdentityColor::Palette(PaletteColor::Identity9))
    );

    // The read model rebuilds identically from the outbox.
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

#[tokio::test]
async fn upload_set_and_remove_an_image_through_the_buses() {
    let (_dir, p) = persistence().await;
    let mut web = server("web-01");
    p.servers.save(&mut web).await.unwrap();
    let (commands, queries) = buses(&p);

    let uploaded = commands
        .dispatch(UploadImage {
            bytes: encode(&picture(500, 300), Codec::Jpeg),
        })
        .await
        .unwrap();
    assert_eq!(uploaded.size, 256);
    let image = queries
        .ask(GetImage {
            image_id: uploaded.id.clone(),
        })
        .await
        .unwrap();
    assert_eq!(image.mime, "image/png");

    commands
        .dispatch(SetServerAppearance {
            server_id: web.id().to_string(),
            appearance: AppearanceDto {
                color: None,
                icon: Some(IconRefDto::Image {
                    id: uploaded.id.clone(),
                }),
            },
        })
        .await
        .unwrap();
    // "Quitar": the image goes with it.
    commands
        .dispatch(SetServerAppearance {
            server_id: web.id().to_string(),
            appearance: AppearanceDto::default(),
        })
        .await
        .unwrap();
    let err = queries
        .ask(GetImage {
            image_id: uploaded.id,
        })
        .await
        .unwrap_err();
    assert_eq!(err.code(), "not_found");

    // SVG is refused before anything is stored.
    let err = commands
        .dispatch(UploadImage {
            bytes: b"<svg xmlns='http://www.w3.org/2000/svg'/>".to_vec(),
        })
        .await
        .unwrap_err();
    assert!(matches!(err, AppError::Validation(_)));
}

// --- Migration 0004 ------------------------------------------------------------------------------

#[tokio::test]
async fn migration_0004_moves_group_colours_to_the_identity_palette() {
    use sqlx::{Connection, SqliteConnection};

    let dir = tempfile::tempdir().unwrap();
    let url = format!("sqlite://{}?mode=rwc", dir.path().join("old.db").display());
    let mut c = SqliteConnection::connect(&url).await.unwrap();
    for sql in [
        include_str!("../migrations/0001_initial.sql"),
        include_str!("../migrations/0002_versions_run_id.sql"),
        include_str!("../migrations/0003_server_groups.sql"),
    ] {
        sqlx::raw_sql(sql).execute(&mut c).await.unwrap();
    }
    let t = "2026-11-26T03:15:00.000000000Z";
    sqlx::query(
        "INSERT INTO server_groups (id, name, name_key, color, position, created_at, updated_at, version)
         VALUES ('g1', 'Producción', 'producción', 'group-5', 0, ?, ?, 1),
                ('g2', 'Arena', 'arena', 'group-7', 1, ?, ?, 1)",
    )
    .bind(t)
    .bind(t)
    .bind(t)
    .bind(t)
    .execute(&mut c)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO rm_server_groups (id, name, color, position, updated_at)
         VALUES ('g1', 'Producción', 'group-5', 0, ?)",
    )
    .bind(t)
    .execute(&mut c)
    .await
    .unwrap();

    sqlx::raw_sql(include_str!("../migrations/0004_appearance.sql"))
        .execute(&mut c)
        .await
        .unwrap();
    let colors: Vec<(String, Option<String>, Option<String>)> =
        sqlx::query_as("SELECT id, color, icon FROM server_groups ORDER BY id")
            .fetch_all(&mut c)
            .await
            .unwrap();
    assert_eq!(
        colors,
        vec![
            ("g1".into(), Some("identity-6".into()), None),
            ("g2".into(), Some("identity-1".into()), None)
        ]
    );
    let rm: Option<String> =
        sqlx::query_scalar("SELECT color FROM rm_server_groups WHERE id = 'g1'")
            .fetch_one(&mut c)
            .await
            .unwrap();
    assert_eq!(rm.as_deref(), Some("identity-6"));
    // Every migrated value parses as an identity colour.
    for (_, color, _) in colors {
        assert!(color.unwrap().parse::<IdentityColor>().is_ok());
    }
}
