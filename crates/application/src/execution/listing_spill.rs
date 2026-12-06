//! The listing of a files source, spilled to a temporary row file of the staging area
//! (issue #57): the pipeline never keeps a `Vec<RemoteEntry>` with the whole tree.
//!
//! The file is written while the source is walked and read back in bounded batches, once to
//! prepare the copy (bytes to read, change detection) and once to build the zip or the tree.
//! It lives in `staging/<run>/` and [`crate::ports::StagingArea::cleanup`] removes it on
//! success, failure and cancellation. The format is private to this module (a
//! length-prefixed row per entry), so no schema of the index is touched.
//!
//! `spawn_blocking` is not needed here: the writes and reads are sequential and already
//! async through the staging port; the CPU work is a few field encodings per entry.

use std::collections::VecDeque;

use arka_time::Timestamp;
use futures::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

use crate::dto::EntryKind;
use crate::ports::{FileStat, RemoteEntry, StoreError};

/// Name of the temporary listing in `staging/<run>/`.
pub(crate) const LISTING_STAGING_NAME: &str = "listing.rows";
/// Entries written to the spill at once (and read back at once).
pub(crate) const LISTING_BATCH: usize = 1024;

/// Writes the listing of a files source to a row file.
pub(crate) struct ListingSpillWriter {
    inner: Box<dyn AsyncWrite + Unpin + Send>,
    buffer: Vec<u8>,
    entries: u64,
    finished: bool,
}

impl ListingSpillWriter {
    /// `inner` is `staging/<run>/listing.rows` opened for writing.
    pub(crate) fn new(inner: Box<dyn AsyncWrite + Unpin + Send>) -> Self {
        Self {
            inner,
            buffer: Vec::with_capacity(LISTING_BATCH * 128),
            entries: 0,
            finished: false,
        }
    }

    /// Appends entries (they keep their listing order).
    pub(crate) async fn add(&mut self, entries: &[RemoteEntry]) -> Result<(), StoreError> {
        for entry in entries {
            encode(&mut self.buffer, entry);
            self.entries = self.entries.saturating_add(1);
        }
        if self.buffer.len() >= 64 * 1024 {
            self.flush_buffer().await?;
        }
        Ok(())
    }

    /// Writes what is left and closes the file. Returns how many entries it holds.
    pub(crate) async fn finish(mut self) -> Result<u64, StoreError> {
        self.flush_buffer().await?;
        self.inner
            .close()
            .await
            .map_err(|e| StoreError::Io(format!("listing: {e}")))?;
        self.finished = true;
        Ok(self.entries)
    }

    async fn flush_buffer(&mut self) -> Result<(), StoreError> {
        if self.buffer.is_empty() {
            return Ok(());
        }
        self.inner
            .write_all(&self.buffer)
            .await
            .map_err(|e| StoreError::Io(format!("listing: {e}")))?;
        self.buffer.clear();
        Ok(())
    }
}

impl Drop for ListingSpillWriter {
    fn drop(&mut self) {
        // A writer dropped without `finish` (cancellation, internal error) is discarded by
        // `Cleanup` with the rest of the staging folder.
        if !self.finished {
            tracing::debug!("listing spill dropped before it was finished");
        }
    }
}

/// Reads back a spilled listing in bounded batches.
pub(crate) struct ListingSpillReader {
    inner: Box<dyn AsyncRead + Unpin + Send>,
    /// Rows already read but not returned yet (at most one batch).
    pending: VecDeque<RemoteEntry>,
    done: bool,
}

impl ListingSpillReader {
    pub(crate) fn new(inner: Box<dyn AsyncRead + Unpin + Send>) -> Self {
        Self {
            inner,
            pending: VecDeque::new(),
            done: false,
        }
    }

    /// The next `max` entries, or `None` at the end.
    pub(crate) async fn next_batch(
        &mut self,
        max: usize,
    ) -> Result<Option<Vec<RemoteEntry>>, StoreError> {
        if let Some(entry) = self.pending.pop_front() {
            let mut batch = Vec::with_capacity(max.min(self.pending.len() + 1));
            batch.push(entry);
            while batch.len() < max {
                match self.pending.pop_front() {
                    Some(entry) => batch.push(entry),
                    None => break,
                }
            }
            return Ok(Some(batch));
        }
        if self.done {
            return Ok(None);
        }
        let mut count = 0usize;
        while count < max {
            match read_row(&mut *self.inner).await? {
                Some(entry) => {
                    self.pending.push_back(entry);
                    count += 1;
                }
                None => {
                    self.done = true;
                    break;
                }
            }
        }
        if self.pending.is_empty() {
            return Ok(None);
        }
        Ok(Some(self.pending.drain(..).collect()))
    }
}

// --- Row encoding ---------------------------------------------------------------------------

fn put_u8(out: &mut Vec<u8>, value: u8) {
    out.push(value);
}

fn put_u32(out: &mut Vec<u8>, value: u32) {
    out.extend_from_slice(&value.to_le_bytes());
}

fn put_u64(out: &mut Vec<u8>, value: u64) {
    out.extend_from_slice(&value.to_le_bytes());
}

fn put_i64(out: &mut Vec<u8>, value: i64) {
    out.extend_from_slice(&value.to_le_bytes());
}

fn put_str(out: &mut Vec<u8>, value: &str) {
    let len = u32::try_from(value.len()).unwrap_or(u32::MAX);
    put_u32(out, len);
    out.extend_from_slice(value.as_bytes());
}

fn put_opt_str(out: &mut Vec<u8>, value: Option<&str>) {
    match value {
        Some(value) => {
            put_u8(out, 1);
            put_str(out, value);
        }
        None => put_u8(out, 0),
    }
}

fn put_opt_u32(out: &mut Vec<u8>, value: Option<u32>) {
    match value {
        Some(value) => {
            put_u8(out, 1);
            put_u32(out, value);
        }
        None => put_u8(out, 0),
    }
}

fn put_opt_u64(out: &mut Vec<u8>, value: Option<u64>) {
    match value {
        Some(value) => {
            put_u8(out, 1);
            put_u64(out, value);
        }
        None => put_u8(out, 0),
    }
}

fn put_opt_date(out: &mut Vec<u8>, value: Option<Timestamp>) {
    match value {
        Some(value) => {
            put_u8(out, 1);
            // Floor seconds and a fraction in 0..1e9 (`as_second` truncates toward zero and
            // `subsec_nanosecond` is negative before 1970).
            let nanos = value.as_nanosecond();
            put_i64(
                out,
                i64::try_from(nanos.div_euclid(1_000_000_000)).unwrap_or(i64::MIN),
            );
            put_u32(
                out,
                u32::try_from(nanos.rem_euclid(1_000_000_000)).unwrap_or(0),
            );
        }
        None => put_u8(out, 0),
    }
}

fn encode(out: &mut Vec<u8>, entry: &RemoteEntry) {
    let start = out.len();
    put_u32(out, 0); // room for the row length
    put_str(out, &entry.path);
    put_str(out, &entry.relative);
    put_u8(
        out,
        match entry.kind {
            EntryKind::File => 0,
            EntryKind::Directory => 1,
            EntryKind::Symlink => 2,
        },
    );
    put_u64(out, entry.size);
    put_opt_date(out, entry.modified);
    put_opt_u32(out, entry.mode);
    put_opt_date(out, entry.stat.accessed);
    put_opt_date(out, entry.stat.changed);
    put_opt_date(out, entry.stat.created);
    put_opt_u32(out, entry.stat.uid);
    put_opt_u32(out, entry.stat.gid);
    put_opt_str(out, entry.stat.owner.as_deref());
    put_opt_str(out, entry.stat.group.as_deref());
    put_opt_str(out, entry.stat.symlink_target.as_deref());
    put_opt_u32(out, entry.stat.mode);
    put_opt_u64(out, entry.stat.inode);
    put_opt_u64(out, entry.stat.device);
    let len = u32::try_from(out.len().saturating_sub(start + 4)).unwrap_or(u32::MAX);
    out[start..start + 4].copy_from_slice(&len.to_le_bytes());
}

fn take<'a>(data: &'a [u8], at: &mut usize, n: usize) -> Result<&'a [u8], StoreError> {
    let end = at
        .checked_add(n)
        .ok_or_else(|| StoreError::Io("listing: row is too large".into()))?;
    if end > data.len() {
        return Err(StoreError::Io("listing: truncated row".into()));
    }
    let slice = &data[*at..end];
    *at = end;
    Ok(slice)
}

fn get_u8(data: &[u8], at: &mut usize) -> Result<u8, StoreError> {
    Ok(take(data, at, 1)?[0])
}

fn get_u32(data: &[u8], at: &mut usize) -> Result<u32, StoreError> {
    let bytes = take(data, at, 4)?;
    Ok(u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
}

fn get_u64(data: &[u8], at: &mut usize) -> Result<u64, StoreError> {
    let bytes = take(data, at, 8)?;
    let mut out = [0u8; 8];
    out.copy_from_slice(bytes);
    Ok(u64::from_le_bytes(out))
}

fn get_i64(data: &[u8], at: &mut usize) -> Result<i64, StoreError> {
    Ok(get_u64(data, at)? as i64)
}

fn get_str(data: &[u8], at: &mut usize) -> Result<String, StoreError> {
    let len = usize::try_from(get_u32(data, at)?)
        .map_err(|_| StoreError::Io("listing: bad string length".into()))?;
    let bytes = take(data, at, len)?;
    String::from_utf8(bytes.to_vec()).map_err(|e| StoreError::Io(format!("listing: {e}")))
}

fn get_opt_str(data: &[u8], at: &mut usize) -> Result<Option<String>, StoreError> {
    match get_u8(data, at)? {
        1 => Ok(Some(get_str(data, at)?)),
        0 => Ok(None),
        _ => Err(StoreError::Io("listing: bad option tag".into())),
    }
}

fn get_opt_u32(data: &[u8], at: &mut usize) -> Result<Option<u32>, StoreError> {
    match get_u8(data, at)? {
        1 => Ok(Some(get_u32(data, at)?)),
        0 => Ok(None),
        _ => Err(StoreError::Io("listing: bad option tag".into())),
    }
}

fn get_opt_u64(data: &[u8], at: &mut usize) -> Result<Option<u64>, StoreError> {
    match get_u8(data, at)? {
        1 => Ok(Some(get_u64(data, at)?)),
        0 => Ok(None),
        _ => Err(StoreError::Io("listing: bad option tag".into())),
    }
}

fn get_opt_date(data: &[u8], at: &mut usize) -> Result<Option<Timestamp>, StoreError> {
    match get_u8(data, at)? {
        1 => {
            let secs = get_i64(data, at)?;
            let nanos = get_u32(data, at)?;
            arka_time::from_unix(secs, i32::try_from(nanos).unwrap_or(0))
                .map(Some)
                .ok_or_else(|| StoreError::Io("listing: bad date".into()))
        }
        0 => Ok(None),
        _ => Err(StoreError::Io("listing: bad option tag".into())),
    }
}

fn decode(data: &[u8]) -> Result<RemoteEntry, StoreError> {
    let mut at = 0usize;
    let path = get_str(data, &mut at)?;
    let relative = get_str(data, &mut at)?;
    let kind = match get_u8(data, &mut at)? {
        0 => EntryKind::File,
        1 => EntryKind::Directory,
        2 => EntryKind::Symlink,
        _ => return Err(StoreError::Io("listing: bad entry kind".into())),
    };
    let size = get_u64(data, &mut at)?;
    let modified = get_opt_date(data, &mut at)?;
    let mode = get_opt_u32(data, &mut at)?;
    let stat = FileStat {
        accessed: get_opt_date(data, &mut at)?,
        changed: get_opt_date(data, &mut at)?,
        created: get_opt_date(data, &mut at)?,
        uid: get_opt_u32(data, &mut at)?,
        gid: get_opt_u32(data, &mut at)?,
        owner: get_opt_str(data, &mut at)?,
        group: get_opt_str(data, &mut at)?,
        symlink_target: get_opt_str(data, &mut at)?,
        mode: get_opt_u32(data, &mut at)?,
        inode: get_opt_u64(data, &mut at)?,
        device: get_opt_u64(data, &mut at)?,
    };
    Ok(RemoteEntry {
        path,
        relative,
        kind,
        size,
        modified,
        mode,
        stat,
    })
}

async fn read_row(
    reader: &mut (dyn AsyncRead + Unpin + Send),
) -> Result<Option<RemoteEntry>, StoreError> {
    let mut len = [0u8; 4];
    // A clean EOF at the boundary of a row is the end of the listing.
    let mut read = 0usize;
    while read < len.len() {
        match reader.read(&mut len[read..]).await {
            Ok(0) if read == 0 => return Ok(None),
            Ok(0) => return Err(StoreError::Io("listing: truncated row length".into())),
            Ok(n) => read += n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(e) => return Err(StoreError::Io(format!("listing: {e}"))),
        }
    }
    let len = u32::from_le_bytes(len) as usize;
    if len > 64 * 1024 * 1024 {
        return Err(StoreError::Io("listing: row is too large".into()));
    }
    let mut row = vec![0u8; len];
    reader
        .read_exact(&mut row)
        .await
        .map_err(|e| StoreError::Io(format!("listing: {e}")))?;
    decode(&row).map(Some)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_before_1970_keep_their_fraction() {
        for at in [
            arka_time::from_unix(-2, 500_000_000).unwrap(),
            arka_time::from_unix(-1, 0).unwrap(),
            arka_time::from_unix(1_700_000_001, 123).unwrap(),
        ] {
            let mut out = Vec::new();
            put_opt_date(&mut out, Some(at));
            let mut pos = 0;
            assert_eq!(get_opt_date(&out, &mut pos).unwrap(), Some(at));
        }
    }
    use crate::ports::FileStat;

    fn entry(index: usize) -> RemoteEntry {
        RemoteEntry {
            path: format!("/srv/root/dir{}/file-{index}.txt", index % 7),
            relative: format!("dir{}/file-{index}.txt", index % 7),
            kind: if index.is_multiple_of(11) {
                EntryKind::Directory
            } else if index.is_multiple_of(13) {
                EntryKind::Symlink
            } else {
                EntryKind::File
            },
            size: u64::try_from(index).unwrap_or(0) * 3,
            modified: arka_time::from_unix(1_700_000_000 + i64::try_from(index).unwrap_or(0), 0),
            mode: Some(0o644),
            stat: FileStat {
                accessed: None,
                changed: arka_time::from_unix(1_700_000_001, 123),
                created: None,
                uid: Some(501),
                gid: Some(20),
                owner: Some("ana".into()),
                group: Some("staff".into()),
                symlink_target: index.is_multiple_of(13).then(|| "target.txt".into()),
                mode: Some(0o600),
                inode: Some(u64::try_from(index).unwrap_or(0)),
                device: Some(7),
            },
        }
    }

    #[test]
    fn rows_round_trip() {
        let rows: Vec<RemoteEntry> = (0..LISTING_BATCH * 2 + 7).map(entry).collect();
        let mut bytes = Vec::new();
        for row in &rows {
            encode(&mut bytes, row);
        }
        let mut at = 0usize;
        let mut decoded = Vec::new();
        while at < bytes.len() {
            let len = u32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]])
                as usize;
            at += 4;
            decoded.push(decode(&bytes[at..at + len]).unwrap());
            at += len;
        }
        assert_eq!(decoded, rows);
    }
}
