//! `ListVersions`: the registry of copies, filtered and paginated.

use std::sync::Arc;

use arka_domain::shared::{PlanId, ServerId};
use async_trait::async_trait;

use super::groups::GroupFilter;
use super::nodes::with_absolute_path;
use crate::bus::{Query, QueryHandler};
use crate::context::AppContext;
use crate::dto::{Page, SourceKindDto, VersionDto, VersionStatusDto};
use crate::error::AppError;
use crate::ports::{
    CatalogReader, PageRequest, SchematicReader, SettingsRepository, VersionFilter,
};
use crate::support::{parse_id, parse_time};

/// Filters (all optional, combined with AND).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase", default)
)]
pub struct VersionFilterInput {
    pub plan_id: Option<String>,
    pub server_id: Option<String>,
    /// Server group, or `"ungrouped"` for the servers without one.
    pub group_id: Option<String>,
    pub kind: Option<SourceKindDto>,
    pub statuses: Vec<VersionStatusDto>,
    /// RFC 3339.
    pub from: Option<String>,
    pub to: Option<String>,
    pub pinned_only: bool,
    pub search: Option<String>,
}

impl VersionFilterInput {
    /// The filter without the group (resolved by the handler: it needs the read model).
    pub fn parse(&self) -> Result<VersionFilter, AppError> {
        GroupFilter::parse(self.group_id.as_deref())?;
        Ok(VersionFilter {
            plan_id: self
                .plan_id
                .as_deref()
                .map(parse_id::<PlanId>)
                .transpose()?,
            server_id: self
                .server_id
                .as_deref()
                .map(parse_id::<ServerId>)
                .transpose()?,
            server_ids: None,
            kind: self.kind,
            statuses: self.statuses.clone(),
            from: parse_time("from", self.from.as_deref())?,
            to: parse_time("to", self.to.as_deref())?,
            pinned_only: self.pinned_only,
            search: self
                .search
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned),
        })
    }
}

/// Clamps the page size to `1..=MAX_PAGE_SIZE`.
pub(crate) fn clamp(page: PageRequest) -> PageRequest {
    PageRequest {
        page: page.page,
        page_size: page.page_size.clamp(1, PageRequest::MAX_PAGE_SIZE),
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct ListVersions {
    #[cfg_attr(feature = "ipc", serde(default))]
    pub filter: VersionFilterInput,
    #[cfg_attr(feature = "ipc", serde(default))]
    pub page: PageRequest,
}

impl Query for ListVersions {
    type Output = Page<VersionDto>;
    const NAME: &'static str = "ListVersions";

    fn validate(&self) -> Result<(), AppError> {
        self.filter.parse().map(drop)
    }
}

pub struct ListVersionsHandler {
    catalog: Arc<dyn CatalogReader>,
    reader: Arc<dyn SchematicReader>,
    settings: Arc<dyn SettingsRepository>,
}

impl ListVersionsHandler {
    #[must_use]
    pub fn new(ctx: &AppContext) -> Self {
        Self {
            catalog: ctx.catalog.clone(),
            reader: ctx.schematic.clone(),
            settings: ctx.settings.clone(),
        }
    }
}

#[async_trait]
impl QueryHandler<ListVersions> for ListVersionsHandler {
    async fn handle(&self, query: ListVersions) -> Result<Page<VersionDto>, AppError> {
        let mut filter = query.filter.parse()?;
        if let Some(group) = GroupFilter::parse(query.filter.group_id.as_deref())? {
            filter.server_ids = Some(group.servers(&self.reader.servers().await?));
        }
        let root = self.settings.get().await?.repository_root;
        let mut page = self
            .catalog
            .list_versions(&filter, clamp(query.page))
            .await?;
        page.items = page
            .items
            .into_iter()
            .map(|v| with_absolute_path(v, &root))
            .collect();
        Ok(page)
    }
}

#[cfg(test)]
mod tests {
    use futures::executor::block_on;

    use super::*;
    use crate::testing::{TestEnv, version_dto};

    #[test]
    fn filters_paginates_and_fills_absolute_paths() {
        let env = TestEnv::new();
        let plan = PlanId::new();
        env.catalog.set(
            (0..5)
                .map(|i| version_dto(plan, &format!("web-01/db-shop/{i}.zip")))
                .chain([version_dto(PlanId::new(), "other/x.zip")])
                .collect(),
        );
        let page = block_on(env.queries().ask(ListVersions {
            filter: VersionFilterInput {
                plan_id: Some(plan.to_string()),
                ..Default::default()
            },
            page: PageRequest {
                page: 1,
                page_size: 2,
            },
        }))
        .unwrap();
        assert_eq!(page.total, 5);
        assert_eq!(page.items.len(), 2);
        assert!(
            std::path::Path::new(&page.items[0].absolute_path)
                .starts_with(std::path::Path::new("/Users/test/ArkaBackups").join("web-01"))
        );
        assert!(
            !cfg!(windows) || !page.items[0].absolute_path.contains("web-01/"),
            "native separators only"
        );
    }

    #[test]
    fn invalid_filters_are_rejected() {
        let env = TestEnv::new();
        let err = block_on(env.queries().ask(ListVersions {
            filter: VersionFilterInput {
                from: Some("yesterday".into()),
                ..Default::default()
            },
            page: PageRequest::default(),
        }))
        .unwrap_err();
        assert_eq!(err.code(), "validation");
    }
}
