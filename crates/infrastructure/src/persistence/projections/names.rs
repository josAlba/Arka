//! Names each projector remembers from the events (`rm_names`), so a server removed from the
//! write tables still has a name in the registry and in the activity log (also on rebuild).

use arka_application::ports::RepoError;
use sqlx::SqliteConnection;

use crate::persistence::codec::db_err;

pub(super) const SERVER: &str = "server";
pub(super) const PLAN: &str = "plan";
pub(super) const VERSION: &str = "version";
pub(super) const GROUP: &str = "server_group";
/// Retention policy of a plan (`name` holds its JSON).
pub(super) const RETENTION: &str = "retention";

pub(super) async fn remember(
    c: &mut SqliteConnection,
    projector: &str,
    kind: &str,
    id: &str,
    name: &str,
    bytes: Option<i64>,
) -> Result<(), RepoError> {
    sqlx::query(
        "INSERT INTO rm_names (projector, kind, id, name, bytes) VALUES (?, ?, ?, ?, ?)
         ON CONFLICT (projector, kind, id) DO UPDATE SET
            name = excluded.name, bytes = COALESCE(excluded.bytes, rm_names.bytes)",
    )
    .bind(projector)
    .bind(kind)
    .bind(id)
    .bind(name)
    .bind(bytes)
    .execute(&mut *c)
    .await
    .map_err(db_err)?;
    Ok(())
}

/// `(name, bytes)` remembered by `projector`, if any.
pub(super) async fn recall(
    c: &mut SqliteConnection,
    projector: &str,
    kind: &str,
    id: &str,
) -> Result<Option<(String, Option<i64>)>, RepoError> {
    sqlx::query_as::<_, (String, Option<i64>)>(
        "SELECT name, bytes FROM rm_names WHERE projector = ? AND kind = ? AND id = ?",
    )
    .bind(projector)
    .bind(kind)
    .bind(id)
    .fetch_optional(&mut *c)
    .await
    .map_err(db_err)
}

/// Current name of a plan in the write table (plans are never hard-deleted).
pub(super) async fn plan_name(
    c: &mut SqliteConnection,
    id: &str,
) -> Result<Option<String>, RepoError> {
    sqlx::query_scalar::<_, String>("SELECT name FROM plans WHERE id = ?")
        .bind(id)
        .fetch_optional(&mut *c)
        .await
        .map_err(db_err)
}

/// Current name of a server in the write table (gone once removed).
pub(super) async fn server_name(
    c: &mut SqliteConnection,
    id: &str,
) -> Result<Option<String>, RepoError> {
    sqlx::query_scalar::<_, String>("SELECT name FROM servers WHERE id = ?")
        .bind(id)
        .fetch_optional(&mut *c)
        .await
        .map_err(db_err)
}

/// Forgets everything `projector` remembered (rebuild).
pub(super) async fn forget_all(c: &mut SqliteConnection, projector: &str) -> Result<(), RepoError> {
    sqlx::query("DELETE FROM rm_names WHERE projector = ?")
        .bind(projector)
        .execute(&mut *c)
        .await
        .map_err(db_err)?;
    Ok(())
}
