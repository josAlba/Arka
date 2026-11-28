//! Interface preferences (SDD §14.3, §13 `ui_prefs`): one JSON object per key, which the UI
//! owns. The JSON is checked here (and by the `json_valid` constraint of the table).

use arka_application::ports::RepoError;
use arka_application::ui_prefs::ports::UiPreferencesStore;
use async_trait::async_trait;
use chrono::{DateTime, Utc};

use crate::persistence::Database;
use crate::persistence::codec::{db_err, ts};
use crate::persistence::tx::{read, write};

/// SQLite [`UiPreferencesStore`].
#[derive(Debug, Clone)]
pub struct SqliteUiPreferencesStore {
    db: Database,
}

impl SqliteUiPreferencesStore {
    #[must_use]
    pub fn new(db: Database) -> Self {
        Self { db }
    }
}

#[async_trait]
impl UiPreferencesStore for SqliteUiPreferencesStore {
    async fn get(&self, key: &str) -> Result<Option<String>, RepoError> {
        let key = key.to_owned();
        read(&self.db, move |c| {
            Box::pin(async move {
                sqlx::query_scalar("SELECT value_json FROM ui_prefs WHERE key = ?")
                    .bind(key)
                    .fetch_optional(&mut *c)
                    .await
                    .map_err(db_err)
            })
        })
        .await
    }

    async fn put(
        &self,
        key: &str,
        value: Option<String>,
        at: DateTime<Utc>,
    ) -> Result<(), RepoError> {
        if let Some(value) = &value {
            serde_json::from_str::<serde::de::IgnoredAny>(value)
                .map_err(|e| RepoError::Backend(format!("ui preference {key} is not JSON: {e}")))?;
        }
        let key = key.to_owned();
        write(&self.db, move |c| {
            Box::pin(async move {
                match value {
                    Some(value) => sqlx::query(
                        "INSERT INTO ui_prefs (key, value_json, updated_at) VALUES (?, ?, ?)
                         ON CONFLICT (key) DO UPDATE
                         SET value_json = excluded.value_json, updated_at = excluded.updated_at",
                    )
                    .bind(key)
                    .bind(value)
                    .bind(ts(at)),
                    None => sqlx::query("DELETE FROM ui_prefs WHERE key = ?").bind(key),
                }
                .execute(&mut *c)
                .await
                .map_err(db_err)?;
                Ok(())
            })
        })
        .await
    }
}
