use std::collections::HashMap;

use futures_util::future::join_all;
use russh_sftp::client::{Config, SftpSession};
use tokio::io::AsyncReadExt;

use super::{READ_WAIT, SftpClient, map_sftp_err, map_ssh_err};
use crate::{EngineError, Result};

pub const SMALL_FILE_LIMIT: u64 = 64 * 1024;

#[derive(Default)]
pub(super) enum SmallReads {
    #[default]
    New,
    Ready(SftpSession),
    Unsupported,
}

impl SftpClient {
    async fn small_session(&self) -> Result<SftpSession> {
        let channel = self
            .conn
            .handle
            .channel_open_session()
            .await
            .map_err(map_ssh_err)?;
        channel
            .request_subsystem(true, "sftp")
            .await
            .map_err(map_ssh_err)?;
        SftpSession::new_with_config(channel.into_stream(), small_config())
            .await
            .map_err(|e| map_sftp_err(e, "prefetch session"))
    }

    /// Fetch at most eight complete small files on the existing SSH connection.
    /// Missing results must be opened normally; nothing partial enters the ZIP.
    pub async fn prefetch_small(&self, paths: &[&str]) -> Result<HashMap<String, Vec<u8>>> {
        let mut files = HashMap::new();
        if paths.is_empty() {
            return Ok(files);
        }
        let mut state = self.conn.prefetch.lock().await;
        if matches!(*state, SmallReads::New) {
            *state = match tokio::time::timeout(READ_WAIT, self.small_session()).await {
                Ok(Ok(session)) => SmallReads::Ready(session),
                Ok(Err(e)) => {
                    tracing::warn!(error = %e, "SFTP prefetch channel unavailable; using streaming reads");
                    SmallReads::Unsupported
                }
                Err(_) => return Err(EngineError::Timeout("opening SFTP prefetch channel".into())),
            };
        }
        let SmallReads::Ready(session) = &*state else {
            return Ok(files);
        };
        let results = join_all(paths.iter().take(8).map(|path| read_small(session, path))).await;
        for (&path, result) in paths.iter().zip(results) {
            match result {
                Ok(Some(bytes)) => {
                    files.insert(path.to_owned(), bytes);
                }
                Ok(None) | Err(EngineError::NotFound(_) | EngineError::PermissionDenied(_)) => {}
                Err(EngineError::Protocol(reason) | EngineError::Io(reason)) => {
                    tracing::warn!(%reason, "SFTP prefetch refused; using streaming reads");
                    *state = SmallReads::Unsupported;
                    break;
                }
                Err(e) => return Err(e),
            }
        }
        Ok(files)
    }
}

fn small_config() -> Config {
    Config {
        max_concurrent_reads: 1,
        request_timeout_secs: READ_WAIT.as_secs(),
        ..Config::default()
    }
}

async fn read_small(session: &SftpSession, path: &str) -> Result<Option<Vec<u8>>> {
    let start = std::time::Instant::now();
    let mut file = tokio::time::timeout(READ_WAIT, session.open(path))
        .await
        .map_err(|_| EngineError::Timeout(format!("SFTP OPEN {path}")))?
        .map_err(|e| map_sftp_err(e, path))?;
    let opened = std::time::Instant::now();
    let mut reader = (&mut file).take(SMALL_FILE_LIMIT + 1);
    let mut bytes = Vec::new();
    let mut milestone = 0;
    let mut deadline = tokio::time::Instant::now() + READ_WAIT;
    loop {
        let n = tokio::time::timeout_at(deadline, reader.read_buf(&mut bytes))
            .await
            .map_err(|_| {
                EngineError::Timeout(format!(
                    "SFTP READ {path}: less than 1 KiB of progress in 60s"
                ))
            })?
            .map_err(|e| EngineError::from_io(&e, path))?;
        if n == 0 {
            break;
        }
        if bytes.len() - milestone >= 1024 {
            milestone = bytes.len();
            deadline = tokio::time::Instant::now() + READ_WAIT;
        }
    }
    let read = std::time::Instant::now();
    tokio::time::timeout(READ_WAIT, file.close())
        .await
        .map_err(|_| EngineError::Timeout(format!("SFTP CLOSE {path}")))?
        .map_err(|e| EngineError::from_io(&e, path))?;
    tracing::trace!(
        open_us = (opened - start).as_micros(),
        read_us = (read - opened).as_micros(),
        close_us = read.elapsed().as_micros(),
        bytes = bytes.len(),
        "SFTP small file"
    );
    Ok((bytes.len() as u64 <= SMALL_FILE_LIMIT).then_some(bytes))
}

#[cfg(test)]
mod tests {
    use super::*;
    use russh_sftp::protocol::{
        Data, FileAttributes, Handle, OpenFlags, SftpHandle, SftpString, Status, StatusCode,
    };
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct Server {
        reads: Arc<AtomicUsize>,
        size: usize,
        trickle: bool,
    }

    impl russh_sftp::server::Handler for Server {
        type Error = StatusCode;
        fn unimplemented(&self) -> StatusCode {
            StatusCode::OpUnsupported
        }
        async fn open(
            &mut self,
            id: u32,
            name: SftpString,
            _: OpenFlags,
            _: FileAttributes,
        ) -> std::result::Result<Handle, StatusCode> {
            Ok(Handle {
                id,
                handle: name.into(),
            })
        }
        async fn read(
            &mut self,
            id: u32,
            _: SftpHandle,
            offset: u64,
            len: u32,
        ) -> std::result::Result<Data, StatusCode> {
            self.reads.fetch_add(1, Ordering::SeqCst);
            let len = if self.trickle {
                tokio::time::sleep(std::time::Duration::from_secs(5)).await;
                1
            } else {
                len
            };
            let n = self.size.saturating_sub(offset as usize).min(len as usize);
            if n == 0 {
                return Err(StatusCode::Eof);
            }
            Ok(Data {
                id,
                data: vec![42; n],
            })
        }
        async fn close(
            &mut self,
            _: u32,
            _: SftpHandle,
        ) -> std::result::Result<Status, StatusCode> {
            Err(StatusCode::Ok)
        }
    }

    #[tokio::test]
    async fn small_file_costs_one_data_read_and_one_eof() {
        for (config, expected) in [(Config::default(), 17), (small_config(), 2)] {
            let (client, server) = tokio::io::duplex(262144);
            let reads = Arc::new(AtomicUsize::default());
            russh_sftp::server::run(
                server,
                Server {
                    reads: reads.clone(),
                    size: 10_000,
                    trickle: false,
                },
            )
            .await;
            let session = SftpSession::new_with_config(client, config).await.unwrap();
            assert_eq!(
                read_small(&session, "vendor/test.php").await.unwrap(),
                Some(vec![42; 10_000])
            );
            assert_eq!(reads.load(Ordering::SeqCst), expected);
        }
    }

    #[tokio::test]
    async fn a_file_that_outgrows_the_buffer_is_not_returned_as_complete() {
        let (client, server) = tokio::io::duplex(262144);
        russh_sftp::server::run(
            server,
            Server {
                reads: Arc::default(),
                size: SMALL_FILE_LIMIT as usize + 1,
                trickle: false,
            },
        )
        .await;
        let session = SftpSession::new_with_config(client, small_config())
            .await
            .unwrap();
        assert_eq!(read_small(&session, "growing").await.unwrap(), None);
    }

    #[tokio::test(start_paused = true)]
    async fn timely_replies_without_useful_progress_time_out() {
        let (client, server) = tokio::io::duplex(262144);
        russh_sftp::server::run(
            server,
            Server {
                reads: Arc::default(),
                size: 10_000,
                trickle: true,
            },
        )
        .await;
        let session = SftpSession::new_with_config(client, small_config())
            .await
            .unwrap();
        let error = read_small(&session, "slow").await.unwrap_err();
        assert!(matches!(error, EngineError::Timeout(reason) if reason.contains("SFTP READ slow")));
    }
}
