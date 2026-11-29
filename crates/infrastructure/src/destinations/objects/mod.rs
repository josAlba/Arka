//! [`RepositoryObjects`](arka_application::storage::objects::RepositoryObjects) of each
//! destination family (ADR-013 §3, SDD §12.4), on top of the stores and engines the zip
//! versions already use, and [`ObjectLocks`], the repository lock over any of them.
//!
//! | Family | Atomic object |
//! |---|---|
//! | Volume ([`VolumeObjects`]) | `.<name>.arka-….partial` → `fsync` → *rename* → `fsync` of the folder |
//! | SFTP / FTP ([`RemoteObjects`]) | the connectors' `write_atomic`: hidden temporary (flushed with `fsync@openssh.com` when the server has it) → `posix-rename` / `RNFR`+`RNTO`; size checked |
//! | S3 and WebDAV ([`CloudObjects`]) | `PutObject` or multipart (nothing until `CompleteMultipartUpload`); `.<name>.arka-<id>.partial` → `MOVE` |

mod cloud;
mod lock;
mod remote;
mod volume;

use std::collections::HashSet;
use std::io;
use std::pin::Pin;
use std::sync::{Mutex, PoisonError};
use std::task::{Context, Poll};

use arka_application::storage::objects::ObjectKey;
use futures::io::AsyncRead;

pub use cloud::CloudObjects;
pub use lock::ObjectLocks;
pub use remote::RemoteObjects;
pub use volume::VolumeObjects;

/// Whether a file name is a temporary of an atomic write (hidden, `.partial`): the
/// connectors' `.<name>.arka-<pid>-<n>-<ns>.partial` and WebDAV's `.<name>.arka-<id>.partial`.
pub(crate) fn is_temporary(name: &str) -> bool {
    name.starts_with('.') && name.ends_with(".partial")
}

/// The keys this process is writing now: their temporaries are not orphans.
#[derive(Debug, Default)]
pub(crate) struct InFlight {
    keys: Mutex<HashSet<String>>,
}

impl InFlight {
    pub(crate) fn enter(&self, key: &ObjectKey) -> InFlightGuard<'_> {
        self.keys
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(key.as_str().to_owned());
        InFlightGuard {
            set: self,
            key: key.as_str().to_owned(),
        }
    }

    /// Whether the temporary `path` (relative to the root, `/`-separated) belongs to a write
    /// in flight: same folder and `.<final name>.arka-` prefix.
    pub(crate) fn covers(&self, path: &str) -> bool {
        let (dir, name) = path.rsplit_once('/').unwrap_or(("", path));
        self.keys
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .any(|key| {
                let (kdir, kname) = key.rsplit_once('/').unwrap_or(("", key.as_str()));
                kdir == dir && name.starts_with(&format!(".{kname}.arka-"))
            })
    }
}

pub(crate) struct InFlightGuard<'a> {
    set: &'a InFlight,
    key: String,
}

impl Drop for InFlightGuard<'_> {
    fn drop(&mut self) {
        self.set
            .keys
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&self.key);
    }
}

/// Yields exactly `len` bytes of `inner` after skipping `skip` (a server that ignored the
/// range); an early end is `UnexpectedEof`, never a short read taken for the whole range.
pub(crate) struct RangeReader<R> {
    inner: R,
    skip: u64,
    remaining: u64,
}

impl<R> RangeReader<R> {
    pub(crate) const fn new(inner: R, skip: u64, len: u64) -> Self {
        Self {
            inner,
            skip,
            remaining: len,
        }
    }
}

impl<R: AsyncRead + Unpin> AsyncRead for RangeReader<R> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut [u8],
    ) -> Poll<io::Result<usize>> {
        let this = &mut *self;
        while this.skip > 0 {
            let mut scratch = [0u8; 8192];
            let want = usize::try_from(this.skip.min(8192)).unwrap_or(8192);
            let n = match Pin::new(&mut this.inner).poll_read(cx, &mut scratch[..want]) {
                Poll::Ready(Ok(n)) => n,
                other => return other,
            };
            if n == 0 {
                return Poll::Ready(Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "the object is shorter than the range",
                )));
            }
            this.skip -= n as u64;
        }
        if this.remaining == 0 || buf.is_empty() {
            return Poll::Ready(Ok(0));
        }
        let want = usize::try_from(this.remaining.min(buf.len() as u64)).unwrap_or(buf.len());
        match Pin::new(&mut this.inner).poll_read(cx, &mut buf[..want]) {
            Poll::Ready(Ok(0)) => Poll::Ready(Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "the object is shorter than the range",
            ))),
            Poll::Ready(Ok(n)) => {
                this.remaining -= n as u64;
                Poll::Ready(Ok(n))
            }
            other => other,
        }
    }
}

/// An ISO 8601 / RFC 3339 date of a listing.
pub(crate) fn parse_date(text: &str) -> Option<chrono::DateTime<chrono::Utc>> {
    chrono::DateTime::parse_from_rfc3339(text)
        .ok()
        .map(|d| d.with_timezone(&chrono::Utc))
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures::io::AsyncReadExt;

    #[test]
    fn temporaries_and_writes_in_flight() {
        assert!(is_temporary(".a.pack.arka-12-0-5.partial"));
        assert!(is_temporary(".a.pack.arka-0190abcd.partial"));
        assert!(!is_temporary("a.pack"));
        assert!(!is_temporary("a.partial"));
        let flight = InFlight::default();
        let key = ObjectKey::new(".arka/dedup/packs/ab/ab.pack").unwrap();
        {
            let _guard = flight.enter(&key);
            assert!(flight.covers(".arka/dedup/packs/ab/.ab.pack.arka-1-2-3.partial"));
            assert!(!flight.covers(".arka/dedup/packs/cd/.ab.pack.arka-1-2-3.partial"));
            assert!(!flight.covers(".arka/dedup/packs/ab/.ac.pack.arka-1-2-3.partial"));
        }
        assert!(!flight.covers(".arka/dedup/packs/ab/.ab.pack.arka-1-2-3.partial"));
    }

    #[test]
    fn ranges_are_exact() {
        let data: Vec<u8> = (0..100u8).collect();
        let read = |skip, len| {
            let mut out = Vec::new();
            let r = futures::executor::block_on(
                RangeReader::new(futures::io::Cursor::new(data.clone()), skip, len)
                    .read_to_end(&mut out),
            );
            r.map(|_| out)
        };
        assert_eq!(read(0, 10).unwrap(), (0..10u8).collect::<Vec<_>>());
        assert_eq!(read(95, 5).unwrap(), (95..100u8).collect::<Vec<_>>());
        assert_eq!(read(0, 0).unwrap(), Vec::<u8>::new());
        assert_eq!(
            read(95, 6).unwrap_err().kind(),
            io::ErrorKind::UnexpectedEof
        );
        assert_eq!(
            read(101, 1).unwrap_err().kind(),
            io::ErrorKind::UnexpectedEof
        );
        assert_eq!(
            parse_date("2026-11-29T10:00:00.000Z").unwrap().timestamp(),
            1_795_946_400
        );
        assert!(parse_date("nope").is_none());
    }
}
