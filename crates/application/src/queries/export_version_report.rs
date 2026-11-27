//! `ExportVersionReport`: the report of a version as a self-contained HTML page (inline
//! styles with the palette of the app, light and dark), ready to save or print.

use std::sync::Arc;

use arka_domain::shared::VersionId;
use async_trait::async_trait;

use super::index_support::build_report;
use super::report_html::render_report;
use crate::bus::{Query, QueryHandler};
use crate::context::AppContext;
use crate::dto::ExportedReportDto;
use crate::error::AppError;
use crate::execution::RestoreContext;
use crate::ports::{Clock, DirScope, RunRepository, VersionIndexReader, VersionRepository};
use crate::support::{load_version, parse_id};

/// Files listed in the exported tree at most (the HTML stays small).
const EXPORTED_FILES: usize = 2000;

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct ExportVersionReport {
    pub version_id: String,
}

impl Query for ExportVersionReport {
    type Output = ExportedReportDto;
    const NAME: &'static str = "ExportVersionReport";

    fn validate(&self) -> Result<(), AppError> {
        parse_id::<VersionId>(&self.version_id).map(drop)
    }
}

pub struct ExportVersionReportHandler {
    versions: Arc<dyn VersionRepository>,
    runs: Arc<dyn RunRepository>,
    index: Arc<dyn VersionIndexReader>,
    clock: Arc<dyn Clock>,
}

impl ExportVersionReportHandler {
    #[must_use]
    pub fn new(ctx: &AppContext, restore: &RestoreContext) -> Self {
        Self {
            versions: ctx.versions.clone(),
            runs: ctx.runs.clone(),
            index: restore.index.clone(),
            clock: ctx.clock.clone(),
        }
    }

    /// Every entry of the tree, breadth first, at most [`EXPORTED_FILES`].
    async fn files(
        &self,
        version: &arka_domain::catalog::BackupVersion,
    ) -> Vec<crate::ports::IndexFile> {
        let mut out = Vec::new();
        let mut pending = vec![String::new()];
        while let Some(dir) = pending.pop() {
            let Ok(Some(entries)) = self
                .index
                .list_dir(version.file(), &dir, DirScope::All)
                .await
            else {
                break;
            };
            for e in entries {
                if e.is_dir {
                    pending.insert(0, e.path.clone());
                }
                if let Some(f) = e.file {
                    out.push(f);
                }
                if out.len() >= EXPORTED_FILES {
                    return out;
                }
            }
        }
        out.sort_by(|a, b| a.path.cmp(&b.path));
        out
    }
}

/// `informe-<plan>-<version>.html` with a safe plan name.
fn file_name(plan: &str, version_file: &str) -> String {
    let plan: String = plan
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || c == '-' {
                c
            } else {
                '-'
            }
        })
        .collect::<String>()
        .trim_matches('-')
        .to_lowercase();
    let stem = version_file
        .strip_suffix(".zip")
        .unwrap_or(version_file)
        .to_owned();
    if plan.is_empty() {
        format!("informe-{stem}.html")
    } else {
        format!("informe-{plan}-{stem}.html")
    }
}

#[async_trait]
impl QueryHandler<ExportVersionReport> for ExportVersionReportHandler {
    async fn handle(&self, q: ExportVersionReport) -> Result<ExportedReportDto, AppError> {
        let id: VersionId = parse_id(&q.version_id)?;
        let version = load_version(&*self.versions, id).await?;
        let report = build_report(&version, &*self.runs, &*self.index).await?;
        let files = if report.has_index && report.tree.is_some() {
            self.files(&version).await
        } else {
            Vec::new()
        };
        let html = render_report(&report, &files, self.clock.now());
        Ok(ExportedReportDto {
            file_name: file_name(&report.summary.plan_name, version.file().file_name()),
            html,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exported_file_names_are_safe() {
        assert_eq!(
            file_name("shop (MySQL)", "2026-11-26_031500.zip"),
            "informe-shop--mysql-2026-11-26_031500.html"
        );
        assert_eq!(file_name("", "a.zip"), "informe-a.html");
    }
}
