//! Streaming read of the entries of a version, for restores (SDD §10.7).
//!
//! - [`ZipReader::open`] lists the archive and checks every entry name against *zip slip*:
//!   an absolute path, a drive (`C:`), a backslash, a `..` segment or a NUL byte, and a
//!   symbolic link whose target leaves the root, make the whole archive unsafe
//!   ([`EngineError::InvalidInput`]): a version written by Arka never has them (a backslash in
//!   a POSIX name is stored encoded, and decoded here). On Windows
//!   also a segment that the system would change or treat as a device
//!   ([`windows_unsafe_segment`]): a `:` (an alternate data stream), a trailing dot or space
//!   (dropped, so `a.` would overwrite `a`) and the reserved names (`CON`, `NUL`, `COM1`…).
//! - [`ZipReader::open_entry`] streams one entry (`AsyncRead`) from a dedicated blocking
//!   worker that keeps the archive open (the central directory is read once). The CRC is
//!   checked by the zip reader at the end of the entry: a damaged entry ends with an error.

use std::fs::File;
use std::io::{self, BufReader, Read};
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::mpsc as std_mpsc;
use std::task::{Context, Poll};

use bytes::Bytes;
use tokio::io::{AsyncRead, ReadBuf};
use tokio::sync::mpsc;
use zip::ZipArchive;
use zip::extra_fields::ExtraField;

use super::{CHUNK_SIZE, real_name, zip_read_err};
use crate::common::{EngineError, Result};

/// Unix file type bits of a symbolic link (`S_IFLNK`).
const S_IFLNK: u32 = 0o120_000;
/// Longest symbolic link target read from an archive.
const MAX_LINK: usize = 4096;
/// Chunks buffered between the worker and the reader.
const CHANNEL_DEPTH: usize = 4;

/// What an entry is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ZipEntryKind {
    File,
    Dir,
    /// A symbolic link that stays inside the root (relative target).
    Symlink {
        target: String,
    },
}

/// An entry of the archive, already checked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ZipEntry {
    pub index: usize,
    /// Safe relative path, `/`-separated, without a trailing slash (`files/a/b.txt`).
    pub path: String,
    pub kind: ZipEntryKind,
    /// Uncompressed size.
    pub size: u64,
    pub crc32: u32,
    /// Modification time, seconds since the Unix epoch (UTC).
    pub mtime: Option<i64>,
    /// Unix permissions (the 12 low bits).
    pub unix_mode: Option<u32>,
}

/// Checks the name of an entry and returns its safe relative form (see the module docs).
pub fn safe_relative_path(name: &str) -> Result<String> {
    let unsafe_name =
        |why: &str| EngineError::InvalidInput(format!("unsafe entry {name:?}: {why}"));
    if name.contains('\0') {
        return Err(unsafe_name("NUL byte"));
    }
    if name.contains('\\') {
        return Err(unsafe_name("backslash"));
    }
    if name.starts_with('/') {
        return Err(unsafe_name("absolute path"));
    }
    let bytes = name.as_bytes();
    if bytes.len() >= 2 && bytes[1] == b':' && bytes[0].is_ascii_alphabetic() {
        return Err(unsafe_name("drive path"));
    }
    let trimmed = name.strip_suffix('/').unwrap_or(name);
    let mut parts = Vec::new();
    for part in trimmed.split('/') {
        match part {
            "" | "." => {}
            ".." => return Err(unsafe_name("'..' segment")),
            p => {
                if cfg!(windows)
                    && let Some(why) = windows_unsafe_segment(p)
                {
                    return Err(unsafe_name(why));
                }
                parts.push(p);
            }
        }
    }
    if parts.is_empty() {
        return Err(unsafe_name("empty path"));
    }
    Ok(parts.join("/"))
}

/// Why Windows cannot write a path segment as it is (`None`: it can): a `:` anywhere (an
/// alternate data stream, or a drive), a trailing dot or space (Windows drops them, so the
/// file would land on another name) or a reserved device name, with or without an
/// extension (`CON`, `PRN`, `AUX`, `NUL`, `COM1`–`COM9`, `LPT1`–`LPT9`, `CONIN$`,
/// `CONOUT$`; also with the superscript digits `¹²³`). Checked on Windows only: on macOS and
/// Linux these are ordinary names.
#[must_use]
pub fn windows_unsafe_segment(segment: &str) -> Option<&'static str> {
    if segment.contains(':') {
        return Some("':' in a name (Windows)");
    }
    if segment.ends_with('.') || segment.ends_with(' ') {
        return Some("trailing dot or space (Windows)");
    }
    let stem = segment
        .split('.')
        .next()
        .unwrap_or(segment)
        .trim_end_matches(' ');
    let upper = stem.to_uppercase();
    let reserved = matches!(
        upper.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
    ) || ["COM", "LPT"].iter().any(|prefix| {
        upper.strip_prefix(prefix).is_some_and(|rest| {
            matches!(
                rest,
                "1" | "2"
                    | "3"
                    | "4"
                    | "5"
                    | "6"
                    | "7"
                    | "8"
                    | "9"
                    | "\u{b9}"
                    | "\u{b2}"
                    | "\u{b3}"
            )
        })
    });
    reserved.then_some("reserved device name (Windows)")
}

/// Whether a symbolic link at `link_path` (relative to the root) pointing to `target` stays
/// inside the root. Absolute targets never do.
#[must_use]
pub fn link_stays_inside(link_path: &str, target: &str) -> bool {
    if target.is_empty()
        || target.starts_with('/')
        || target.contains('\\')
        || target.contains('\0')
    {
        return false;
    }
    let bytes = target.as_bytes();
    if bytes.len() >= 2 && bytes[1] == b':' {
        return false;
    }
    // Resolve against the folder of the link.
    let mut stack: Vec<&str> = link_path.split('/').collect();
    stack.pop();
    for part in target.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                if stack.pop().is_none() {
                    return false;
                }
            }
            p => stack.push(p),
        }
    }
    true
}

/// Days since 1970-01-01 of a civil date (H. Hinnant).
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// The DOS date of an entry as Unix seconds (Arka writes it in UTC).
fn unix_from_dos(dt: zip::DateTime) -> Option<i64> {
    let (m, d) = (i64::from(dt.month()), i64::from(dt.day()));
    if !(1..=12).contains(&m) || !(1..=31).contains(&d) {
        return None;
    }
    let days = days_from_civil(i64::from(dt.year()), m, d);
    Some(
        days * 86_400
            + i64::from(dt.hour()) * 3600
            + i64::from(dt.minute()) * 60
            + i64::from(dt.second()),
    )
}

fn open_archive(path: &Path) -> Result<ZipArchive<BufReader<File>>> {
    let ctx = path.display().to_string();
    let file = File::open(path).map_err(|e| EngineError::from_io(&e, &ctx))?;
    ZipArchive::new(BufReader::new(file)).map_err(|e| zip_read_err(e, &ctx))
}

/// Lists and checks every entry (blocking).
pub fn list_entries(path: &Path) -> Result<Vec<ZipEntry>> {
    let mut archive = open_archive(path)?;
    list(&mut archive, path)
}

fn list(archive: &mut ZipArchive<BufReader<File>>, path: &Path) -> Result<Vec<ZipEntry>> {
    let ctx = path.display().to_string();
    let mut entries = Vec::with_capacity(archive.len());
    for index in 0..archive.len() {
        let mut file = archive.by_index(index).map_err(|e| zip_read_err(e, &ctx))?;
        let name = file.name().map_err(|e| zip_read_err(e, &ctx))?.into_owned();
        // The stored name is checked, not the real one: decoding only adds backslashes and
        // percent signs, ordinary characters of a POSIX name. On Windows, where a backslash
        // separates folders, the file keeps its encoded name.
        let mut safe = safe_relative_path(&name)?;
        if !cfg!(windows) {
            safe = real_name(safe, file.comment());
        }
        let mode = file.unix_mode();
        let is_link = mode.is_some_and(|m| m & 0o170_000 == S_IFLNK) || file.is_symlink();
        let mtime = file
            .extra_data_fields()
            .find_map(|f| match f {
                ExtraField::ExtendedTimestamp(ts) => ts.mod_time().map(i64::from),
                _ => None,
            })
            .or_else(|| file.last_modified().and_then(unix_from_dos));
        let kind = if file.is_dir() {
            ZipEntryKind::Dir
        } else if is_link {
            let mut target = Vec::new();
            (&mut file)
                .take(MAX_LINK as u64 + 1)
                .read_to_end(&mut target)
                .map_err(|e| EngineError::CorruptArchive(format!("{name}: {e}")))?;
            let target = String::from_utf8(target).map_err(|_| {
                EngineError::InvalidInput(format!(
                    "unsafe entry {name:?}: link target is not UTF-8"
                ))
            })?;
            if target.len() > MAX_LINK || !link_stays_inside(&safe, &target) {
                return Err(EngineError::InvalidInput(format!(
                    "unsafe entry {name:?}: link to {target:?} leaves the root"
                )));
            }
            ZipEntryKind::Symlink { target }
        } else {
            ZipEntryKind::File
        };
        entries.push(ZipEntry {
            index,
            path: safe,
            kind,
            size: file.size(),
            crc32: file.crc32(),
            mtime,
            unix_mode: mode.map(|m| m & 0o7777),
        });
    }
    Ok(entries)
}

enum Request {
    Read {
        index: usize,
        chunks: mpsc::Sender<io::Result<Bytes>>,
    },
}

/// An archive open for streaming its entries (see the module docs).
pub struct ZipReader {
    path: PathBuf,
    entries: Vec<ZipEntry>,
    requests: std_mpsc::Sender<Request>,
}

impl std::fmt::Debug for ZipReader {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ZipReader")
            .field("path", &self.path)
            .field("entries", &self.entries.len())
            .finish_non_exhaustive()
    }
}

impl ZipReader {
    /// Opens and checks the archive. The worker lives until the reader is dropped.
    pub async fn open(path: &Path) -> Result<Self> {
        let (requests, inbox) = std_mpsc::channel::<Request>();
        let (ready_tx, ready_rx) = tokio::sync::oneshot::channel();
        let owned = path.to_path_buf();
        tokio::task::spawn_blocking(move || {
            let mut archive = match open_archive(&owned) {
                Ok(a) => a,
                Err(e) => {
                    let _ = ready_tx.send(Err(e));
                    return;
                }
            };
            match list(&mut archive, &owned) {
                Ok(entries) => {
                    if ready_tx.send(Ok(entries)).is_err() {
                        return;
                    }
                }
                Err(e) => {
                    let _ = ready_tx.send(Err(e));
                    return;
                }
            }
            while let Ok(Request::Read { index, chunks }) = inbox.recv() {
                stream_entry(&mut archive, index, &chunks, &owned);
            }
        });
        let entries = ready_rx
            .await
            .map_err(|_| EngineError::Internal("zip worker stopped".to_owned()))??;
        Ok(Self {
            path: path.to_path_buf(),
            entries,
            requests,
        })
    }

    #[must_use]
    pub fn entries(&self) -> &[ZipEntry] {
        &self.entries
    }

    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Streams the content of entry `index`. Entries are served one after another: read
    /// (or drop) a reader before the next one makes progress.
    pub fn open_entry(&self, index: usize) -> Result<ZipEntryReader> {
        if index >= self.entries.len() {
            return Err(EngineError::NotFound(format!("zip entry #{index}")));
        }
        let (tx, rx) = mpsc::channel(CHANNEL_DEPTH);
        self.requests
            .send(Request::Read { index, chunks: tx })
            .map_err(|_| EngineError::Internal("zip worker stopped".to_owned()))?;
        Ok(ZipEntryReader {
            rx,
            current: Bytes::new(),
            done: false,
        })
    }
}

fn stream_entry(
    archive: &mut ZipArchive<BufReader<File>>,
    index: usize,
    chunks: &mpsc::Sender<io::Result<Bytes>>,
    path: &Path,
) {
    let mut file = match archive.by_index(index) {
        Ok(f) => f,
        Err(e) => {
            let e = zip_read_err(e, &path.display().to_string());
            let _ = chunks.blocking_send(Err(io::Error::new(
                io::ErrorKind::InvalidData,
                e.to_string(),
            )));
            return;
        }
    };
    let mut buf = vec![0u8; CHUNK_SIZE];
    loop {
        match file.read(&mut buf) {
            Ok(0) => return,
            Ok(n) => {
                if chunks
                    .blocking_send(Ok(Bytes::copy_from_slice(&buf[..n])))
                    .is_err()
                {
                    // The reader was dropped: stop streaming this entry.
                    return;
                }
            }
            Err(e) => {
                let _ = chunks.blocking_send(Err(e));
                return;
            }
        }
    }
}

/// The content of one entry (`tokio::io::AsyncRead`). A CRC mismatch or damaged data is an
/// `InvalidData` error.
#[derive(Debug)]
pub struct ZipEntryReader {
    rx: mpsc::Receiver<io::Result<Bytes>>,
    current: Bytes,
    done: bool,
}

impl AsyncRead for ZipEntryReader {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        loop {
            if !self.current.is_empty() {
                let n = self.current.len().min(buf.remaining());
                let chunk = self.current.split_to(n);
                buf.put_slice(&chunk);
                return Poll::Ready(Ok(()));
            }
            if self.done {
                return Poll::Ready(Ok(()));
            }
            match self.rx.poll_recv(cx) {
                Poll::Ready(Some(Ok(bytes))) => self.current = bytes,
                Poll::Ready(Some(Err(e))) => {
                    self.done = true;
                    return Poll::Ready(Err(e));
                }
                Poll::Ready(None) => self.done = true,
                Poll::Pending => return Poll::Pending,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    use tokio::io::AsyncReadExt;
    use zip::write::SimpleFileOptions;

    use super::*;
    use crate::archive::{ArchiveOptions, EntryMeta, ZipBuilder};

    #[test]
    fn entry_names_are_checked() {
        assert_eq!(
            safe_relative_path("files/a/b.txt").unwrap(),
            "files/a/b.txt"
        );
        assert_eq!(safe_relative_path("files/dir/").unwrap(), "files/dir");
        assert_eq!(safe_relative_path("./files//x").unwrap(), "files/x");
        for bad in [
            "/etc/passwd",
            "../evil",
            "files/../../evil",
            "files/..",
            "C:/Windows/x",
            "c:evil",
            "files\\..\\evil",
            "a\0b",
            "",
            "./",
        ] {
            assert!(safe_relative_path(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn names_windows_cannot_write_are_spotted() {
        for bad in [
            "a:b.txt",
            "file.txt:stream",
            "dir.",
            "name ",
            "CON",
            "con.txt",
            "Nul",
            "nul.tar.gz",
            "COM1",
            "lpt9.log",
            "COM\u{b9}",
            "CONOUT$",
            "aux .txt",
        ] {
            assert!(windows_unsafe_segment(bad).is_some(), "{bad:?}");
        }
        for good in [
            "a.txt",
            ".env",
            "console.log",
            "COM10",
            "LPT",
            "nul_device",
            "CONFIG",
            "a b",
            "x.y.z",
        ] {
            assert_eq!(windows_unsafe_segment(good), None, "{good:?}");
        }
        // Rejected when extracting on Windows; ordinary names elsewhere.
        assert_eq!(safe_relative_path("files/CON/a:b.").is_err(), cfg!(windows));
    }

    #[test]
    fn links_must_stay_inside_the_root() {
        assert!(link_stays_inside("files/a/link", "b.txt"));
        assert!(link_stays_inside("files/a/link", "../b/c"));
        assert!(link_stays_inside("files/a/link", "../../x"));
        assert!(!link_stays_inside("files/a/link", "../../../etc/passwd"));
        assert!(!link_stays_inside("link", "../x"));
        assert!(!link_stays_inside("files/link", "/etc/passwd"));
        assert!(!link_stays_inside("files/link", "C:/x"));
        assert!(!link_stays_inside("files/link", ""));
    }

    #[test]
    fn dos_dates_round_trip() {
        let dt = zip::DateTime::from_date_and_time(2026, 11, 26, 3, 15, 30).unwrap();
        // 2026-11-26T03:15:30Z
        assert_eq!(unix_from_dos(dt), Some(1_795_662_930));
    }

    fn malicious(name: &str, f: impl FnOnce(&mut zip::ZipWriter<File>)) -> PathBuf {
        let dir = tempfile::tempdir().unwrap().keep();
        let path = dir.join(format!("{name}.zip"));
        let mut w = zip::ZipWriter::new(File::create(&path).unwrap());
        w.start_file("manifest.json", SimpleFileOptions::default())
            .unwrap();
        w.write_all(b"{}").unwrap();
        f(&mut w);
        w.finish().unwrap();
        path
    }

    #[tokio::test]
    async fn zip_slip_archives_are_refused() {
        let cases = [
            malicious("dotdot", |w| {
                w.start_file("files/../../evil.sh", SimpleFileOptions::default())
                    .unwrap();
                w.write_all(b"x").unwrap();
            }),
            malicious("absolute", |w| {
                w.start_file("/tmp/evil.sh", SimpleFileOptions::default())
                    .unwrap();
                w.write_all(b"x").unwrap();
            }),
            malicious("backslash", |w| {
                w.start_file("files\\..\\..\\evil", SimpleFileOptions::default())
                    .unwrap();
                w.write_all(b"x").unwrap();
            }),
            malicious("link_out", |w| {
                w.add_symlink("files/link", "../../../etc", SimpleFileOptions::default())
                    .unwrap();
            }),
            malicious("link_abs", |w| {
                w.add_symlink("files/link", "/etc/passwd", SimpleFileOptions::default())
                    .unwrap();
            }),
        ];
        for path in cases {
            let err = ZipReader::open(&path).await.unwrap_err();
            assert!(
                matches!(&err, EngineError::InvalidInput(m) if m.contains("unsafe entry")),
                "{}: {err:?}",
                path.display()
            );
            assert!(list_entries(&path).is_err());
        }
        // A link inside the root is fine.
        let ok = malicious("link_in", |w| {
            w.add_symlink("files/a/link", "../b.txt", SimpleFileOptions::default())
                .unwrap();
        });
        let reader = ZipReader::open(&ok).await.unwrap();
        assert_eq!(
            reader.entries()[1].kind,
            ZipEntryKind::Symlink {
                target: "../b.txt".into()
            }
        );
    }

    #[tokio::test]
    async fn streams_entries_with_metadata() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("v.zip");
        let mut b = ZipBuilder::create(&path, ArchiveOptions::default()).unwrap();
        let big: Vec<u8> = (0..700_000u32).map(|i| (i % 251) as u8).collect();
        b.add_reader(
            "files/big.bin",
            &mut &big[..],
            EntryMeta {
                mtime: Some(1_700_000_000),
                unix_mode: Some(0o640),
                size_hint: Some(big.len() as u64),
            },
        )
        .unwrap();
        b.add_directory("files/empty/", EntryMeta::default())
            .unwrap();
        b.add_bytes("manifest.json", b"{}").unwrap();
        b.finish().unwrap();

        let reader = ZipReader::open(&path).await.unwrap();
        let entries = reader.entries().to_vec();
        assert_eq!(entries.len(), 3);
        let file = &entries[0];
        assert_eq!(file.path, "files/big.bin");
        assert_eq!(file.kind, ZipEntryKind::File);
        assert_eq!(file.size, big.len() as u64);
        assert_eq!(file.mtime, Some(1_700_000_000));
        assert_eq!(file.unix_mode, Some(0o640));
        assert_eq!(entries[1].kind, ZipEntryKind::Dir);
        assert_eq!(entries[1].path, "files/empty");
        // Two entries read one after the other through the same worker.
        let mut out = Vec::new();
        reader
            .open_entry(0)
            .unwrap()
            .read_to_end(&mut out)
            .await
            .unwrap();
        assert_eq!(out, big);
        let mut manifest = Vec::new();
        reader
            .open_entry(2)
            .unwrap()
            .read_to_end(&mut manifest)
            .await
            .unwrap();
        assert_eq!(manifest, b"{}");
        // A reader dropped half way does not block the next one.
        let mut partial = reader.open_entry(0).unwrap();
        let mut first = [0u8; 10];
        partial.read_exact(&mut first).await.unwrap();
        drop(partial);
        let mut again = Vec::new();
        reader
            .open_entry(2)
            .unwrap()
            .read_to_end(&mut again)
            .await
            .unwrap();
        assert_eq!(again, b"{}");
        assert!(reader.open_entry(9).is_err());
    }

    #[tokio::test]
    async fn corrupt_data_fails_the_entry() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("v.zip");
        let mut b = ZipBuilder::create(
            &path,
            ArchiveOptions {
                method: crate::archive::CompressionMethod::Stored,
                level: None,
            },
        )
        .unwrap();
        b.add_bytes("files/a.txt", &[b'A'; 4096]).unwrap();
        b.finish().unwrap();
        // Flip a byte of the stored data (after the local header).
        let mut raw = std::fs::read(&path).unwrap();
        let pos = raw.windows(16).position(|w| w == [b'A'; 16]).unwrap();
        raw[pos + 100] = b'B';
        std::fs::write(&path, raw).unwrap();
        let reader = ZipReader::open(&path).await.unwrap();
        let mut out = Vec::new();
        let err = reader
            .open_entry(0)
            .unwrap()
            .read_to_end(&mut out)
            .await
            .unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidData, "{err}");
    }
}
