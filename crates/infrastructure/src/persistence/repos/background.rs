//! Arka in the background (SDD §14.15) over the key/value `settings` table: the pause of the
//! scheduled copies (`schedule_pause`) and whether the "Arka sigue copiando desde la barra
//! de menús" hint was already shown (`close_hint_shown`). Neither is a setting of the user,
//! so `SettingsRepository` does not see them.

use arka_application::background::ports::{SchedulePause, SchedulePauseStore};
use arka_application::ports::RepoError;
use async_trait::async_trait;
use chrono::{DateTime, Utc};
use tokio::sync::Mutex;

use crate::persistence::Database;
use crate::persistence::codec::{db_err, from_json, parse_ts, to_json, ts};
use crate::persistence::tx::{read, write};

const SCHEDULE_PAUSE: &str = "schedule_pause";
const CLOSE_HINT_SHOWN: &str = "close_hint_shown";

/// `schedule_pause` as stored (`null`: not paused).
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
struct PauseJson {
    since: String,
    until: Option<String>,
}

/// SQLite [`SchedulePauseStore`], cached in memory: the scheduler asks it every second.
#[derive(Debug)]
pub struct SqliteBackgroundStore {
    db: Database,
    /// `None`: not loaded yet.
    cache: Mutex<Option<Option<SchedulePause>>>,
}

impl SqliteBackgroundStore {
    #[must_use]
    pub fn new(db: Database) -> Self {
        Self {
            db,
            cache: Mutex::new(None),
        }
    }

    async fn value(&self, key: &'static str) -> Result<Option<String>, RepoError> {
        read(&self.db, move |c| {
            Box::pin(async move {
                sqlx::query_scalar("SELECT value_json FROM settings WHERE key = ?")
                    .bind(key)
                    .fetch_optional(&mut *c)
                    .await
                    .map_err(db_err)
            })
        })
        .await
    }

    async fn put(&self, key: &'static str, value: String) -> Result<(), RepoError> {
        write(&self.db, move |c| {
            Box::pin(async move {
                sqlx::query(
                    "INSERT INTO settings (key, value_json) VALUES (?, ?)
                     ON CONFLICT (key) DO UPDATE SET value_json = excluded.value_json",
                )
                .bind(key)
                .bind(value)
                .execute(&mut *c)
                .await
                .map_err(db_err)?;
                Ok(())
            })
        })
        .await
    }

    async fn load(&self) -> Result<Option<SchedulePause>, RepoError> {
        let Some(raw) = self.value(SCHEDULE_PAUSE).await? else {
            return Ok(None);
        };
        let Some(json) = from_json::<Option<PauseJson>>(&raw)? else {
            return Ok(None);
        };
        Ok(Some(SchedulePause {
            since: parse_ts(&json.since)?,
            until: json.until.as_deref().map(parse_ts).transpose()?,
        }))
    }

    async fn store(&self, pause: Option<SchedulePause>) -> Result<(), RepoError> {
        let json = pause.map(|p| PauseJson {
            since: ts(p.since),
            until: p.until.map(ts),
        });
        self.put(SCHEDULE_PAUSE, to_json(&json)?).await
    }

    /// The first time the window is closed: `true` once, then `false` for good.
    pub async fn take_close_hint(&self) -> Result<bool, RepoError> {
        let shown = match self.value(CLOSE_HINT_SHOWN).await? {
            Some(raw) => from_json::<bool>(&raw)?,
            None => false,
        };
        if shown {
            return Ok(false);
        }
        self.put(CLOSE_HINT_SHOWN, to_json(&true)?).await?;
        Ok(true)
    }
}

#[async_trait]
impl SchedulePauseStore for SqliteBackgroundStore {
    async fn get(&self) -> Result<Option<SchedulePause>, RepoError> {
        let mut cache = self.cache.lock().await;
        if let Some(pause) = *cache {
            return Ok(pause);
        }
        let pause = self.load().await?;
        *cache = Some(pause);
        Ok(pause)
    }

    async fn set(&self, pause: Option<SchedulePause>) -> Result<(), RepoError> {
        let mut cache = self.cache.lock().await;
        self.store(pause).await?;
        *cache = Some(pause);
        Ok(())
    }

    async fn expire(&self, now: DateTime<Utc>) -> Result<Option<SchedulePause>, RepoError> {
        let mut cache = self.cache.lock().await;
        let current = match *cache {
            Some(pause) => pause,
            None => self.load().await?,
        };
        match current {
            Some(pause) if !pause.is_active(now) => {
                self.store(None).await?;
                *cache = Some(None);
                Ok(Some(pause))
            }
            other => {
                *cache = Some(other);
                Ok(None)
            }
        }
    }
}
