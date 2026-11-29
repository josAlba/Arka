//! `GetFileExplorer`: what the explorer can do on a server (SDD §14.12): its accesses with
//! their locks, where it opens and the quick places (the roots of its files tasks, the home
//! folder, `/var/www` and `/`). With the `Local` access, it opens at its folder if it has one. Git repositories are added by the Git view (SDD §6.14).

use async_trait::async_trait;

use crate::bus::{Query, QueryHandler};
use crate::dto::TransitDto;
use crate::error::AppError;
use crate::files::FilesContext;
use crate::files::dto::{FsAccessDto, FsAccessInfoDto, FsExplorerDto, FsPlaceDto, FsPlaceKindDto};
use crate::files::support::{connect, parse_path};
use arka_domain::inventory::Access;
use arka_domain::tasks::Source;

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct GetFileExplorer {
    pub server_id: String,
    pub access: Option<FsAccessDto>,
}

impl Query for GetFileExplorer {
    type Output = FsExplorerDto;
    const NAME: &'static str = "GetFileExplorer";
}

pub struct GetFileExplorerHandler {
    ctx: FilesContext,
}

impl GetFileExplorerHandler {
    #[must_use]
    pub fn new(ctx: &FilesContext) -> Self {
        Self { ctx: ctx.clone() }
    }
}

/// The web root most servers have.
const WEB_ROOT: &str = "/var/www";

#[async_trait]
impl QueryHandler<GetFileExplorer> for GetFileExplorerHandler {
    async fn handle(&self, q: GetFileExplorer) -> Result<FsExplorerDto, AppError> {
        let (server, access, conn) = connect(
            &*self.ctx.servers,
            &*self.ctx.secrets,
            &q.server_id,
            q.access,
        )
        .await?;
        let fs = self.ctx.fs.get(access.kind())?;
        let accesses = FsAccessDto::PREFERENCE
            .into_iter()
            .filter_map(|kind| {
                server.access(kind.kind()).map(|a| FsAccessInfoDto {
                    kind,
                    transit: a.transit().map(TransitDto::from),
                })
            })
            .collect();
        let mut places = Vec::new();
        // The folder of the `Local` access, when it is there (an unplugged volume is not).
        if access == FsAccessDto::Local
            && let Some(folder) = server.access(access.kind()).and_then(Access::local_folder)
            && matches!(fs.stat(&conn, folder.path()).await, Ok(Some(s)) if s.is_dir)
        {
            places.push(FsPlaceDto {
                kind: FsPlaceKindDto::Folder,
                label: folder.path().to_string(),
                path: folder.path().to_string(),
                plan_id: None,
            });
        }
        for plan in self.ctx.plans.list_by_server(server.id()).await? {
            if let Source::Files {
                access: a, root, ..
            } = plan.source()
                && *a == access.kind()
            {
                places.push(FsPlaceDto {
                    kind: FsPlaceKindDto::Plan,
                    label: plan.name().as_str().to_owned(),
                    path: root.to_string(),
                    plan_id: Some(plan.id().to_string()),
                });
            }
        }
        let home = match fs.home(&conn).await {
            Ok(home) => Some(home),
            Err(e) => {
                tracing::debug!(server_id = %server.id(), error = %e, "no home folder");
                None
            }
        };
        if let Some(home) = &home
            && !home.is_root()
        {
            places.push(FsPlaceDto {
                kind: FsPlaceKindDto::Home,
                label: home.to_string(),
                path: home.to_string(),
                plan_id: None,
            });
        }
        if access != FsAccessDto::Local {
            let web = parse_path(WEB_ROOT)?;
            if matches!(fs.stat(&conn, &web).await, Ok(Some(s)) if s.is_dir) {
                places.push(FsPlaceDto {
                    kind: FsPlaceKindDto::Web,
                    label: WEB_ROOT.to_owned(),
                    path: WEB_ROOT.to_owned(),
                    plan_id: None,
                });
            }
        }
        places.push(FsPlaceDto {
            kind: FsPlaceKindDto::Root,
            label: "/".to_owned(),
            path: "/".to_owned(),
            plan_id: None,
        });
        let start_path = places
            .iter()
            .find(|p| p.kind == FsPlaceKindDto::Folder)
            .or_else(|| places.iter().find(|p| p.kind == FsPlaceKindDto::Plan))
            .map(|p| p.path.clone())
            .or_else(|| home.map(|h| h.to_string()))
            .unwrap_or_else(|| "/".to_owned());
        Ok(FsExplorerDto {
            server_id: server.id().to_string(),
            server_name: server.name().as_str().to_owned(),
            accesses,
            default_access: access,
            start_path,
            places,
        })
    }
}
