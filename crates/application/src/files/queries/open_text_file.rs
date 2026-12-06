//! `OpenTextFile`: a file of the server for the editor (SDD §14.12). Up to 5 MB; binary files
//! are not edited (only the quick look); the encoding, line endings and BOM are detected so the
//! save keeps them. The content never reaches a log.

use arka_time::Timestamp;
use async_trait::async_trait;
use futures::io::AsyncReadExt;

use crate::bus::{Query, QueryHandler};
use crate::error::AppError;
use crate::files::FilesContext;
use crate::files::dto::{FsAccessDto, FsTextFileDto};
use crate::files::ports::{ByteRange, ContentHasher};
use crate::files::support::{
    MAX_TEXT_BYTES, connect, decode_text, file_name, is_secret_like, parse_path, stamp,
};
use crate::ports::{ConnectorError, ConnectorErrorKind};

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct OpenTextFile {
    pub server_id: String,
    pub access: Option<FsAccessDto>,
    pub path: String,
}

impl Query for OpenTextFile {
    type Output = FsTextFileDto;
    const NAME: &'static str = "OpenTextFile";

    fn validate(&self) -> Result<(), AppError> {
        parse_path(&self.path).map(drop)
    }
}

/// What the editor gets for `bytes` read from `path` (also for a file inside a version).
#[must_use]
pub fn text_file_dto(
    hasher: &dyn ContentHasher,
    path: &str,
    name: &str,
    bytes: &[u8],
    size: u64,
    modified: Option<Timestamp>,
) -> FsTextFileDto {
    let secret_like = is_secret_like(name);
    if size > MAX_TEXT_BYTES {
        return FsTextFileDto::TooLarge {
            path: path.to_owned(),
            name: name.to_owned(),
            size,
            limit: MAX_TEXT_BYTES,
        };
    }
    match decode_text(bytes) {
        Some(text) => FsTextFileDto::Text {
            path: path.to_owned(),
            name: name.to_owned(),
            content: text.content,
            encoding: text.encoding,
            line_ending: text.line_ending,
            bom: text.bom,
            stamp: stamp(bytes.len() as u64, modified, hasher.sha256(bytes)),
            secret_like,
        },
        None => FsTextFileDto::Binary {
            path: path.to_owned(),
            name: name.to_owned(),
            size,
            secret_like,
        },
    }
}

pub struct OpenTextFileHandler {
    ctx: FilesContext,
}

impl OpenTextFileHandler {
    #[must_use]
    pub fn new(ctx: &FilesContext) -> Self {
        Self { ctx: ctx.clone() }
    }
}

#[async_trait]
impl QueryHandler<OpenTextFile> for OpenTextFileHandler {
    async fn handle(&self, q: OpenTextFile) -> Result<FsTextFileDto, AppError> {
        let path = parse_path(&q.path)?;
        let (_, access, conn) = connect(
            &*self.ctx.servers,
            &*self.ctx.secrets,
            &q.server_id,
            q.access,
        )
        .await?;
        let fs = self.ctx.fs.get(access.kind())?;
        let stat = fs.stat(&conn, &path).await?.ok_or_else(|| {
            AppError::from(ConnectorError::new(
                ConnectorErrorKind::NotFound,
                format!("{path} does not exist"),
            ))
        })?;
        if stat.is_dir {
            return Err(ConnectorError::new(
                ConnectorErrorKind::InvalidInput,
                format!("{path} is a folder"),
            )
            .into());
        }
        let name = file_name(&path).to_owned();
        if stat.size > MAX_TEXT_BYTES {
            return Ok(text_file_dto(
                &*self.ctx.hasher,
                path.as_str(),
                &name,
                &[],
                stat.size,
                stat.modified,
            ));
        }
        let mut reader = fs
            .read(
                &conn,
                &path,
                Some(ByteRange {
                    offset: 0,
                    length: Some(MAX_TEXT_BYTES + 1),
                }),
            )
            .await?;
        let mut bytes = Vec::with_capacity(usize::try_from(stat.size).unwrap_or(0));
        reader.read_to_end(&mut bytes).await.map_err(|e| {
            AppError::from(ConnectorError::new(
                ConnectorErrorKind::Network,
                e.to_string(),
            ))
        })?;
        let size = bytes.len() as u64;
        Ok(text_file_dto(
            &*self.ctx.hasher,
            path.as_str(),
            &name,
            &bytes,
            size,
            stat.modified,
        ))
    }
}
