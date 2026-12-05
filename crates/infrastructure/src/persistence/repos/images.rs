//! `ImageRepository` over the `images` table (SDD §6.10.1, §13): normalised PNGs stored as
//! BLOBs, deduplicated by SHA-256. A server or group uses an image when its `icon` column is
//! `img:<id>`.

use arka_application::ports::{ImageRepository, NormalizedImage, RepoError, StoredImage};
use arka_domain::shared::{ImageId, Sha256};
use async_trait::async_trait;
use chrono::{DateTime, Utc};

use crate::persistence::Database;
use crate::persistence::codec::{db_err, parse, parse_ts, ts, u32_of, valid};
use crate::persistence::tx::{read, write};

/// `true` when no server or group uses the image `?1` (`img:<id>`).
const UNREFERENCED: &str = "NOT EXISTS (SELECT 1 FROM servers WHERE icon = 'img:' || images.id)
     AND NOT EXISTS (SELECT 1 FROM server_groups WHERE icon = 'img:' || images.id)";

#[derive(sqlx::FromRow)]
struct ImageRow {
    id: String,
    sha256: String,
    mime: String,
    width: i64,
    bytes: Vec<u8>,
    created_at: String,
}

/// SQLite implementation of [`ImageRepository`].
#[derive(Debug, Clone)]
pub struct SqliteImageRepository {
    db: Database,
}

impl SqliteImageRepository {
    #[must_use]
    pub const fn new(db: Database) -> Self {
        Self { db }
    }
}

#[async_trait]
impl ImageRepository for SqliteImageRepository {
    async fn store(
        &self,
        id: ImageId,
        image: &NormalizedImage,
        now: DateTime<Utc>,
    ) -> Result<ImageId, RepoError> {
        let sha = image.sha256.as_str().to_owned();
        let bytes = image.png.clone();
        let size = i64::from(image.size);
        let id = id.to_string();
        let now = ts(now);
        let stored: String = write(&self.db, move |c| {
            Box::pin(async move {
                sqlx::query(
                    "INSERT INTO images (id, sha256, mime, width, height, bytes, created_at)
                     VALUES (?, ?, 'image/png', ?, ?, ?, ?)
                     ON CONFLICT (sha256) DO NOTHING",
                )
                .bind(&id)
                .bind(&sha)
                .bind(size)
                .bind(size)
                .bind(bytes)
                .bind(&now)
                .execute(&mut *c)
                .await
                .map_err(db_err)?;
                sqlx::query_scalar("SELECT id FROM images WHERE sha256 = ?")
                    .bind(&sha)
                    .fetch_one(&mut *c)
                    .await
                    .map_err(db_err)
            })
        })
        .await?;
        parse(&stored)
    }

    async fn get(&self, id: ImageId) -> Result<Option<StoredImage>, RepoError> {
        let id = id.to_string();
        let row = read(&self.db, move |c| {
            Box::pin(async move {
                sqlx::query_as::<_, ImageRow>(
                    "SELECT id, sha256, mime, width, bytes, created_at FROM images WHERE id = ?",
                )
                .bind(id)
                .fetch_optional(&mut *c)
                .await
                .map_err(db_err)
            })
        })
        .await?;
        row.map(|r| {
            Ok(StoredImage {
                id: parse(&r.id)?,
                sha256: valid(Sha256::new(r.sha256))?,
                mime: r.mime,
                size: u32_of(r.width)?,
                bytes: r.bytes,
                created_at: parse_ts(&r.created_at)?,
            })
        })
        .transpose()
    }

    async fn exists(&self, id: ImageId) -> Result<bool, RepoError> {
        let id = id.to_string();
        read(&self.db, move |c| {
            Box::pin(async move {
                sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM images WHERE id = ?")
                    .bind(id)
                    .fetch_one(&mut *c)
                    .await
                    .map(|n| n > 0)
                    .map_err(db_err)
            })
        })
        .await
    }

    async fn delete_if_unreferenced(&self, id: ImageId) -> Result<bool, RepoError> {
        let id = id.to_string();
        write(&self.db, move |c| {
            Box::pin(async move {
                let sql = format!("DELETE FROM images WHERE id = ? AND {UNREFERENCED}");
                sqlx::query(sqlx::AssertSqlSafe((sql).as_str()))
                    .bind(id)
                    .execute(&mut *c)
                    .await
                    .map(|r| r.rows_affected() > 0)
                    .map_err(db_err)
            })
        })
        .await
    }

    async fn purge_unreferenced(&self, before: DateTime<Utc>) -> Result<u64, RepoError> {
        let before = ts(before);
        write(&self.db, move |c| {
            Box::pin(async move {
                let sql = format!("DELETE FROM images WHERE created_at < ? AND {UNREFERENCED}");
                sqlx::query(sqlx::AssertSqlSafe((sql).as_str()))
                    .bind(before)
                    .execute(&mut *c)
                    .await
                    .map(|r| r.rows_affected())
                    .map_err(db_err)
            })
        })
        .await
    }
}
