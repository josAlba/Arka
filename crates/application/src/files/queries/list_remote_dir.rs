//! `ListRemoteDir`: one level of a folder of the server, folders first, then by name.

use async_trait::async_trait;

use crate::bus::{Query, QueryHandler};
use crate::dto::{EntryKind, timestamp};
use crate::error::AppError;
use crate::files::FilesContext;
use crate::files::dto::{FsAccessDto, FsEntryDto, FsEntryKindDto, FsListingDto};
use crate::files::support::{connect, file_name, parent, parse_path};
use crate::ports::RemoteEntry;

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct ListRemoteDir {
    pub server_id: String,
    pub access: Option<FsAccessDto>,
    pub path: String,
}

impl Query for ListRemoteDir {
    type Output = FsListingDto;
    const NAME: &'static str = "ListRemoteDir";

    fn validate(&self) -> Result<(), AppError> {
        parse_path(&self.path).map(drop)
    }
}

/// An entry as the explorer shows it.
#[must_use]
pub fn entry_dto(e: &RemoteEntry) -> FsEntryDto {
    let name = arka_domain::tasks::RemotePath::new(&e.path)
        .map(|p| file_name(&p).to_owned())
        .unwrap_or_else(|_| e.relative.clone());
    FsEntryDto {
        name,
        path: e.path.clone(),
        kind: match e.kind {
            EntryKind::Directory => FsEntryKindDto::Directory,
            EntryKind::Symlink => FsEntryKindDto::Symlink,
            EntryKind::File => FsEntryKindDto::File,
        },
        size: e.size,
        modified_at: e.modified.map(timestamp),
        mode: e.stat.mode.or(e.mode),
        owner: e.stat.owner.clone(),
        group: e.stat.group.clone(),
        symlink_target: e.stat.symlink_target.clone(),
    }
}

pub struct ListRemoteDirHandler {
    ctx: FilesContext,
}

impl ListRemoteDirHandler {
    #[must_use]
    pub fn new(ctx: &FilesContext) -> Self {
        Self { ctx: ctx.clone() }
    }
}

#[async_trait]
impl QueryHandler<ListRemoteDir> for ListRemoteDirHandler {
    async fn handle(&self, q: ListRemoteDir) -> Result<FsListingDto, AppError> {
        let path = parse_path(&q.path)?;
        let (server, access, conn) = connect(
            &*self.ctx.servers,
            &*self.ctx.secrets,
            &q.server_id,
            q.access,
        )
        .await?;
        let fs = self.ctx.fs.get(access.kind())?;
        let mut entries: Vec<FsEntryDto> =
            fs.list(&conn, &path).await?.iter().map(entry_dto).collect();
        entries.sort_by(|a, b| {
            (a.kind != FsEntryKindDto::Directory)
                .cmp(&(b.kind != FsEntryKindDto::Directory))
                .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
                .then_with(|| a.name.cmp(&b.name))
        });
        Ok(FsListingDto {
            server_id: server.id().to_string(),
            access,
            path: path.to_string(),
            parent: parent(&path).map(|p| p.to_string()),
            entries,
        })
    }
}
