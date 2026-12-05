//! Read-side fakes: rows are programmed by the test; filters and pages work in memory.

use std::sync::Mutex;

use arka_domain::shared::{PlanId, ServerId};
use async_trait::async_trait;

use super::lock;
use crate::dto::{
    ActivityCursor, ActivityDto, ActivityPage, BreakdownItemDto, FinishedRunDto, Page, VersionDto,
};
use crate::ports::{
    ActivityFilter, ActivityPageRequest, ActivityReader, CatalogReader, FinishedRunFilter,
    PageRequest, RepoError, RepositoryUsage, ResourceRow, SchematicReader, ServerGroupRow,
    ServerRow, VersionFilter,
};

fn paginate<T: Clone>(items: &[T], page: PageRequest) -> Page<T> {
    let start = usize::try_from(page.offset()).unwrap_or(usize::MAX);
    let size = usize::try_from(page.page_size).unwrap_or(usize::MAX);
    Page {
        items: items.iter().skip(start).take(size).cloned().collect(),
        total: u64::try_from(items.len()).unwrap_or(u64::MAX),
        page: page.page,
        page_size: page.page_size,
    }
}

#[derive(Default)]
struct SchematicState {
    servers: Vec<ServerRow>,
    groups: Vec<ServerGroupRow>,
    resources: Vec<ResourceRow>,
    usage: RepositoryUsage,
    breakdown: Vec<BreakdownItemDto>,
}

#[derive(Default)]
pub struct StaticSchematicReader {
    state: Mutex<SchematicState>,
}

impl StaticSchematicReader {
    pub fn set(&self, servers: Vec<ServerRow>, resources: Vec<ResourceRow>) {
        let mut state = lock(&self.state);
        state.servers = servers;
        state.resources = resources;
    }

    pub fn set_groups(&self, groups: Vec<ServerGroupRow>) {
        lock(&self.state).groups = groups;
    }

    pub fn set_usage(&self, usage: RepositoryUsage) {
        lock(&self.state).usage = usage;
    }

    pub fn set_breakdown(&self, breakdown: Vec<BreakdownItemDto>) {
        lock(&self.state).breakdown = breakdown;
    }
}

#[async_trait]
impl SchematicReader for StaticSchematicReader {
    async fn servers(&self) -> Result<Vec<ServerRow>, RepoError> {
        Ok(lock(&self.state).servers.clone())
    }

    async fn server_groups(&self) -> Result<Vec<ServerGroupRow>, RepoError> {
        let mut groups = lock(&self.state).groups.clone();
        groups.sort_by_key(|g| g.position);
        Ok(groups)
    }

    async fn server(&self, id: ServerId) -> Result<Option<ServerRow>, RepoError> {
        Ok(lock(&self.state)
            .servers
            .iter()
            .find(|s| s.id == id)
            .cloned())
    }

    async fn resources(&self) -> Result<Vec<ResourceRow>, RepoError> {
        Ok(lock(&self.state).resources.clone())
    }

    async fn resource(&self, plan: PlanId) -> Result<Option<ResourceRow>, RepoError> {
        Ok(lock(&self.state)
            .resources
            .iter()
            .find(|r| r.plan_id == plan)
            .cloned())
    }

    async fn repository_usage(&self) -> Result<RepositoryUsage, RepoError> {
        Ok(lock(&self.state).usage)
    }

    async fn breakdown(&self, _plan: PlanId) -> Result<Vec<BreakdownItemDto>, RepoError> {
        Ok(lock(&self.state).breakdown.clone())
    }
}

#[derive(Default)]
pub struct StaticCatalogReader {
    versions: Mutex<Vec<VersionDto>>,
    finished: Mutex<Vec<FinishedRunDto>>,
}

impl StaticCatalogReader {
    pub fn set(&self, versions: Vec<VersionDto>) {
        *lock(&self.versions) = versions;
    }

    pub fn set_finished(&self, runs: Vec<FinishedRunDto>) {
        *lock(&self.finished) = runs;
    }
}

#[async_trait]
impl CatalogReader for StaticCatalogReader {
    async fn list_versions(
        &self,
        filter: &VersionFilter,
        page: PageRequest,
    ) -> Result<Page<VersionDto>, RepoError> {
        let plan = filter.plan_id.map(|p| p.to_string());
        let server = filter.server_id.map(|s| s.to_string());
        let matching: Vec<_> = lock(&self.versions)
            .iter()
            .filter(|v| plan.as_ref().is_none_or(|p| &v.plan_id == p))
            .filter(|v| server.as_ref().is_none_or(|s| &v.server_id == s))
            .filter(|v| {
                filter
                    .server_ids
                    .as_ref()
                    .is_none_or(|ids| ids.iter().any(|id| id.to_string() == v.server_id))
            })
            .filter(|v| filter.kind.is_none_or(|k| v.kind == k))
            .filter(|v| filter.statuses.is_empty() || filter.statuses.contains(&v.status))
            .filter(|v| !filter.pinned_only || v.pinned)
            .filter(|v| {
                filter
                    .search
                    .as_ref()
                    .is_none_or(|q| v.file.contains(q.as_str()) || v.plan_name.contains(q.as_str()))
            })
            .cloned()
            .collect();
        Ok(paginate(&matching, page))
    }

    async fn finished_runs(
        &self,
        filter: &FinishedRunFilter,
    ) -> Result<Vec<FinishedRunDto>, RepoError> {
        let from = crate::dto::timestamp(filter.from);
        let servers: Vec<String> = filter.server_ids.iter().map(ToString::to_string).collect();
        let plans: Vec<String> = filter.plan_ids.iter().map(ToString::to_string).collect();
        Ok(lock(&self.finished)
            .iter()
            .filter(|r| r.ended_at >= from)
            .filter(|r| servers.is_empty() || servers.contains(&r.server_id))
            .filter(|r| plans.is_empty() || plans.contains(&r.plan_id))
            .cloned()
            .collect())
    }
}

#[derive(Default)]
pub struct StaticActivityReader {
    entries: Mutex<Vec<ActivityDto>>,
}

impl StaticActivityReader {
    pub fn set(&self, entries: Vec<ActivityDto>) {
        *lock(&self.entries) = entries;
    }
}

#[async_trait]
impl ActivityReader for StaticActivityReader {
    async fn list_activity(
        &self,
        filter: &ActivityFilter,
        page: ActivityPageRequest,
    ) -> Result<ActivityPage, RepoError> {
        let mut matching: Vec<_> = lock(&self.entries)
            .iter()
            .filter(|a| filter.categories.is_empty() || filter.categories.contains(&a.category))
            .filter(|a| filter.min_level.is_none_or(|l| a.level >= l))
            .filter(|a| {
                filter.server_ids.as_ref().is_none_or(|ids| {
                    a.server_id
                        .as_ref()
                        .is_some_and(|s| ids.iter().any(|id| &id.to_string() == s))
                })
            })
            .filter(|a| {
                filter
                    .plan_id
                    .is_none_or(|p| a.plan_id.as_deref() == Some(p.to_string().as_str()))
            })
            .filter(|a| {
                filter
                    .search
                    .as_ref()
                    .is_none_or(|q| a.message.contains(q.as_str()))
            })
            .cloned()
            .collect();
        matching.sort_by(|a, b| b.ts.cmp(&a.ts).then_with(|| b.id.cmp(&a.id)));
        let after = |a: &ActivityDto| match &page.cursor {
            None => true,
            Some(cursor) => a.ts < cursor.ts || (a.ts == cursor.ts && a.id < cursor.id),
        };
        let limit = usize::try_from(page.limit.clamp(1, ActivityPageRequest::MAX_PAGE_SIZE))
            .unwrap_or(usize::MAX);
        let mut rows: Vec<ActivityDto> = matching.into_iter().filter(after).collect();
        let has_more = rows.len() > limit;
        rows.truncate(limit);
        let next_cursor = has_more
            .then(|| {
                rows.last().map(|a| ActivityCursor {
                    ts: a.ts.clone(),
                    id: a.id,
                })
            })
            .flatten();
        Ok(ActivityPage {
            items: rows,
            has_more,
            next_cursor,
        })
    }
}
