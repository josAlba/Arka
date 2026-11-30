//! The general bandwidth limit in the key/value `settings` table (key `bandwidth`, SDD §13).

use arka_application::bandwidth::ports::BandwidthSettingsStore;
use arka_application::ports::RepoError;
use arka_domain::shared::BandwidthPolicy;
use async_trait::async_trait;

use crate::persistence::Database;
use crate::persistence::codec::db_err;
use crate::persistence::model::dedup::{bandwidth_from_db, bandwidth_to_db};
use crate::persistence::tx::{read, write};

const KEY: &str = "bandwidth";

/// SQLite [`BandwidthSettingsStore`].
#[derive(Debug, Clone)]
pub struct SqliteBandwidthSettings {
    db: Database,
}

impl SqliteBandwidthSettings {
    #[must_use]
    pub fn new(db: Database) -> Self {
        Self { db }
    }
}

#[async_trait]
impl BandwidthSettingsStore for SqliteBandwidthSettings {
    async fn general(&self) -> Result<Option<BandwidthPolicy>, RepoError> {
        let raw: Option<String> = read(&self.db, |c| {
            Box::pin(async move {
                sqlx::query_scalar("SELECT value_json FROM settings WHERE key = ?")
                    .bind(KEY)
                    .fetch_optional(&mut *c)
                    .await
                    .map_err(db_err)
            })
        })
        .await?;
        match raw.as_deref() {
            None | Some("null") => Ok(None),
            raw => bandwidth_from_db(raw),
        }
    }

    async fn set_general(&self, policy: Option<BandwidthPolicy>) -> Result<(), RepoError> {
        let value = bandwidth_to_db(policy.as_ref())?;
        write(&self.db, move |c| {
            Box::pin(async move {
                match value {
                    Some(value) => sqlx::query(
                        "INSERT INTO settings (key, value_json) VALUES (?, ?)
                         ON CONFLICT (key) DO UPDATE SET value_json = excluded.value_json",
                    )
                    .bind(KEY)
                    .bind(value)
                    .execute(&mut *c)
                    .await
                    .map_err(db_err)?,
                    None => sqlx::query("DELETE FROM settings WHERE key = ?")
                        .bind(KEY)
                        .execute(&mut *c)
                        .await
                        .map_err(db_err)?,
                };
                Ok(())
            })
        })
        .await
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use arka_domain::shared::RateLimit;

    use super::*;

    #[tokio::test]
    async fn the_general_limit_round_trips() {
        let dir = tempfile::tempdir().unwrap();
        let db = Database::open(dir.path().join("arka.db")).await.unwrap();
        let store = SqliteBandwidthSettings::new(db);
        assert_eq!(store.general().await.unwrap(), None);
        let policy =
            BandwidthPolicy::new(Some(RateLimit::new(1_000_000).unwrap()), None, vec![]).unwrap();
        store.set_general(Some(policy.clone())).await.unwrap();
        assert_eq!(store.general().await.unwrap(), Some(policy));
        store.set_general(None).await.unwrap();
        assert_eq!(store.general().await.unwrap(), None);
    }
}
