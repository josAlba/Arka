//! Unit of work over the single write connection.
//!
//! # How transactions work
//!
//! - [`SqliteTransactionScope`] implements the application's `TransactionScope`. The
//!   transaction middleware calls it for every command whose `TRANSACTIONAL` is `true`: it
//!   opens a transaction on the write connection and runs the handler inside a
//!   **task-local** ([`tokio::task_local!`]) that holds that transaction. It commits if the
//!   handler returns `Ok` and rolls back on `Err` (or if the future is dropped / panics).
//! - Every repository, the outbox writer and the projectors write through [`write`]: if the
//!   current task has a transaction they join it (as a `SAVEPOINT`, so a failed `save` undoes
//!   only its own statements); otherwise they open and commit their own short transaction.
//!   Reads ([`read`]) also use the task-local transaction when there is one (read-your-writes
//!   inside a command) and the read pool otherwise.
//! - The task-local does **not** cross `tokio::spawn`: work spawned by a handler runs outside
//!   the transaction. While a transaction is open it owns the only write connection, so
//!   other tasks that write wait (`DatabaseOptions::write_timeout`); a handler must not wait
//!   for another task that writes, or it would deadlock until that timeout.
//! - Nested scopes join the outer transaction.
//! - After each commit the outbox signal is notified (relay wake-up).

use std::future::Future;
use std::sync::Arc;

use arka_application::AppError;
use arka_application::bus::{ErasedOutput, TransactionScope};
use arka_application::ports::RepoError;
use async_trait::async_trait;
use futures::future::BoxFuture;
use sqlx::{Connection, Sqlite, SqliteConnection, Transaction};
use tokio::sync::Mutex;

use super::Database;
use super::codec::db_err;

struct TxCell {
    tx: Mutex<Option<Transaction<'static, Sqlite>>>,
}

tokio::task_local! {
    static CURRENT_TX: Arc<TxCell>;
}

fn current() -> Option<Arc<TxCell>> {
    CURRENT_TX.try_with(Arc::clone).ok()
}

fn closed() -> RepoError {
    RepoError::Backend("the transaction is already closed".to_owned())
}

/// Runs `f` on a writable connection, atomically (see the module docs).
pub(crate) async fn write<T, F>(db: &Database, f: F) -> Result<T, RepoError>
where
    T: Send,
    F: for<'c> FnOnce(&'c mut SqliteConnection) -> BoxFuture<'c, Result<T, RepoError>> + Send,
{
    if let Some(cell) = current() {
        let mut guard = cell.tx.lock().await;
        let outer = guard.as_mut().ok_or_else(closed)?;
        let mut savepoint = Connection::begin(&mut **outer).await.map_err(db_err)?;
        let out = f(&mut savepoint).await?;
        savepoint.commit().await.map_err(db_err)?;
        Ok(out)
    } else {
        let mut tx = db.write.begin().await.map_err(db_err)?;
        let out = f(&mut tx).await?;
        tx.commit().await.map_err(db_err)?;
        db.notify_commit();
        Ok(out)
    }
}

/// Runs `f` on a connection that sees the current transaction, if any; otherwise on the
/// read pool.
pub(crate) async fn read<T, F>(db: &Database, f: F) -> Result<T, RepoError>
where
    T: Send,
    F: for<'c> FnOnce(&'c mut SqliteConnection) -> BoxFuture<'c, Result<T, RepoError>> + Send,
{
    if let Some(cell) = current() {
        let mut guard = cell.tx.lock().await;
        let tx = guard.as_mut().ok_or_else(closed)?;
        f(tx).await
    } else {
        let mut conn = db.read.acquire().await.map_err(db_err)?;
        f(&mut conn).await
    }
}

/// Runs `work` inside one write transaction bound to the current task.
pub(crate) async fn run_in_transaction<T, E, Fut>(db: &Database, work: Fut) -> Result<T, E>
where
    Fut: Future<Output = Result<T, E>>,
    E: From<RepoError>,
{
    if current().is_some() {
        return work.await;
    }
    let tx = db.write.begin().await.map_err(|e| E::from(db_err(e)))?;
    let cell = Arc::new(TxCell {
        tx: Mutex::new(Some(tx)),
    });
    let result = CURRENT_TX.scope(cell.clone(), work).await;
    let tx = cell
        .tx
        .lock()
        .await
        .take()
        .ok_or_else(|| E::from(closed()))?;
    match result {
        Ok(value) => {
            tx.commit().await.map_err(|e| E::from(db_err(e)))?;
            db.notify_commit();
            Ok(value)
        }
        Err(e) => {
            if let Err(rollback) = tx.rollback().await {
                tracing::warn!(error = %rollback, "rollback failed");
            }
            Err(e)
        }
    }
}

/// `TransactionScope` over SQLite (see the module docs).
#[derive(Debug, Clone)]
pub struct SqliteTransactionScope {
    db: Database,
}

impl SqliteTransactionScope {
    #[must_use]
    pub const fn new(db: Database) -> Self {
        Self { db }
    }
}

#[async_trait]
impl TransactionScope for SqliteTransactionScope {
    async fn run<'a>(
        &'a self,
        work: BoxFuture<'a, Result<ErasedOutput, AppError>>,
    ) -> Result<ErasedOutput, AppError> {
        run_in_transaction(&self.db, work).await
    }
}
