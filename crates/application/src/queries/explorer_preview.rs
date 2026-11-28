//! `PreviewDataExplorer`: the dialog before opening the data explorer of a version (SDD
//! §14.13): its header, the tables with their rows and sizes (from the index of the version,
//! §12.3), the estimated size in SQLite, the free space and an explorer already open.

use std::sync::Arc;

use arka_domain::catalog::VersionStatus;
use arka_domain::shared::VersionId;
use arka_domain::tasks::SourceKind;
use async_trait::async_trait;

use crate::bus::{Query, QueryHandler};
use crate::context::AppContext;
use crate::dto::{DbEngine, ExplorerPreviewDto, ExplorerPreviewTableDto};
use crate::error::AppError;
use crate::execution::RestoreContext;
use crate::explorer::{ExplorerContext, estimate_table, version_engine, version_header};
use crate::ports::{PlanRepository, ServerRepository, VersionIndexReader, VersionRepository};
use crate::support::{load_version, parse_id};

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct PreviewDataExplorer {
    pub version_id: String,
}

impl Query for PreviewDataExplorer {
    type Output = ExplorerPreviewDto;
    const NAME: &'static str = "PreviewDataExplorer";

    fn validate(&self) -> Result<(), AppError> {
        parse_id::<VersionId>(&self.version_id).map(drop)
    }
}

pub struct PreviewDataExplorerHandler {
    versions: Arc<dyn VersionRepository>,
    plans: Arc<dyn PlanRepository>,
    servers: Arc<dyn ServerRepository>,
    index: Arc<dyn VersionIndexReader>,
    explorer: ExplorerContext,
}

impl PreviewDataExplorerHandler {
    #[must_use]
    pub fn new(ctx: &AppContext, restore: &RestoreContext, explorer: &ExplorerContext) -> Self {
        Self {
            versions: ctx.versions.clone(),
            plans: ctx.plans.clone(),
            servers: ctx.servers.clone(),
            index: restore.index.clone(),
            explorer: explorer.clone(),
        }
    }
}

#[async_trait]
impl QueryHandler<PreviewDataExplorer> for PreviewDataExplorerHandler {
    async fn handle(&self, query: PreviewDataExplorer) -> Result<ExplorerPreviewDto, AppError> {
        let version = load_version(&*self.versions, parse_id(&query.version_id)?).await?;
        let report = self.index.report(version.file()).await.ok().flatten();
        let engine = version_engine(&*self.plans, &version, report.as_ref()).await;
        let header = version_header(
            &*self.plans,
            &*self.servers,
            &version,
            report.as_ref(),
            engine.unwrap_or(DbEngine::Mysql),
        )
        .await;
        let unsupported_reason = if version.kind() != SourceKind::Database {
            Some("notDatabase")
        } else if !matches!(version.status(), VersionStatus::Available) {
            Some("unavailable")
        } else if engine.is_none_or(|e| self.explorer.converters.get(e).is_none()) {
            Some("engine")
        } else {
            None
        };
        let meta = report.as_ref().map(|r| &r.meta);
        let tables: Vec<ExplorerPreviewTableDto> = meta
            .map(|m| {
                m.tables
                    .iter()
                    .filter(|t| t.kind != "view")
                    .map(|t| ExplorerPreviewTableDto {
                        name: t.name.clone(),
                        rows: t.rows,
                        dump_bytes: t.dump_bytes,
                        estimated_bytes: estimate_table(t.dump_bytes.unwrap_or(0), t.rows, None),
                    })
                    .collect()
            })
            .unwrap_or_default();
        let count = |kinds: &[&str]| {
            meta.map_or(0, |m| {
                let objects = m
                    .objects
                    .iter()
                    .filter(|o| kinds.contains(&o.kind.as_str()))
                    .count();
                let views =
                    if kinds.contains(&"view") && !m.objects.iter().any(|o| o.kind == "view") {
                        m.tables.iter().filter(|t| t.kind == "view").count()
                    } else {
                        0
                    };
                u32::try_from(objects + views).unwrap_or(u32::MAX)
            })
        };
        let estimated_bytes = if tables.iter().any(|t| t.dump_bytes.is_some()) {
            tables.iter().map(|t| t.estimated_bytes).sum()
        } else {
            estimate_table(version.original_size().bytes(), None, None)
        };
        Ok(ExplorerPreviewDto {
            version: header,
            supported: unsupported_reason.is_none(),
            unsupported_reason: unsupported_reason.map(str::to_owned),
            has_index: report.is_some(),
            views: count(&["view"]),
            routines: count(&["procedure", "function"]),
            triggers: count(&["trigger"]),
            tables,
            estimated_bytes,
            free_bytes: self
                .explorer
                .workspace
                .free_space()
                .await
                .ok()
                .map(|b| b.bytes()),
            open_explorer_id: self.explorer.sessions.of_version(&query.version_id),
        })
    }
}
