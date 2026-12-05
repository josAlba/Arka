//! SQLite storage of the SourceControl context: `git_repositories` (aggregate + outbox in one
//! transaction, optimistic version) and `git_capabilities`.

use arka_application::ports::RepoError;
use arka_application::source_control::ports::{
    ExecCapability, ExecCapabilityStore, GitRepositoryRepository,
};
use arka_domain::inventory::AccessKind;
use arka_domain::shared::{GitRepoId, ServerId};
use arka_domain::source_control::{GitRepository, GitRepositoryParts};
use arka_domain::tasks::RemotePath;
use async_trait::async_trait;

use super::model::{mode_of, mode_str};
use crate::persistence::Database;
use crate::persistence::codec::{
    conflict_or_backend, db_err, int, parse, parse_ts, ts, uint, valid,
};
use crate::persistence::model::enums;
use crate::persistence::repos::outbox::{encode_all, insert_events};
use crate::persistence::tx::{read, write};

const COLUMNS: &str = "id, server_id, access, path, mode, detected_at, pinned, version";

#[derive(sqlx::FromRow)]
struct RepoRow {
    id: String,
    server_id: String,
    access: String,
    path: String,
    mode: String,
    detected_at: String,
    pinned: i64,
    version: i64,
}

impl RepoRow {
    fn into_domain(self) -> Result<GitRepository, RepoError> {
        Ok(GitRepository::restore(GitRepositoryParts {
            id: parse(&self.id)?,
            server: parse(&self.server_id)?,
            access: enums::access_kind(&self.access)?,
            path: valid(RemotePath::new(&self.path))?,
            mode: mode_of(&self.mode)?,
            detected_at: parse_ts(&self.detected_at)?,
            pinned: self.pinned != 0,
            version: uint(self.version)?,
        }))
    }
}

fn restored(repo: &GitRepository, version: u64) -> GitRepository {
    GitRepository::restore(GitRepositoryParts {
        id: repo.id(),
        server: repo.server(),
        access: repo.access(),
        path: repo.path().clone(),
        mode: repo.mode(),
        detected_at: repo.detected_at(),
        pinned: repo.is_pinned(),
        version,
    })
}

/// SQLite implementation of [`GitRepositoryRepository`].
#[derive(Debug, Clone)]
pub struct SqliteGitRepositoryRepository {
    db: Database,
}

impl SqliteGitRepositoryRepository {
    #[must_use]
    pub const fn new(db: Database) -> Self {
        Self { db }
    }

    async fn one(
        &self,
        sql: String,
        binds: Vec<String>,
    ) -> Result<Option<GitRepository>, RepoError> {
        read(&self.db, move |c| {
            Box::pin(async move {
                let mut q = sqlx::query_as::<_, RepoRow>(sqlx::AssertSqlSafe((sql).as_str()));
                for b in &binds {
                    q = q.bind(b);
                }
                q.fetch_optional(&mut *c)
                    .await
                    .map_err(db_err)?
                    .map(RepoRow::into_domain)
                    .transpose()
            })
        })
        .await
    }
}

#[async_trait]
impl GitRepositoryRepository for SqliteGitRepositoryRepository {
    async fn get(&self, id: GitRepoId) -> Result<Option<GitRepository>, RepoError> {
        self.one(
            format!("SELECT {COLUMNS} FROM git_repositories WHERE id = ?"),
            vec![id.to_string()],
        )
        .await
    }

    async fn list(&self, server: Option<ServerId>) -> Result<Vec<GitRepository>, RepoError> {
        let server = server.map(|s| s.to_string());
        read(&self.db, move |c| {
            Box::pin(async move {
                let rows = match &server {
                    Some(s) => sqlx::query_as::<_, RepoRow>(sqlx::AssertSqlSafe(format!(
                        "SELECT {COLUMNS} FROM git_repositories WHERE server_id = ? ORDER BY path"
                    )))
                    .bind(s)
                    .fetch_all(&mut *c)
                    .await,
                    None => {
                        sqlx::query_as::<_, RepoRow>(sqlx::AssertSqlSafe(format!(
                            "SELECT {COLUMNS} FROM git_repositories ORDER BY server_id, path"
                        )))
                        .fetch_all(&mut *c)
                        .await
                    }
                }
                .map_err(db_err)?;
                rows.into_iter().map(RepoRow::into_domain).collect()
            })
        })
        .await
    }

    async fn find(
        &self,
        server: ServerId,
        path: &RemotePath,
    ) -> Result<Option<GitRepository>, RepoError> {
        self.one(
            format!("SELECT {COLUMNS} FROM git_repositories WHERE server_id = ? AND path = ?"),
            vec![server.to_string(), path.to_string()],
        )
        .await
    }

    async fn save(&self, repo: &mut GitRepository) -> Result<(), RepoError> {
        let events = encode_all(&repo.pull_events())?;
        let expected = repo.version();
        let current = int(expected)?;
        let next = int(expected + 1)?;
        let id = repo.id().to_string();
        let server = repo.server().to_string();
        let access = repo.access().as_str().to_owned();
        let path = repo.path().to_string();
        let mode = mode_str(repo.mode()).to_owned();
        let detected_at = ts(repo.detected_at());
        let pinned = i64::from(repo.is_pinned());
        write(&self.db, move |c| {
            Box::pin(async move {
                let done = if current == 0 {
                    sqlx::query(
                        "INSERT INTO git_repositories
                            (id, server_id, access, path, mode, detected_at, pinned, version)
                         VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
                    )
                    .bind(&id)
                    .bind(&server)
                    .bind(&access)
                    .bind(&path)
                    .bind(&mode)
                    .bind(&detected_at)
                    .bind(pinned)
                    .bind(next)
                    .execute(&mut *c)
                    .await
                    .map_err(|e| conflict_or_backend(e, "git_repository", &id))?
                } else {
                    sqlx::query(
                        "UPDATE git_repositories SET access = ?, mode = ?, pinned = ?, version = ?
                         WHERE id = ? AND version = ?",
                    )
                    .bind(&access)
                    .bind(&mode)
                    .bind(pinned)
                    .bind(next)
                    .bind(&id)
                    .bind(current)
                    .execute(&mut *c)
                    .await
                    .map_err(db_err)?
                };
                if done.rows_affected() == 0 {
                    return Err(RepoError::Conflict {
                        entity: "git_repository",
                        id,
                    });
                }
                insert_events(c, &events).await
            })
        })
        .await?;
        *repo = restored(repo, expected + 1);
        Ok(())
    }

    async fn delete(&self, repo: &mut GitRepository) -> Result<(), RepoError> {
        let events = encode_all(&repo.pull_events())?;
        let id = repo.id().to_string();
        write(&self.db, move |c| {
            Box::pin(async move {
                sqlx::query("DELETE FROM git_repositories WHERE id = ?")
                    .bind(&id)
                    .execute(&mut *c)
                    .await
                    .map_err(db_err)?;
                insert_events(c, &events).await
            })
        })
        .await
    }
}

#[derive(sqlx::FromRow)]
struct CapabilityRow {
    server_id: String,
    access: String,
    can_exec: i64,
    git_version: Option<String>,
    checked_at: String,
}

impl CapabilityRow {
    fn into_port(self) -> Result<ExecCapability, RepoError> {
        Ok(ExecCapability {
            server: parse(&self.server_id)?,
            access: enums::access_kind(&self.access)?,
            can_exec: self.can_exec != 0,
            git_version: self.git_version,
            checked_at: parse_ts(&self.checked_at)?,
        })
    }
}

/// SQLite implementation of [`ExecCapabilityStore`].
#[derive(Debug, Clone)]
pub struct SqliteCapabilityStore {
    db: Database,
}

impl SqliteCapabilityStore {
    #[must_use]
    pub const fn new(db: Database) -> Self {
        Self { db }
    }
}

#[async_trait]
impl ExecCapabilityStore for SqliteCapabilityStore {
    async fn get(
        &self,
        server: ServerId,
        access: AccessKind,
    ) -> Result<Option<ExecCapability>, RepoError> {
        let (server, access) = (server.to_string(), access.as_str().to_owned());
        read(&self.db, move |c| {
            Box::pin(async move {
                sqlx::query_as::<_, CapabilityRow>(
                    "SELECT server_id, access, can_exec, git_version, checked_at
                     FROM git_capabilities WHERE server_id = ? AND access = ?",
                )
                .bind(&server)
                .bind(&access)
                .fetch_optional(&mut *c)
                .await
                .map_err(db_err)?
                .map(CapabilityRow::into_port)
                .transpose()
            })
        })
        .await
    }

    async fn list(&self, server: Option<ServerId>) -> Result<Vec<ExecCapability>, RepoError> {
        let server = server.map(|s| s.to_string());
        read(&self.db, move |c| {
            Box::pin(async move {
                let sql = "SELECT server_id, access, can_exec, git_version, checked_at
                           FROM git_capabilities WHERE (?1 IS NULL OR server_id = ?1)
                           ORDER BY server_id, access";
                sqlx::query_as::<_, CapabilityRow>(sql)
                    .bind(&server)
                    .fetch_all(&mut *c)
                    .await
                    .map_err(db_err)?
                    .into_iter()
                    .map(CapabilityRow::into_port)
                    .collect()
            })
        })
        .await
    }

    async fn put(&self, capability: &ExecCapability) -> Result<(), RepoError> {
        let row = (
            capability.server.to_string(),
            capability.access.as_str().to_owned(),
            i64::from(capability.can_exec),
            capability.git_version.clone(),
            ts(capability.checked_at),
        );
        write(&self.db, move |c| {
            Box::pin(async move {
                sqlx::query(
                    "INSERT INTO git_capabilities (server_id, access, can_exec, git_version, checked_at)
                     VALUES (?, ?, ?, ?, ?)
                     ON CONFLICT (server_id, access) DO UPDATE SET
                        can_exec = excluded.can_exec, git_version = excluded.git_version,
                        checked_at = excluded.checked_at",
                )
                .bind(&row.0)
                .bind(&row.1)
                .bind(row.2)
                .bind(&row.3)
                .bind(&row.4)
                .execute(&mut *c)
                .await
                .map_err(db_err)?;
                Ok(())
            })
        })
        .await
    }
}
