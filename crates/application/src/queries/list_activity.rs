//! `ListActivity`: the activity log, filtered and paginated.

use std::sync::Arc;

use arka_domain::shared::{PlanId, RunId, ServerId};
use async_trait::async_trait;

use super::groups::GroupFilter;
use super::list_versions::clamp;
use crate::bus::{Query, QueryHandler};
use crate::context::AppContext;
use crate::dto::{ActivityCategory, ActivityDto, ActivityLevel, Page};
use crate::error::AppError;
use crate::ports::{ActivityFilter, ActivityReader, PageRequest, SchematicReader};
use crate::support::{parse_id, parse_time};

/// Filters (all optional, combined with AND).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase", default)
)]
pub struct ActivityFilterInput {
    pub categories: Vec<ActivityCategory>,
    pub min_level: Option<ActivityLevel>,
    pub server_id: Option<String>,
    /// Server group, or `"ungrouped"` for the servers without one.
    pub group_id: Option<String>,
    pub plan_id: Option<String>,
    pub run_id: Option<String>,
    /// RFC 3339.
    pub from: Option<String>,
    pub to: Option<String>,
    pub search: Option<String>,
}

impl ActivityFilterInput {
    /// The filter without the group (resolved by the handler: it needs the read model).
    pub fn parse(&self) -> Result<ActivityFilter, AppError> {
        GroupFilter::parse(self.group_id.as_deref())?;
        Ok(ActivityFilter {
            categories: self.categories.clone(),
            min_level: self.min_level,
            server_id: self
                .server_id
                .as_deref()
                .map(parse_id::<ServerId>)
                .transpose()?,
            server_ids: None,
            plan_id: self
                .plan_id
                .as_deref()
                .map(parse_id::<PlanId>)
                .transpose()?,
            run_id: self.run_id.as_deref().map(parse_id::<RunId>).transpose()?,
            from: parse_time("from", self.from.as_deref())?,
            to: parse_time("to", self.to.as_deref())?,
            search: self
                .search
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned),
        })
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct ListActivity {
    #[cfg_attr(feature = "ipc", serde(default))]
    pub filter: ActivityFilterInput,
    #[cfg_attr(feature = "ipc", serde(default))]
    pub page: PageRequest,
}

impl Query for ListActivity {
    type Output = Page<ActivityDto>;
    const NAME: &'static str = "ListActivity";

    fn validate(&self) -> Result<(), AppError> {
        self.filter.parse().map(drop)
    }
}

pub struct ListActivityHandler {
    activity: Arc<dyn ActivityReader>,
    reader: Arc<dyn SchematicReader>,
}

impl ListActivityHandler {
    #[must_use]
    pub fn new(ctx: &AppContext) -> Self {
        Self {
            activity: ctx.activity.clone(),
            reader: ctx.schematic.clone(),
        }
    }
}

#[async_trait]
impl QueryHandler<ListActivity> for ListActivityHandler {
    async fn handle(&self, query: ListActivity) -> Result<Page<ActivityDto>, AppError> {
        let mut filter = query.filter.parse()?;
        if let Some(group) = GroupFilter::parse(query.filter.group_id.as_deref())? {
            filter.server_ids = Some(group.servers(&self.reader.servers().await?));
        }
        Ok(self
            .activity
            .list_activity(&filter, clamp(query.page))
            .await?)
    }
}

#[cfg(test)]
mod tests {
    use futures::executor::block_on;

    use super::*;
    use crate::testing::{TestEnv, activity_dto};

    #[test]
    fn filters_by_category_and_level() {
        let env = TestEnv::new();
        env.activity.set(vec![
            activity_dto(1, ActivityCategory::Run, ActivityLevel::Info),
            activity_dto(2, ActivityCategory::Run, ActivityLevel::Error),
            activity_dto(3, ActivityCategory::Health, ActivityLevel::Warn),
        ]);
        let page = block_on(env.queries().ask(ListActivity {
            filter: ActivityFilterInput {
                categories: vec![ActivityCategory::Run],
                min_level: Some(ActivityLevel::Warn),
                ..Default::default()
            },
            page: PageRequest::default(),
        }))
        .unwrap();
        assert_eq!(page.total, 1);
        assert_eq!(page.items[0].id, 2);
        let all = block_on(env.queries().ask(ListActivity::default())).unwrap();
        assert_eq!(all.total, 3);
        let err = block_on(env.queries().ask(ListActivity {
            filter: ActivityFilterInput {
                run_id: Some("x".into()),
                ..Default::default()
            },
            page: PageRequest::default(),
        }))
        .unwrap_err();
        assert_eq!(err.code(), "validation");
    }
}
