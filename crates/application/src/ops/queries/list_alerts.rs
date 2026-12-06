//! `ListAlerts(filter, page)`: the notification centre (SDD §14.14): open and resolved alerts
//! of the last 90 days, newest first, by kind, severity, server, group, destination and task,
//! with a search over their names and reason.

use std::sync::Arc;

use arka_domain::ops::{AlertKind, Severity};
use arka_domain::shared::{DestinationId, PlanId, ServerId};
use arka_time::SignedDuration;
use async_trait::async_trait;

use crate::bus::{Query, QueryHandler};
use crate::context::AppContext;
use crate::dto::Page;
use crate::error::AppError;
use crate::ops::OpsContext;
use crate::ops::alerts::dto::{AlertDto, AlertKindDto, SeverityDto};
use crate::ops::alerts::engine::RESOLVED_RETENTION_DAYS;
use crate::ops::alerts::ports::{AlertFilter, AlertReader};
use crate::ports::{Clock, PageRequest, SchematicReader};
use crate::queries::groups::GroupFilter;
use crate::support::parse_id;

/// Filters of the view (all optional).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase", default)
)]
pub struct AlertFilterInput {
    /// Only the open ones ("Abiertas", the default tab).
    pub open_only: bool,
    pub unread_only: bool,
    pub kinds: Vec<AlertKindDto>,
    pub severities: Vec<SeverityDto>,
    pub server_id: Option<String>,
    /// A server group id or `ungrouped`.
    pub group_id: Option<String>,
    pub plan_id: Option<String>,
    pub destination_id: Option<String>,
    pub search: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct ListAlerts {
    pub filter: AlertFilterInput,
    pub page: PageRequest,
}

impl Query for ListAlerts {
    type Output = Page<AlertDto>;
    const NAME: &'static str = "ListAlerts";

    fn validate(&self) -> Result<(), AppError> {
        let f = &self.filter;
        if let Some(id) = &f.server_id {
            parse_id::<ServerId>(id)?;
        }
        if let Some(id) = &f.plan_id {
            parse_id::<PlanId>(id)?;
        }
        if let Some(id) = &f.destination_id {
            parse_id::<DestinationId>(id)?;
        }
        GroupFilter::parse(f.group_id.as_deref())?;
        Ok(())
    }
}

pub struct ListAlertsHandler {
    reader: Arc<dyn AlertReader>,
    schematic: Arc<dyn SchematicReader>,
    clock: Arc<dyn Clock>,
}

impl ListAlertsHandler {
    #[must_use]
    pub fn new(ctx: &AppContext, ops: &OpsContext) -> Self {
        Self {
            reader: ops.alert_reader.clone(),
            schematic: ctx.schematic.clone(),
            clock: ctx.clock.clone(),
        }
    }
}

#[async_trait]
impl QueryHandler<ListAlerts> for ListAlertsHandler {
    async fn handle(&self, q: ListAlerts) -> Result<Page<AlertDto>, AppError> {
        let f = q.filter;
        let server_ids = match GroupFilter::parse(f.group_id.as_deref())? {
            Some(group) => Some(group.servers(&self.schematic.servers().await?)),
            None => None,
        };
        let filter = AlertFilter {
            open_only: f.open_only,
            unread_only: f.unread_only,
            kinds: f.kinds.into_iter().map(AlertKind::from).collect(),
            severities: f.severities.into_iter().map(Severity::from).collect(),
            server_id: f.server_id.as_deref().map(parse_id).transpose()?,
            server_ids,
            plan_id: f.plan_id.as_deref().map(parse_id).transpose()?,
            destination_id: f.destination_id.as_deref().map(parse_id).transpose()?,
            search: f
                .search
                .map(|s| s.trim().to_owned())
                .filter(|s| !s.is_empty()),
            resolved_after: Some(
                self.clock.now()
                    - SignedDuration::from_hours(24 * (i64::from(RESOLVED_RETENTION_DAYS))),
            ),
        };
        let page = PageRequest {
            page: q.page.page,
            page_size: q.page.page_size.clamp(1, PageRequest::MAX_PAGE_SIZE),
        };
        let (rows, total) = self.reader.list(&filter, page).await?;
        Ok(Page {
            items: rows.into_iter().map(AlertDto::from).collect(),
            total,
            page: page.page,
            page_size: page.page_size,
        })
    }
}
