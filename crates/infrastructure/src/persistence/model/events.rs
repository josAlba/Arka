//! JSON of the domain events (`outbox.payload_json`). Tagged by the event name
//! (`DomainEvent::name`).

use arka_application::ports::RepoError;
use arka_domain::DomainEvent;
use arka_domain::catalog::RepositoryPath;
use arka_domain::inventory::{Host, ServerGroupName, ServerName};
use arka_domain::shared::{Appearance, ByteSize, VersionFormat};
use arka_domain::tasks::PlanName;
use serde::{Deserialize, Serialize};

use super::appearance::{AppearanceJson, color_to_db, event_color};
use super::dedup::{DedupStatsJson, ServerBandwidthJson};
use super::enums;
use super::execution::{RunErrorJson, TriggerJson};
use super::restore::RestoreEventJson;
use super::tasks::RetentionJson;
use crate::alerts::model::AlertEventJson;
use crate::containers::model::ContainerEventJson;
use crate::persistence::codec::{json_err, parse, parse_ts, ts, valid};
use crate::source_control::model::SourceControlEventJson;
use crate::space::model::SpaceEventJson;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type")]
enum EventJson {
    ServerRegistered {
        server_id: String,
        name: String,
        host: String,
        accesses: Vec<String>,
        occurred_at: String,
    },
    ServerUpdated {
        server_id: String,
        name: String,
        host: String,
        occurred_at: String,
    },
    AccessAdded {
        server_id: String,
        access: String,
        occurred_at: String,
    },
    AccessRemoved {
        server_id: String,
        access: String,
        occurred_at: String,
    },
    ServerHealthChanged {
        server_id: String,
        previous: String,
        current: String,
        occurred_at: String,
    },
    ServerRemoved {
        server_id: String,
        occurred_at: String,
    },
    ServerMovedToGroup {
        server_id: String,
        from: Option<String>,
        to: Option<String>,
        occurred_at: String,
    },
    ServerAppearanceChanged {
        server_id: String,
        previous: AppearanceJson,
        appearance: AppearanceJson,
        occurred_at: String,
    },
    ServerGroupCreated {
        group_id: String,
        name: String,
        /// `identity-N` / `hue:NNN`, `null` (accent) or, before migration 0004, `group-N`.
        color: Option<String>,
        occurred_at: String,
    },
    ServerGroupRenamed {
        group_id: String,
        previous: String,
        name: String,
        occurred_at: String,
    },
    /// Before migration 0004 (`group-N` colours): read as `ServerGroupAppearanceChanged`,
    /// never written.
    ServerGroupRecolored {
        group_id: String,
        previous: String,
        color: String,
        occurred_at: String,
    },
    ServerGroupAppearanceChanged {
        group_id: String,
        previous: AppearanceJson,
        appearance: AppearanceJson,
        occurred_at: String,
    },
    ServerGroupsReordered {
        order: Vec<String>,
        occurred_at: String,
    },
    ServerGroupDeleted {
        group_id: String,
        name: String,
        occurred_at: String,
    },
    PlanCreated {
        plan_id: String,
        server_id: String,
        name: String,
        kind: String,
        occurred_at: String,
    },
    PlanUpdated {
        plan_id: String,
        server_id: String,
        occurred_at: String,
    },
    PlanEnabled {
        plan_id: String,
        server_id: String,
        occurred_at: String,
    },
    PlanDisabled {
        plan_id: String,
        server_id: String,
        occurred_at: String,
    },
    PlanDeleted {
        plan_id: String,
        server_id: String,
        occurred_at: String,
    },
    RetentionChanged {
        plan_id: String,
        server_id: String,
        previous: RetentionJson,
        current: RetentionJson,
        occurred_at: String,
    },
    RetentionQuotaExceeded {
        plan_id: String,
        server_id: String,
        kept_size: u64,
        limit: u64,
        occurred_at: String,
    },
    RunQueued {
        run_id: String,
        plan_id: String,
        server_id: String,
        trigger: TriggerJson,
        occurred_at: String,
    },
    RunStarted {
        run_id: String,
        plan_id: String,
        server_id: String,
        attempt: u8,
        occurred_at: String,
    },
    RunPhaseStarted {
        run_id: String,
        plan_id: String,
        server_id: String,
        phase: String,
        attempt: u8,
        occurred_at: String,
    },
    RunPhaseCompleted {
        run_id: String,
        plan_id: String,
        server_id: String,
        phase: String,
        attempt: u8,
        bytes: u64,
        items: u64,
        occurred_at: String,
    },
    RunRetrying {
        run_id: String,
        plan_id: String,
        server_id: String,
        attempt: u8,
        error: RunErrorJson,
        occurred_at: String,
    },
    RunCancellationRequested {
        run_id: String,
        plan_id: String,
        server_id: String,
        occurred_at: String,
    },
    RunSucceeded {
        run_id: String,
        plan_id: String,
        server_id: String,
        version_id: String,
        occurred_at: String,
    },
    RunFailed {
        run_id: String,
        plan_id: String,
        server_id: String,
        error: RunErrorJson,
        occurred_at: String,
    },
    RunCancelled {
        run_id: String,
        plan_id: String,
        server_id: String,
        occurred_at: String,
    },
    RunSkipped {
        run_id: String,
        plan_id: String,
        server_id: String,
        reason: String,
        occurred_at: String,
    },
    VersionRecorded {
        version_id: String,
        plan_id: String,
        server_id: String,
        run_id: String,
        file: String,
        stored_size: u64,
        /// Absent in events stored before the incremental copies: `zip`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        format: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        dedup: Option<DedupStatsJson>,
        occurred_at: String,
    },
    VersionPinned {
        version_id: String,
        plan_id: String,
        occurred_at: String,
    },
    VersionUnpinned {
        version_id: String,
        plan_id: String,
        occurred_at: String,
    },
    VersionDeleted {
        version_id: String,
        plan_id: String,
        reason: String,
        occurred_at: String,
    },
    VersionVerified {
        version_id: String,
        plan_id: String,
        occurred_at: String,
    },
    VersionCorruptDetected {
        version_id: String,
        plan_id: String,
        occurred_at: String,
    },
    VersionMissingDetected {
        version_id: String,
        plan_id: String,
        occurred_at: String,
    },
    /// Every restore event (`event.kind` = its name).
    Restore { event: RestoreEventJson },
    /// Every container event (`event.kind` = its name).
    Containers { event: ContainerEventJson },
    /// Every Git event (`event.kind` = its name).
    SourceControl { event: SourceControlEventJson },
    /// Every space event (`event.kind` = its name).
    Space { event: SpaceEventJson },
    /// Every alert event (`event.kind` = its name).
    Alert { event: AlertEventJson },
    /// Every storage event (`event.kind` = its name).
    Storage {
        event: crate::storage::model::StorageEventJson,
    },
    TargetsChanged {
        plan_id: String,
        server_id: String,
        primary: String,
        copies: Vec<String>,
        occurred_at: String,
    },
    /// The backup mode of a task changed (audit).
    PlanFormatChanged {
        plan_id: String,
        server_id: String,
        from: String,
        to: String,
        occurred_at: String,
    },
    /// The bandwidth limit of a server changed (audit; `None` = no limit).
    ServerBandwidthChanged {
        server_id: String,
        from: Option<ServerBandwidthJson>,
        to: Option<ServerBandwidthJson>,
        occurred_at: String,
    },
    /// The scripts of a task changed (audit).
    PlanHooksChanged {
        plan_id: String,
        server_id: String,
        before: Option<String>,
        after: Option<String>,
        occurred_at: String,
    },
    /// A restore drill ended (SDD §10.11).
    VersionDrilled {
        drill_id: String,
        version_id: String,
        version_created_at: String,
        plan_id: String,
        server_id: String,
        trigger: String,
        method: String,
        outcome: String,
        detail: Option<String>,
        checked: u64,
        total: u64,
        reduced: bool,
        duration_ms: u64,
        occurred_at: String,
    },
}

#[allow(clippy::too_many_lines)]
fn to_json(event: &DomainEvent) -> EventJson {
    use DomainEvent as E;
    match event {
        E::ServerRegistered {
            server_id,
            name,
            host,
            accesses,
            occurred_at,
        } => EventJson::ServerRegistered {
            server_id: server_id.to_string(),
            name: name.as_str().to_owned(),
            host: host.to_string(),
            accesses: accesses.iter().map(|a| a.as_str().to_owned()).collect(),
            occurred_at: ts(*occurred_at),
        },
        E::ServerUpdated {
            server_id,
            name,
            host,
            occurred_at,
        } => EventJson::ServerUpdated {
            server_id: server_id.to_string(),
            name: name.as_str().to_owned(),
            host: host.to_string(),
            occurred_at: ts(*occurred_at),
        },
        E::AccessAdded {
            server_id,
            access,
            occurred_at,
        } => EventJson::AccessAdded {
            server_id: server_id.to_string(),
            access: access.as_str().to_owned(),
            occurred_at: ts(*occurred_at),
        },
        E::AccessRemoved {
            server_id,
            access,
            occurred_at,
        } => EventJson::AccessRemoved {
            server_id: server_id.to_string(),
            access: access.as_str().to_owned(),
            occurred_at: ts(*occurred_at),
        },
        E::ServerHealthChanged {
            server_id,
            previous,
            current,
            occurred_at,
        } => EventJson::ServerHealthChanged {
            server_id: server_id.to_string(),
            previous: previous.as_str().to_owned(),
            current: current.as_str().to_owned(),
            occurred_at: ts(*occurred_at),
        },
        E::ServerRemoved {
            server_id,
            occurred_at,
        } => EventJson::ServerRemoved {
            server_id: server_id.to_string(),
            occurred_at: ts(*occurred_at),
        },
        E::ServerMovedToGroup {
            server_id,
            from,
            to,
            occurred_at,
        } => EventJson::ServerMovedToGroup {
            server_id: server_id.to_string(),
            from: from.map(|g| g.to_string()),
            to: to.map(|g| g.to_string()),
            occurred_at: ts(*occurred_at),
        },
        E::ServerGroupCreated {
            group_id,
            name,
            color,
            occurred_at,
        } => EventJson::ServerGroupCreated {
            group_id: group_id.to_string(),
            name: name.as_str().to_owned(),
            color: color_to_db(*color),
            occurred_at: ts(*occurred_at),
        },
        E::ServerAppearanceChanged {
            server_id,
            previous,
            appearance,
            occurred_at,
        } => EventJson::ServerAppearanceChanged {
            server_id: server_id.to_string(),
            previous: previous.into(),
            appearance: appearance.into(),
            occurred_at: ts(*occurred_at),
        },
        E::ServerGroupRenamed {
            group_id,
            previous,
            name,
            occurred_at,
        } => EventJson::ServerGroupRenamed {
            group_id: group_id.to_string(),
            previous: previous.as_str().to_owned(),
            name: name.as_str().to_owned(),
            occurred_at: ts(*occurred_at),
        },
        E::ServerGroupAppearanceChanged {
            group_id,
            previous,
            appearance,
            occurred_at,
        } => EventJson::ServerGroupAppearanceChanged {
            group_id: group_id.to_string(),
            previous: previous.into(),
            appearance: appearance.into(),
            occurred_at: ts(*occurred_at),
        },
        E::ServerGroupsReordered { order, occurred_at } => EventJson::ServerGroupsReordered {
            order: order.iter().map(ToString::to_string).collect(),
            occurred_at: ts(*occurred_at),
        },
        E::ServerGroupDeleted {
            group_id,
            name,
            occurred_at,
        } => EventJson::ServerGroupDeleted {
            group_id: group_id.to_string(),
            name: name.as_str().to_owned(),
            occurred_at: ts(*occurred_at),
        },
        E::PlanCreated {
            plan_id,
            server_id,
            name,
            kind,
            occurred_at,
        } => EventJson::PlanCreated {
            plan_id: plan_id.to_string(),
            server_id: server_id.to_string(),
            name: name.as_str().to_owned(),
            kind: kind.as_str().to_owned(),
            occurred_at: ts(*occurred_at),
        },
        E::PlanUpdated {
            plan_id,
            server_id,
            occurred_at,
        } => EventJson::PlanUpdated {
            plan_id: plan_id.to_string(),
            server_id: server_id.to_string(),
            occurred_at: ts(*occurred_at),
        },
        E::PlanEnabled {
            plan_id,
            server_id,
            occurred_at,
        } => EventJson::PlanEnabled {
            plan_id: plan_id.to_string(),
            server_id: server_id.to_string(),
            occurred_at: ts(*occurred_at),
        },
        E::PlanDisabled {
            plan_id,
            server_id,
            occurred_at,
        } => EventJson::PlanDisabled {
            plan_id: plan_id.to_string(),
            server_id: server_id.to_string(),
            occurred_at: ts(*occurred_at),
        },
        E::PlanDeleted {
            plan_id,
            server_id,
            occurred_at,
        } => EventJson::PlanDeleted {
            plan_id: plan_id.to_string(),
            server_id: server_id.to_string(),
            occurred_at: ts(*occurred_at),
        },
        E::RetentionChanged {
            plan_id,
            server_id,
            previous,
            current,
            occurred_at,
        } => EventJson::RetentionChanged {
            plan_id: plan_id.to_string(),
            server_id: server_id.to_string(),
            previous: previous.into(),
            current: current.into(),
            occurred_at: ts(*occurred_at),
        },
        E::RetentionQuotaExceeded {
            plan_id,
            server_id,
            kept_size,
            limit,
            occurred_at,
        } => EventJson::RetentionQuotaExceeded {
            plan_id: plan_id.to_string(),
            server_id: server_id.to_string(),
            kept_size: kept_size.bytes(),
            limit: limit.bytes(),
            occurred_at: ts(*occurred_at),
        },
        E::RunQueued {
            run_id,
            plan_id,
            server_id,
            trigger,
            occurred_at,
        } => EventJson::RunQueued {
            run_id: run_id.to_string(),
            plan_id: plan_id.to_string(),
            server_id: server_id.to_string(),
            trigger: trigger.into(),
            occurred_at: ts(*occurred_at),
        },
        E::RunStarted {
            run_id,
            plan_id,
            server_id,
            attempt,
            occurred_at,
        } => EventJson::RunStarted {
            run_id: run_id.to_string(),
            plan_id: plan_id.to_string(),
            server_id: server_id.to_string(),
            attempt: *attempt,
            occurred_at: ts(*occurred_at),
        },
        E::RunPhaseStarted {
            run_id,
            plan_id,
            server_id,
            phase,
            attempt,
            occurred_at,
        } => EventJson::RunPhaseStarted {
            run_id: run_id.to_string(),
            plan_id: plan_id.to_string(),
            server_id: server_id.to_string(),
            phase: phase.as_str().to_owned(),
            attempt: *attempt,
            occurred_at: ts(*occurred_at),
        },
        E::RunPhaseCompleted {
            run_id,
            plan_id,
            server_id,
            phase,
            attempt,
            bytes,
            items,
            occurred_at,
        } => EventJson::RunPhaseCompleted {
            run_id: run_id.to_string(),
            plan_id: plan_id.to_string(),
            server_id: server_id.to_string(),
            phase: phase.as_str().to_owned(),
            attempt: *attempt,
            bytes: bytes.bytes(),
            items: *items,
            occurred_at: ts(*occurred_at),
        },
        E::RunRetrying {
            run_id,
            plan_id,
            server_id,
            attempt,
            error,
            occurred_at,
        } => EventJson::RunRetrying {
            run_id: run_id.to_string(),
            plan_id: plan_id.to_string(),
            server_id: server_id.to_string(),
            attempt: *attempt,
            error: error.into(),
            occurred_at: ts(*occurred_at),
        },
        E::RunCancellationRequested {
            run_id,
            plan_id,
            server_id,
            occurred_at,
        } => EventJson::RunCancellationRequested {
            run_id: run_id.to_string(),
            plan_id: plan_id.to_string(),
            server_id: server_id.to_string(),
            occurred_at: ts(*occurred_at),
        },
        E::RunSucceeded {
            run_id,
            plan_id,
            server_id,
            version_id,
            occurred_at,
        } => EventJson::RunSucceeded {
            run_id: run_id.to_string(),
            plan_id: plan_id.to_string(),
            server_id: server_id.to_string(),
            version_id: version_id.to_string(),
            occurred_at: ts(*occurred_at),
        },
        E::RunFailed {
            run_id,
            plan_id,
            server_id,
            error,
            occurred_at,
        } => EventJson::RunFailed {
            run_id: run_id.to_string(),
            plan_id: plan_id.to_string(),
            server_id: server_id.to_string(),
            error: error.into(),
            occurred_at: ts(*occurred_at),
        },
        E::RunCancelled {
            run_id,
            plan_id,
            server_id,
            occurred_at,
        } => EventJson::RunCancelled {
            run_id: run_id.to_string(),
            plan_id: plan_id.to_string(),
            server_id: server_id.to_string(),
            occurred_at: ts(*occurred_at),
        },
        E::RunSkipped {
            run_id,
            plan_id,
            server_id,
            reason,
            occurred_at,
        } => EventJson::RunSkipped {
            run_id: run_id.to_string(),
            plan_id: plan_id.to_string(),
            server_id: server_id.to_string(),
            reason: reason.as_str().to_owned(),
            occurred_at: ts(*occurred_at),
        },
        E::VersionRecorded {
            version_id,
            plan_id,
            server_id,
            run_id,
            file,
            stored_size,
            format,
            dedup,
            occurred_at,
        } => EventJson::VersionRecorded {
            version_id: version_id.to_string(),
            plan_id: plan_id.to_string(),
            server_id: server_id.to_string(),
            run_id: run_id.to_string(),
            file: file.as_str().to_owned(),
            stored_size: stored_size.bytes(),
            format: format.is_dedup().then(|| format.as_str().to_owned()),
            dedup: dedup.as_ref().map(DedupStatsJson::from),
            occurred_at: ts(*occurred_at),
        },
        E::PlanFormatChanged {
            plan_id,
            server_id,
            from,
            to,
            occurred_at,
        } => EventJson::PlanFormatChanged {
            plan_id: plan_id.to_string(),
            server_id: server_id.to_string(),
            from: from.as_str().to_owned(),
            to: to.as_str().to_owned(),
            occurred_at: ts(*occurred_at),
        },
        E::ServerBandwidthChanged {
            server_id,
            from,
            to,
            occurred_at,
        } => EventJson::ServerBandwidthChanged {
            server_id: server_id.to_string(),
            from: from.as_ref().map(ServerBandwidthJson::from),
            to: to.as_ref().map(ServerBandwidthJson::from),
            occurred_at: ts(*occurred_at),
        },
        E::VersionPinned {
            version_id,
            plan_id,
            occurred_at,
        } => EventJson::VersionPinned {
            version_id: version_id.to_string(),
            plan_id: plan_id.to_string(),
            occurred_at: ts(*occurred_at),
        },
        E::VersionUnpinned {
            version_id,
            plan_id,
            occurred_at,
        } => EventJson::VersionUnpinned {
            version_id: version_id.to_string(),
            plan_id: plan_id.to_string(),
            occurred_at: ts(*occurred_at),
        },
        E::VersionDeleted {
            version_id,
            plan_id,
            reason,
            occurred_at,
        } => EventJson::VersionDeleted {
            version_id: version_id.to_string(),
            plan_id: plan_id.to_string(),
            reason: reason.as_str().to_owned(),
            occurred_at: ts(*occurred_at),
        },
        E::VersionVerified {
            version_id,
            plan_id,
            occurred_at,
        } => EventJson::VersionVerified {
            version_id: version_id.to_string(),
            plan_id: plan_id.to_string(),
            occurred_at: ts(*occurred_at),
        },
        E::VersionCorruptDetected {
            version_id,
            plan_id,
            occurred_at,
        } => EventJson::VersionCorruptDetected {
            version_id: version_id.to_string(),
            plan_id: plan_id.to_string(),
            occurred_at: ts(*occurred_at),
        },
        E::VersionMissingDetected {
            version_id,
            plan_id,
            occurred_at,
        } => EventJson::VersionMissingDetected {
            version_id: version_id.to_string(),
            plan_id: plan_id.to_string(),
            occurred_at: ts(*occurred_at),
        },
        E::Restore(event) => EventJson::Restore {
            event: event.into(),
        },
        E::Containers(event) => EventJson::Containers {
            event: event.into(),
        },
        E::SourceControl(event) => EventJson::SourceControl {
            event: event.into(),
        },
        E::Storage(event) => EventJson::Storage {
            event: event.into(),
        },
        E::TargetsChanged {
            plan_id,
            server_id,
            primary,
            copies,
            occurred_at,
        } => EventJson::TargetsChanged {
            plan_id: plan_id.to_string(),
            server_id: server_id.to_string(),
            primary: primary.to_string(),
            copies: copies.iter().map(ToString::to_string).collect(),
            occurred_at: ts(*occurred_at),
        },
        E::Space(event) => EventJson::Space {
            event: event.into(),
        },
        E::Alert(event) => EventJson::Alert {
            event: event.into(),
        },
        E::PlanHooksChanged {
            plan_id,
            server_id,
            before,
            after,
            occurred_at,
        } => EventJson::PlanHooksChanged {
            plan_id: plan_id.to_string(),
            server_id: server_id.to_string(),
            before: before.clone(),
            after: after.clone(),
            occurred_at: ts(*occurred_at),
        },
        E::VersionDrilled {
            drill_id,
            version_id,
            version_created_at,
            plan_id,
            server_id,
            trigger,
            method,
            outcome,
            checked,
            total,
            reduced,
            duration_ms,
            occurred_at,
        } => EventJson::VersionDrilled {
            drill_id: drill_id.to_string(),
            version_id: version_id.to_string(),
            version_created_at: ts(*version_created_at),
            plan_id: plan_id.to_string(),
            server_id: server_id.to_string(),
            trigger: trigger.as_str().to_owned(),
            method: method.as_str().to_owned(),
            outcome: outcome.kind().to_owned(),
            detail: outcome.detail(),
            checked: *checked,
            total: *total,
            reduced: *reduced,
            duration_ms: *duration_ms,
            occurred_at: ts(*occurred_at),
        },
    }
}

#[allow(clippy::too_many_lines)]
fn from_json(json: EventJson) -> Result<DomainEvent, RepoError> {
    use DomainEvent as E;
    use EventJson as J;
    let at = |raw: &str| parse_ts(raw);
    Ok(match json {
        J::ServerRegistered {
            server_id,
            name,
            host,
            accesses,
            occurred_at,
        } => E::ServerRegistered {
            server_id: parse(&server_id)?,
            name: valid(ServerName::new(name))?,
            host: valid(Host::parse(&host))?,
            accesses: accesses
                .iter()
                .map(|a| enums::access_kind(a))
                .collect::<Result<_, _>>()?,
            occurred_at: at(&occurred_at)?,
        },
        J::ServerUpdated {
            server_id,
            name,
            host,
            occurred_at,
        } => E::ServerUpdated {
            server_id: parse(&server_id)?,
            name: valid(ServerName::new(name))?,
            host: valid(Host::parse(&host))?,
            occurred_at: at(&occurred_at)?,
        },
        J::AccessAdded {
            server_id,
            access,
            occurred_at,
        } => E::AccessAdded {
            server_id: parse(&server_id)?,
            access: enums::access_kind(&access)?,
            occurred_at: at(&occurred_at)?,
        },
        J::AccessRemoved {
            server_id,
            access,
            occurred_at,
        } => E::AccessRemoved {
            server_id: parse(&server_id)?,
            access: enums::access_kind(&access)?,
            occurred_at: at(&occurred_at)?,
        },
        J::ServerHealthChanged {
            server_id,
            previous,
            current,
            occurred_at,
        } => E::ServerHealthChanged {
            server_id: parse(&server_id)?,
            previous: enums::server_health(&previous)?,
            current: enums::server_health(&current)?,
            occurred_at: at(&occurred_at)?,
        },
        J::ServerRemoved {
            server_id,
            occurred_at,
        } => E::ServerRemoved {
            server_id: parse(&server_id)?,
            occurred_at: at(&occurred_at)?,
        },
        J::ServerMovedToGroup {
            server_id,
            from,
            to,
            occurred_at,
        } => E::ServerMovedToGroup {
            server_id: parse(&server_id)?,
            from: from.as_deref().map(parse).transpose()?,
            to: to.as_deref().map(parse).transpose()?,
            occurred_at: at(&occurred_at)?,
        },
        J::ServerGroupCreated {
            group_id,
            name,
            color,
            occurred_at,
        } => E::ServerGroupCreated {
            group_id: parse(&group_id)?,
            name: valid(ServerGroupName::new(name))?,
            color: event_color(color.as_deref())?,
            occurred_at: at(&occurred_at)?,
        },
        J::ServerAppearanceChanged {
            server_id,
            previous,
            appearance,
            occurred_at,
        } => E::ServerAppearanceChanged {
            server_id: parse(&server_id)?,
            previous: previous.into_domain()?,
            appearance: appearance.into_domain()?,
            occurred_at: at(&occurred_at)?,
        },
        J::ServerGroupRenamed {
            group_id,
            previous,
            name,
            occurred_at,
        } => E::ServerGroupRenamed {
            group_id: parse(&group_id)?,
            previous: valid(ServerGroupName::new(previous))?,
            name: valid(ServerGroupName::new(name))?,
            occurred_at: at(&occurred_at)?,
        },
        J::ServerGroupRecolored {
            group_id,
            previous,
            color,
            occurred_at,
        } => E::ServerGroupAppearanceChanged {
            group_id: parse(&group_id)?,
            previous: Appearance::new(event_color(Some(&previous))?, None),
            appearance: Appearance::new(event_color(Some(&color))?, None),
            occurred_at: at(&occurred_at)?,
        },
        J::ServerGroupAppearanceChanged {
            group_id,
            previous,
            appearance,
            occurred_at,
        } => E::ServerGroupAppearanceChanged {
            group_id: parse(&group_id)?,
            previous: previous.into_domain()?,
            appearance: appearance.into_domain()?,
            occurred_at: at(&occurred_at)?,
        },
        J::ServerGroupsReordered { order, occurred_at } => E::ServerGroupsReordered {
            order: order.iter().map(|id| parse(id)).collect::<Result<_, _>>()?,
            occurred_at: at(&occurred_at)?,
        },
        J::ServerGroupDeleted {
            group_id,
            name,
            occurred_at,
        } => E::ServerGroupDeleted {
            group_id: parse(&group_id)?,
            name: valid(ServerGroupName::new(name))?,
            occurred_at: at(&occurred_at)?,
        },
        J::PlanCreated {
            plan_id,
            server_id,
            name,
            kind,
            occurred_at,
        } => E::PlanCreated {
            plan_id: parse(&plan_id)?,
            server_id: parse(&server_id)?,
            name: valid(PlanName::new(name))?,
            kind: enums::source_kind(&kind)?,
            occurred_at: at(&occurred_at)?,
        },
        J::PlanUpdated {
            plan_id,
            server_id,
            occurred_at,
        } => E::PlanUpdated {
            plan_id: parse(&plan_id)?,
            server_id: parse(&server_id)?,
            occurred_at: at(&occurred_at)?,
        },
        J::PlanEnabled {
            plan_id,
            server_id,
            occurred_at,
        } => E::PlanEnabled {
            plan_id: parse(&plan_id)?,
            server_id: parse(&server_id)?,
            occurred_at: at(&occurred_at)?,
        },
        J::PlanDisabled {
            plan_id,
            server_id,
            occurred_at,
        } => E::PlanDisabled {
            plan_id: parse(&plan_id)?,
            server_id: parse(&server_id)?,
            occurred_at: at(&occurred_at)?,
        },
        J::PlanDeleted {
            plan_id,
            server_id,
            occurred_at,
        } => E::PlanDeleted {
            plan_id: parse(&plan_id)?,
            server_id: parse(&server_id)?,
            occurred_at: at(&occurred_at)?,
        },
        J::RetentionChanged {
            plan_id,
            server_id,
            previous,
            current,
            occurred_at,
        } => E::RetentionChanged {
            plan_id: parse(&plan_id)?,
            server_id: parse(&server_id)?,
            previous: previous.into_domain()?,
            current: current.into_domain()?,
            occurred_at: at(&occurred_at)?,
        },
        J::RetentionQuotaExceeded {
            plan_id,
            server_id,
            kept_size,
            limit,
            occurred_at,
        } => E::RetentionQuotaExceeded {
            plan_id: parse(&plan_id)?,
            server_id: parse(&server_id)?,
            kept_size: ByteSize::new(kept_size),
            limit: ByteSize::new(limit),
            occurred_at: at(&occurred_at)?,
        },
        J::RunQueued {
            run_id,
            plan_id,
            server_id,
            trigger,
            occurred_at,
        } => E::RunQueued {
            run_id: parse(&run_id)?,
            plan_id: parse(&plan_id)?,
            server_id: parse(&server_id)?,
            trigger: trigger.into_domain()?,
            occurred_at: at(&occurred_at)?,
        },
        J::RunStarted {
            run_id,
            plan_id,
            server_id,
            attempt,
            occurred_at,
        } => E::RunStarted {
            run_id: parse(&run_id)?,
            plan_id: parse(&plan_id)?,
            server_id: parse(&server_id)?,
            attempt,
            occurred_at: at(&occurred_at)?,
        },
        J::RunPhaseStarted {
            run_id,
            plan_id,
            server_id,
            phase,
            attempt,
            occurred_at,
        } => E::RunPhaseStarted {
            run_id: parse(&run_id)?,
            plan_id: parse(&plan_id)?,
            server_id: parse(&server_id)?,
            phase: enums::run_phase(&phase)?,
            attempt,
            occurred_at: at(&occurred_at)?,
        },
        J::RunPhaseCompleted {
            run_id,
            plan_id,
            server_id,
            phase,
            attempt,
            bytes,
            items,
            occurred_at,
        } => E::RunPhaseCompleted {
            run_id: parse(&run_id)?,
            plan_id: parse(&plan_id)?,
            server_id: parse(&server_id)?,
            phase: enums::run_phase(&phase)?,
            attempt,
            bytes: ByteSize::new(bytes),
            items,
            occurred_at: at(&occurred_at)?,
        },
        J::RunRetrying {
            run_id,
            plan_id,
            server_id,
            attempt,
            error,
            occurred_at,
        } => E::RunRetrying {
            run_id: parse(&run_id)?,
            plan_id: parse(&plan_id)?,
            server_id: parse(&server_id)?,
            attempt,
            error: error.into_domain()?,
            occurred_at: at(&occurred_at)?,
        },
        J::RunCancellationRequested {
            run_id,
            plan_id,
            server_id,
            occurred_at,
        } => E::RunCancellationRequested {
            run_id: parse(&run_id)?,
            plan_id: parse(&plan_id)?,
            server_id: parse(&server_id)?,
            occurred_at: at(&occurred_at)?,
        },
        J::RunSucceeded {
            run_id,
            plan_id,
            server_id,
            version_id,
            occurred_at,
        } => E::RunSucceeded {
            run_id: parse(&run_id)?,
            plan_id: parse(&plan_id)?,
            server_id: parse(&server_id)?,
            version_id: parse(&version_id)?,
            occurred_at: at(&occurred_at)?,
        },
        J::RunFailed {
            run_id,
            plan_id,
            server_id,
            error,
            occurred_at,
        } => E::RunFailed {
            run_id: parse(&run_id)?,
            plan_id: parse(&plan_id)?,
            server_id: parse(&server_id)?,
            error: error.into_domain()?,
            occurred_at: at(&occurred_at)?,
        },
        J::RunCancelled {
            run_id,
            plan_id,
            server_id,
            occurred_at,
        } => E::RunCancelled {
            run_id: parse(&run_id)?,
            plan_id: parse(&plan_id)?,
            server_id: parse(&server_id)?,
            occurred_at: at(&occurred_at)?,
        },
        J::RunSkipped {
            run_id,
            plan_id,
            server_id,
            reason,
            occurred_at,
        } => E::RunSkipped {
            run_id: parse(&run_id)?,
            plan_id: parse(&plan_id)?,
            server_id: parse(&server_id)?,
            reason: enums::skip_reason(&reason)?,
            occurred_at: at(&occurred_at)?,
        },
        J::VersionRecorded {
            version_id,
            plan_id,
            server_id,
            run_id,
            file,
            stored_size,
            format,
            dedup,
            occurred_at,
        } => {
            let dedup = dedup.map(DedupStatsJson::into_domain).transpose()?;
            E::VersionRecorded {
                version_id: parse(&version_id)?,
                plan_id: parse(&plan_id)?,
                server_id: parse(&server_id)?,
                run_id: parse(&run_id)?,
                file: valid(RepositoryPath::new(file))?,
                stored_size: ByteSize::new(stored_size),
                format: match format {
                    Some(f) => parse(&f)?,
                    None if dedup.is_some() => VersionFormat::Dedup,
                    None => VersionFormat::Zip,
                },
                dedup,
                occurred_at: at(&occurred_at)?,
            }
        }
        J::PlanFormatChanged {
            plan_id,
            server_id,
            from,
            to,
            occurred_at,
        } => E::PlanFormatChanged {
            plan_id: parse(&plan_id)?,
            server_id: parse(&server_id)?,
            from: parse(&from)?,
            to: parse(&to)?,
            occurred_at: at(&occurred_at)?,
        },
        J::ServerBandwidthChanged {
            server_id,
            from,
            to,
            occurred_at,
        } => E::ServerBandwidthChanged {
            server_id: parse(&server_id)?,
            from: from.map(ServerBandwidthJson::into_domain).transpose()?,
            to: to.map(ServerBandwidthJson::into_domain).transpose()?,
            occurred_at: at(&occurred_at)?,
        },
        J::VersionPinned {
            version_id,
            plan_id,
            occurred_at,
        } => E::VersionPinned {
            version_id: parse(&version_id)?,
            plan_id: parse(&plan_id)?,
            occurred_at: at(&occurred_at)?,
        },
        J::VersionUnpinned {
            version_id,
            plan_id,
            occurred_at,
        } => E::VersionUnpinned {
            version_id: parse(&version_id)?,
            plan_id: parse(&plan_id)?,
            occurred_at: at(&occurred_at)?,
        },
        J::VersionDeleted {
            version_id,
            plan_id,
            reason,
            occurred_at,
        } => E::VersionDeleted {
            version_id: parse(&version_id)?,
            plan_id: parse(&plan_id)?,
            reason: enums::deletion_reason(&reason)?,
            occurred_at: at(&occurred_at)?,
        },
        J::VersionVerified {
            version_id,
            plan_id,
            occurred_at,
        } => E::VersionVerified {
            version_id: parse(&version_id)?,
            plan_id: parse(&plan_id)?,
            occurred_at: at(&occurred_at)?,
        },
        J::VersionCorruptDetected {
            version_id,
            plan_id,
            occurred_at,
        } => E::VersionCorruptDetected {
            version_id: parse(&version_id)?,
            plan_id: parse(&plan_id)?,
            occurred_at: at(&occurred_at)?,
        },
        J::VersionMissingDetected {
            version_id,
            plan_id,
            occurred_at,
        } => E::VersionMissingDetected {
            version_id: parse(&version_id)?,
            plan_id: parse(&plan_id)?,
            occurred_at: at(&occurred_at)?,
        },
        J::Restore { event } => E::Restore(event.into_domain()?),
        J::Containers { event } => E::Containers(event.into_domain()?),
        J::SourceControl { event } => E::SourceControl(event.into_domain()?),
        J::Space { event } => E::Space(event.into_domain()?),
        J::Storage { event } => E::Storage(event.into_domain()?),
        J::TargetsChanged {
            plan_id,
            server_id,
            primary,
            copies,
            occurred_at,
        } => E::TargetsChanged {
            plan_id: parse(&plan_id)?,
            server_id: parse(&server_id)?,
            primary: parse(&primary)?,
            copies: copies.iter().map(|c| parse(c)).collect::<Result<_, _>>()?,
            occurred_at: at(&occurred_at)?,
        },
        J::Alert { event } => E::Alert(event.into_domain()?),
        J::PlanHooksChanged {
            plan_id,
            server_id,
            before,
            after,
            occurred_at,
        } => E::PlanHooksChanged {
            plan_id: parse(&plan_id)?,
            server_id: parse(&server_id)?,
            before,
            after,
            occurred_at: at(&occurred_at)?,
        },
        J::VersionDrilled {
            drill_id,
            version_id,
            version_created_at,
            plan_id,
            server_id,
            trigger,
            method,
            outcome,
            detail,
            checked,
            total,
            reduced,
            duration_ms,
            occurred_at,
        } => E::VersionDrilled {
            drill_id: parse(&drill_id)?,
            version_id: parse(&version_id)?,
            version_created_at: at(&version_created_at)?,
            plan_id: parse(&plan_id)?,
            server_id: parse(&server_id)?,
            trigger: valid(trigger.parse())?,
            method: valid(method.parse())?,
            outcome: valid(arka_domain::drill::DrillOutcome::from_parts(
                &outcome,
                detail.as_deref(),
            ))?,
            checked,
            total,
            reduced,
            duration_ms,
            occurred_at: at(&occurred_at)?,
        },
    })
}

/// `DomainEvent` → `payload_json`.
pub(crate) fn encode(event: &DomainEvent) -> Result<String, RepoError> {
    serde_json::to_string(&to_json(event)).map_err(json_err)
}

/// `payload_json` → `DomainEvent`.
pub(crate) fn decode(payload: &str) -> Result<DomainEvent, RepoError> {
    from_json(serde_json::from_str(payload).map_err(json_err)?)
}

#[cfg(test)]
mod appearance_tests {
    use arka_domain::shared::{IconKey, IconRef, IdentityColor, PaletteColor, ServerId};
    use arka_time::Timestamp;

    use super::*;

    /// Events stored before migration 0004 still decode, with the colours mapped.
    #[test]
    fn legacy_group_events_decode_into_the_identity_palette() {
        let created = r#"{"type":"ServerGroupCreated","group_id":"0193f1f2-0000-7000-8000-000000000001","name":"Producción","color":"group-1","occurred_at":"2026-11-26T03:15:00.000000000Z"}"#;
        let DomainEvent::ServerGroupCreated { color, .. } = decode(created).unwrap() else {
            panic!("created expected")
        };
        assert_eq!(color, Some(IdentityColor::Palette(PaletteColor::Identity8)));
        let recolored = r#"{"type":"ServerGroupRecolored","group_id":"0193f1f2-0000-7000-8000-000000000001","previous":"group-1","color":"group-5","occurred_at":"2026-11-26T03:15:00.000000000Z"}"#;
        let event = decode(recolored).unwrap();
        assert_eq!(event.name(), "ServerGroupAppearanceChanged");
        let DomainEvent::ServerGroupAppearanceChanged { appearance, .. } = event else {
            panic!("appearance expected")
        };
        assert_eq!(
            appearance.color,
            Some(IdentityColor::Palette(PaletteColor::Identity6))
        );
    }

    #[test]
    fn appearance_events_roundtrip() {
        let event = DomainEvent::ServerAppearanceChanged {
            server_id: ServerId::new(),
            previous: Appearance::default(),
            appearance: Appearance::new(
                IdentityColor::custom(212).ok(),
                Some(IconRef::Library(IconKey::new("store").unwrap())),
            ),
            occurred_at: Timestamp::now(),
        };
        let back = decode(&encode(&event).unwrap()).unwrap();
        // Timestamps keep nanoseconds: the whole event roundtrips.
        assert_eq!(back, event);
    }

    /// A `VersionRecorded` stored before the incremental copies decodes as a zip version.
    #[test]
    fn old_version_recorded_events_decode_as_zip() {
        let old = r#"{"type":"VersionRecorded","version_id":"0193f1f2-0000-7000-8000-000000000001","plan_id":"0193f1f2-0000-7000-8000-000000000002","server_id":"0193f1f2-0000-7000-8000-000000000003","run_id":"0193f1f2-0000-7000-8000-000000000004","file":"web-01/db-shop/a.zip","stored_size":5,"occurred_at":"2026-11-26T03:15:00.000000000Z"}"#;
        let DomainEvent::VersionRecorded { format, dedup, .. } = decode(old).unwrap() else {
            panic!("VersionRecorded expected")
        };
        assert_eq!(format, VersionFormat::Zip);
        assert_eq!(dedup, None);
        // A zip version writes no new field: older Arka versions read it as before.
        let event = decode(old).unwrap();
        let json = encode(&event).unwrap();
        assert!(!json.contains("format") && !json.contains("dedup"));
    }

    /// The storage events of the incremental copies and of the bandwidth limits round trip.
    #[test]
    fn storage_events_of_dedup_and_bandwidth_roundtrip() {
        use arka_domain::shared::{
            BandwidthPolicy, DedupKeyId, DedupRepoId, DestinationId, PackId, RateLimit,
        };
        use arka_domain::storage::{DestinationName, StorageEvent};
        let name = DestinationName::new("R2 offsite").unwrap();
        let destination_id = DestinationId::new();
        let policy =
            BandwidthPolicy::new(Some(RateLimit::new(1_000_000).unwrap()), None, vec![]).unwrap();
        let events = [
            StorageEvent::DestinationBandwidthChanged {
                destination_id,
                name: name.clone(),
                from: None,
                to: Some(policy),
                occurred_at: Timestamp::now(),
            },
            StorageEvent::DedupRepositoryInitialized {
                destination_id,
                name: name.clone(),
                repo_id: DedupRepoId::new(),
                key: DedupKeyId::from_bytes([1; 8]),
                occurred_at: Timestamp::now(),
            },
            StorageEvent::DedupRepositoryPruned {
                destination_id,
                name: name.clone(),
                packs_deleted: 3,
                packs_repacked: 1,
                bytes_freed: ByteSize::new(1_000),
                bytes_rewritten: ByteSize::new(10),
                occurred_at: Timestamp::now(),
            },
            StorageEvent::DedupRepositoryDamaged {
                destination_id,
                name,
                packs: vec![PackId::from_bytes([7; 32])],
                occurred_at: Timestamp::now(),
            },
        ];
        for event in events {
            let event = DomainEvent::Storage(event);
            assert_eq!(decode(&encode(&event).unwrap()).unwrap(), event);
        }
    }
}
