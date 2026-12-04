//! Bounded SFTP prefetch. A dropped stream cancels and aborts its producer.

use std::io;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::Duration;

use arka_application::ports::{
    ConnectorError, FileReader, FileSource, PreparedEntries, RemoteEntry, ResolvedAccess,
};
use futures::io::{AsyncRead, AsyncReadExt, Cursor};
use futures::{Stream, StreamExt};
use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use tokio::time::{Sleep, sleep};
use tokio_util::sync::CancellationToken;

use super::map_io_error;

pub(super) const PREFETCH_FILES: usize = 8;
pub(super) const PREFIX_BYTES: u64 = 256 * 1024;
const READ_IDLE_TIMEOUT: Duration = Duration::from_secs(60);

/// Starts the deadline only while waiting for a source read, never while the ZIP writer
/// applies backpressure. Successful reads disarm it, including short reads and EOF.
pub(super) struct IdleReader<R> {
    inner: R,
    deadline: Option<Pin<Box<Sleep>>>,
    timeout: Duration,
}

impl<R> IdleReader<R> {
    pub(super) fn new(inner: R) -> Self {
        Self {
            inner,
            deadline: None,
            timeout: READ_IDLE_TIMEOUT,
        }
    }
}

impl<R: AsyncRead + Unpin> AsyncRead for IdleReader<R> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut [u8],
    ) -> Poll<io::Result<usize>> {
        match Pin::new(&mut self.inner).poll_read(cx, buf) {
            Poll::Ready(result) => {
                self.deadline = None;
                Poll::Ready(result)
            }
            Poll::Pending => {
                let timeout = self.timeout;
                let deadline = self
                    .deadline
                    .get_or_insert_with(|| Box::pin(sleep(timeout)));
                if deadline.as_mut().poll(cx).is_ready() {
                    Poll::Ready(Err(io::Error::new(
                        io::ErrorKind::TimedOut,
                        "SFTP source read made no progress for 60 seconds",
                    )))
                } else {
                    Poll::Pending
                }
            }
        }
    }
}

type Prepared = (RemoteEntry, Result<FileReader, ConnectorError>);

struct Prefetch {
    rx: mpsc::Receiver<Prepared>,
    task: JoinHandle<()>,
    cancel: CancellationToken,
    entries: Arc<[RemoteEntry]>,
    index: usize,
}

impl Stream for Prefetch {
    type Item = Prepared;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        match self.rx.poll_recv(cx) {
            Poll::Ready(Some(entry)) => {
                self.index += 1;
                Poll::Ready(Some(entry))
            }
            Poll::Ready(None) if self.index < self.entries.len() => {
                let entry = self.entries[self.index].clone();
                self.index = self.entries.len();
                let error = if self.cancel.is_cancelled() {
                    ConnectorError::cancelled()
                } else {
                    ConnectorError::new(
                        arka_application::ports::ConnectorErrorKind::Internal,
                        "SFTP prefetch stopped before returning every listed entry",
                    )
                };
                Poll::Ready(Some((entry, Err(error))))
            }
            other => other,
        }
    }
}

impl Drop for Prefetch {
    fn drop(&mut self) {
        self.cancel.cancel();
        self.task.abort();
    }
}

pub(super) fn prepare(
    source: Arc<dyn FileSource>,
    conn: ResolvedAccess,
    entries: Arc<[RemoteEntry]>,
    cancel: &CancellationToken,
) -> PreparedEntries {
    let cancel = cancel.child_token();
    let token = cancel.clone();
    let remaining = entries.clone();
    // At most eight futures plus one queued result and the consumer's current entry.
    let (tx, rx) = mpsc::channel(1);
    let task = tokio::spawn(async move {
        let work = futures::stream::iter(0..entries.len())
            .map(|index| {
                let entry = entries[index].clone();
                let source = source.clone();
                let conn = &conn;
                async move {
                    let result = async {
                        let mut reader = source.open_entry(conn, &entry).await?;
                        if entry.size <= PREFIX_BYTES {
                            // The limit is independent of the listed size: a growing file must
                            // neither exhaust RAM nor be silently truncated.
                            let mut prefix = Vec::new();
                            (&mut reader)
                                .take(PREFIX_BYTES)
                                .read_to_end(&mut prefix)
                                .await
                                .map_err(|e| map_io_error(&e, &entry.path))?;
                            reader = Box::new(Cursor::new(prefix).chain(reader));
                        }
                        Ok(reader)
                    }
                    .await;
                    (entry, result)
                }
            })
            .buffered(PREFETCH_FILES);
        tokio::pin!(work);
        loop {
            tokio::select! {
                biased;
                () = token.cancelled() => break,
                next = work.next() => match next {
                    Some(entry) => {
                        tokio::select! {
                            biased;
                            () = token.cancelled() => break,
                            result = tx.send(entry) => if result.is_err() { break; },
                        }
                    }
                    None => break,
                }
            }
        }
    });
    Box::pin(Prefetch {
        rx,
        task,
        cancel,
        entries: remaining,
        index: 0,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use arka_application::dto::EntryKind;
    use arka_application::ports::{FileFilter, FileListing};
    use arka_domain::inventory::{Access, AccessKind, Host};
    use arka_domain::shared::ServerId;
    use arka_domain::tasks::RemotePath;
    use async_trait::async_trait;
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct Source {
        opens: AtomicUsize,
        barrier: Option<Arc<tokio::sync::Barrier>>,
    }

    #[async_trait]
    impl FileSource for Source {
        fn supports(&self, _: AccessKind) -> bool {
            true
        }
        async fn list(
            &self,
            _: &ResolvedAccess,
            _: &RemotePath,
            _: &FileFilter,
            _: &CancellationToken,
        ) -> Result<FileListing, ConnectorError> {
            unreachable!()
        }
        async fn read_dir(
            &self,
            _: &ResolvedAccess,
            _: &RemotePath,
        ) -> Result<Vec<RemoteEntry>, ConnectorError> {
            unreachable!()
        }
        async fn open(&self, _: &ResolvedAccess, _: &str) -> Result<FileReader, ConnectorError> {
            self.opens.fetch_add(1, Ordering::SeqCst);
            if let Some(barrier) = &self.barrier {
                barrier.wait().await;
            }
            Ok(Box::new(Cursor::new(vec![7; PREFIX_BYTES as usize + 50])))
        }
    }

    #[tokio::test]
    async fn prefetch_is_bounded_and_preserves_a_growing_file() {
        let source = Arc::new(Source {
            opens: AtomicUsize::new(0),
            barrier: None,
        });
        let conn = ResolvedAccess::new(
            ServerId::new(),
            Host::parse("localhost").unwrap(),
            Access::Local,
            Duration::from_secs(10),
            Vec::new(),
        );
        let entries = (0..1000)
            .map(|i| RemoteEntry {
                path: format!("/{i}"),
                relative: i.to_string(),
                kind: EntryKind::File,
                size: 10,
                modified: None,
                mode: None,
                stat: Default::default(),
            })
            .collect::<Vec<_>>()
            .into();
        let mut prepared = prepare(source.clone(), conn, entries, &CancellationToken::new());
        let (_, reader) = prepared.next().await.unwrap();
        let mut reader = reader.unwrap();
        for _ in 0..20 {
            tokio::task::yield_now().await;
        }
        assert!(source.opens.load(Ordering::SeqCst) <= PREFETCH_FILES + 2);
        let mut bytes = Vec::new();
        reader.read_to_end(&mut bytes).await.unwrap();
        assert_eq!(
            bytes,
            vec![7; PREFIX_BYTES as usize + 50],
            "never truncate to the listed size"
        );
        drop(prepared);
        for _ in 0..20 {
            tokio::task::yield_now().await;
        }
        let stopped = source.opens.load(Ordering::SeqCst);
        for _ in 0..20 {
            tokio::task::yield_now().await;
        }
        assert_eq!(stopped, source.opens.load(Ordering::SeqCst));
    }

    #[tokio::test]
    async fn opens_are_really_concurrent_not_just_buffered_after_sequential_reads() {
        let source = Arc::new(Source {
            opens: AtomicUsize::new(0),
            barrier: Some(Arc::new(tokio::sync::Barrier::new(PREFETCH_FILES))),
        });
        let conn = ResolvedAccess::new(
            ServerId::new(),
            Host::parse("localhost").unwrap(),
            Access::Local,
            Duration::from_secs(10),
            Vec::new(),
        );
        let entries = (0..PREFETCH_FILES)
            .map(|i| RemoteEntry {
                path: format!("/{i}"),
                relative: i.to_string(),
                kind: EntryKind::File,
                size: 10,
                modified: None,
                mode: None,
                stat: Default::default(),
            })
            .collect::<Vec<_>>()
            .into();
        let mut prepared = prepare(source.clone(), conn, entries, &CancellationToken::new());
        let (_, reader) = tokio::time::timeout(Duration::from_secs(2), prepared.next())
            .await
            .unwrap()
            .unwrap();
        assert!(reader.is_ok());
        assert_eq!(source.opens.load(Ordering::SeqCst), PREFETCH_FILES);
    }

    #[tokio::test]
    async fn a_lost_producer_never_silently_truncates_the_backup() {
        let (tx, rx) = mpsc::channel(1);
        drop(tx);
        let entry = RemoteEntry {
            path: "/missing".into(),
            relative: "missing".into(),
            kind: EntryKind::File,
            size: 10,
            modified: None,
            mode: None,
            stat: Default::default(),
        };
        let mut prepared = Prefetch {
            rx,
            task: tokio::spawn(async {}),
            cancel: CancellationToken::new(),
            entries: vec![entry].into(),
            index: 0,
        };
        let (_, result) = prepared.next().await.unwrap();
        assert_eq!(
            result.err().unwrap().kind,
            arka_application::ports::ConnectorErrorKind::Internal
        );
        assert!(prepared.next().await.is_none());
    }

    struct PendingReader;
    impl AsyncRead for PendingReader {
        fn poll_read(
            self: Pin<&mut Self>,
            _: &mut Context<'_>,
            _: &mut [u8],
        ) -> Poll<io::Result<usize>> {
            Poll::Pending
        }
    }

    #[tokio::test(start_paused = true)]
    async fn an_idle_source_times_out_but_backpressure_does_not_start_the_clock() {
        let mut reader = IdleReader::new(PendingReader);
        tokio::time::advance(Duration::from_secs(600)).await;
        // No read was requested during the ten minutes of compressor backpressure.
        let mut buf = [0; 1];
        let read = reader.read(&mut buf);
        tokio::pin!(read);
        assert!(futures::poll!(&mut read).is_pending());
        tokio::time::advance(Duration::from_secs(59)).await;
        assert!(futures::poll!(&mut read).is_pending());
        tokio::time::advance(Duration::from_secs(1)).await;
        assert_eq!(read.await.unwrap_err().kind(), io::ErrorKind::TimedOut);
    }
}
