//! Readers and writers that wait for their throttle between chunks of 64 KiB, and the pacing
//! hook of the engines built from a [`TransferContext`].

use std::io;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll, ready};

use arka_application::ports::{Throttle, TransferContext};
use arka_engines::pace::{PACE_CHUNK, Pace};
use futures::future::BoxFuture;
use futures::io::{AsyncRead, AsyncWrite};

/// The pacing hook of a context with a throttle (`None` without one).
#[must_use]
pub fn ctx_pace(ctx: &TransferContext) -> Option<Pace> {
    ctx.throttle()?;
    let ctx = ctx.clone();
    Some(Arc::new(move |bytes| {
        let ctx = ctx.clone();
        Box::pin(async move { ctx.pace(bytes).await })
    }))
}

/// The pacing hook of a bare throttle (a read without a context).
#[must_use]
pub fn pace_of(throttle: Arc<dyn Throttle>) -> Pace {
    Arc::new(move |bytes| {
        let throttle = throttle.clone();
        Box::pin(async move {
            throttle.acquire(bytes).await;
        })
    })
}

/// `reader`, paced by the throttle of `ctx` when it has one.
pub fn throttled_reader(
    reader: Box<dyn AsyncRead + Unpin + Send>,
    ctx: &TransferContext,
) -> Box<dyn AsyncRead + Unpin + Send> {
    match ctx_pace(ctx) {
        Some(pace) => Box::new(ThrottledRead::new(reader, pace)),
        None => reader,
    }
}

/// A reader that hands out at most 64 KiB per read and waits for the tokens of what it read
/// before the next read.
pub struct ThrottledRead<R> {
    inner: R,
    pace: Pace,
    pending: Option<BoxFuture<'static, ()>>,
}

impl<R> ThrottledRead<R> {
    pub fn new(inner: R, pace: Pace) -> Self {
        Self {
            inner,
            pace,
            pending: None,
        }
    }
}

impl<R: AsyncRead + Unpin> AsyncRead for ThrottledRead<R> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut [u8],
    ) -> Poll<io::Result<usize>> {
        if let Some(wait) = self.pending.as_mut() {
            ready!(wait.as_mut().poll(cx));
            self.pending = None;
        }
        let len = buf.len().min(PACE_CHUNK);
        let Some(chunk) = buf.get_mut(..len) else {
            return Poll::Ready(Ok(0));
        };
        let n = ready!(Pin::new(&mut self.inner).poll_read(cx, chunk))?;
        if n > 0 {
            self.pending = Some((self.pace)(n as u64));
        }
        Poll::Ready(Ok(n))
    }
}

/// A writer that accepts at most 64 KiB per write and waits for the tokens of what it wrote
/// before the next write (the output of a database dump).
pub struct ThrottledWrite<'a> {
    inner: &'a mut (dyn AsyncWrite + Unpin + Send),
    pace: Pace,
    pending: Option<BoxFuture<'static, ()>>,
}

impl<'a> ThrottledWrite<'a> {
    pub fn new(inner: &'a mut (dyn AsyncWrite + Unpin + Send), pace: Pace) -> Self {
        Self {
            inner,
            pace,
            pending: None,
        }
    }
}

impl AsyncWrite for ThrottledWrite<'_> {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        if let Some(wait) = self.pending.as_mut() {
            ready!(wait.as_mut().poll(cx));
            self.pending = None;
        }
        let len = buf.len().min(PACE_CHUNK);
        let chunk = buf.get(..len).unwrap_or(buf);
        let n = ready!(Pin::new(&mut *self.inner).poll_write(cx, chunk))?;
        if n > 0 {
            self.pending = Some((self.pace)(n as u64));
        }
        Poll::Ready(Ok(n))
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut *self.inner).poll_flush(cx)
    }

    fn poll_close(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut *self.inner).poll_close(cx)
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use std::sync::Mutex;

    use futures::executor::block_on;
    use futures::io::{AsyncReadExt, AsyncWriteExt, Cursor};

    use super::*;

    fn recording() -> (Pace, Arc<Mutex<Vec<u64>>>) {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let s = seen.clone();
        let pace: Pace = Arc::new(move |n| {
            s.lock().unwrap().push(n);
            Box::pin(async {})
        });
        (pace, seen)
    }

    #[test]
    fn a_read_is_paced_in_chunks_of_64_kib() {
        let (pace, seen) = recording();
        let data = vec![7u8; 200 * 1024];
        let mut r = ThrottledRead::new(Cursor::new(data.clone()), pace);
        let mut out = Vec::new();
        block_on(r.read_to_end(&mut out)).unwrap();
        assert_eq!(out, data);
        let seen = seen.lock().unwrap();
        assert!(seen.iter().all(|n| *n <= 64 * 1024));
        assert_eq!(seen.iter().sum::<u64>(), 200 * 1024);
    }

    #[test]
    fn a_write_is_paced_in_chunks_of_64_kib() {
        let (pace, seen) = recording();
        let mut sink = Cursor::new(Vec::new());
        {
            let mut w = ThrottledWrite::new(&mut sink, pace);
            block_on(w.write_all(&vec![1u8; 130 * 1024])).unwrap();
            block_on(w.flush()).unwrap();
        }
        assert_eq!(sink.into_inner().len(), 130 * 1024);
        assert_eq!(seen.lock().unwrap().iter().sum::<u64>(), 130 * 1024);
    }
}
