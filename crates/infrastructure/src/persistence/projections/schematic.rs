//! `SchematicProjector`: `rm_servers`, `rm_server_groups`, `rm_resources` and
//! `rm_plan_breakdown` (servers, server groups and live plans of the schematic, the task list,
//! the Servers screen and the side panel).
//!
//! The engine version and the breakdown of a resource come from the contents of the version
//! produced by its last successful run (`versions.contents_json`).

use arka_application::dto::{TransitChannelDto, TransitDto, TransitSecurityDto};
use arka_application::ports::RepoError;
use arka_application::projections::Projector;
use arka_domain::DomainEvent;
use arka_domain::catalog::{ContentsItem, ContentsSummary};
use arka_domain::execution::RunPhase;
use arka_domain::inventory::ServerHealth;
use arka_domain::shared::ServerId;
use arka_time::Timestamp;
use async_trait::async_trait;
use sqlx::SqliteConnection;

use super::RebuildableProjector;
use crate::persistence::Database;
use crate::persistence::codec::{db_err, from_json, parse_ts, to_json, ts};
use crate::persistence::model::execution::{ContentsJson, RunErrorJson};
use crate::persistence::model::inventory::AccessJson;
use crate::persistence::model::tasks::{ScheduleJson, SourceJson};
use crate::persistence::tx::write;

const NAME: &str = "schematic";

/// Projects servers and resources (see the module docs).
#[derive(Debug, Clone)]
pub struct SchematicProjector {
    db: Database,
}

impl SchematicProjector {
    #[must_use]
    pub const fn new(db: Database) -> Self {
        Self { db }
    }

    /// Stores the latency measured by the health probe (not a domain event). `None` clears
    /// it. A rebuild forgets it until the next probe.
    pub async fn record_latency(
        &self,
        server: ServerId,
        latency_ms: Option<u32>,
    ) -> Result<(), RepoError> {
        let id = server.to_string();
        write(&self.db, move |c| {
            Box::pin(async move {
                sqlx::query("UPDATE rm_servers SET latency_ms = ? WHERE id = ?")
                    .bind(latency_ms.map(i64::from))
                    .bind(id)
                    .execute(&mut *c)
                    .await
                    .map_err(db_err)?;
                Ok(())
            })
        })
        .await
    }
}

/// What the projector does for one event.
enum Work {
    /// Restores: the "Restaurando" line is computed live by `GetSchematic`.
    Nothing,
    Server(String),
    /// The server and every resource of it.
    ServerAndResources(String),
    Group(String),
    AllGroups,
    Health {
        server: String,
        offline: bool,
        at: String,
    },
    Plan {
        plan: String,
        server: String,
    },
    Resource(String),
    Quota {
        plan: String,
        exceeded: bool,
    },
}

fn work(event: &DomainEvent) -> Work {
    use DomainEvent as E;
    match event {
        E::Restore(_)
        | E::Containers(_)
        | E::SourceControl(_)
        | E::Space(_)
        | E::Alert(_)
        | E::ServerBandwidthChanged { .. }
        | E::VersionDrilled { .. } => Work::Nothing,
        // The destinations of a resource (and their roles) live in its row.
        E::TargetsChanged {
            plan_id, server_id, ..
        }
        | E::PlanFormatChanged {
            plan_id, server_id, ..
        } => Work::Plan {
            plan: plan_id.to_string(),
            server: server_id.to_string(),
        },
        // A copy deleted by the retention of a destination changes what the plan keeps.
        E::Storage(arka_domain::storage::StorageEvent::VersionCopyDeleted { plan_id, .. }) => {
            Work::Resource(plan_id.to_string())
        }
        E::Storage(_) => Work::Nothing,
        // The accesses (TLS, tunnel, trusted keys…) decide the transit lock of every resource.
        E::ServerUpdated { server_id, .. }
        | E::AccessAdded { server_id, .. }
        | E::AccessRemoved { server_id, .. } => Work::ServerAndResources(server_id.to_string()),
        E::ServerRegistered { server_id, .. }
        | E::ServerRemoved { server_id, .. }
        | E::ServerMovedToGroup { server_id, .. }
        | E::ServerAppearanceChanged { server_id, .. } => Work::Server(server_id.to_string()),
        E::ServerGroupCreated { group_id, .. }
        | E::ServerGroupRenamed { group_id, .. }
        | E::ServerGroupAppearanceChanged { group_id, .. }
        | E::ServerGroupDeleted { group_id, .. } => Work::Group(group_id.to_string()),
        // A delete also closes the gap in the positions of the others (no event of its own).
        E::ServerGroupsReordered { .. } => Work::AllGroups,
        E::ServerHealthChanged {
            server_id,
            current,
            occurred_at,
            ..
        } => Work::Health {
            server: server_id.to_string(),
            offline: *current == ServerHealth::Offline,
            at: ts(*occurred_at),
        },
        E::PlanCreated {
            plan_id, server_id, ..
        }
        | E::PlanUpdated {
            plan_id, server_id, ..
        }
        | E::PlanHooksChanged {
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
        }
        | E::RetentionChanged {
            plan_id, server_id, ..
        } => Work::Plan {
            plan: plan_id.to_string(),
            server: server_id.to_string(),
        },
        E::RetentionQuotaExceeded { plan_id, .. } => Work::Quota {
            plan: plan_id.to_string(),
            exceeded: true,
        },
        // A new retention starts: the quota flag waits for its verdict.
        E::RunPhaseStarted {
            plan_id,
            phase: RunPhase::Retention,
            ..
        } => Work::Quota {
            plan: plan_id.to_string(),
            exceeded: false,
        },
        E::RunQueued { plan_id, .. }
        | E::RunStarted { plan_id, .. }
        | E::RunPhaseStarted { plan_id, .. }
        | E::RunPhaseCompleted { plan_id, .. }
        | E::RunRetrying { plan_id, .. }
        | E::RunCancellationRequested { plan_id, .. }
        | E::RunSucceeded { plan_id, .. }
        | E::RunFailed { plan_id, .. }
        | E::RunCancelled { plan_id, .. }
        | E::RunSkipped { plan_id, .. }
        | E::VersionRecorded { plan_id, .. }
        | E::VersionPinned { plan_id, .. }
        | E::VersionUnpinned { plan_id, .. }
        | E::VersionDeleted { plan_id, .. }
        | E::VersionVerified { plan_id, .. }
        | E::VersionCorruptDetected { plan_id, .. }
        | E::VersionMissingDetected { plan_id, .. } => Work::Resource(plan_id.to_string()),
    }
}

#[async_trait]
impl Projector for SchematicProjector {
    fn name(&self) -> &'static str {
        NAME
    }

    async fn handle(&self, event: &DomainEvent) -> Result<(), RepoError> {
        let work = work(event);
        write(&self.db, move |c| {
            Box::pin(async move {
                match work {
                    Work::Nothing => Ok(()),
                    Work::Server(id) => refresh_server(c, &id).await,
                    Work::ServerAndResources(id) => {
                        refresh_server(c, &id).await?;
                        let plans: Vec<String> = sqlx::query_scalar(
                            "SELECT id FROM plans WHERE server_id = ? AND deleted = 0",
                        )
                        .bind(&id)
                        .fetch_all(&mut *c)
                        .await
                        .map_err(db_err)?;
                        for plan in plans {
                            refresh_resource(c, &plan).await?;
                        }
                        Ok(())
                    }
                    Work::Group(id) => {
                        refresh_group(c, &id).await?;
                        refresh_all_groups(c).await
                    }
                    Work::AllGroups => refresh_all_groups(c).await,
                    Work::Health {
                        server,
                        offline,
                        at,
                    } => {
                        refresh_server(c, &server).await?;
                        sqlx::query(
                            "UPDATE rm_servers SET offline_since =
                                CASE WHEN ? THEN COALESCE(offline_since, ?) ELSE NULL END
                             WHERE id = ?",
                        )
                        .bind(offline)
                        .bind(at)
                        .bind(server)
                        .execute(&mut *c)
                        .await
                        .map_err(db_err)?;
                        Ok(())
                    }
                    Work::Plan { plan, server } => {
                        refresh_resource(c, &plan).await?;
                        refresh_server(c, &server).await
                    }
                    Work::Resource(plan) => refresh_resource(c, &plan).await,
                    Work::Quota { plan, exceeded } => {
                        refresh_resource(c, &plan).await?;
                        sqlx::query("UPDATE rm_resources SET quota_exceeded = ? WHERE plan_id = ?")
                            .bind(exceeded)
                            .bind(plan)
                            .execute(&mut *c)
                            .await
                            .map_err(db_err)?;
                        Ok(())
                    }
                }
            })
        })
        .await
    }
}

#[async_trait]
impl RebuildableProjector for SchematicProjector {
    async fn reset(&self) -> Result<(), RepoError> {
        write(&self.db, |c| {
            Box::pin(async move {
                for table in [
                    "rm_servers",
                    "rm_server_groups",
                    "rm_resources",
                    "rm_plan_breakdown",
                ] {
                    sqlx::query(sqlx::AssertSqlSafe(format!("DELETE FROM {table}")))
                        .execute(&mut *c)
                        .await
                        .map_err(db_err)?;
                }
                Ok(())
            })
        })
        .await
    }
}

#[derive(sqlx::FromRow)]
struct ServerSource {
    name: String,
    host: String,
    accesses_json: String,
    tags_json: String,
    group_id: Option<String>,
    color: Option<String>,
    icon: Option<String>,
    group_color: Option<String>,
    health: String,
    created_at: String,
}

/// Recomputes the `rm_server_groups` row from `server_groups` (and deletes it if the group is
/// gone), and the group colour its servers inherit.
async fn refresh_group(c: &mut SqliteConnection, id: &str) -> Result<(), RepoError> {
    sqlx::query(
        "UPDATE rm_servers SET group_color = (SELECT color FROM server_groups WHERE id = ?)
         WHERE group_id = ?",
    )
    .bind(id)
    .bind(id)
    .execute(&mut *c)
    .await
    .map_err(db_err)?;
    let source = sqlx::query_as::<_, (String, Option<String>, Option<String>, i64)>(
        "SELECT name, color, icon, position FROM server_groups WHERE id = ?",
    )
    .bind(id)
    .fetch_optional(&mut *c)
    .await
    .map_err(db_err)?;
    let Some((name, color, icon, position)) = source else {
        sqlx::query("DELETE FROM rm_server_groups WHERE id = ?")
            .bind(id)
            .execute(&mut *c)
            .await
            .map_err(db_err)?;
        return Ok(());
    };
    sqlx::query(
        "INSERT INTO rm_server_groups (id, name, color, icon, position, updated_at)
         VALUES (?, ?, ?, ?, ?, ?)
         ON CONFLICT (id) DO UPDATE SET
            name = excluded.name, color = excluded.color, icon = excluded.icon,
            position = excluded.position, updated_at = excluded.updated_at",
    )
    .bind(id)
    .bind(name)
    .bind(color)
    .bind(icon)
    .bind(position)
    .bind(ts(Timestamp::now()))
    .execute(&mut *c)
    .await
    .map_err(db_err)?;
    Ok(())
}

/// Positions of every projected group from `server_groups` (reorder, or the gap a deleted
/// group leaves); groups that no longer exist are dropped.
async fn refresh_all_groups(c: &mut SqliteConnection) -> Result<(), RepoError> {
    sqlx::query("DELETE FROM rm_server_groups WHERE id NOT IN (SELECT id FROM server_groups)")
        .execute(&mut *c)
        .await
        .map_err(db_err)?;
    sqlx::query(
        "UPDATE rm_server_groups SET position =
            (SELECT g.position FROM server_groups g WHERE g.id = rm_server_groups.id)",
    )
    .execute(&mut *c)
    .await
    .map_err(db_err)?;
    Ok(())
}

/// Recomputes the `rm_servers` row from `servers` (and deletes it if the server is gone).
/// Keeps `latency_ms` and `offline_since`.
async fn refresh_server(c: &mut SqliteConnection, id: &str) -> Result<(), RepoError> {
    let source = sqlx::query_as::<_, ServerSource>(
        "SELECT s.name, s.host, s.accesses_json, s.tags_json, s.group_id, s.color, s.icon,
                g.color AS group_color, s.health, s.created_at
         FROM servers s LEFT JOIN server_groups g ON g.id = s.group_id
         WHERE s.id = ?",
    )
    .bind(id)
    .fetch_optional(&mut *c)
    .await
    .map_err(db_err)?;
    let Some(s) = source else {
        sqlx::query("DELETE FROM rm_servers WHERE id = ?")
            .bind(id)
            .execute(&mut *c)
            .await
            .map_err(db_err)?;
        return Ok(());
    };
    let kinds: Vec<&'static str> = from_json::<Vec<AccessJson>>(&s.accesses_json)?
        .iter()
        .map(|a| a.kind().as_str())
        .collect();
    let plan_count: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM plans WHERE server_id = ? AND deleted = 0")
            .bind(id)
            .fetch_one(&mut *c)
            .await
            .map_err(db_err)?;
    sqlx::query(
        "INSERT INTO rm_servers (id, name, host, tags_json, health, accesses_json, plan_count,
                                 group_id, color, icon, group_color, created_at, updated_at)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
         ON CONFLICT (id) DO UPDATE SET
            name = excluded.name, host = excluded.host, tags_json = excluded.tags_json,
            health = excluded.health, accesses_json = excluded.accesses_json,
            plan_count = excluded.plan_count, group_id = excluded.group_id,
            color = excluded.color, icon = excluded.icon, group_color = excluded.group_color,
            updated_at = excluded.updated_at",
    )
    .bind(id)
    .bind(s.name)
    .bind(s.host)
    .bind(s.tags_json)
    .bind(s.health)
    .bind(to_json(&kinds)?)
    .bind(plan_count)
    .bind(s.group_id)
    .bind(s.color)
    .bind(s.icon)
    .bind(s.group_color)
    .bind(s.created_at)
    .bind(ts(Timestamp::now()))
    .execute(&mut *c)
    .await
    .map_err(db_err)?;
    Ok(())
}

#[derive(sqlx::FromRow)]
struct PlanSource {
    server_id: String,
    name: String,
    source_json: String,
    schedule_json: String,
    retention_json: String,
    targets_json: String,
    enabled: bool,
    deleted: bool,
    created_at: String,
}

#[derive(sqlx::FromRow)]
struct FinishedRun {
    id: String,
    state: String,
    started_at: Option<String>,
    finished_at: String,
    error_json: Option<String>,
}

fn duration_ms(started: Option<&str>, finished: &str) -> Result<i64, RepoError> {
    let Some(started) = started else { return Ok(0) };
    Ok((parse_ts(finished)? - parse_ts(started)?)
        .as_millis()
        .try_into()
        .unwrap_or(i64::MAX)
        .max(0))
}

/// Recomputes the `rm_resources` row of a plan from `plans`, `runs`, `run_phases` and
/// `versions` (and deletes it if the plan is deleted). Keeps `quota_exceeded`.
#[allow(clippy::too_many_lines)]
async fn refresh_resource(c: &mut SqliteConnection, plan_id: &str) -> Result<(), RepoError> {
    let plan = sqlx::query_as::<_, PlanSource>(
        "SELECT server_id, name, source_json, schedule_json, retention_json, targets_json,
                enabled, deleted, created_at
         FROM plans WHERE id = ?",
    )
    .bind(plan_id)
    .fetch_optional(&mut *c)
    .await
    .map_err(db_err)?;
    let Some(plan) = plan.filter(|p| !p.deleted) else {
        for table in ["rm_resources", "rm_plan_breakdown"] {
            sqlx::query(sqlx::AssertSqlSafe(format!(
                "DELETE FROM {table} WHERE plan_id = ?"
            )))
            .bind(plan_id)
            .execute(&mut *c)
            .await
            .map_err(db_err)?;
        }
        return Ok(());
    };
    let source: SourceJson = from_json(&plan.source_json)?;
    let (kind, access, title) = source.summary();
    let engine = match (&source, access) {
        (SourceJson::Database { file: Some(_), .. }, _) => Some("sqlite".to_owned()),
        (_, "mysql" | "postgres") => Some(access.to_owned()),
        _ => None,
    };
    let schedule = from_json::<ScheduleJson>(&plan.schedule_json)?.into_domain()?;
    let source_volume_json = match &source {
        SourceJson::Files {
            volume: Some(volume),
            ..
        } => {
            let volume = volume.clone().into_domain()?;
            Some(to_json(&SourceVolumeProjection {
                uuid: volume.uuid().as_str().to_owned(),
                label: volume.label().to_owned(),
                when_connected: schedule.is_when_connected(),
            })?)
        }
        _ => None,
    };
    let transit_json = transit_json(c, &plan.server_id, access).await?;

    // Last finished run (succeeded or failed).
    let last = sqlx::query_as::<_, FinishedRun>(
        "SELECT id, state, started_at, finished_at, error_json FROM runs
         WHERE plan_id = ? AND state IN ('succeeded', 'failed') AND finished_at IS NOT NULL
         ORDER BY finished_at DESC, id DESC LIMIT 1",
    )
    .bind(plan_id)
    .fetch_optional(&mut *c)
    .await
    .map_err(db_err)?;
    let (mut last_id, mut last_at, mut last_ok, mut last_ms, mut last_err, mut last_warn) =
        (None, None, None, None, None, None);
    if let Some(run) = &last {
        let warnings: i64 =
            sqlx::query_scalar("SELECT COALESCE(MAX(warnings), 0) FROM versions WHERE run_id = ?")
                .bind(&run.id)
                .fetch_one(&mut *c)
                .await
                .map_err(db_err)?;
        let succeeded = run.state == "succeeded";
        last_id = Some(run.id.clone());
        last_at = Some(run.finished_at.clone());
        last_ok = Some(succeeded);
        last_ms = Some(duration_ms(run.started_at.as_deref(), &run.finished_at)?);
        last_err = if succeeded {
            None
        } else {
            run.error_json
                .as_deref()
                .map(|raw| from_json::<RunErrorJson>(raw).map(|e| e.message))
                .transpose()?
        };
        last_warn = Some(warnings);
    }

    // Last success: when, and the size of the source it saw.
    let success = sqlx::query_as::<_, (String, String)>(
        "SELECT id, finished_at FROM runs
         WHERE plan_id = ? AND state = 'succeeded' AND finished_at IS NOT NULL
         ORDER BY finished_at DESC, id DESC LIMIT 1",
    )
    .bind(plan_id)
    .fetch_optional(&mut *c)
    .await
    .map_err(db_err)?;
    let (mut size_bytes, mut item_count) = (None, None);
    if let Some((run_id, _)) = &success {
        // Databases: the dump (bytes, tables). Files: the listing (bytes, files).
        let phase = if kind == "database" {
            "extracting"
        } else {
            "preparing"
        };
        if let Some((bytes, items)) = sqlx::query_as::<_, (i64, i64)>(
            "SELECT bytes, items FROM run_phases
             WHERE run_id = ? AND phase = ? AND outcome = 'completed'
             ORDER BY attempt DESC LIMIT 1",
        )
        .bind(run_id)
        .bind(phase)
        .fetch_optional(&mut *c)
        .await
        .map_err(db_err)?
        {
            size_bytes = Some(bytes);
            item_count = Some(items);
        }
    }

    // The version of the last success: engine version and breakdown (tables / file types).
    let (mut engine_version, mut breakdown) = (None, Vec::new());
    if let Some((run_id, _)) = &success
        && let Some(raw) = sqlx::query_scalar::<_, String>(
            "SELECT contents_json FROM versions WHERE run_id = ?
             ORDER BY created_at DESC, id DESC LIMIT 1",
        )
        .bind(run_id)
        .fetch_optional(&mut *c)
        .await
        .map_err(db_err)?
    {
        let contents: ContentsSummary = from_json::<ContentsJson>(&raw)?.into();
        engine_version = contents.server_version().map(str::to_owned);
        breakdown = contents.breakdown().to_vec();
    }

    let active = sqlx::query_as::<_, (String, String)>(
        "SELECT id, state FROM runs WHERE plan_id = ? AND active = 1
         ORDER BY queued_at DESC LIMIT 1",
    )
    .bind(plan_id)
    .fetch_optional(&mut *c)
    .await
    .map_err(db_err)?;

    let (kept, stored): (i64, i64) = sqlx::query_as(
        "SELECT COUNT(*), COALESCE(SUM(stored_size), 0) FROM versions
         WHERE plan_id = ? AND status = 'available'",
    )
    .bind(plan_id)
    .fetch_one(&mut *c)
    .await
    .map_err(db_err)?;

    sqlx::query(
        "INSERT INTO rm_resources (
            plan_id, plan_name, server_id, kind, access, title, engine, engine_version,
            size_bytes, item_count, schedule_json, retention_json, enabled,
            last_run_id, last_run_finished_at, last_run_succeeded, last_run_duration_ms,
            last_run_error, last_run_warnings, last_success_at, active_run_id, active_run_state,
            versions_kept, stored_bytes, transit_json, targets_json, source_volume_json,
            created_at, updated_at)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?,
                 ?, ?, ?)
         ON CONFLICT (plan_id) DO UPDATE SET
            plan_name = excluded.plan_name, server_id = excluded.server_id,
            kind = excluded.kind, access = excluded.access, title = excluded.title,
            engine = excluded.engine, engine_version = excluded.engine_version,
            size_bytes = excluded.size_bytes,
            item_count = excluded.item_count, schedule_json = excluded.schedule_json,
            retention_json = excluded.retention_json, enabled = excluded.enabled,
            last_run_id = excluded.last_run_id,
            last_run_finished_at = excluded.last_run_finished_at,
            last_run_succeeded = excluded.last_run_succeeded,
            last_run_duration_ms = excluded.last_run_duration_ms,
            last_run_error = excluded.last_run_error,
            last_run_warnings = excluded.last_run_warnings,
            last_success_at = excluded.last_success_at,
            active_run_id = excluded.active_run_id,
            active_run_state = excluded.active_run_state,
            versions_kept = excluded.versions_kept, stored_bytes = excluded.stored_bytes,
            transit_json = excluded.transit_json, targets_json = excluded.targets_json,
            source_volume_json = excluded.source_volume_json,
            updated_at = excluded.updated_at",
    )
    .bind(plan_id)
    .bind(&plan.name)
    .bind(&plan.server_id)
    .bind(kind)
    .bind(access)
    .bind(title)
    .bind(engine)
    .bind(engine_version)
    .bind(size_bytes)
    .bind(item_count)
    .bind(&plan.schedule_json)
    .bind(&plan.retention_json)
    .bind(plan.enabled)
    .bind(last_id)
    .bind(last_at)
    .bind(last_ok)
    .bind(last_ms)
    .bind(last_err)
    .bind(last_warn)
    .bind(success.map(|(_, at)| at))
    .bind(active.as_ref().map(|(id, _)| id.clone()))
    .bind(active.map(|(_, state)| state))
    .bind(kept)
    .bind(stored)
    .bind(transit_json)
    .bind(&plan.targets_json)
    .bind(source_volume_json)
    .bind(&plan.created_at)
    .bind(ts(Timestamp::now()))
    .execute(&mut *c)
    .await
    .map_err(db_err)?;
    // Versions the verification found corrupt or missing (warning on the line).
    sqlx::query(
        "UPDATE rm_resources SET damaged_versions = (
            SELECT COUNT(*) FROM versions
            WHERE plan_id = ?1 AND status IN ('corrupt', 'missing'))
         WHERE plan_id = ?1",
    )
    .bind(plan_id)
    .execute(&mut *c)
    .await
    .map_err(db_err)?;
    replace_breakdown(c, plan_id, &breakdown).await
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct SourceVolumeProjection {
    uuid: String,
    label: String,
    when_connected: bool,
}

#[derive(serde::Serialize)]
struct TransitProjection {
    encrypted: bool,
    security: &'static str,
    channel: &'static str,
}

/// The transit lock of the plan's line, from the access of its server it uses (SDD §14.3).
async fn transit_json(
    c: &mut SqliteConnection,
    server_id: &str,
    access_kind: &str,
) -> Result<Option<String>, RepoError> {
    let raw: Option<String> = sqlx::query_scalar("SELECT accesses_json FROM servers WHERE id = ?")
        .bind(server_id)
        .fetch_optional(&mut *c)
        .await
        .map_err(db_err)?;
    let Some(raw) = raw else { return Ok(None) };
    let Some(access) = from_json::<Vec<AccessJson>>(&raw)?
        .into_iter()
        .find(|a| a.kind().as_str() == access_kind)
    else {
        return Ok(None);
    };
    let Some(transit) = TransitDto::of(&access.into_domain()?) else {
        return Ok(None);
    };
    let security = match transit.security {
        TransitSecurityDto::Verified => "verified",
        TransitSecurityDto::Unverified => "unverified",
        TransitSecurityDto::Open => "open",
    };
    let channel = match transit.channel {
        TransitChannelDto::Ssh => "ssh",
        TransitChannelDto::SshTunnel => "sshTunnel",
        TransitChannelDto::Tls => "tls",
        TransitChannelDto::TlsIfOffered => "tlsIfOffered",
        TransitChannelDto::Ftps => "ftps",
        TransitChannelDto::PlainFtp => "plainFtp",
        TransitChannelDto::PlainDatabase => "plainDatabase",
    };
    Ok(Some(to_json(&TransitProjection {
        encrypted: transit.encrypted,
        security,
        channel,
    })?))
}

/// Replaces the `rm_plan_breakdown` rows of a plan (labels repeated by mistake are merged).
async fn replace_breakdown(
    c: &mut SqliteConnection,
    plan_id: &str,
    items: &[ContentsItem],
) -> Result<(), RepoError> {
    sqlx::query("DELETE FROM rm_plan_breakdown WHERE plan_id = ?")
        .bind(plan_id)
        .execute(&mut *c)
        .await
        .map_err(db_err)?;
    let int = |n: u64| i64::try_from(n).unwrap_or(i64::MAX);
    for item in items {
        sqlx::query(
            "INSERT INTO rm_plan_breakdown (plan_id, label, bytes, items) VALUES (?, ?, ?, ?)
             ON CONFLICT (plan_id, label) DO UPDATE SET
                bytes = rm_plan_breakdown.bytes + excluded.bytes,
                items = rm_plan_breakdown.items + excluded.items",
        )
        .bind(plan_id)
        .bind(&item.label)
        .bind(int(item.bytes.bytes()))
        .bind(item.items.map(int))
        .execute(&mut *c)
        .await
        .map_err(db_err)?;
    }
    Ok(())
}
