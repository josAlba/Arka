//! Server file explorer (SDD §11.6 `RemoteFs`, §14.12, §16, RF-44): browse a server over
//! SFTP, FTP/FTPS or local folders; create folders, rename and delete (always confirmed, with
//! what it removes and the backups that include it); upload and download through a queue of
//! its own (2 jobs at a time per server, never the backups' semaphores); edit text files with
//! atomic saves and conflict detection; and "Versiones en las copias" of a file, from the
//! indexes of the versions (SDD §12.3).
//!
//! Nothing here is an aggregate of Arka: the commands act on the servers and leave a trace in
//! the activity log (category `files`: path and size, never the content).

pub mod commands;
mod context;
pub mod dto;
pub mod ports;
pub mod queries;
pub mod support;

#[cfg(any(test, feature = "testing"))]
pub mod testing;

#[cfg(test)]
mod tests;

use std::sync::Arc;

use chrono::{DateTime, Utc};

pub use context::FilesContext;

use self::commands::{
    CancelTransfer, CancelTransferHandler, ClearTransfers, ClearTransfersHandler,
    CreateRemoteFolder, CreateRemoteFolderHandler, DeleteRemotePaths, DeleteRemotePathsHandler,
    EnqueueDownload, EnqueueDownloadHandler, EnqueueUpload, EnqueueUploadHandler, RenameRemotePath,
    RenameRemotePathHandler, RetryTransfer, RetryTransferHandler, SaveTextFile,
    SaveTextFileHandler, WriteIgnoreFile, WriteIgnoreFileHandler,
};
use self::queries::{
    GetFileExplorer, GetFileExplorerHandler, GetFileVersions, GetFileVersionsHandler,
    ListRemoteDir, ListRemoteDirHandler, ListTransfers, ListTransfersHandler, OpenTextFile,
    OpenTextFileHandler, PreviewDelete, PreviewDeleteHandler, PreviewUpload, PreviewUploadHandler,
    ReadVersionFile, ReadVersionFileHandler,
};
use crate::bus::{CommandBusBuilder, QueryBusBuilder};
use crate::dto::{ActivityCategory, ActivityLevel};
use crate::ops::ports::ActivityRecorder;

/// Registers the commands of the file explorer.
#[must_use]
pub fn register_commands(builder: CommandBusBuilder, ctx: &FilesContext) -> CommandBusBuilder {
    builder
        .handler::<CreateRemoteFolder>(Arc::new(CreateRemoteFolderHandler::new(ctx)))
        .handler::<RenameRemotePath>(Arc::new(RenameRemotePathHandler::new(ctx)))
        .handler::<DeleteRemotePaths>(Arc::new(DeleteRemotePathsHandler::new(ctx)))
        .handler::<SaveTextFile>(Arc::new(SaveTextFileHandler::new(ctx)))
        .handler::<WriteIgnoreFile>(Arc::new(WriteIgnoreFileHandler::new(ctx)))
        .handler::<EnqueueUpload>(Arc::new(EnqueueUploadHandler::new(ctx)))
        .handler::<EnqueueDownload>(Arc::new(EnqueueDownloadHandler::new(ctx)))
        .handler::<CancelTransfer>(Arc::new(CancelTransferHandler::new(ctx)))
        .handler::<RetryTransfer>(Arc::new(RetryTransferHandler::new(ctx)))
        .handler::<ClearTransfers>(Arc::new(ClearTransfersHandler::new(ctx)))
}

/// Registers the queries of the file explorer.
#[must_use]
pub fn register_queries(builder: QueryBusBuilder, ctx: &FilesContext) -> QueryBusBuilder {
    builder
        .handler::<GetFileExplorer>(Arc::new(GetFileExplorerHandler::new(ctx)))
        .handler::<ListRemoteDir>(Arc::new(ListRemoteDirHandler::new(ctx)))
        .handler::<OpenTextFile>(Arc::new(OpenTextFileHandler::new(ctx)))
        .handler::<PreviewDelete>(Arc::new(PreviewDeleteHandler::new(ctx)))
        .handler::<PreviewUpload>(Arc::new(PreviewUploadHandler::new(ctx)))
        .handler::<ListTransfers>(Arc::new(ListTransfersHandler::new(ctx)))
        .handler::<GetFileVersions>(Arc::new(GetFileVersionsHandler::new(ctx)))
        .handler::<ReadVersionFile>(Arc::new(ReadVersionFileHandler::new(ctx)))
}

/// An entry of the activity log (category `files`). A failure to record is only logged: the
/// change on the server already happened.
pub async fn audit(
    activity: &dyn ActivityRecorder,
    at: DateTime<Utc>,
    level: ActivityLevel,
    key: &'static str,
    message: String,
) {
    if let Err(e) = activity
        .record(at, ActivityCategory::Files, level, key, message)
        .await
    {
        tracing::warn!(key, error = %e, "file explorer activity not recorded");
    }
}
