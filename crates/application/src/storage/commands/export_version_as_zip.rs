//! `ExportVersionAsZip` ("Exportar como zip", SDD §16.4): writes a deduplicated version as
//! a plain zip (the layout of a zip version, with `manifest.json` and its index) in a folder
//! of this computer, so it can be taken elsewhere or opened without Arka. It is read from
//! the first connected destination that holds it (the primary first); every file is
//! checked against its SHA-256 while it is read.

use std::path::PathBuf;

use arka_domain::DomainError;
use arka_domain::catalog::BackupVersion;
use arka_domain::shared::VersionId;
use async_trait::async_trait;
use tokio_util::sync::CancellationToken;

use crate::bus::{Command, CommandHandler};
use crate::error::AppError;
use crate::ports::{ArchiveError, TransferContext};
use crate::storage::StorageContext;
use crate::support::{load_version, parse_id};

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct ExportVersionAsZip {
    pub version_id: String,
    /// An absolute folder of this computer (chosen with the system dialog).
    pub folder: String,
}

/// The zip written.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct ExportedZipDto {
    pub path: String,
    pub size_bytes: u64,
    pub sha256: String,
    pub files: u64,
}

impl Command for ExportVersionAsZip {
    type Output = ExportedZipDto;
    const NAME: &'static str = "ExportVersionAsZip";
    const TRANSACTIONAL: bool = false;

    fn validate(&self) -> Result<(), AppError> {
        parse_id::<VersionId>(&self.version_id)?;
        if !std::path::Path::new(&self.folder).is_absolute() {
            return Err(AppError::Validation(DomainError::InvalidValue {
                field: "folder",
                reason: "must be an absolute path".into(),
            }));
        }
        Ok(())
    }
}

/// The name of the zip: the path of the version in its destination, flattened
/// (`web-01_files-www_2026-11-26_031500.zip`).
#[must_use]
pub fn export_file_name(version: &BackupVersion) -> String {
    let path = version.file().unsealed();
    let flat = path.as_str().replace('/', "_");
    let stem = flat.strip_suffix(".tree.zst").unwrap_or(&flat);
    format!("{stem}.zip")
}

pub struct ExportVersionAsZipHandler {
    ctx: StorageContext,
}

impl ExportVersionAsZipHandler {
    #[must_use]
    pub fn new(ctx: &StorageContext) -> Self {
        Self { ctx: ctx.clone() }
    }
}

#[async_trait]
impl CommandHandler<ExportVersionAsZip> for ExportVersionAsZipHandler {
    async fn handle(&self, cmd: ExportVersionAsZip) -> Result<ExportedZipDto, AppError> {
        let version = load_version(&*self.ctx.versions, parse_id(&cmd.version_id)?).await?;
        if !version.format().is_dedup() {
            return Err(AppError::Validation(DomainError::InvalidValue {
                field: "version",
                reason: "only incremental versions are exported as zip".into(),
            }));
        }
        let folder = PathBuf::from(&cmd.folder);
        let name = export_file_name(&version);
        let mut copies: Vec<_> = version
            .copies()
            .iter()
            .filter(|c| c.state().is_available())
            .collect();
        copies.sort_by_key(|c| !c.is_primary());
        let ctx = TransferContext::detached(CancellationToken::new());
        let mut last: Option<ArchiveError> = None;
        for copy in copies {
            let Some(destination) = self.ctx.destinations.get(copy.destination()).await? else {
                continue;
            };
            if destination.is_removed() {
                continue;
            }
            let Ok(store) = self.ctx.stores.store(&destination).await else {
                continue;
            };
            if !store.status().await.is_ok_and(|s| s.mounted) {
                continue;
            }
            match self
                .ctx
                .repositories
                .export_zip(
                    &destination,
                    &version.copy_file(destination.id()),
                    version.sha256(),
                    &folder,
                    &name,
                    &ctx,
                )
                .await
            {
                Ok(zip) => {
                    return Ok(ExportedZipDto {
                        path: zip.path.to_string_lossy().into_owned(),
                        size_bytes: zip.size.bytes(),
                        sha256: zip.sha256.as_str().to_owned(),
                        files: zip.files,
                    });
                }
                // Locked here: another destination may be readable.
                Err(e) => {
                    tracing::warn!(destination = %destination.id(), error = %e, "version not exported from here");
                    last = Some(e);
                }
            }
        }
        Err(match last {
            Some(e) => e.into(),
            None => AppError::Unavailable(format!(
                "ningún destino con la versión `{}` está conectado",
                version.file().file_name()
            )),
        })
    }
}
