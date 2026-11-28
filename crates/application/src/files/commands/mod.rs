//! Commands of the file explorer (SDD §14.12). They act on the servers, never on the
//! aggregates of Arka: none is transactional (no SQLite transaction is held while a server
//! answers) and each one leaves its trace in the activity log (category `files`).

mod cancel_transfer;
mod clear_transfers;
mod create_folder;
mod delete_paths;
mod enqueue_download;
mod enqueue_upload;
mod rename_path;
mod retry_transfer;
mod save_text_file;
mod write_ignore_file;

pub use cancel_transfer::{CancelTransfer, CancelTransferHandler};
pub use clear_transfers::{ClearTransfers, ClearTransfersHandler};
pub use create_folder::{CreateRemoteFolder, CreateRemoteFolderHandler};
pub use delete_paths::{DeleteRemotePaths, DeleteRemotePathsHandler};
pub use enqueue_download::{EnqueueDownload, EnqueueDownloadHandler};
pub use enqueue_upload::{EnqueueUpload, EnqueueUploadHandler};
pub use rename_path::{RenameRemotePath, RenameRemotePathHandler};
pub use retry_transfer::{RetryTransfer, RetryTransferHandler};
pub use save_text_file::{SaveTextFile, SaveTextFileHandler};
pub use write_ignore_file::{WriteIgnoreFile, WriteIgnoreFileHandler};
