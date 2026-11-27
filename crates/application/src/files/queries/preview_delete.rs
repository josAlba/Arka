//! `PreviewDelete`: what a deletion would remove (files, folders and bytes, walking the tree
//! up to a limit) and which backup tasks cover it, with their latest version ("Hay una copia
//! de hace 2 h que lo incluye").

use async_trait::async_trait;

use crate::bus::{Query, QueryHandler};
use crate::dto::{EntryKind, VersionStatusDto};
use crate::error::AppError;
use crate::files::FilesContext;
use crate::files::dto::{FsAccessDto, FsCoverDto, FsDeletePreviewDto};
use crate::files::support::{connect, covering_plans, parse_path};
use crate::ports::{PageRequest, VersionFilter};
use arka_domain::tasks::{BackupPlan, RemotePath};

/// Entries counted before giving up (`truncated`).
const COUNT_LIMIT: u64 = 20_000;

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct PreviewDelete {
    pub server_id: String,
    pub access: Option<FsAccessDto>,
    pub paths: Vec<String>,
}

impl Query for PreviewDelete {
    type Output = FsDeletePreviewDto;
    const NAME: &'static str = "PreviewDelete";

    fn validate(&self) -> Result<(), AppError> {
        for p in &self.paths {
            parse_path(p)?;
        }
        Ok(())
    }
}

pub struct PreviewDeleteHandler {
    ctx: FilesContext,
}

impl PreviewDeleteHandler {
    #[must_use]
    pub fn new(ctx: &FilesContext) -> Self {
        Self { ctx: ctx.clone() }
    }
}

/// The tasks covering any of `paths`, each with its latest available version.
pub(crate) async fn covers(
    ctx: &FilesContext,
    plans: &[BackupPlan],
    paths: &[RemotePath],
) -> Result<Vec<FsCoverDto>, AppError> {
    let mut out: Vec<FsCoverDto> = Vec::new();
    for path in paths {
        for (plan, root) in covering_plans(plans, path) {
            let id = plan.id().to_string();
            if out.iter().any(|c| c.plan_id == id) {
                continue;
            }
            let latest = ctx
                .catalog
                .list_versions(
                    &VersionFilter {
                        plan_id: Some(plan.id()),
                        statuses: vec![VersionStatusDto::Available],
                        ..VersionFilter::default()
                    },
                    PageRequest::first(1),
                )
                .await?
                .items
                .into_iter()
                .next();
            out.push(FsCoverDto {
                plan_id: id,
                plan_name: plan.name().as_str().to_owned(),
                root: root.to_string(),
                version_id: latest.as_ref().map(|v| v.id.clone()),
                version_at: latest.map(|v| v.created_at),
            });
        }
    }
    Ok(out)
}

#[async_trait]
impl QueryHandler<PreviewDelete> for PreviewDeleteHandler {
    async fn handle(&self, q: PreviewDelete) -> Result<FsDeletePreviewDto, AppError> {
        let paths = q
            .paths
            .iter()
            .map(|p| parse_path(p))
            .collect::<Result<Vec<_>, _>>()?;
        let (server, access, conn) = connect(
            &*self.ctx.servers,
            &*self.ctx.secrets,
            &q.server_id,
            q.access,
        )
        .await?;
        let fs = self.ctx.fs.get(access.kind())?;
        let mut out = FsDeletePreviewDto {
            files: 0,
            dirs: 0,
            bytes: 0,
            truncated: false,
            covered: Vec::new(),
        };
        let mut pending: Vec<RemotePath> = Vec::new();
        for path in &paths {
            match fs.stat(&conn, path).await? {
                Some(s) if s.is_dir => {
                    out.dirs += 1;
                    pending.push(path.clone());
                }
                Some(s) => {
                    out.files += 1;
                    out.bytes += s.size;
                }
                None => {}
            }
        }
        'walk: while let Some(dir) = pending.pop() {
            for entry in fs.list(&conn, &dir).await? {
                if out.files + out.dirs >= COUNT_LIMIT {
                    out.truncated = true;
                    break 'walk;
                }
                match entry.kind {
                    EntryKind::Directory => {
                        out.dirs += 1;
                        if let Ok(p) = RemotePath::new(&entry.path) {
                            pending.push(p);
                        }
                    }
                    _ => {
                        out.files += 1;
                        out.bytes += entry.size;
                    }
                }
            }
        }
        let plans = self.ctx.plans.list_by_server(server.id()).await?;
        out.covered = covers(&self.ctx, &plans, &paths).await?;
        Ok(out)
    }
}
