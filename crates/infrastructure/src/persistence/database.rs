//! The SQLite database of the app (ADR-005): WAL, one writer connection and N readers.

use std::path::{Path, PathBuf};
use std::str::FromStr;
use std::sync::Arc;
use std::time::Duration;

use arka_application::format::THIS_COMPUTER;
use arka_application::ports::RepoError;
use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions, SqliteSynchronous};
use sqlx::{Sqlite, SqlitePool, Transaction};
use tokio::sync::Notify;

use super::codec::db_err;

/// How long opening a connection may take (creating the file, the WAL pragmas). It is not
/// the wait for the writer: that is [`DatabaseOptions::write_timeout`], applied in
/// [`Database::begin_write`]. A short write timeout must not make the app fail to open on a
/// busy machine, where starting SQLite's worker thread can take longer than the wait itself.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(30);

/// Tuning of [`Database::open_with`].
#[derive(Debug, Clone)]
pub struct DatabaseOptions {
    /// Connections of the read pool (default 4).
    pub readers: u32,
    /// How long a writer waits for the single write connection (default 30 s).
    pub write_timeout: Duration,
    /// SQLite `busy_timeout` of every connection (default 5 s).
    pub busy_timeout: Duration,
}

impl Default for DatabaseOptions {
    fn default() -> Self {
        Self {
            readers: 4,
            write_timeout: Duration::from_secs(30),
            busy_timeout: Duration::from_secs(5),
        }
    }
}

/// Handle to `arka.db`. Cheap to clone (pools and the signal are shared).
///
/// - **Write pool** of exactly one connection: SQLite has a single writer, so serialising in
///   the pool avoids `SQLITE_BUSY` and makes outbox ids follow the commit order.
/// - **Read pool** of N connections (WAL lets them read while the writer writes).
/// - **Outbox signal**: notified after every commit made through this handle, so the
///   [`crate::events::OutboxRelay`] wakes up without polling.
#[derive(Clone)]
pub struct Database {
    pub(crate) write: SqlitePool,
    pub(crate) read: SqlitePool,
    signal: Arc<Notify>,
    path: PathBuf,
    write_timeout: Duration,
}

impl std::fmt::Debug for Database {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Database")
            .field("path", &self.path)
            .finish()
    }
}

impl Database {
    /// Opens (or creates) the database at `path` with the default options and applies the
    /// pending migrations. The parent folder is created if needed. In the app the path is
    /// `~/Library/Application Support/Arka/arka.db`.
    pub async fn open(path: impl AsRef<Path>) -> Result<Self, RepoError> {
        Self::open_with(path, DatabaseOptions::default()).await
    }

    /// [`Database::open`] with explicit options.
    pub async fn open_with(
        path: impl AsRef<Path>,
        options: DatabaseOptions,
    ) -> Result<Self, RepoError> {
        let path = path.as_ref().to_path_buf();
        if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
            tokio::fs::create_dir_all(parent)
                .await
                .map_err(|e| RepoError::Backend(format!("cannot create {parent:?}: {e}")))?;
        }
        let base = SqliteConnectOptions::from_str("sqlite://")
            .map_err(db_err)?
            .filename(&path)
            .journal_mode(SqliteJournalMode::Wal)
            .synchronous(SqliteSynchronous::Normal)
            .foreign_keys(true)
            .busy_timeout(options.busy_timeout);
        let connect_timeout = CONNECT_TIMEOUT.max(options.write_timeout);
        let write = SqlitePoolOptions::new()
            .max_connections(1)
            .min_connections(1)
            // Bounds the connection itself; waiting for it is bounded in `begin_write`.
            .acquire_timeout(connect_timeout)
            // The writer is never recycled: it may hold the task-local transaction.
            .idle_timeout(None)
            .max_lifetime(None)
            .connect_with(base.clone().create_if_missing(true))
            .await
            .map_err(db_err)?;
        sqlx::migrate!("./migrations")
            .run(&write)
            .await
            .map_err(|e| RepoError::Backend(format!("migration failed: {e}")))?;
        name_this_computer(&write, THIS_COMPUTER).await?;
        let read = SqlitePoolOptions::new()
            .max_connections(options.readers.max(1))
            .acquire_timeout(connect_timeout)
            .connect_with(base.read_only(true))
            .await
            .map_err(db_err)?;
        Ok(Self {
            write,
            read,
            signal: Arc::new(Notify::new()),
            path,
            write_timeout: options.write_timeout,
        })
    }

    /// Begins a transaction on the single write connection, waiting for it at most
    /// [`DatabaseOptions::write_timeout`].
    pub(crate) async fn begin_write(&self) -> Result<Transaction<'static, Sqlite>, RepoError> {
        let conn = tokio::time::timeout(self.write_timeout, self.write.acquire())
            .await
            .map_err(|_| {
                RepoError::Backend(format!(
                    "timed out after {:?} waiting for the write connection",
                    self.write_timeout
                ))
            })?
            .map_err(db_err)?;
        Transaction::begin(conn, None).await.map_err(db_err)
    }

    /// Path of the database file.
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Notified after every commit (outbox relay wake-up).
    #[must_use]
    pub fn outbox_signal(&self) -> Arc<Notify> {
        self.signal.clone()
    }

    pub(crate) fn notify_commit(&self) {
        self.signal.notify_one();
    }

    /// Closes both pools (waits for the connections in use).
    pub async fn close(&self) {
        self.read.close().await;
        self.write.close().await;
    }
}

/// Migration 0010 names the default destination "Este Mac" on every system. On Windows and
/// Linux it takes the name of the platform, unless the user already chose one (or another
/// destination has it).
async fn name_this_computer(pool: &SqlitePool, name: &str) -> Result<(), RepoError> {
    sqlx::query(
        "UPDATE OR IGNORE destinations SET name = ?1, name_key = ?2 \
         WHERE kind = 'thisMac' AND name = 'Este Mac' AND name <> ?1",
    )
    .bind(name)
    .bind(name.to_lowercase())
    .execute(pool)
    .await
    .map_err(db_err)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn this_computer(db: &Database) -> (String, String) {
        sqlx::query_as("SELECT name, name_key FROM destinations WHERE kind = 'thisMac'")
            .fetch_one(&db.write)
            .await
            .unwrap()
    }

    #[tokio::test]
    async fn the_default_destination_is_named_after_the_system() {
        let dir = tempfile::tempdir().unwrap();
        let db = Database::open(&dir.path().join("arka.db")).await.unwrap();
        assert_eq!(this_computer(&db).await.0, THIS_COMPUTER);

        // A database whose destination still has the name of the migration.
        sqlx::query("UPDATE destinations SET name = 'Este Mac', name_key = 'este mac'")
            .execute(&db.write)
            .await
            .unwrap();
        name_this_computer(&db.write, "Este equipo").await.unwrap();
        assert_eq!(
            this_computer(&db).await,
            ("Este equipo".to_owned(), "este equipo".to_owned())
        );

        // A name the user chose is never touched.
        sqlx::query(
            "UPDATE destinations SET name = 'Servidor de casa', name_key = 'servidor de casa'",
        )
        .execute(&db.write)
        .await
        .unwrap();
        name_this_computer(&db.write, "Este equipo").await.unwrap();
        assert_eq!(this_computer(&db).await.0, "Servidor de casa");
    }
}
