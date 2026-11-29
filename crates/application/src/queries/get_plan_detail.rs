//! `GetPlanDetail`: side panel of a resource (data, retention and the versions timeline).

use std::sync::Arc;

use arka_domain::shared::PlanId;
use async_trait::async_trait;

use super::nodes::{resource_node, server_node, with_absolute_path};
use crate::bus::{Query, QueryHandler};
use crate::context::{AppContext, FireCalendar};
use crate::dto::PlanDetailDto;
use crate::error::AppError;
use crate::format;
use crate::ports::{
    CatalogReader, Clock, PageRequest, SchematicReader, SettingsRepository, VersionFilter,
};
use crate::support::parse_id;

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct GetPlanDetail {
    pub plan_id: String,
}

impl Query for GetPlanDetail {
    type Output = PlanDetailDto;
    const NAME: &'static str = "GetPlanDetail";

    fn validate(&self) -> Result<(), AppError> {
        parse_id::<PlanId>(&self.plan_id).map(drop)
    }
}

pub struct GetPlanDetailHandler {
    reader: Arc<dyn SchematicReader>,
    catalog: Arc<dyn CatalogReader>,
    settings: Arc<dyn SettingsRepository>,
    clock: Arc<dyn Clock>,
    calendar: Arc<dyn FireCalendar>,
}

impl GetPlanDetailHandler {
    #[must_use]
    pub fn new(ctx: &AppContext) -> Self {
        Self {
            reader: ctx.schematic.clone(),
            catalog: ctx.catalog.clone(),
            settings: ctx.settings.clone(),
            clock: ctx.clock.clone(),
            calendar: ctx.calendar.clone(),
        }
    }
}

#[async_trait]
impl QueryHandler<GetPlanDetail> for GetPlanDetailHandler {
    async fn handle(&self, query: GetPlanDetail) -> Result<PlanDetailDto, AppError> {
        let id: PlanId = parse_id(&query.plan_id)?;
        let row = self
            .reader
            .resource(id)
            .await?
            .ok_or_else(|| AppError::not_found("plan", id))?;
        let server = self
            .reader
            .server(row.server_id)
            .await?
            .ok_or_else(|| AppError::not_found("server", row.server_id))?;
        let root = self.settings.get().await?.repository_root;
        let filter = VersionFilter {
            plan_id: Some(id),
            ..VersionFilter::default()
        };
        let versions = self
            .catalog
            .list_versions(&filter, PageRequest::first(PageRequest::MAX_PAGE_SIZE))
            .await?
            .items
            .into_iter()
            .map(|v| with_absolute_path(v, &root))
            .collect();
        Ok(PlanDetailDto {
            resource: resource_node(&row, Some(&server), &*self.calendar, self.clock.now()),
            server: server_node(&server),
            retention_label: format::retention_label(&row.retention),
            versions,
            breakdown: self.reader.breakdown(id).await?,
        })
    }
}

#[cfg(test)]
mod tests {
    use arka_domain::inventory::ServerHealth;
    use futures::executor::block_on;

    use super::*;
    use crate::dto::BreakdownItemDto;
    use crate::testing::{TestEnv, resource_row, server_row, version_dto};

    #[test]
    fn composes_resource_server_versions_and_breakdown() {
        let env = TestEnv::new();
        let web = server_row("web-01", ServerHealth::Online);
        let shop = resource_row(&web, "shop");
        let id = shop.plan_id;
        env.reader.set(vec![web], vec![shop]);
        env.reader.set_breakdown(vec![BreakdownItemDto {
            label: "orders".into(),
            bytes: 1000,
            items: Some(10),
        }]);
        env.catalog.set(vec![
            version_dto(id, "web-01/db-shop/2026-11-26_031500.zip"),
            version_dto(PlanId::new(), "web-02/db-x/a.zip"),
        ]);
        let dto = block_on(env.queries().ask(GetPlanDetail {
            plan_id: id.to_string(),
        }))
        .unwrap();
        assert_eq!(dto.resource.id, id.to_string());
        assert_eq!(dto.server.name, "web-01");
        assert_eq!(dto.retention_label, "Últimas 7 copias");
        assert_eq!(dto.versions.len(), 1);
        // Joined with the separator of this system (a backslash on Windows).
        let expected = std::path::Path::new("/Users/test/ArkaBackups")
            .join("web-01")
            .join("db-shop")
            .join("2026-11-26_031500.zip");
        assert_eq!(dto.versions[0].absolute_path, expected.to_string_lossy());
        assert_eq!(dto.breakdown.len(), 1);
    }

    #[test]
    fn unknown_plan_is_not_found() {
        let env = TestEnv::new();
        let err = block_on(env.queries().ask(GetPlanDetail {
            plan_id: PlanId::new().to_string(),
        }))
        .unwrap_err();
        assert_eq!(err.code(), "not_found");
    }
}
