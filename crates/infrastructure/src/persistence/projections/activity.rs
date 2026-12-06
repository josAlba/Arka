//! `ActivityProjector`: one readable Spanish entry in `activity` per relevant event
//! (SDD §8.2), plus [`SqliteActivityLog`] for system entries that are not domain events.

use arka_application::dto::{ActivityCategory, ActivityLevel};
use arka_application::format;
use arka_application::ports::RepoError;
use arka_application::projections::Projector;
use arka_domain::DomainEvent;
use arka_domain::catalog::{DeletionReason, RepositoryPath};
use arka_domain::inventory::ServerHealth;
use arka_domain::restore::RestoreEvent;
use arka_domain::shared::{ByteSize, PlanId, RunId, ServerGroupId, ServerId, VersionId};
use arka_domain::tasks::RetentionPolicy;
use arka_time::Timestamp;
use async_trait::async_trait;
use serde_json::{Value, json};
use sqlx::SqliteConnection;

use super::RebuildableProjector;
use super::messages::{access_label, category_str, duration, level_int, phase_label, rule_label};
use super::names::{self, GROUP, PLAN, RETENTION, SERVER, VERSION};
use crate::persistence::Database;
use crate::persistence::codec::{db_err, from_json, int, parse_ts, to_json, ts, uint};
use crate::persistence::model::tasks::RetentionJson;
use crate::persistence::tx::write;

const NAME: &str = "activity";

/// One row of `activity`.
struct Entry {
    ts: String,
    category: ActivityCategory,
    level: ActivityLevel,
    server_id: Option<String>,
    plan_id: Option<String>,
    run_id: Option<String>,
    version_id: Option<String>,
    key: &'static str,
    params: Value,
    message: String,
    from_event: bool,
}

impl Entry {
    fn new(
        at: Timestamp,
        category: ActivityCategory,
        level: ActivityLevel,
        key: &'static str,
        params: Value,
        message: String,
    ) -> Self {
        Self {
            ts: ts(at),
            category,
            level,
            server_id: None,
            plan_id: None,
            run_id: None,
            version_id: None,
            key,
            params,
            message,
            from_event: true,
        }
    }

    fn server(mut self, id: ServerId) -> Self {
        self.server_id = Some(id.to_string());
        self
    }

    fn plan(mut self, id: PlanId) -> Self {
        self.plan_id = Some(id.to_string());
        self
    }

    fn run(mut self, id: RunId) -> Self {
        self.run_id = Some(id.to_string());
        self
    }

    fn version(mut self, id: VersionId) -> Self {
        self.version_id = Some(id.to_string());
        self
    }

    async fn insert(self, c: &mut SqliteConnection) -> Result<(), RepoError> {
        sqlx::query(
            "INSERT INTO activity (ts, category, level, server_id, plan_id, run_id, version_id,
                                   message_key, params_json, message, from_event)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(self.ts)
        .bind(category_str(self.category))
        .bind(level_int(self.level))
        .bind(self.server_id)
        .bind(self.plan_id)
        .bind(self.run_id)
        .bind(self.version_id)
        .bind(self.key)
        .bind(self.params.to_string())
        .bind(self.message)
        .bind(self.from_event)
        .execute(&mut *c)
        .await
        .map_err(db_err)?;
        Ok(())
    }
}

/// Writes the activity log from the domain events (see the module docs).
#[derive(Debug, Clone)]
pub struct ActivityProjector {
    db: Database,
}

impl ActivityProjector {
    #[must_use]
    pub const fn new(db: Database) -> Self {
        Self { db }
    }
}

#[async_trait]
impl Projector for ActivityProjector {
    fn name(&self) -> &'static str {
        NAME
    }

    async fn handle(&self, event: &DomainEvent) -> Result<(), RepoError> {
        let event = event.clone();
        write(&self.db, move |c| {
            Box::pin(async move {
                remember_names(c, &event).await?;
                if let Some(entry) = describe(c, &event).await? {
                    entry.insert(c).await?;
                }
                Ok(())
            })
        })
        .await
    }
}

#[async_trait]
impl RebuildableProjector for ActivityProjector {
    /// Deletes the entries that came from events (they are regenerated identically); system
    /// entries stay.
    async fn reset(&self) -> Result<(), RepoError> {
        write(&self.db, |c| {
            Box::pin(async move {
                sqlx::query("DELETE FROM activity WHERE from_event = 1")
                    .execute(&mut *c)
                    .await
                    .map_err(db_err)?;
                names::forget_all(c, NAME).await
            })
        })
        .await
    }
}

/// Appends entries that are not domain events (app start and stop, low disk space,
/// recovered misfires…). They survive a rebuild of the read models.
#[derive(Debug, Clone)]
pub struct SqliteActivityLog {
    db: Database,
}

impl SqliteActivityLog {
    #[must_use]
    pub const fn new(db: Database) -> Self {
        Self { db }
    }

    /// Appends an entry. `key` is a stable message key (`"system.started"`), `message` the
    /// Spanish text shown in the log.
    pub async fn record(
        &self,
        at: Timestamp,
        category: ActivityCategory,
        level: ActivityLevel,
        key: &'static str,
        message: impl Into<String>,
    ) -> Result<(), RepoError> {
        let mut entry = Entry::new(at, category, level, key, json!({}), message.into());
        entry.from_event = false;
        write(&self.db, move |c| {
            Box::pin(async move { entry.insert(c).await })
        })
        .await
    }
}

/// Summary entries of the operations context (import of the configuration, rebuild of the
/// registry, verification passes).
#[async_trait::async_trait]
impl arka_application::ops::ports::ActivityRecorder for SqliteActivityLog {
    async fn record(
        &self,
        at: Timestamp,
        category: ActivityCategory,
        level: ActivityLevel,
        key: &'static str,
        message: String,
    ) -> Result<(), RepoError> {
        Self::record(self, at, category, level, key, message).await
    }
}

// --- Names --------------------------------------------------------------------------------

async fn remember_names(c: &mut SqliteConnection, event: &DomainEvent) -> Result<(), RepoError> {
    use DomainEvent as E;
    match event {
        E::ServerRegistered {
            server_id, name, ..
        }
        | E::ServerUpdated {
            server_id, name, ..
        } => names::remember(c, NAME, SERVER, &server_id.to_string(), name.as_str(), None).await,
        E::ServerGroupCreated { group_id, name, .. }
        | E::ServerGroupRenamed { group_id, name, .. } => {
            names::remember(c, NAME, GROUP, &group_id.to_string(), name.as_str(), None).await
        }
        E::PlanCreated { plan_id, name, .. } => {
            let id = plan_id.to_string();
            names::remember(c, NAME, PLAN, &id, name.as_str(), None).await?;
            if let Some(policy) = initial_retention(c, &id).await? {
                names::remember(c, NAME, RETENTION, &id, &policy, None).await?;
            }
            Ok(())
        }
        E::RetentionChanged {
            plan_id, current, ..
        } => {
            let policy = to_json(&RetentionJson::from(current))?;
            names::remember(c, NAME, RETENTION, &plan_id.to_string(), &policy, None).await
        }
        E::PlanUpdated { plan_id, .. } => {
            let id = plan_id.to_string();
            match names::plan_name(c, &id).await? {
                Some(name) => names::remember(c, NAME, PLAN, &id, &name, None).await,
                None => Ok(()),
            }
        }
        E::VersionRecorded {
            version_id,
            file,
            stored_size,
            ..
        } => {
            names::remember(
                c,
                NAME,
                VERSION,
                &version_id.to_string(),
                file.file_name(),
                Some(int(stored_size.bytes())?),
            )
            .await
        }
        _ => Ok(()),
    }
}

async fn server_name(c: &mut SqliteConnection, id: ServerId) -> Result<String, RepoError> {
    let id = id.to_string();
    if let Some((name, _)) = names::recall(c, NAME, SERVER, &id).await? {
        return Ok(name);
    }
    Ok(names::server_name(c, &id)
        .await?
        .unwrap_or_else(|| "servidor desconocido".to_owned()))
}

/// Name of a server group at this point of the event stream.
async fn group_name(c: &mut SqliteConnection, id: ServerGroupId) -> Result<String, RepoError> {
    let id = id.to_string();
    if let Some((name, _)) = names::recall(c, NAME, GROUP, &id).await? {
        return Ok(name);
    }
    Ok(
        sqlx::query_scalar::<_, String>("SELECT name FROM server_groups WHERE id = ?")
            .bind(&id)
            .fetch_optional(&mut *c)
            .await
            .map_err(db_err)?
            .unwrap_or_else(|| "grupo desconocido".to_owned()),
    )
}

/// Whether a version still has a copy that is not deleted.
async fn has_live_copies(c: &mut SqliteConnection, version: VersionId) -> Result<bool, RepoError> {
    let live: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM version_copies WHERE version_id = ? AND state <> 'deleted'",
    )
    .bind(version.to_string())
    .fetch_one(&mut *c)
    .await
    .map_err(db_err)?;
    Ok(live > 0)
}

/// The name of a destination (`destinations` keeps removed ones).
async fn destination_name(
    c: &mut SqliteConnection,
    id: arka_domain::shared::DestinationId,
) -> Result<String, RepoError> {
    let name: Option<String> = sqlx::query_scalar("SELECT name FROM destinations WHERE id = ?")
        .bind(id.to_string())
        .fetch_optional(&mut *c)
        .await
        .map_err(db_err)?;
    Ok(name.unwrap_or_else(|| "un destino".to_owned()))
}

const fn storage_plan(event: &arka_domain::storage::StorageEvent) -> Option<PlanId> {
    use arka_domain::storage::StorageEvent as S;
    match event {
        S::VersionCopyStored { plan_id, .. }
        | S::VersionCopyPending { plan_id, .. }
        | S::VersionCopyFailed { plan_id, .. }
        | S::VersionCopyDeleted { plan_id, .. } => Some(*plan_id),
        _ => None,
    }
}

const fn storage_version(event: &arka_domain::storage::StorageEvent) -> Option<VersionId> {
    use arka_domain::storage::StorageEvent as S;
    match event {
        S::VersionCopyStored { version_id, .. }
        | S::VersionCopyPending { version_id, .. }
        | S::VersionCopyFailed { version_id, .. }
        | S::VersionCopyDeleted { version_id, .. } => Some(*version_id),
        _ => None,
    }
}

async fn plan_name(c: &mut SqliteConnection, id: PlanId) -> Result<String, RepoError> {
    let id = id.to_string();
    if let Some((name, _)) = names::recall(c, NAME, PLAN, &id).await? {
        return Ok(name);
    }
    Ok(names::plan_name(c, &id)
        .await?
        .unwrap_or_else(|| "tarea desconocida".to_owned()))
}

/// File name and stored size of a version.
async fn version_file(
    c: &mut SqliteConnection,
    id: VersionId,
) -> Result<(String, Option<ByteSize>), RepoError> {
    let id = id.to_string();
    if let Some((name, bytes)) = names::recall(c, NAME, VERSION, &id).await? {
        return Ok((name, bytes.map(uint).transpose()?.map(ByteSize::new)));
    }
    let row =
        sqlx::query_as::<_, (String, i64)>("SELECT file, stored_size FROM versions WHERE id = ?")
            .bind(&id)
            .fetch_optional(&mut *c)
            .await
            .map_err(db_err)?;
    Ok(match row {
        Some((file, size)) => {
            let name = RepositoryPath::new(&file)
                .map(|p| p.file_name().to_owned())
                .unwrap_or(file);
            (name, Some(ByteSize::new(uint(size)?)))
        }
        None => ("versión desconocida".to_owned(), None),
    })
}

async fn version_server(
    c: &mut SqliteConnection,
    id: VersionId,
) -> Result<Option<String>, RepoError> {
    sqlx::query_scalar::<_, String>("SELECT server_id FROM versions WHERE id = ?")
        .bind(id.to_string())
        .fetch_optional(&mut *c)
        .await
        .map_err(db_err)
}

/// Retention policy a plan was created with: the `previous` of its first
/// `RetentionChanged`, or the current one if it never changed. Replaying the outbox gives
/// the same answer as the live projection, so rebuilt messages name the rule of the time.
async fn initial_retention(
    c: &mut SqliteConnection,
    plan: &str,
) -> Result<Option<String>, RepoError> {
    let first_change = sqlx::query_scalar::<_, String>(
        "SELECT json_extract(payload_json, '$.previous') FROM outbox
         WHERE event_type = 'RetentionChanged' AND json_extract(payload_json, '$.plan_id') = ?
         ORDER BY id LIMIT 1",
    )
    .bind(plan)
    .fetch_optional(&mut *c)
    .await
    .map_err(db_err)?;
    if first_change.is_some() {
        return Ok(first_change);
    }
    sqlx::query_scalar::<_, String>("SELECT retention_json FROM plans WHERE id = ?")
        .bind(plan)
        .fetch_optional(&mut *c)
        .await
        .map_err(db_err)
}

/// Retention policy of a plan at this point of the event stream.
async fn plan_retention(
    c: &mut SqliteConnection,
    id: PlanId,
) -> Result<Option<RetentionPolicy>, RepoError> {
    let id = id.to_string();
    let raw = match names::recall(c, NAME, RETENTION, &id).await? {
        Some((json, _)) => Some(json),
        None => sqlx::query_scalar::<_, String>("SELECT retention_json FROM plans WHERE id = ?")
            .bind(&id)
            .fetch_optional(&mut *c)
            .await
            .map_err(db_err)?,
    };
    raw.map(|r| from_json::<RetentionJson>(&r)?.into_domain())
        .transpose()
}

/// Milliseconds since `started_at` of the phase (same run and attempt).
async fn phase_duration(
    c: &mut SqliteConnection,
    run: RunId,
    phase: &str,
    attempt: u8,
    end: Timestamp,
) -> Result<Option<i64>, RepoError> {
    let started = sqlx::query_scalar::<_, String>(
        "SELECT started_at FROM run_phases WHERE run_id = ? AND phase = ? AND attempt = ?
         ORDER BY idx DESC LIMIT 1",
    )
    .bind(run.to_string())
    .bind(phase)
    .bind(i64::from(attempt))
    .fetch_optional(&mut *c)
    .await
    .map_err(db_err)?;
    started
        .map(|s| {
            Ok((end - parse_ts(&s)?)
                .as_millis()
                .try_into()
                .unwrap_or(i64::MAX))
        })
        .transpose()
}

fn with_size(text: String, size: Option<ByteSize>) -> String {
    match size {
        Some(size) => format!("{text} ({})", format::bytes(size)),
        None => text,
    }
}

// --- Messages ------------------------------------------------------------------------------

#[allow(clippy::too_many_lines)]
async fn describe(
    c: &mut SqliteConnection,
    event: &DomainEvent,
) -> Result<Option<Entry>, RepoError> {
    use ActivityCategory as Cat;
    use ActivityLevel as Lvl;
    use DomainEvent as E;
    let at = event.occurred_at();
    let entry = match event {
        // --- Restore -----------------------------------------------------------------------
        E::Restore(restore) => return describe_restore(c, restore).await,
        // --- Containers (SDD §8.2) ---------------------------------------------------------
        E::Containers(event) => {
            let server = match event.server_id() {
                Some(id) => Some(server_name(c, id).await?),
                None => None,
            };
            return Ok(
                crate::containers::activity::describe(event, server.as_deref()).map(|e| {
                    let entry = Entry::new(at, e.category, e.level, e.key, e.params, e.message);
                    match e.server_id {
                        Some(id) => entry.server(id),
                        None => entry,
                    }
                }),
            );
        }
        // --- Space (SDD §10.9): the transitions and the configuration of the watch ----------
        E::Space(event) => {
            let name = match event.subject().server() {
                Some(id) => Some(server_name(c, id).await?),
                None => None,
            };
            return Ok(
                crate::space::activity::describe(event, name.as_deref()).map(|e| {
                    let entry = Entry::new(at, e.category, e.level, e.key, e.params, e.message);
                    match e.server_id {
                        Some(id) => entry.server(id),
                        None => entry,
                    }
                }),
            );
        }
        // --- Alerts (SDD §10.10): never in the activity (their causes already are) ---------
        E::Alert(_) => return Ok(None),
        // --- SourceControl (SDD §6.14): every repository change and operation ---------------
        E::SourceControl(event) => {
            let server = server_name(c, event.server_id()).await?;
            let e = crate::source_control::activity::describe(event, &server);
            return Ok(Some(
                Entry::new(at, e.category, e.level, e.key, e.params, e.message).server(e.server_id),
            ));
        }
        E::Storage(event) => {
            // The deletion of the last copy is the deletion of the version: its own entry
            // (`VersionDeleted`) says it once.
            if let arka_domain::storage::StorageEvent::VersionCopyDeleted { version_id, .. } = event
                && !has_live_copies(c, *version_id).await?
            {
                return Ok(None);
            }
            let destination = destination_name(c, event.destination_id()).await?;
            let plan = match storage_plan(event) {
                Some(id) => Some(plan_name(c, id).await?),
                None => None,
            };
            return Ok(
                crate::storage::activity::describe(event, &destination, plan.as_deref()).map(|e| {
                    let entry = Entry::new(at, e.category, e.level, e.key, e.params, e.message);
                    match (storage_plan(event), storage_version(event)) {
                        (Some(p), Some(v)) => entry.plan(p).version(v),
                        _ => entry,
                    }
                }),
            );
        }
        E::TargetsChanged {
            plan_id,
            server_id,
            copies,
            ..
        } => {
            let plan = plan_name(c, *plan_id).await?;
            Entry::new(
                at,
                Cat::Config,
                Lvl::Info,
                "activity.plan.targetsChanged",
                json!({ "plan": plan, "copies": copies.len() }),
                format!("Destinos de {plan} cambiados ({} copias)", copies.len()),
            )
            .server(*server_id)
            .plan(*plan_id)
        }
        // --- Inventory ---------------------------------------------------------------------
        E::ServerRegistered {
            server_id,
            name,
            host,
            accesses,
            ..
        } => {
            let labels: Vec<&str> = accesses.iter().map(|a| access_label(a.as_str())).collect();
            Entry::new(
                at,
                Cat::Config,
                Lvl::Info,
                "server.registered",
                json!({ "server": name.as_str(), "host": host.to_string(), "accesses": labels }),
                format!(
                    "Servidor {name} añadido ({host}) · accesos: {}",
                    labels.join(", ")
                ),
            )
            .server(*server_id)
        }
        E::ServerUpdated {
            server_id, name, ..
        } => Entry::new(
            at,
            Cat::Config,
            Lvl::Info,
            "server.updated",
            json!({ "server": name.as_str() }),
            format!("Servidor {name} editado"),
        )
        .server(*server_id),
        E::AccessAdded {
            server_id, access, ..
        } => {
            let server = server_name(c, *server_id).await?;
            let label = access_label(access.as_str());
            Entry::new(
                at,
                Cat::Config,
                Lvl::Info,
                "server.access_added",
                json!({ "server": server, "access": label }),
                format!("Acceso {label} añadido a {server}"),
            )
            .server(*server_id)
        }
        E::AccessRemoved {
            server_id, access, ..
        } => {
            let server = server_name(c, *server_id).await?;
            let label = access_label(access.as_str());
            Entry::new(
                at,
                Cat::Config,
                Lvl::Info,
                "server.access_removed",
                json!({ "server": server, "access": label }),
                format!("Acceso {label} eliminado de {server}"),
            )
            .server(*server_id)
        }
        E::ServerHealthChanged {
            server_id,
            previous,
            current,
            ..
        } => {
            let server = server_name(c, *server_id).await?;
            let was_down = matches!(previous, ServerHealth::Offline | ServerHealth::Degraded);
            let (key, level, message) = match current {
                ServerHealth::Offline => (
                    "health.offline",
                    Lvl::Warn,
                    format!("{server} sin conexión"),
                ),
                ServerHealth::Degraded => (
                    "health.degraded",
                    Lvl::Warn,
                    format!("{server} responde con problemas"),
                ),
                ServerHealth::Online if was_down => (
                    "health.recovered",
                    Lvl::Info,
                    format!("{server} vuelve a estar en línea"),
                ),
                ServerHealth::Online => ("health.online", Lvl::Info, format!("{server} en línea")),
                ServerHealth::Unknown => (
                    "health.unknown",
                    Lvl::Info,
                    format!("Estado de {server} desconocido"),
                ),
            };
            Entry::new(
                at,
                Cat::Health,
                level,
                key,
                json!({ "server": server, "previous": previous.as_str(), "current": current.as_str() }),
                message,
            )
            .server(*server_id)
        }
        E::ServerRemoved { server_id, .. } => {
            let server = server_name(c, *server_id).await?;
            Entry::new(
                at,
                Cat::Config,
                Lvl::Info,
                "server.removed",
                json!({ "server": server }),
                format!("Servidor {server} eliminado"),
            )
            .server(*server_id)
        }

        E::ServerMovedToGroup {
            server_id,
            from,
            to,
            ..
        } => {
            let server = server_name(c, *server_id).await?;
            let (key, params, message) = match (from, to) {
                (_, Some(to)) => {
                    let group = group_name(c, *to).await?;
                    (
                        "server.moved_to_group",
                        json!({ "server": server, "group": group }),
                        format!("Servidor {server} movido al grupo {group}"),
                    )
                }
                (Some(from), None) => {
                    let group = group_name(c, *from).await?;
                    (
                        "server.removed_from_group",
                        json!({ "server": server, "group": group }),
                        format!("Servidor {server} sacado del grupo {group} (sin grupo)"),
                    )
                }
                (None, None) => return Ok(None),
            };
            Entry::new(at, Cat::Config, Lvl::Info, key, params, message).server(*server_id)
        }
        E::ServerGroupCreated { name, .. } => Entry::new(
            at,
            Cat::Config,
            Lvl::Info,
            "group.created",
            json!({ "group": name.as_str() }),
            format!("Grupo {name} creado"),
        ),
        E::ServerGroupRenamed { previous, name, .. } => Entry::new(
            at,
            Cat::Config,
            Lvl::Info,
            "group.renamed",
            json!({ "previous": previous.as_str(), "group": name.as_str() }),
            format!("Grupo {previous} renombrado a {name}"),
        ),
        E::ServerGroupAppearanceChanged {
            group_id,
            previous,
            appearance,
            ..
        } => {
            let group = group_name(c, *group_id).await?;
            // Only the colour changed: the former "recolored" entry.
            let (key, message) = if previous.icon == appearance.icon {
                (
                    "group.recolored",
                    format!("Color del grupo {group} cambiado"),
                )
            } else {
                (
                    "group.appearance_changed",
                    format!("Apariencia del grupo {group} cambiada"),
                )
            };
            Entry::new(
                at,
                Cat::Config,
                Lvl::Info,
                key,
                json!({ "group": group }),
                message,
            )
        }
        E::ServerAppearanceChanged { server_id, .. } => {
            let server = server_name(c, *server_id).await?;
            Entry::new(
                at,
                Cat::Config,
                Lvl::Info,
                "server.appearance_changed",
                json!({ "server": server }),
                format!("Apariencia del servidor {server} cambiada"),
            )
            .server(*server_id)
        }
        E::ServerGroupsReordered { order, .. } => Entry::new(
            at,
            Cat::Config,
            Lvl::Info,
            "group.reordered",
            json!({ "count": order.len() }),
            "Orden de los grupos de servidores cambiado".to_owned(),
        ),
        E::ServerGroupDeleted { name, .. } => Entry::new(
            at,
            Cat::Config,
            Lvl::Info,
            "group.deleted",
            json!({ "group": name.as_str() }),
            format!("Grupo {name} eliminado; sus servidores pasan a Sin grupo"),
        ),

        // --- Tasks -------------------------------------------------------------------------
        E::PlanCreated {
            plan_id,
            server_id,
            name,
            ..
        } => {
            let server = server_name(c, *server_id).await?;
            Entry::new(
                at,
                Cat::Config,
                Lvl::Info,
                "plan.created",
                json!({ "plan": name.as_str(), "server": server }),
                format!("Tarea {name} creada en {server}"),
            )
            .server(*server_id)
            .plan(*plan_id)
        }
        E::PlanUpdated {
            plan_id, server_id, ..
        }
        | E::PlanEnabled {
            plan_id, server_id, ..
        }
        | E::PlanDisabled {
            plan_id, server_id, ..
        }
        | E::PlanDeleted {
            plan_id, server_id, ..
        } => {
            let plan = plan_name(c, *plan_id).await?;
            let (key, verb) = match event {
                E::PlanUpdated { .. } => ("plan.updated", "editada"),
                E::PlanEnabled { .. } => ("plan.enabled", "activada"),
                E::PlanDisabled { .. } => ("plan.disabled", "desactivada"),
                _ => ("plan.deleted", "eliminada"),
            };
            Entry::new(
                at,
                Cat::Config,
                Lvl::Info,
                key,
                json!({ "plan": plan }),
                format!("Tarea {plan} {verb}"),
            )
            .server(*server_id)
            .plan(*plan_id)
        }
        // The scripts run code on a server: audited with what they run (no secrets: the
        // domain refuses them in the arguments).
        E::PlanFormatChanged {
            plan_id,
            server_id,
            to,
            ..
        } => {
            let plan = plan_name(c, *plan_id).await?;
            let mode = if to.is_dedup() {
                "incremental deduplicada"
            } else {
                "copia completa (zip)"
            };
            Entry::new(
                at,
                Cat::Config,
                Lvl::Info,
                "plan.format_changed",
                json!({ "plan": plan, "format": to.as_str() }),
                format!("Modo de copia de la tarea {plan}: {mode}"),
            )
            .server(*server_id)
            .plan(*plan_id)
        }
        E::ServerBandwidthChanged { server_id, to, .. } => {
            let server = server_name(c, *server_id).await?;
            Entry::new(
                at,
                Cat::Config,
                Lvl::Info,
                "server.bandwidth_changed",
                json!({ "server": server, "limited": to.is_some() }),
                if to.is_some() {
                    format!("Límite de velocidad del servidor {server} cambiado")
                } else {
                    format!("Límite de velocidad del servidor {server} quitado")
                },
            )
            .server(*server_id)
        }
        E::PlanHooksChanged {
            plan_id,
            server_id,
            before,
            after,
            ..
        } => {
            let plan = plan_name(c, *plan_id).await?;
            let none = || "ninguno".to_owned();
            Entry::new(
                at,
                Cat::Config,
                Lvl::Info,
                "plan.hooks_changed",
                json!({ "plan": plan, "before": before, "after": after }),
                format!(
                    "Scripts de la tarea {plan} cambiados · antes: {} · después: {}",
                    before.clone().unwrap_or_else(none),
                    after.clone().unwrap_or_else(none)
                ),
            )
            .server(*server_id)
            .plan(*plan_id)
        }
        // a restore drill ended (SDD §10.11), in the "Restauración" category.
        E::VersionDrilled {
            version_id,
            plan_id,
            server_id,
            outcome,
            checked,
            reduced,
            ..
        } => {
            let plan = plan_name(c, *plan_id).await?;
            let (file, _) = version_file(c, *version_id).await?;
            let reduced_label = if *reduced {
                " (comprobación reducida)"
            } else {
                ""
            };
            let (level, key, message) = match outcome {
                arka_domain::drill::DrillOutcome::Passed => (
                    Lvl::Info,
                    "drill.passed",
                    format!(
                        "Restauración probada de {plan} (`{file}`): correcta, {checked} elementos comprobados{reduced_label}"
                    ),
                ),
                arka_domain::drill::DrillOutcome::Failed { reason } => (
                    Lvl::Error,
                    "drill.failed",
                    format!("La copia `{file}` de {plan} no se pudo restaurar: {reason}"),
                ),
                arka_domain::drill::DrillOutcome::Skipped { reason } => (
                    Lvl::Warn,
                    "drill.skipped",
                    format!(
                        "Prueba de restauración de {plan} (`{file}`) sin hacer: {}",
                        match reason {
                            arka_domain::drill::DrillSkipReason::DestinationLocked =>
                                "el destino está bloqueado y hace falta su contraseña",
                            arka_domain::drill::DrillSkipReason::InsufficientSpace =>
                                "no hay espacio suficiente en este equipo",
                            arka_domain::drill::DrillSkipReason::VersionUnavailable =>
                                "la versión no está disponible",
                        }
                    ),
                ),
            };
            Entry::new(
                at,
                Cat::Restore,
                level,
                key,
                json!({ "plan": plan, "file": file, "outcome": outcome.kind() }),
                message,
            )
            .server(*server_id)
            .plan(*plan_id)
            .version(*version_id)
        }
        E::RetentionChanged {
            plan_id,
            server_id,
            previous,
            current,
            ..
        } => {
            let plan = plan_name(c, *plan_id).await?;
            let (before, after) = (
                format::retention_label(previous),
                format::retention_label(current),
            );
            Entry::new(
                at,
                Cat::Config,
                Lvl::Info,
                "plan.retention_changed",
                json!({ "plan": plan, "previous": before, "current": after }),
                format!("Retención de {plan}: {before} → {after}"),
            )
            .server(*server_id)
            .plan(*plan_id)
        }
        E::RetentionQuotaExceeded {
            plan_id,
            server_id,
            kept_size,
            limit,
            ..
        } => {
            let plan = plan_name(c, *plan_id).await?;
            let (kept, limit) = (format::bytes(*kept_size), format::bytes(*limit));
            Entry::new(
                at,
                Cat::Retention,
                Lvl::Warn,
                "retention.quota_exceeded",
                json!({ "plan": plan, "kept": kept, "limit": limit }),
                format!("{plan} supera el límite de espacio: ocupa {kept} de {limit} permitidos"),
            )
            .server(*server_id)
            .plan(*plan_id)
        }

        // --- Execution ---------------------------------------------------------------------
        // Queued runs and phase starts are telemetry (`run://state`), not log entries.
        E::RunQueued { .. } | E::RunPhaseStarted { .. } => return Ok(None),
        E::RunStarted {
            run_id,
            plan_id,
            server_id,
            attempt,
            ..
        } => {
            let plan = plan_name(c, *plan_id).await?;
            let message = if *attempt > 1 {
                format!("Copia de {plan}: intento {attempt} iniciado")
            } else {
                format!("Copia de {plan} iniciada")
            };
            Entry::new(
                at,
                Cat::Run,
                Lvl::Info,
                "run.started",
                json!({ "plan": plan, "attempt": attempt }),
                message,
            )
            .server(*server_id)
            .plan(*plan_id)
            .run(*run_id)
        }
        E::RunPhaseCompleted {
            run_id,
            plan_id,
            server_id,
            phase,
            attempt,
            bytes,
            items,
            ..
        } => {
            let plan = plan_name(c, *plan_id).await?;
            let took = phase_duration(c, *run_id, phase.as_str(), *attempt, at)
                .await?
                .map(duration);
            let label = phase_label(*phase);
            let mut message = match phase {
                arka_domain::execution::RunPhase::Retention if *items > 0 => format!(
                    "{plan} · {label} completada: {items} {} ({} liberados)",
                    if *items == 1 {
                        "versión eliminada"
                    } else {
                        "versiones eliminadas"
                    },
                    format::bytes(*bytes)
                ),
                arka_domain::execution::RunPhase::Retention => {
                    format!("{plan} · {label} completada: nada que eliminar")
                }
                _ => format!("{plan} · {label} completada"),
            };
            if let Some(took) = &took {
                message.push_str(&format!(" en {took}"));
            }
            if !bytes.is_zero()
                && !matches!(
                    phase,
                    arka_domain::execution::RunPhase::Retention
                        | arka_domain::execution::RunPhase::Cleanup
                )
            {
                message.push_str(&format!(" · {}", format::bytes(*bytes)));
            }
            Entry::new(
                at,
                Cat::Run,
                Lvl::Info,
                "run.phase_completed",
                json!({ "plan": plan, "phase": phase.as_str(), "attempt": attempt,
                        "bytes": bytes.bytes(), "items": items, "duration": took }),
                message,
            )
            .server(*server_id)
            .plan(*plan_id)
            .run(*run_id)
        }
        E::RunRetrying {
            run_id,
            plan_id,
            server_id,
            attempt,
            error,
            ..
        } => {
            let plan = plan_name(c, *plan_id).await?;
            Entry::new(
                at,
                Cat::Run,
                Lvl::Warn,
                "run.retrying",
                json!({ "plan": plan, "attempt": attempt, "code": error.code().as_str(),
                        "error": error.message() }),
                format!(
                    "Copia de {plan} fallida en el intento {attempt}: {}. Se reintentará",
                    error.message()
                ),
            )
            .server(*server_id)
            .plan(*plan_id)
            .run(*run_id)
        }
        E::RunCancellationRequested {
            run_id,
            plan_id,
            server_id,
            ..
        } => {
            let plan = plan_name(c, *plan_id).await?;
            Entry::new(
                at,
                Cat::Run,
                Lvl::Info,
                "run.cancelling",
                json!({ "plan": plan }),
                format!("Cancelando la copia de {plan}"),
            )
            .server(*server_id)
            .plan(*plan_id)
            .run(*run_id)
        }
        E::RunSucceeded {
            run_id,
            plan_id,
            server_id,
            version_id,
            ..
        } => {
            let plan = plan_name(c, *plan_id).await?;
            let started =
                sqlx::query_scalar::<_, Option<String>>("SELECT started_at FROM runs WHERE id = ?")
                    .bind(run_id.to_string())
                    .fetch_optional(&mut *c)
                    .await
                    .map_err(db_err)?
                    .flatten();
            let took = started
                .map(|s| {
                    parse_ts(&s)
                        .map(|s| duration((at - s).as_millis().try_into().unwrap_or(i64::MAX)))
                })
                .transpose()?;
            let sizes = sqlx::query_as::<_, (i64, i64, i64)>(
                "SELECT original_size, stored_size, warnings FROM versions WHERE id = ?",
            )
            .bind(version_id.to_string())
            .fetch_optional(&mut *c)
            .await
            .map_err(db_err)?;
            let mut message = format!("Copia de {plan} completada");
            if let Some(took) = &took {
                message.push_str(&format!(" en {took}"));
            }
            let mut warnings = 0;
            if let Some((original, stored, w)) = sizes {
                message.push_str(&format!(
                    " · {} → {}",
                    format::bytes(ByteSize::new(uint(original)?)),
                    format::bytes(ByteSize::new(uint(stored)?))
                ));
                warnings = w;
            }
            if warnings > 0 {
                message.push_str(&format!(
                    " · {warnings} {}",
                    if warnings == 1 { "aviso" } else { "avisos" }
                ));
            }
            Entry::new(
                at,
                Cat::Run,
                if warnings > 0 { Lvl::Warn } else { Lvl::Info },
                "run.succeeded",
                json!({ "plan": plan, "duration": took, "warnings": warnings }),
                message,
            )
            .server(*server_id)
            .plan(*plan_id)
            .run(*run_id)
            .version(*version_id)
        }
        E::RunFailed {
            run_id,
            plan_id,
            server_id,
            error,
            ..
        } => {
            let plan = plan_name(c, *plan_id).await?;
            Entry::new(
                at,
                Cat::Run,
                Lvl::Error,
                "run.failed",
                json!({ "plan": plan, "code": error.code().as_str(), "error": error.message() }),
                format!("Copia de {plan} fallida: {}", error.message()),
            )
            .server(*server_id)
            .plan(*plan_id)
            .run(*run_id)
        }
        E::RunCancelled {
            run_id,
            plan_id,
            server_id,
            ..
        } => {
            let plan = plan_name(c, *plan_id).await?;
            Entry::new(
                at,
                Cat::Run,
                Lvl::Warn,
                "run.cancelled",
                json!({ "plan": plan }),
                format!("Copia de {plan} cancelada"),
            )
            .server(*server_id)
            .plan(*plan_id)
            .run(*run_id)
        }
        E::RunSkipped {
            run_id,
            plan_id,
            server_id,
            ..
        } => {
            let plan = plan_name(c, *plan_id).await?;
            Entry::new(
                at,
                Cat::Run,
                Lvl::Info,
                "run.skipped",
                json!({ "plan": plan }),
                format!("Copia de {plan} omitida: ya hay una en curso"),
            )
            .server(*server_id)
            .plan(*plan_id)
            .run(*run_id)
        }

        // --- Catalog -----------------------------------------------------------------------
        E::VersionRecorded {
            version_id,
            plan_id,
            server_id,
            run_id,
            file,
            stored_size,
            ..
        } => Entry::new(
            at,
            Cat::Run,
            Lvl::Info,
            "version.recorded",
            json!({ "file": file.file_name(), "bytes": stored_size.bytes() }),
            with_size(
                format!("Nueva versión `{}`", file.file_name()),
                Some(*stored_size),
            ),
        )
        .server(*server_id)
        .plan(*plan_id)
        .run(*run_id)
        .version(*version_id),
        E::VersionPinned {
            version_id,
            plan_id,
            ..
        }
        | E::VersionUnpinned {
            version_id,
            plan_id,
            ..
        }
        | E::VersionVerified {
            version_id,
            plan_id,
            ..
        }
        | E::VersionCorruptDetected {
            version_id,
            plan_id,
            ..
        }
        | E::VersionMissingDetected {
            version_id,
            plan_id,
            ..
        } => {
            let (file, _) = version_file(c, *version_id).await?;
            let (category, level, key, message) = match event {
                E::VersionPinned { .. } => (
                    Cat::Config,
                    Lvl::Info,
                    "version.pinned",
                    format!("Versión `{file}` protegida"),
                ),
                E::VersionUnpinned { .. } => (
                    Cat::Config,
                    Lvl::Info,
                    "version.unpinned",
                    format!("Versión `{file}` desprotegida"),
                ),
                E::VersionVerified { .. } => (
                    Cat::System,
                    Lvl::Info,
                    "version.verified",
                    format!("Versión `{file}` verificada"),
                ),
                E::VersionCorruptDetected { .. } => (
                    Cat::System,
                    Lvl::Error,
                    "version.corrupt",
                    format!("Versión `{file}` dañada: no supera la verificación"),
                ),
                _ => (
                    Cat::System,
                    Lvl::Warn,
                    "version.missing",
                    format!("Versión `{file}` no encontrada en el disco"),
                ),
            };
            let mut entry = Entry::new(at, category, level, key, json!({ "file": file }), message)
                .plan(*plan_id)
                .version(*version_id);
            entry.server_id = version_server(c, *version_id).await?;
            entry
        }
        E::VersionDeleted {
            version_id,
            plan_id,
            reason,
            ..
        } => {
            let (file, size) = version_file(c, *version_id).await?;
            let (category, level, message) = match reason {
                DeletionReason::Retention { rule } => {
                    let policy = plan_retention(c, *plan_id).await?;
                    let rule = rule_label(*rule, policy.as_ref());
                    (
                        Cat::Retention,
                        Lvl::Info,
                        format!(
                            "{} · regla: {rule}",
                            with_size(format!("Eliminada `{file}`"), size)
                        ),
                    )
                }
                DeletionReason::Manual => (
                    Cat::Config,
                    Lvl::Info,
                    format!(
                        "{} manualmente",
                        with_size(format!("Eliminada `{file}`"), size)
                    ),
                ),
                DeletionReason::MissingOnDisk => (
                    Cat::System,
                    Lvl::Warn,
                    format!("`{file}` retirada del registro: ya no está en el disco"),
                ),
                DeletionReason::Transferred { .. } => (
                    Cat::System,
                    Lvl::Info,
                    format!("`{file}` pasada a otro destino"),
                ),
            };
            let mut entry = Entry::new(
                at,
                category,
                level,
                "version.deleted",
                json!({ "file": file, "bytes": size.map(ByteSize::bytes), "reason": reason.as_str() }),
                message,
            )
            .plan(*plan_id)
            .version(*version_id);
            entry.server_id = version_server(c, *version_id).await?;
            entry
        }
    };
    Ok(Some(entry))
}

/// Restores (category `restore`): the job queued and ended, each item's result and the
/// protected safety versions. Phases are not logged here (they are in the restore log).
async fn describe_restore(
    c: &mut SqliteConnection,
    event: &RestoreEvent,
) -> Result<Option<Entry>, RepoError> {
    use ActivityCategory as Cat;
    use ActivityLevel as Lvl;
    use RestoreEvent as R;
    let at = event.occurred_at();
    let id = event.restore_id().to_string();
    let params = |extra: Value| {
        let mut base = json!({ "restoreId": id });
        if let (Some(base), Value::Object(extra)) = (base.as_object_mut(), extra) {
            base.extend(extra);
        }
        base
    };
    let job = crate::persistence::repos::load_restore(c, &id).await?;
    let title = job
        .as_ref()
        .map(|j| {
            j.items()
                .iter()
                .map(|i| match i.target() {
                    arka_domain::restore::RestoreTarget::Database { database, .. } => {
                        format!("BD {database}")
                    }
                    arka_domain::restore::RestoreTarget::LocalFolder { path, .. } => {
                        format!("ficheros → {path}")
                    }
                    arka_domain::restore::RestoreTarget::ServerFiles { root, .. } => {
                        format!("ficheros {root}")
                    }
                })
                .collect::<Vec<_>>()
                .join(" + ")
        })
        .unwrap_or_else(|| "restauración".to_owned());
    let item_title = |item: &arka_domain::shared::RestoreItemId| {
        job.as_ref()
            .and_then(|j| j.item(*item))
            .map(|i| match i.target() {
                arka_domain::restore::RestoreTarget::Database { database, .. } => {
                    format!("la BD {database}")
                }
                arka_domain::restore::RestoreTarget::LocalFolder { path, .. } => {
                    format!("los ficheros en {path}")
                }
                arka_domain::restore::RestoreTarget::ServerFiles { root, .. } => {
                    format!("los ficheros de {root}")
                }
            })
            .unwrap_or_else(|| "un elemento".to_owned())
    };
    let first_server = job.as_ref().and_then(|j| j.servers().first().copied());
    let entry = match event {
        R::RestoreQueued { .. } => Entry::new(
            at,
            Cat::Restore,
            Lvl::Info,
            "restore.queued",
            params(json!({ "title": title })),
            format!("Restauración en cola: {title}"),
        ),
        R::RestoreSafetyBackupTaken { versions, .. } => Entry::new(
            at,
            Cat::Restore,
            Lvl::Info,
            "restore.safety_backup",
            params(json!({ "versions": versions.len() })),
            format!(
                "Copia previa hecha y protegida («antes de restaurar»): {} versiones",
                versions.len()
            ),
        ),
        R::RestoreItemSucceeded {
            item_id,
            server_id,
            plan_id,
            items,
            warnings,
            ..
        } => {
            let mut entry = Entry::new(
                at,
                Cat::Restore,
                if *warnings > 0 { Lvl::Warn } else { Lvl::Info },
                "restore.item_succeeded",
                params(json!({ "items": items, "warnings": warnings })),
                if *warnings > 0 {
                    format!("Restaurado {} con {warnings} avisos", item_title(item_id))
                } else {
                    format!("Restaurado {}", item_title(item_id))
                },
            );
            entry.server_id = server_id.map(|s| s.to_string());
            entry.plan_id = plan_id.map(|p| p.to_string());
            entry
        }
        R::RestoreItemFailed {
            item_id,
            server_id,
            plan_id,
            error,
            ..
        } => {
            let mut entry = Entry::new(
                at,
                Cat::Restore,
                Lvl::Error,
                "restore.item_failed",
                params(json!({ "code": error.code().as_str() })),
                format!(
                    "No se pudo restaurar {}: {}",
                    item_title(item_id),
                    error.message()
                ),
            );
            entry.server_id = server_id.map(|s| s.to_string());
            entry.plan_id = plan_id.map(|p| p.to_string());
            entry
        }
        R::RestoreSucceeded { .. } => Entry::new(
            at,
            Cat::Restore,
            Lvl::Info,
            "restore.succeeded",
            params(json!({ "title": title })),
            format!("Restauración completada: {title}"),
        ),
        R::RestorePartiallySucceeded {
            succeeded, failed, ..
        } => Entry::new(
            at,
            Cat::Restore,
            Lvl::Warn,
            "restore.partially_succeeded",
            params(json!({ "succeeded": succeeded, "failed": failed })),
            format!("Restauración parcial: {succeeded} bien, {failed} con problemas ({title})"),
        ),
        R::RestoreFailed { error, .. } => Entry::new(
            at,
            Cat::Restore,
            Lvl::Error,
            "restore.failed",
            params(json!({ "title": title })),
            match error {
                Some(e) => format!("La restauración falló: {} ({title})", e.message()),
                None => format!("La restauración falló ({title})"),
            },
        ),
        R::RestoreCancelled { .. } => Entry::new(
            at,
            Cat::Restore,
            Lvl::Warn,
            "restore.cancelled",
            params(json!({ "title": title })),
            format!("Restauración cancelada: {title}"),
        ),
        R::RestoreStarted { .. }
        | R::RestoreItemStarted { .. }
        | R::RestoreItemPhaseStarted { .. }
        | R::RestoreItemPhaseCompleted { .. } => return Ok(None),
    };
    let mut entry = entry;
    if entry.server_id.is_none() {
        entry.server_id = first_server.map(|s| s.to_string());
    }
    Ok(Some(entry))
}
