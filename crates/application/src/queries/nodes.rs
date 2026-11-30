//! Mapping of read-model rows to the node DTOs (shared by several queries).

use std::path::Path;

use arka_domain::inventory::ServerHealth;
use arka_domain::tasks::Schedule;
use chrono::{DateTime, TimeDelta, Utc};

use super::line_state::{LineFacts, line_state};
use crate::context::FireCalendar;
use crate::dto::{
    IdentityDto, LastRunDto, PlanSummaryDto, ResourceNodeDto, RunOutcomeDto, ServerNodeDto,
    ServerSummaryDto, VersionDto, timestamp,
};
use crate::format;
use crate::ports::{LastRunRow, ResourceRow, ServerRow};

pub(crate) fn server_node(row: &ServerRow) -> ServerNodeDto {
    ServerNodeDto {
        id: row.id.to_string(),
        name: row.name.clone(),
        host: row.host.clone(),
        health: row.health.into(),
        latency_ms: row.latency_ms,
        offline_since: row.offline_since.map(timestamp),
        accesses: row.access_dtos(),
        group_id: row.group_id.map(|g| g.to_string()),
        identity: row.identity(),
    }
}

pub(crate) fn server_summary(row: &ServerRow) -> ServerSummaryDto {
    ServerSummaryDto {
        id: row.id.to_string(),
        name: row.name.clone(),
        host: row.host.clone(),
        tags: row.tags.clone(),
        health: row.health.into(),
        latency_ms: row.latency_ms,
        offline_since: row.offline_since.map(timestamp),
        accesses: row.access_dtos(),
        plan_count: row.plan_count,
        group_id: row.group_id.map(|g| g.to_string()),
        identity: row.identity(),
        access_details: None,
    }
}

/// Expected time between two runs: the interval, or the gap between the next two cron
/// fires. `None` for manual schedules.
pub(crate) fn expected_interval(
    schedule: &Schedule,
    calendar: &dyn FireCalendar,
    now: DateTime<Utc>,
) -> Option<TimeDelta> {
    match schedule {
        // «Al conectarlo» has no expected rhythm: an absent pen drive is not "late".
        Schedule::Manual | Schedule::WhenConnected { .. } => None,
        Schedule::Interval(every) => TimeDelta::from_std(every.get()).ok(),
        Schedule::Cron(_) => match calendar.upcoming(schedule, now, 2).as_slice() {
            [a, b] => Some(*b - *a),
            _ => None,
        },
    }
}

fn last_run(row: &LastRunRow) -> LastRunDto {
    LastRunDto {
        at: timestamp(row.finished_at),
        outcome: if !row.succeeded {
            RunOutcomeDto::Failed
        } else if row.warnings > 0 {
            RunOutcomeDto::Warnings
        } else {
            RunOutcomeDto::Succeeded
        },
        duration_ms: row.duration_ms,
        error: row.error.clone(),
    }
}

/// Builds the resource node, deriving its line state (from the health of its server) and its
/// identity (its server's).
pub(crate) fn resource_node(
    row: &ResourceRow,
    server: Option<&ServerRow>,
    calendar: &dyn FireCalendar,
    now: DateTime<Utc>,
) -> ResourceNodeDto {
    let server_health = server.map_or(ServerHealth::Unknown, |s| s.health);
    let facts = LineFacts {
        enabled: row.enabled,
        active_run: row.active_run.map(|r| r.state),
        server_health,
        last_run_failed: row.last_run.as_ref().map(|r| !r.succeeded),
        last_run_warnings: row
            .last_run
            .as_ref()
            .is_some_and(|r| r.succeeded && r.warnings > 0),
        quota_exceeded: row.quota_exceeded,
        damaged_versions: row.damaged_versions,
        last_success_at: row.last_success_at,
        expected_interval: expected_interval(&row.schedule, calendar, now),
        next_run_at: row.next_run_at,
        now,
    };
    ResourceNodeDto {
        id: row.plan_id.to_string(),
        server_id: row.server_id.to_string(),
        kind: row.kind.into(),
        access: row.access.into(),
        title: row.title.clone(),
        engine: row.engine,
        engine_version: row.engine_version.clone(),
        size_bytes: row.size_bytes,
        item_count: row.item_count,
        last_run: row.last_run.as_ref().map(last_run),
        next_run_at: row.next_run_at.map(timestamp),
        schedule_label: format::schedule_label(&row.schedule),
        versions_kept: row.versions_kept,
        versions_max: format::versions_max(&row.retention),
        stored_bytes: row.stored_bytes.bytes(),
        enabled: row.enabled,
        line_state: line_state(&facts),
        active_run_id: row.active_run.map(|r| r.run_id.to_string()),
        identity: server.map_or_else(IdentityDto::accent, ServerRow::identity),
        // Filled by the queries that read the server aggregates (`with_transit`).
        transit: None,
        damaged_versions: row.damaged_versions,
        source_volume: None,
        targets: Default::default(),
        format: row.format.into(),
    }
}

pub(crate) fn plan_summary(
    row: &ResourceRow,
    server: Option<&ServerRow>,
    calendar: &dyn FireCalendar,
    now: DateTime<Utc>,
) -> PlanSummaryDto {
    let node = resource_node(row, server, calendar, now);
    PlanSummaryDto {
        id: node.id,
        name: row.plan_name.clone(),
        server_id: node.server_id,
        server_name: server.map(|s| s.name.clone()).unwrap_or_default(),
        server_group_id: server.and_then(|s| s.group_id).map(|g| g.to_string()),
        server_identity: node.identity.clone(),
        kind: node.kind,
        access: node.access,
        title: node.title,
        schedule_label: node.schedule_label,
        retention_label: format::retention_label(&row.retention),
        enabled: node.enabled,
        line_state: node.line_state,
        last_run: node.last_run,
        next_run_at: node.next_run_at,
        versions_kept: node.versions_kept,
        stored_bytes: node.stored_bytes,
        active_run_id: node.active_run_id,
        format: node.format,
        definition: None,
    }
}

/// `<root>/<file>`, with the separator of this system: the repository path (`a/b.zip`) is
/// joined segment by segment, so a Windows path never mixes `/` and `\`.
pub(crate) fn with_absolute_path(mut version: VersionDto, root: &Path) -> VersionDto {
    let mut path = root.to_path_buf();
    path.extend(version.file.split('/').filter(|s| !s.is_empty()));
    version.absolute_path = path.to_string_lossy().into_owned();
    version
}

/// Fills the transit lock of each resource from the access it uses (SDD §14.3). The read
/// models do not keep the access configuration: the aggregates are read, like `ListServers`.
pub(crate) fn with_transit(
    resources: &mut [ResourceNodeDto],
    servers: &[arka_domain::inventory::Server],
) {
    for node in resources {
        let access = servers
            .iter()
            .find(|s| s.id().to_string() == node.server_id)
            .and_then(|s| s.access(node.access.into()));
        node.transit = access.and_then(|a| a.transit()).map(Into::into);
    }
}
