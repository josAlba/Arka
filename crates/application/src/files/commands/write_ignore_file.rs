//! `WriteIgnoreFile`: creates or replaces the `.arkaignore` of a folder (SDD §6.3.2), from the
//! task wizard or the file explorer. Atomic like `SaveTextFile` (UTF-8, `\n`, no BOM) and with
//! the same conflict check: a new file must not exist yet; an edited one must still be the one
//! that was read (`expected`), unless `force`. It is an explicit action of the user, so it is
//! the one write Arka does on a removable source volume (§6.3.1). The content never reaches a
//! log: only the path and the number of rules.

use arka_domain::tasks::{ARKAIGNORE_FILE, IgnoreRules};
use async_trait::async_trait;
use futures::io::Cursor;

use super::save_text_file::{current_stamp, precondition};
use crate::bus::{Command, CommandHandler};
use crate::dto::ActivityLevel;
use crate::error::AppError;
use crate::files::FilesContext;
use crate::files::dto::{FsAccessDto, FsSaveOutcomeDto, FsStampDto};
use crate::files::support::{connect, parse_path, stamp_of};
use crate::ports::{ConnectorErrorKind, EntryMeta, TransferContext};

#[derive(Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct WriteIgnoreFile {
    pub server_id: String,
    /// The file access of the server (absent: the default one).
    pub access: Option<FsAccessDto>,
    /// The folder of the `.arkaignore` (absolute).
    pub dir: String,
    pub content: String,
    /// The stamp of the file when it was read (absent: a new file, or with `force`).
    pub expected: Option<FsStampDto>,
    /// Overwrite whatever is there now.
    pub force: bool,
}

/// Never prints the content.
impl std::fmt::Debug for WriteIgnoreFile {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WriteIgnoreFile")
            .field("server_id", &self.server_id)
            .field("dir", &self.dir)
            .field("bytes", &self.content.len())
            .field("force", &self.force)
            .finish_non_exhaustive()
    }
}

impl WriteIgnoreFile {
    /// `<dir>/.arkaignore`.
    fn path(&self) -> Result<arka_domain::tasks::RemotePath, AppError> {
        let dir = parse_path(&self.dir)?;
        let path = if dir.is_root() {
            format!("/{ARKAIGNORE_FILE}")
        } else {
            format!("{dir}/{ARKAIGNORE_FILE}")
        };
        parse_path(&path)
    }

    /// The text as it is written: `\n` line endings and a final newline.
    fn bytes(&self) -> Vec<u8> {
        let mut text = self.content.replace("\r\n", "\n");
        if !text.is_empty() && !text.ends_with('\n') {
            text.push('\n');
        }
        text.into_bytes()
    }
}

impl Command for WriteIgnoreFile {
    type Output = FsSaveOutcomeDto;
    const NAME: &'static str = "WriteIgnoreFile";
    const TRANSACTIONAL: bool = false;

    fn validate(&self) -> Result<(), AppError> {
        self.path()?;
        if self.bytes().len() > IgnoreRules::MAX_BYTES {
            return Err(arka_domain::DomainError::InvalidValue {
                field: "content",
                reason: format!("larger than {} bytes", IgnoreRules::MAX_BYTES),
            }
            .into());
        }
        Ok(())
    }
}

pub struct WriteIgnoreFileHandler {
    ctx: FilesContext,
}

impl WriteIgnoreFileHandler {
    #[must_use]
    pub fn new(ctx: &FilesContext) -> Self {
        Self { ctx: ctx.clone() }
    }
}

#[async_trait]
impl CommandHandler<WriteIgnoreFile> for WriteIgnoreFileHandler {
    async fn handle(&self, cmd: WriteIgnoreFile) -> Result<FsSaveOutcomeDto, AppError> {
        let path = cmd.path()?;
        let bytes = cmd.bytes();
        let rules = IgnoreRules::parse(&String::from_utf8_lossy(&bytes)).0.len();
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
                    // A new file gets the default permissions; a replaced one keeps its own.
                    unix_mode: None,
                },
                Box::new(Cursor::new(bytes)),
                expect,
                &TransferContext::detached(tokio_util::sync::CancellationToken::new()),
            )
            .await;
        match written {
            Ok(stat) => {
                tracing::info!(server = %server.id(), path = %path, rules, "ignore file written");
                crate::files::audit(
                    &*self.ctx.activity,
                    self.ctx.clock.now(),
                    ActivityLevel::Info,
                    "files.ignoreWritten",
                    format!(
                        "Guardado en {}: {path} ({rules} {})",
                        server.name(),
                        if rules == 1 { "regla" } else { "reglas" }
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
