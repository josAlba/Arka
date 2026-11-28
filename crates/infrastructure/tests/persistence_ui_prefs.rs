//! Interface preferences over a real SQLite file (SDD §14.3 "Disposición personal", §13).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use arka_application::ui_prefs::ports::UiPreferencesStore;
use arka_infrastructure::persistence::{Database, SqliteUiPreferencesStore};
use chrono::{TimeZone, Utc};
use tempfile::TempDir;

const KEY: &str = "schematic.layout.convergent";

#[tokio::test]
async fn ui_preferences_round_trip_and_survive_a_reopen() {
    let dir = TempDir::new().unwrap();
    let path = dir.path().join("arka.db");
    let at = Utc.with_ymd_and_hms(2026, 11, 28, 10, 0, 0).unwrap();
    {
        let store = SqliteUiPreferencesStore::new(Database::open(&path).await.unwrap());
        assert_eq!(store.get(KEY).await.unwrap(), None);
        store
            .put(KEY, Some(r#"{"version":1,"nodes":{}}"#.into()), at)
            .await
            .unwrap();
        // Replacing keeps one row.
        store
            .put(
                KEY,
                Some(r#"{"version":1,"nodes":{"mac":{"x":1,"y":2}}}"#.into()),
                at,
            )
            .await
            .unwrap();
        store
            .put("schematic.layout.radial", Some("{}".into()), at)
            .await
            .unwrap();
    }
    let store = SqliteUiPreferencesStore::new(Database::open(&path).await.unwrap());
    assert_eq!(
        store.get(KEY).await.unwrap().as_deref(),
        Some(r#"{"version":1,"nodes":{"mac":{"x":1,"y":2}}}"#)
    );
    store.put(KEY, None, at).await.unwrap();
    assert_eq!(store.get(KEY).await.unwrap(), None);
    assert_eq!(
        store
            .get("schematic.layout.radial")
            .await
            .unwrap()
            .as_deref(),
        Some("{}"),
        "the other mode is untouched"
    );
}

#[tokio::test]
async fn ui_preferences_reject_what_is_not_json() {
    let dir = TempDir::new().unwrap();
    let store =
        SqliteUiPreferencesStore::new(Database::open(dir.path().join("arka.db")).await.unwrap());
    let at = Utc.with_ymd_and_hms(2026, 11, 28, 10, 0, 0).unwrap();
    assert!(store.put(KEY, Some("{not json".into()), at).await.is_err());
    assert_eq!(store.get(KEY).await.unwrap(), None);
}
