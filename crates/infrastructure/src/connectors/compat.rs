//! Bridges between `tokio::io` (used by the engines) and `futures::io` (used by the ports).
//!
//! The application ports are runtime-agnostic (`futures::io`), the engines are tokio based.
//! These thin wrappers forward every poll without buffering.

use std::io;
use std::pin::Pin;
use std::task::{Context, Poll};

use tokio::io::ReadBuf;

/// A tokio reader seen as a `futures::io::AsyncRead`.
#[derive(Debug)]
pub struct TokioRead<R>(pub R);

impl<R: tokio::io::AsyncRead + Unpin> futures::io::AsyncRead for TokioRead<R> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut [u8],
    ) -> Poll<io::Result<usize>> {
        let mut read_buf = ReadBuf::new(buf);
        match Pin::new(&mut self.0).poll_read(cx, &mut read_buf) {
            Poll::Ready(Ok(())) => Poll::Ready(Ok(read_buf.filled().len())),
            Poll::Ready(Err(e)) => Poll::Ready(Err(e)),
            Poll::Pending => Poll::Pending,
        }
    }
}

/// A tokio writer seen as a `futures::io::AsyncWrite` (`close` = `shutdown`).
#[derive(Debug)]
pub struct TokioWrite<W>(pub W);

impl<W: tokio::io::AsyncWrite + Unpin> futures::io::AsyncWrite for TokioWrite<W> {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.0).poll_write(cx, buf)
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.0).poll_flush(cx)
    }

    fn poll_close(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.0).poll_shutdown(cx)
    }
}

/// A `futures::io::AsyncWrite` seen as a tokio writer (`shutdown` = `close`).
#[derive(Debug)]
pub struct FuturesWrite<W>(pub W);

impl<W: futures::io::AsyncWrite + Unpin> tokio::io::AsyncWrite for FuturesWrite<W> {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.0).poll_write(cx, buf)
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.0).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.0).poll_close(cx)
    }
}

/// A `futures::io::AsyncRead` seen as a tokio reader (restores feed the engines with the
/// streams of the ports).
#[derive(Debug)]
pub struct FuturesRead<R>(pub R);

impl<R: futures::io::AsyncRead + Unpin> tokio::io::AsyncRead for FuturesRead<R> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let dst = buf.initialize_unfilled();
        match Pin::new(&mut self.0).poll_read(cx, dst) {
            Poll::Ready(Ok(n)) => {
                buf.advance(n);
                Poll::Ready(Ok(()))
            }
            Poll::Ready(Err(e)) => Poll::Ready(Err(e)),
            Poll::Pending => Poll::Pending,
        }
    }
}

#[cfg(test)]
mod tests {
    use futures::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::io::AsyncWriteExt as _;

    use super::*;

    #[tokio::test]
    async fn round_trips_bytes_both_ways() {
        let mut reader = TokioRead(&b"hello world"[..]);
        let mut out = String::new();
        reader.read_to_string(&mut out).await.unwrap();
        assert_eq!(out, "hello world");

        let mut sink = TokioWrite(Vec::new());
        sink.write_all(b"abc").await.unwrap();
        sink.close().await.unwrap();
        assert_eq!(sink.0, b"abc");

        let mut back = Vec::new();
        tokio::io::AsyncReadExt::read_to_end(
            &mut FuturesRead(futures::io::Cursor::new(b"futures".to_vec())),
            &mut back,
        )
        .await
        .unwrap();
        assert_eq!(back, b"futures");

        let mut buf = futures::io::Cursor::new(Vec::new());
        let mut writer = FuturesWrite(&mut buf);
        writer.write_all(b"xyz").await.unwrap();
        writer.shutdown().await.unwrap();
        assert_eq!(buf.into_inner(), b"xyz");
    }
}
