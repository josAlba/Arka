//! Queries of the file explorer (SDD §14.12): they read the servers live (through
//! `RemoteFs`), the queue and the indexes of the versions; they never write.

mod get_file_explorer;
mod get_file_versions;
mod list_remote_dir;
mod list_transfers;
mod open_text_file;
mod preview_delete;
mod preview_upload;
mod read_version_file;

pub use get_file_explorer::{GetFileExplorer, GetFileExplorerHandler};
pub use get_file_versions::{GetFileVersions, GetFileVersionsHandler};
pub use list_remote_dir::{ListRemoteDir, ListRemoteDirHandler, entry_dto};
pub use list_transfers::{ListTransfers, ListTransfersHandler};
pub use open_text_file::{OpenTextFile, OpenTextFileHandler, text_file_dto};
pub use preview_delete::{PreviewDelete, PreviewDeleteHandler};
pub use preview_upload::{PreviewUpload, PreviewUploadHandler};
pub use read_version_file::{ReadVersionFile, ReadVersionFileHandler};
