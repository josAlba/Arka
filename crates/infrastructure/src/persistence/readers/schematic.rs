//! `SchematicReader` over `rm_servers`, `rm_resources`, `rm_versions` and
//! `rm_plan_breakdown`.

use std::sync::Arc;

use arka_application::FireCalendar;
use arka_application::dto::{
    BreakdownItemDto, DbEngine, ResourceTargetDto, TransitChannelDto, TransitDto,
    TransitSecurityDto,
};
use arka_application::ports::{
    ActiveRunRow, Clock, LastRunRow, RepoError, RepositoryUsage, ResourceRow, SchematicReader,
    ServerGroupRow, ServerRow, SourceVolumeRow,
};
use arka_domain::shared::{ByteSize, PlanId, ServerId};
use arka_domain::tasks::Schedule;
use async_trait::async_trait;

use crate::persistence::Database;
use crate::persistence::codec::{
    corrupt, db_err, from_json, parse, parse_opt_ts, parse_ts, u32_of, uint, valid,
};
use crate::persistence::model::appearance::{appearance_from_db, color_from_db};
use crate::persistence::model::enums;
use crate::persistence::model::tasks::{RetentionJson, ScheduleJson};
use crate::persistence::tx::read;

#[derive(sqlx::FromRow)]
struct ServerRmRow {
    id: String,
    name: String,
    host: String,
    tags_json: String,
    health: String,
    latency_ms: Option<i64>,
    offline_since: Option<String>,
    accesses_json: String,
    plan_count: i64,
    group_id: Option<String>,
    color: Option<String>,
    icon: Option<String>,
    group_color: Option<String>,
}

impl ServerRmRow {
    fn into_row(self) -> Result<ServerRow, RepoError> {
        let accesses: Vec<String> = from_json(&self.accesses_json)?;
        Ok(ServerRow {
            id: parse(&self.id)?,
            name: self.name,
            host: self.host,
            tags: from_json(&self.tags_json)?,
            health: enums::server_health(&self.health)?,
            latency_ms: self.latency_ms.map(u32_of).transpose()?,
            offline_since: parse_opt_ts(self.offline_since.as_deref())?,
            accesses: accesses
                .iter()
                .map(|a| enums::access_kind(a))
                .collect::<Result<_, _>>()?,
            plan_count: u32_of(self.plan_count)?,
            group_id: self.group_id.as_deref().map(parse).transpose()?,
            appearance: appearance_from_db(self.color.as_deref(), self.icon.as_deref())?,
            group_color: color_from_db(self.group_color.as_deref())?,
        })
    }
}

#[derive(sqlx::FromRow)]
struct ResourceRmRow {
    plan_id: String,
    plan_name: String,
    server_id: String,
    kind: String,
    access: String,
    title: String,
    engine: Option<String>,
    engine_version: Option<String>,
    size_bytes: Option<i64>,
    item_count: Option<i64>,
    schedule_json: String,
    retention_json: String,
    enabled: bool,
    last_run_id: Option<String>,
    last_run_finished_at: Option<String>,
    last_run_succeeded: Option<bool>,
    last_run_duration_ms: Option<i64>,
    last_run_error: Option<String>,
    last_run_warnings: Option<i64>,
    last_success_at: Option<String>,
    active_run_id: Option<String>,
    active_run_state: Option<String>,
    versions_kept: i64,
    stored_bytes: i64,
    quota_exceeded: bool,
    damaged_versions: i64,
    /// From the options of the plan (absent: a zip).
    format: Option<String>,
    transit_json: Option<String>,
    targets_json: String,
    source_volume_json: Option<String>,
}

fn engine(raw: &str) -> Result<DbEngine, RepoError> {
    match raw {
        "mysql" => Ok(DbEngine::Mysql),
        "postgres" => Ok(DbEngine::Postgres),
        "sqlite" => Ok(DbEngine::Sqlite),
        other => Err(corrupt(format!("unknown engine '{other}'"))),
    }
}

impl ResourceRmRow {
    fn into_row(self) -> Result<ResourceRow, RepoError> {
        let last_run = match (self.last_run_id, self.last_run_finished_at) {
            (Some(id), Some(at)) => Some(LastRunRow {
                run_id: parse(&id)?,
                finished_at: parse_ts(&at)?,
                succeeded: self.last_run_succeeded.unwrap_or(false),
                duration_ms: uint(self.last_run_duration_ms.unwrap_or(0))?,
                error: self.last_run_error,
                warnings: u32_of(self.last_run_warnings.unwrap_or(0))?,
            }),
            _ => None,
        };
        let active_run = match (self.active_run_id, self.active_run_state) {
            (Some(id), Some(state)) => Some(ActiveRunRow {
                run_id: parse(&id)?,
                state: enums::run_state(&state)?,
            }),
            _ => None,
        };
        Ok(ResourceRow {
            plan_id: parse(&self.plan_id)?,
            plan_name: self.plan_name,
            server_id: parse(&self.server_id)?,
            kind: enums::source_kind(&self.kind)?,
            access: enums::access_kind(&self.access)?,
            title: self.title,
            engine: self.engine.as_deref().map(engine).transpose()?,
            engine_version: self.engine_version,
            size_bytes: self.size_bytes.map(uint).transpose()?,
            item_count: self.item_count.map(uint).transpose()?,
            schedule: from_json::<ScheduleJson>(&self.schedule_json)?.into_domain()?,
            retention: from_json::<RetentionJson>(&self.retention_json)?.into_domain()?,
            enabled: self.enabled,
            next_run_at: None,
            last_run,
            last_success_at: parse_opt_ts(self.last_success_at.as_deref())?,
            active_run,
            versions_kept: u32_of(self.versions_kept)?,
            stored_bytes: ByteSize::new(uint(self.stored_bytes)?),
            quota_exceeded: self.quota_exceeded,
            damaged_versions: u32_of(self.damaged_versions)?,
            format: match self.format.as_deref() {
                Some("dedup") => arka_domain::shared::VersionFormat::Dedup,
                _ => arka_domain::shared::VersionFormat::Zip,
            },
            transit: transit_of(self.transit_json.as_deref())?,
            targets: targets_of(&self.targets_json)?,
            source_volume: source_volume_of(self.source_volume_json.as_deref())?,
        })
    }
}

#[derive(serde::Deserialize)]
struct TransitRow {
    encrypted: bool,
    security: String,
    channel: String,
}

fn transit_of(raw: Option<&str>) -> Result<Option<TransitDto>, RepoError> {
    let Some(raw) = raw else { return Ok(None) };
    let row: TransitRow = from_json(raw)?;
    let security = match row.security.as_str() {
        "verified" => TransitSecurityDto::Verified,
        "unverified" => TransitSecurityDto::Unverified,
        "open" => TransitSecurityDto::Open,
        other => return Err(corrupt(format!("unknown transit security '{other}'"))),
    };
    let channel = match row.channel.as_str() {
        "ssh" => TransitChannelDto::Ssh,
        "sshTunnel" => TransitChannelDto::SshTunnel,
        "tls" => TransitChannelDto::Tls,
        "tlsIfOffered" => TransitChannelDto::TlsIfOffered,
        "ftps" => TransitChannelDto::Ftps,
        "plainFtp" => TransitChannelDto::PlainFtp,
        "plainDatabase" => TransitChannelDto::PlainDatabase,
        other => return Err(corrupt(format!("unknown transit channel '{other}'"))),
    };
    Ok(Some(TransitDto {
        encrypted: row.encrypted,
        security,
        channel,
    }))
}

#[derive(serde::Deserialize)]
struct TargetRow {
    destination: String,
    role: String,
}

fn targets_of(raw: &str) -> Result<Vec<ResourceTargetDto>, RepoError> {
    let rows: Vec<TargetRow> = from_json(raw)?;
    // `PlanTargets::this_mac()` (the default) is stored as its only primary: the node keeps
    // the empty list of the old query (the UI draws Este Mac without a target).
    if rows.len() == 1
        && rows[0].destination == arka_domain::storage::THIS_MAC_DESTINATION.to_string()
        && rows[0].role == "primary"
    {
        return Ok(Vec::new());
    }
    Ok(rows
        .into_iter()
        .map(|t| ResourceTargetDto {
            destination_id: t.destination,
            role: t.role,
        })
        .collect())
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct SourceVolumeJson {
    uuid: String,
    label: String,
    when_connected: bool,
}

fn source_volume_of(raw: Option<&str>) -> Result<Option<SourceVolumeRow>, RepoError> {
    let Some(raw) = raw else { return Ok(None) };
    let row: SourceVolumeJson = from_json(raw)?;
    Ok(Some(SourceVolumeRow {
        uuid: valid(arka_domain::storage::VolumeUuid::new(row.uuid))?,
        label: row.label,
        when_connected: row.when_connected,
    }))
}

const SERVER_COLUMNS: &str =
    "id, name, host, tags_json, health, latency_ms, offline_since, accesses_json, plan_count,
    group_id, color, icon, group_color";

const RESOURCE_COLUMNS: &str = "plan_id, plan_name, server_id, kind, access, title, engine,
    engine_version, size_bytes, item_count, schedule_json, retention_json, enabled, last_run_id,
    last_run_finished_at, last_run_succeeded, last_run_duration_ms, last_run_error,
    last_run_warnings, last_success_at, active_run_id, active_run_state, versions_kept,
    stored_bytes, quota_exceeded, damaged_versions, transit_json, targets_json,
    source_volume_json,
    (SELECT json_extract(p.options_json, '$.format') FROM plans p
      WHERE p.id = rm_resources.plan_id) AS format";

/// SQLite implementation of [`SchematicReader`].
///
/// `next_run_at` is not stored (it moves with the clock): with
/// [`SqliteSchematicReader::with_calendar`] it is computed when reading, for enabled plans
/// with a schedule, using the same calendar as the scheduler.
#[derive(Clone)]
pub struct SqliteSchematicReader {
    db: Database,
    calendar: Option<(Arc<dyn FireCalendar>, Arc<dyn Clock>)>,
}

impl std::fmt::Debug for SqliteSchematicReader {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SqliteSchematicReader")
            .field("db", &self.db)
            .field("calendar", &self.calendar.is_some())
            .finish()
    }
}

impl SqliteSchematicReader {
    #[must_use]
    pub const fn new(db: Database) -> Self {
        Self { db, calendar: None }
    }

    /// Computes `next_run_at` with `calendar` from `clock.now()`.
    #[must_use]
    pub fn with_calendar(mut self, calendar: Arc<dyn FireCalendar>, clock: Arc<dyn Clock>) -> Self {
        self.calendar = Some((calendar, clock));
        self
    }

    fn finish(&self, mut row: ResourceRow) -> ResourceRow {
        if let Some((calendar, clock)) = &self.calendar
            && row.enabled
            && !matches!(row.schedule, Schedule::Manual)
        {
            row.next_run_at = calendar
                .upcoming(&row.schedule, clock.now(), 1)
                .into_iter()
                .next();
        }
        row
    }

    async fn servers_where(
        &self,
        filter: &'static str,
        bind: Option<String>,
    ) -> Result<Vec<ServerRow>, RepoError> {
        let sql = format!(
            "SELECT {SERVER_COLUMNS} FROM rm_servers {filter} ORDER BY name COLLATE NOCASE, id"
        );
        let rows = read(&self.db, move |c| {
            Box::pin(async move {
                let mut q = sqlx::query_as::<_, ServerRmRow>(sqlx::AssertSqlSafe((sql).as_str()));
                if let Some(value) = bind {
                    q = q.bind(value);
                }
                q.fetch_all(&mut *c).await.map_err(db_err)
            })
        })
        .await?;
        rows.into_iter().map(ServerRmRow::into_row).collect()
    }

    async fn resources_where(
        &self,
        filter: &'static str,
        bind: Option<String>,
    ) -> Result<Vec<ResourceRow>, RepoError> {
        let sql = format!(
            "SELECT {RESOURCE_COLUMNS} FROM rm_resources {filter}
             ORDER BY plan_name COLLATE NOCASE, plan_id"
        );
        let rows = read(&self.db, move |c| {
            Box::pin(async move {
                let mut q = sqlx::query_as::<_, ResourceRmRow>(sqlx::AssertSqlSafe((sql).as_str()));
                if let Some(value) = bind {
                    q = q.bind(value);
                }
                q.fetch_all(&mut *c).await.map_err(db_err)
            })
        })
        .await?;
        rows.into_iter()
            .map(|r| r.into_row().map(|row| self.finish(row)))
            .collect()
    }
}

#[async_trait]
impl SchematicReader for SqliteSchematicReader {
    async fn servers(&self) -> Result<Vec<ServerRow>, RepoError> {
        self.servers_where("", None).await
    }

    async fn server_groups(&self) -> Result<Vec<ServerGroupRow>, RepoError> {
        let rows = read(&self.db, |c| {
            Box::pin(async move {
                sqlx::query_as::<_, (String, String, Option<String>, Option<String>, i64)>(
                    "SELECT id, name, color, icon, position FROM rm_server_groups
                     ORDER BY position, id",
                )
                .fetch_all(&mut *c)
                .await
                .map_err(db_err)
            })
        })
        .await?;
        rows.into_iter()
            .map(|(id, name, color, icon, position)| {
                Ok(ServerGroupRow {
                    id: parse(&id)?,
                    name,
                    appearance: appearance_from_db(color.as_deref(), icon.as_deref())?,
                    position: u32_of(position)?,
                })
            })
            .collect()
    }

    async fn server(&self, id: ServerId) -> Result<Option<ServerRow>, RepoError> {
        Ok(self
            .servers_where("WHERE id = ?", Some(id.to_string()))
            .await?
            .pop())
    }

    async fn resources(&self) -> Result<Vec<ResourceRow>, RepoError> {
        self.resources_where("", None).await
    }

    async fn resource(&self, plan: PlanId) -> Result<Option<ResourceRow>, RepoError> {
        Ok(self
            .resources_where("WHERE plan_id = ?", Some(plan.to_string()))
            .await?
            .pop())
    }

    async fn repository_usage(&self) -> Result<RepositoryUsage, RepoError> {
        let (count, bytes) = read(&self.db, |c| {
            Box::pin(async move {
                sqlx::query_as::<_, (i64, i64)>(
                    "SELECT COUNT(*), COALESCE(SUM(stored_size), 0) FROM rm_versions
                     WHERE status = 'available'",
                )
                .fetch_one(&mut *c)
                .await
                .map_err(db_err)
            })
        })
        .await?;
        Ok(RepositoryUsage {
            used_bytes: ByteSize::new(uint(bytes)?),
            version_count: uint(count)?,
        })
    }

    async fn breakdown(&self, plan: PlanId) -> Result<Vec<BreakdownItemDto>, RepoError> {
        let id = plan.to_string();
        let rows = read(&self.db, move |c| {
            Box::pin(async move {
                sqlx::query_as::<_, (String, i64, Option<i64>)>(
                    "SELECT label, bytes, items FROM rm_plan_breakdown WHERE plan_id = ?
                     ORDER BY bytes DESC, label",
                )
                .bind(id)
                .fetch_all(&mut *c)
                .await
                .map_err(db_err)
            })
        })
        .await?;
        rows.into_iter()
            .map(|(label, bytes, items)| {
                Ok(BreakdownItemDto {
                    label,
                    bytes: uint(bytes)?,
                    items: items.map(uint).transpose()?,
                })
            })
            .collect()
    }
}
