//! Zip archiver (SDD §10.2, §12.2) over `arka_engines::archive`.
//!
//! - Writing: every archive streams through [`spawn_streaming_zip`]: the async side reads the
//!   entry source and sends chunks over a bounded channel to a `ZipBuilder` running in
//!   `spawn_blocking` (back-pressure, no temporary copies).
//! - A source that fails while an entry is being written ([`ArchiveError::Source`]) aborts
//!   only that entry: the archive stays usable and the caller may continue.
//! - Verification (CRC of every entry + SHA-256 of the file) runs in `spawn_blocking`.
//! - Dropping a writer without `finish` deletes the partial file.

use std::path::Path;

use arka_application::ports::{
    ArchiveError, ArchiveOptions, ArchiveSummary, ArchiveWriter, Archiver, ConnectorError,
    ConnectorErrorKind, EntryMeta, EntryStats, Transfer, TransferContext, VerifiedArchive,
};
use arka_domain::shared::{ByteSize, Sha256};
use arka_domain::tasks::CompressionMethod;
use arka_engines::archive::{self, ZipSender, spawn_streaming_zip};
use arka_engines::{EngineError, Progress};
use async_trait::async_trait;
use bytes::Bytes;
use futures::io::{AsyncRead, AsyncReadExt};
use tokio::task::JoinHandle;

use crate::connectors::{map_io_error, to_transfer};

/// Size of the chunks read from an entry source.
const CHUNK: usize = 256 * 1024;

/// The [`Archiver`] of the app.
#[derive(Debug, Clone, Copy, Default)]
pub struct ZipArchiver;

impl ZipArchiver {
    #[must_use]
    pub const fn new() -> Self {
        Self
    }
}

/// Port options → engine options.
#[must_use]
pub fn engine_options(options: &ArchiveOptions) -> archive::ArchiveOptions {
    let level = i64::from(options.level.get());
    match options.method {
        CompressionMethod::Deflate => archive::ArchiveOptions {
            method: archive::CompressionMethod::Deflate,
            level: Some(level),
        },
        CompressionMethod::Zstd => archive::ArchiveOptions {
            method: archive::CompressionMethod::Zstd,
            level: Some(level.max(1)),
        },
    }
}

/// Engine error → archive error (disk full and corruption keep their meaning).
#[must_use]
pub fn map_archive_error(error: EngineError) -> ArchiveError {
    match error {
        EngineError::Cancelled => ArchiveError::Cancelled,
        EngineError::DiskFull(m) => ArchiveError::DiskFull(m),
        EngineError::CorruptArchive(m) => ArchiveError::Corrupt(m),
        other => ArchiveError::Io(other.to_string()),
    }
}

fn join_error(e: &tokio::task::JoinError) -> ArchiveError {
    if e.is_cancelled() {
        ArchiveError::Cancelled
    } else {
        ArchiveError::Io(format!("zip task failed: {e}"))
    }
}

#[async_trait]
impl Archiver for ZipArchiver {
    async fn begin(
        &self,
        path: &Path,
        options: &ArchiveOptions,
    ) -> Result<Box<dyn ArchiveWriter>, ArchiveError> {
        let (sender, handle) = spawn_streaming_zip(path, engine_options(options));
        Ok(Box::new(ZipArchiveWriter {
            sender,
            handle,
            entries: 0,
            buffer: vec![0; CHUNK],
        }))
    }

    async fn verify(
        &self,
        path: &Path,
        ctx: &TransferContext,
    ) -> Result<VerifiedArchive, ArchiveError> {
        if ctx.is_cancelled() {
            return Err(ArchiveError::Cancelled);
        }
        let path = path.to_path_buf();
        let progress_ctx = ctx.clone();
        let cancel = ctx.cancel.clone();
        let verified = tokio::task::spawn_blocking(move || {
            let sink = move |p: Progress| progress_ctx.report(to_transfer(p));
            archive::verify_with_cancel(&path, &sink, &cancel)
        })
        .await
        .map_err(|e| join_error(&e))?
        .map_err(map_archive_error)?;
        let sha256 = Sha256::new(&verified.sha256_hex)
            .map_err(|e| ArchiveError::Io(format!("invalid sha256: {e}")))?;
        Ok(VerifiedArchive {
            sha256,
            entries: u64::try_from(verified.entries.len()).unwrap_or(u64::MAX),
            size: ByteSize::new(verified.file_size),
        })
    }
}

/// An archive being written by the streaming zip writer.
struct ZipArchiveWriter {
    sender: ZipSender,
    handle: JoinHandle<arka_engines::Result<archive::ArchiveSummary>>,
    entries: u64,
    buffer: Vec<u8>,
}

impl ZipArchiveWriter {
    /// Streams `reader` into the open entry. `Ok(bytes)` or the error that stopped it.
    async fn pump(
        &mut self,
        name: &str,
        reader: &mut (dyn AsyncRead + Unpin + Send),
        ctx: &TransferContext,
    ) -> Result<u64, ArchiveError> {
        let mut done = 0u64;
        loop {
            if ctx.is_cancelled() {
                return Err(ArchiveError::Cancelled);
            }
            let n = match ctx
                .cancel
                .run_until_cancelled(reader.read(&mut self.buffer))
                .await
                .ok_or(ArchiveError::Cancelled)?
            {
                Ok(0) => return Ok(done),
                Ok(n) => n,
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(ArchiveError::Source(map_io_error(&e, name))),
            };
            let chunk = Bytes::copy_from_slice(&self.buffer[..n]);
            self.sender
                .send_chunk(chunk)
                .await
                .map_err(map_archive_error)?;
            done = done.saturating_add(u64::try_from(n).unwrap_or(u64::MAX));
            ctx.report(Transfer {
                bytes: done,
                items: 0,
                current_item: Some(name.to_owned()),
            });
        }
    }
}

#[async_trait]
impl ArchiveWriter for ZipArchiveWriter {
    async fn add_entry(
        &mut self,
        name: &str,
        meta: EntryMeta,
        mut reader: Box<dyn AsyncRead + Unpin + Send>,
        ctx: &TransferContext,
    ) -> Result<EntryStats, ArchiveError> {
        if ctx.is_cancelled() {
            return Err(ArchiveError::Cancelled);
        }
        let engine_meta = archive::EntryMeta {
            mtime: meta.modified.map(|m| m.timestamp()),
            unix_mode: meta.unix_mode,
            size_hint: meta.size,
        };
        let started = std::time::Instant::now();
        self.sender
            .start_entry(name, engine_meta)
            .await
            .map_err(|e| match e {
                // The name cannot be a zip entry (e.g. a backslash): nothing was written,
                // the archive stays usable and the caller can skip this file.
                EngineError::InvalidInput(m) => {
                    ArchiveError::Source(ConnectorError::new(ConnectorErrorKind::InvalidInput, m))
                }
                other => map_archive_error(other),
            })?;
        match self.pump(name, &mut *reader, ctx).await {
            Ok(bytes) => {
                let summary = self.sender.end_entry().await.map_err(map_archive_error)?;
                tracing::trace!(
                    elapsed_us = started.elapsed().as_micros(),
                    bytes,
                    "ZIP entry including source read"
                );
                self.entries += 1;
                Ok(EntryStats {
                    bytes,
                    crc32: Some(summary.crc32),
                    sha256: summary.sha256,
                })
            }
            Err(e) => {
                // Discard the partial entry; the archive stays consistent.
                self.sender.abort_entry().await.map_err(map_archive_error)?;
                if let ArchiveError::Source(source) = &e {
                    tracing::warn!(entry = name, error = %source, "entry source failed, entry discarded");
                }
                Err(e)
            }
        }
    }

    async fn add_bytes(&mut self, name: &str, bytes: Vec<u8>) -> Result<EntryStats, ArchiveError> {
        let summary = self
            .sender
            .add_bytes(name, Bytes::from(bytes))
            .await
            .map_err(map_archive_error)?;
        self.entries += 1;
        Ok(EntryStats {
            bytes: summary.size,
            crc32: Some(summary.crc32),
            sha256: summary.sha256,
        })
    }

    async fn entry_sizes(&mut self) -> Result<Vec<(String, u64)>, ArchiveError> {
        self.sender.stored_sizes().await.map_err(map_archive_error)
    }

    async fn finish(self: Box<Self>) -> Result<ArchiveSummary, ArchiveError> {
        let Self { sender, handle, .. } = *self;
        sender.finish().await.map_err(map_archive_error)?;
        let summary = handle
            .await
            .map_err(|e| join_error(&e))?
            .map_err(map_archive_error)?;
        Ok(ArchiveSummary {
            entries: u64::try_from(summary.entries.len()).unwrap_or(u64::MAX),
            original_size: ByteSize::new(summary.original_size),
            stored_size: ByteSize::new(summary.stored_size),
        })
    }
}

#[cfg(test)]
mod tests {
    use std::io::Read;
    use std::pin::Pin;
    use std::sync::{Arc, Mutex};
    use std::task::{Context, Poll};

    use arka_application::ports::ConnectorErrorKind;
    use arka_domain::tasks::CompressionLevel;
    use sha2::Digest;
    use tokio_util::sync::CancellationToken;

    use super::*;

    fn options() -> ArchiveOptions {
        ArchiveOptions {
            method: CompressionMethod::Deflate,
            level: CompressionLevel::new(6).unwrap(),
        }
    }

    /// Yields a few bytes, then fails with `kind`.
    struct FailingReader(bool, std::io::ErrorKind);

    impl AsyncRead for FailingReader {
        fn poll_read(
            mut self: Pin<&mut Self>,
            _: &mut Context<'_>,
            buf: &mut [u8],
        ) -> Poll<std::io::Result<usize>> {
            if self.0 {
                return Poll::Ready(Err(std::io::Error::from(self.1)));
            }
            self.0 = true;
            buf[..3].copy_from_slice(b"abc");
            Poll::Ready(Ok(3))
        }
    }

    fn reader(bytes: &'static [u8]) -> Box<dyn AsyncRead + Unpin + Send> {
        Box::new(futures::io::Cursor::new(bytes))
    }

    #[tokio::test]
    async fn writes_and_verifies_an_archive() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("v.zip.partial");
        let ctx = TransferContext::detached(CancellationToken::new());
        let mut writer = ZipArchiver.begin(&path, &options()).await.unwrap();
        let data: &'static [u8] = &[7u8; 300_000];
        let stats = writer
            .add_entry("db/shop.sql", EntryMeta::default(), reader(data), &ctx)
            .await
            .unwrap();
        assert_eq!(stats.bytes, 300_000);
        writer
            .add_bytes("manifest.json", b"{}".to_vec())
            .await
            .unwrap();
        let summary = writer.finish().await.unwrap();
        assert_eq!(summary.entries, 2);
        assert_eq!(summary.original_size.bytes(), 300_002);
        assert!(summary.stored_size.bytes() < 300_000);

        let seen = Arc::new(Mutex::new(0u64));
        let seen_in = seen.clone();
        let ctx = TransferContext::new(CancellationToken::new(), move |t| {
            *seen_in.lock().unwrap() = t.bytes;
        });
        let verified = ZipArchiver.verify(&path, &ctx).await.unwrap();
        assert_eq!(verified.entries, 2);
        assert_eq!(verified.size, summary.stored_size);
        let expected = sha2::Sha256::digest(std::fs::read(&path).unwrap());
        let hex: String = expected.iter().map(|b| format!("{b:02x}")).collect();
        assert_eq!(verified.sha256.as_str(), hex);
        assert!(*seen.lock().unwrap() > 0, "verification reports progress");
    }

    #[tokio::test]
    async fn a_failing_source_discards_only_its_entry() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("v.zip.partial");
        let ctx = TransferContext::detached(CancellationToken::new());
        let mut writer = ZipArchiver.begin(&path, &options()).await.unwrap();
        writer
            .add_entry("files/a.txt", EntryMeta::default(), reader(b"aaa"), &ctx)
            .await
            .unwrap();
        let err = writer
            .add_entry(
                "files/gone.txt",
                EntryMeta::default(),
                Box::new(FailingReader(false, std::io::ErrorKind::NotFound)),
                &ctx,
            )
            .await
            .unwrap_err();
        let ArchiveError::Source(source) = err else {
            panic!("expected a source error, got {err:?}");
        };
        assert_eq!(source.kind, ConnectorErrorKind::NotFound);
        let err = writer
            .add_entry(
                "files/net.txt",
                EntryMeta::default(),
                Box::new(FailingReader(false, std::io::ErrorKind::ConnectionReset)),
                &ctx,
            )
            .await
            .unwrap_err();
        assert!(matches!(err, ArchiveError::Source(ref s) if s.is_transient()));
        writer
            .add_entry("files/b.txt", EntryMeta::default(), reader(b"bb"), &ctx)
            .await
            .unwrap();
        let summary = writer.finish().await.unwrap();
        assert_eq!(summary.entries, 2);

        let verified = ZipArchiver.verify(&path, &ctx).await.unwrap();
        assert_eq!(verified.entries, 2);
        let mut zip = zip::ZipArchive::new(std::fs::File::open(&path).unwrap()).unwrap();
        let names: Vec<String> = zip.file_names().map(|n| n.unwrap().into_owned()).collect();
        assert!(names.contains(&"files/a.txt".to_owned()));
        assert!(names.contains(&"files/b.txt".to_owned()));
        assert!(
            !names
                .iter()
                .any(|n| n.contains("gone") || n.contains("net"))
        );
        let mut text = String::new();
        zip.by_name("files/b.txt")
            .unwrap()
            .read_to_string(&mut text)
            .unwrap();
        assert_eq!(text, "bb");
    }

    #[tokio::test]
    async fn cancellation_and_drop_remove_the_partial_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("v.zip.partial");
        let token = CancellationToken::new();
        let ctx = TransferContext::detached(token.clone());
        let mut writer = ZipArchiver.begin(&path, &options()).await.unwrap();
        // The writer thread creates the file when it starts: on a loaded machine that can be
        // after the checks below, which would then pass the "deleted" one too early.
        for _ in 0..500 {
            if path.exists() {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        assert!(path.exists(), "the writer created the archive");
        use futures::TryStreamExt;
        // The socket never produces a byte or wakes the reader. Cancellation must
        // interrupt the pending read, even without the outer pipeline guard.
        let stalled = futures::stream::pending::<std::io::Result<Vec<u8>>>().into_async_read();
        let err = {
            let add = writer.add_entry("a", EntryMeta::default(), Box::new(stalled), &ctx);
            tokio::pin!(add);
            tokio::select! {
                result = &mut add => panic!("stalled source returned: {result:?}"),
                () = tokio::time::sleep(std::time::Duration::from_millis(20)) => token.cancel(),
            }
            tokio::time::timeout(std::time::Duration::from_secs(2), add)
                .await
                .unwrap()
                .unwrap_err()
        };
        assert_eq!(err, ArchiveError::Cancelled);
        assert_eq!(
            ZipArchiver.verify(&path, &ctx).await.unwrap_err(),
            ArchiveError::Cancelled
        );
        drop(writer);
        // The writer thread deletes it in the background: allow for a loaded machine.
        for _ in 0..500 {
            if !path.exists() {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        assert!(!path.exists(), "an unfinished archive is deleted");
    }

    #[tokio::test]
    async fn corrupt_archives_fail_verification() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("v.zip.partial");
        let ctx = TransferContext::detached(CancellationToken::new());
        let mut writer = ZipArchiver.begin(&path, &options()).await.unwrap();
        let mut seed = 42u32;
        let noise: Vec<u8> = (0..100_000)
            .map(|_| {
                seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
                (seed >> 16) as u8
            })
            .collect();
        writer
            .add_entry(
                "x",
                EntryMeta::default(),
                Box::new(futures::io::Cursor::new(noise)),
                &ctx,
            )
            .await
            .unwrap();
        writer.finish().await.unwrap();
        let mut bytes = std::fs::read(&path).unwrap();
        let middle = bytes.len() / 3;
        bytes[middle] ^= 0xff;
        bytes[middle + 1] ^= 0xff;
        std::fs::write(&path, bytes).unwrap();
        let err = ZipArchiver.verify(&path, &ctx).await.unwrap_err();
        assert!(matches!(err, ArchiveError::Corrupt(_)), "{err:?}");
    }

    #[test]
    fn maps_options() {
        let zstd = engine_options(&ArchiveOptions {
            method: CompressionMethod::Zstd,
            level: CompressionLevel::new(0).unwrap(),
        });
        assert_eq!(zstd.method, archive::CompressionMethod::Zstd);
        assert_eq!(zstd.level, Some(1));
        assert_eq!(engine_options(&options()).level, Some(6));
    }
}
