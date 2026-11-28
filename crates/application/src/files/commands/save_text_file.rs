//! `SaveTextFile`: writes the editor's text back atomically (SDD §14.12), with the file's
//! encoding, line endings and BOM. Unless `force`, the file must still be the one that was
//! opened (`Precondition::Unchanged`: size, date and SHA-256); otherwise nothing is written and
//! the answer is `Conflict` with what is there now (the UI offers the diff, overwrite or
//! reload). The content never reaches a log: only the path and the size.

use async_trait::async_trait;
use futures::io::{AsyncReadExt, Cursor};

use crate::bus::{Command, CommandHandler};
use crate::dto::ActivityLevel;
use crate::error::AppError;
use crate::files::FilesContext;
use crate::files::dto::{
    FsAccessDto, FsEncodingDto, FsLineEndingDto, FsSaveOutcomeDto, FsStampDto,
};
use crate::files::ports::Precondition;
use crate::files::support::{MAX_TEXT_BYTES, connect, encode_text, parse_path, stamp_of};
use crate::ports::{ConnectorErrorKind, EntryMeta, TransferContext};
use crate::support::parse_time;

#[derive(Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct SaveTextFile {
    pub server_id: String,
    pub access: Option<FsAccessDto>,
    pub path: String,
    pub content: String,
    pub encoding: FsEncodingDto,
    pub line_ending: FsLineEndingDto,
    pub bom: bool,
    /// The stamp read when it was opened (absent: a new file, or with `force`).
    pub expected: Option<FsStampDto>,
    /// Overwrite whatever is there now.
    pub force: bool,
}

/// Never prints the content.
impl std::fmt::Debug for SaveTextFile {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SaveTextFile")
            .field("server_id", &self.server_id)
            .field("path", &self.path)
            .field("bytes", &self.content.len())
            .field("force", &self.force)
            .finish_non_exhaustive()
    }
}

impl Command for SaveTextFile {
    type Output = FsSaveOutcomeDto;
    const NAME: &'static str = "SaveTextFile";
    const TRANSACTIONAL: bool = false;

    fn validate(&self) -> Result<(), AppError> {
        parse_path(&self.path)?;
        if self.content.len() as u64 > MAX_TEXT_BYTES {
            return Err(arka_domain::DomainError::InvalidValue {
                field: "content",
                reason: "larger than 5 MB".into(),
            }
            .into());
        }
        Ok(())
    }
}

pub struct SaveTextFileHandler {
    ctx: FilesContext,
}

impl SaveTextFileHandler {
    #[must_use]
    pub fn new(ctx: &FilesContext) -> Self {
        Self { ctx: ctx.clone() }
    }
}

#[async_trait]
impl CommandHandler<SaveTextFile> for SaveTextFileHandler {
    async fn handle(&self, cmd: SaveTextFile) -> Result<FsSaveOutcomeDto, AppError> {
        let path = parse_path(&cmd.path)?;
        let bytes = encode_text(&cmd.content, cmd.encoding, cmd.line_ending, cmd.bom)?;
        let expect = precondition(cmd.expected.as_ref(), cmd.force)?;
        let (server, access, conn) = connect(
            &*self.ctx.servers,
            &*self.ctx.secrets,
            &cmd.server_id,
            cmd.access,
        )
        .await?;
        let fs = self.ctx.fs.get(access.kind())?;
        let sha256 = self.ctx.hasher.sha256(&bytes);
        let size = bytes.len() as u64;
        let written = fs
            .write_atomic(
                &conn,
                &path,
                &EntryMeta {
                    size: Some(size),
                    modified: None,
                    // The adapter keeps the permissions of the file it replaces.
                    unix_mode: None,
                },
                Box::new(Cursor::new(bytes)),
                expect,
                &TransferContext::detached(tokio_util::sync::CancellationToken::new()),
            )
            .await;
        match written {
            Ok(stat) => {
                crate::files::audit(
                    &*self.ctx.activity,
                    self.ctx.clock.now(),
                    ActivityLevel::Info,
                    "files.edited",
                    format!(
                        "Editado en {}: {path} ({})",
                        server.name(),
                        crate::format::bytes(arka_domain::shared::ByteSize::new(size))
                    ),
                )
                .await;
                Ok(FsSaveOutcomeDto::Saved {
                    stamp: stamp_of(&stat, sha256),
                })
            }
            Err(e) if e.kind == ConnectorErrorKind::Conflict => Ok(FsSaveOutcomeDto::Conflict {
                current: current_stamp(&self.ctx, &*fs, &conn, &path).await?,
            }),
            Err(e) => Err(e.into()),
        }
    }
}

/// The stamp of what is at `path` now (after a conflict), if it is a text file.
pub(crate) async fn current_stamp(
    ctx: &FilesContext,
    fs: &dyn crate::files::ports::RemoteFs,
    conn: &crate::ports::ResolvedAccess,
    path: &arka_domain::tasks::RemotePath,
) -> Result<Option<FsStampDto>, AppError> {
    Ok(match fs.stat(conn, path).await? {
        Some(stat) if !stat.is_dir && stat.size <= MAX_TEXT_BYTES => {
            let mut reader = fs.read(conn, path, None).await?;
            let mut now = Vec::new();
            reader
                .read_to_end(&mut now)
                .await
                .map_err(|e| AppError::Internal(e.to_string()))?;
            Some(stamp_of(&stat, ctx.hasher.sha256(&now)))
        }
        _ => None,
    })
}

/// The precondition of a save: overwrite (`force`), a new file, or the one that was read.
pub(crate) fn precondition(
    expected: Option<&FsStampDto>,
    force: bool,
) -> Result<Precondition, AppError> {
    Ok(match (expected, force) {
        (_, true) => Precondition::Any,
        (None, false) => Precondition::NotExists,
        (Some(stamp), false) => Precondition::Unchanged {
            size: stamp.size,
            modified: parse_time("modifiedAt", stamp.modified_at.as_deref())?,
            sha256: Some(stamp.sha256.clone()),
        },
    })
}
