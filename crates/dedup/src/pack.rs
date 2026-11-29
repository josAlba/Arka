//! Packs (format §5): chunks one after another, each a zstd frame or raw bytes, with the
//! table of the pack at the end.
//!
//! ```text
//! header  "ARKAPACK" · version u8 = 1 · [0; 3] · key_id [8] · repo_id [16]   (36 bytes)
//! blobs   one after another, no padding
//! table   count × 48-byte entries · count u32 · table_len u32 · "ARKAEND1"
//! ```
//!
//! The pack id is the SHA-256 of the file **as stored**: [`PackWriter::finish`] gives the
//! SHA-256 of the plaintext pack, which is its id only when the destination does not
//! encrypt (otherwise the caller hashes the encrypted file).

use std::collections::HashSet;
use std::io::{self, Read, Seek, SeekFrom, Write};

use sha2::{Digest, Sha256};
use zstd::zstd_safe;

use crate::chunker::MAX;
use crate::keys::{ChunkId, KeyId, Keys};
use crate::{DedupError, Result};

/// Magic at the start of a pack.
pub const MAGIC: &[u8; 8] = b"ARKAPACK";
/// Magic at the end of a pack.
pub const END_MAGIC: &[u8; 8] = b"ARKAEND1";
/// Version byte of format 1.
pub const VERSION: u8 = 1;
/// Length of the header.
pub const HEADER_LEN: usize = 36;
/// Length of one table entry.
pub const ENTRY_LEN: usize = 48;
/// Length of the trailer after the entries (`count`, `table_len`, magic).
pub const TRAILER_LEN: usize = 16;
/// A pack is closed once it reaches this size.
pub const TARGET_SIZE: u64 = 32 * 1024 * 1024;
/// A pack never exceeds this size.
pub const MAX_SIZE: u64 = 64 * 1024 * 1024;
/// zstd level of the blobs.
pub const ZSTD_LEVEL: i32 = 3;
/// A compressed blob is kept only if it saves at least this percentage.
pub const MIN_SAVING_PERCENT: u64 = 3;

/// `kind` of a chunk of file data (the only kind of format 1).
pub const KIND_FILE_DATA: u8 = 1;
/// `flags` bit 0: the blob is a zstd frame.
pub const FLAG_ZSTD: u8 = 1;

const ZSTD_FRAME_MAGIC: [u8; 4] = [0x28, 0xB5, 0x2F, 0xFD];

/// One entry of a pack table (also of an index segment).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PackEntry {
    /// Id of the chunk.
    pub id: ChunkId,
    /// [`KIND_FILE_DATA`].
    pub kind: u8,
    /// [`FLAG_ZSTD`] or 0.
    pub flags: u8,
    /// Position of the blob from the start of the (decrypted) pack.
    pub offset: u32,
    /// Bytes of the blob in the pack.
    pub stored_len: u32,
    /// Bytes of the chunk uncompressed.
    pub raw_len: u32,
}

impl PackEntry {
    /// Whether the blob is a zstd frame.
    pub fn is_compressed(&self) -> bool {
        self.flags & FLAG_ZSTD != 0
    }

    /// End of the blob in the pack.
    pub fn end(&self) -> u64 {
        u64::from(self.offset) + u64::from(self.stored_len)
    }

    /// The 48 bytes of the entry.
    pub fn encode(&self, out: &mut Vec<u8>) {
        out.extend_from_slice(&self.id.0);
        out.push(self.kind);
        out.push(self.flags);
        out.extend_from_slice(&[0, 0]);
        out.extend_from_slice(&self.offset.to_le_bytes());
        out.extend_from_slice(&self.stored_len.to_le_bytes());
        out.extend_from_slice(&self.raw_len.to_le_bytes());
    }

    /// An entry from its 48 bytes, checking every field that can be checked alone.
    pub fn decode(bytes: &[u8], what: &'static str) -> Result<Self> {
        if bytes.len() != ENTRY_LEN {
            return Err(DedupError::corrupt(what, "short entry"));
        }
        let id = ChunkId::from_slice(&bytes[..32])
            .ok_or_else(|| DedupError::corrupt(what, "short entry"))?;
        let entry = Self {
            id,
            kind: bytes[32],
            flags: bytes[33],
            offset: le_u32(&bytes[36..40]),
            stored_len: le_u32(&bytes[40..44]),
            raw_len: le_u32(&bytes[44..48]),
        };
        if bytes[34] != 0 || bytes[35] != 0 {
            return Err(DedupError::corrupt(
                what,
                "reserved bytes of an entry are not zero",
            ));
        }
        if entry.kind != KIND_FILE_DATA {
            return Err(DedupError::corrupt(
                what,
                format!("unknown chunk kind {}", entry.kind),
            ));
        }
        if entry.flags & !FLAG_ZSTD != 0 {
            return Err(DedupError::corrupt(
                what,
                format!("unknown flags {:#04x}", entry.flags),
            ));
        }
        if entry.raw_len == 0 || entry.raw_len as usize > MAX {
            return Err(DedupError::corrupt(
                what,
                format!("chunk of {} bytes", entry.raw_len),
            ));
        }
        if entry.stored_len == 0 {
            return Err(DedupError::corrupt(what, "empty blob"));
        }
        if !entry.is_compressed() && entry.stored_len != entry.raw_len {
            return Err(DedupError::corrupt(
                what,
                "a raw blob whose length is not the chunk's",
            ));
        }
        if u64::from(entry.offset) < HEADER_LEN as u64 {
            return Err(DedupError::corrupt(what, "a blob inside the header"));
        }
        Ok(entry)
    }
}

/// Checks that the blobs of a table are laid out one after another from the end of the
/// header to `data_end` (exclusive), with no gap and no overlap.
pub fn check_layout(entries: &[PackEntry], data_end: u64, what: &'static str) -> Result<()> {
    let mut expected = HEADER_LEN as u64;
    for e in entries {
        if u64::from(e.offset) != expected {
            return Err(DedupError::corrupt(
                what,
                format!("blob of {} at {} instead of {expected}", e.id, e.offset),
            ));
        }
        expected = e.end();
    }
    if expected != data_end {
        return Err(DedupError::corrupt(
            what,
            format!("blobs end at {expected}, the table starts at {data_end}"),
        ));
    }
    Ok(())
}

pub(crate) fn le_u32(bytes: &[u8]) -> u32 {
    let mut b = [0u8; 4];
    b.copy_from_slice(&bytes[..4]);
    u32::from_le_bytes(b)
}

pub(crate) fn le_u64(bytes: &[u8]) -> u64 {
    let mut b = [0u8; 8];
    b.copy_from_slice(&bytes[..8]);
    u64::from_le_bytes(b)
}

/// The header of a pack.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PackHeader {
    /// Epoch of the key of its chunks.
    pub key_id: KeyId,
    /// `repo_id` of the repository.
    pub repo_id: [u8; 16],
}

impl PackHeader {
    fn encode(&self) -> [u8; HEADER_LEN] {
        let mut out = [0u8; HEADER_LEN];
        out[..8].copy_from_slice(MAGIC);
        out[8] = VERSION;
        out[12..20].copy_from_slice(&self.key_id.0);
        out[20..36].copy_from_slice(&self.repo_id);
        out
    }

    fn decode(bytes: &[u8; HEADER_LEN]) -> Result<Self> {
        if &bytes[..8] != MAGIC {
            return Err(DedupError::corrupt("pack", "not a pack (magic)"));
        }
        if bytes[8] != VERSION {
            return Err(DedupError::unsupported(
                "pack",
                format!("version {}", bytes[8]),
            ));
        }
        if bytes[9..12] != [0, 0, 0] {
            return Err(DedupError::corrupt("pack", "reserved header bytes"));
        }
        let mut key_id = [0u8; 8];
        key_id.copy_from_slice(&bytes[12..20]);
        let mut repo_id = [0u8; 16];
        repo_id.copy_from_slice(&bytes[20..36]);
        Ok(Self {
            key_id: KeyId(key_id),
            repo_id,
        })
    }
}

/// A chunk prepared for a pack: compressed (if it saves ≥ 3 %) or raw.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Blob {
    /// [`FLAG_ZSTD`] or 0.
    pub flags: u8,
    /// The bytes that go into the pack.
    pub bytes: Vec<u8>,
    /// Length of the chunk.
    pub raw_len: u32,
}

/// Compresses chunks into blobs (reuse one per thread: it keeps a zstd context).
pub struct BlobCompressor {
    zstd: zstd::bulk::Compressor<'static>,
}

impl BlobCompressor {
    /// A compressor at [`ZSTD_LEVEL`] with the frame checksum and content size on.
    pub fn new() -> Result<Self> {
        let mut zstd = zstd::bulk::Compressor::new(ZSTD_LEVEL)?;
        zstd.set_parameter(zstd_safe::CParameter::ChecksumFlag(true))?;
        zstd.set_parameter(zstd_safe::CParameter::ContentSizeFlag(true))?;
        Ok(Self { zstd })
    }

    /// The blob of a chunk.
    pub fn blob(&mut self, raw: &[u8]) -> Result<Blob> {
        let raw_len = chunk_len(raw.len())?;
        let compressed = self.zstd.compress(raw)?;
        let keep =
            (compressed.len() as u64) * 100 <= (raw.len() as u64) * (100 - MIN_SAVING_PERCENT);
        Ok(if keep {
            Blob {
                flags: FLAG_ZSTD,
                bytes: compressed,
                raw_len,
            }
        } else {
            Blob {
                flags: 0,
                bytes: raw.to_vec(),
                raw_len,
            }
        })
    }
}

fn chunk_len(len: usize) -> Result<u32> {
    if len == 0 || len > MAX {
        return Err(DedupError::Invalid(format!("a chunk of {len} bytes")));
    }
    u32::try_from(len).map_err(|_| DedupError::Invalid(format!("a chunk of {len} bytes")))
}

/// The bytes of a chunk from its blob: decompresses a zstd frame (which checks its own
/// checksum) and checks the length. Does **not** check the HMAC (see [`Keys::verify`]).
pub fn decode_blob(entry: &PackEntry, blob: &[u8]) -> Result<Vec<u8>> {
    const WHAT: &str = "chunk";
    if blob.len() != entry.stored_len as usize {
        return Err(DedupError::corrupt(WHAT, "blob of the wrong length"));
    }
    if !entry.is_compressed() {
        return Ok(blob.to_vec());
    }
    if blob.len() < 6 || blob[..4] != ZSTD_FRAME_MAGIC {
        return Err(DedupError::corrupt(WHAT, "not a zstd frame"));
    }
    if blob[4] & 0x04 == 0 {
        return Err(DedupError::corrupt(WHAT, "zstd frame without checksum"));
    }
    match zstd_safe::find_frame_compressed_size(blob) {
        Ok(n) if n == blob.len() => {}
        _ => return Err(DedupError::corrupt(WHAT, "not exactly one zstd frame")),
    }
    match zstd_safe::get_frame_content_size(blob) {
        Ok(Some(n)) if n == u64::from(entry.raw_len) => {}
        _ => return Err(DedupError::corrupt(WHAT, "zstd content size mismatch")),
    }
    let raw = zstd::bulk::decompress(blob, entry.raw_len as usize)
        .map_err(|e| DedupError::corrupt(WHAT, format!("zstd: {e}")))?;
    if raw.len() != entry.raw_len as usize {
        return Err(DedupError::corrupt(
            WHAT,
            "decompressed to the wrong length",
        ));
    }
    Ok(raw)
}

/// What a closed pack is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackSummary {
    /// Its table.
    pub entries: Vec<PackEntry>,
    /// Bytes of the (plaintext) pack.
    pub size: u64,
    /// SHA-256 of the plaintext pack: its [`crate::PackId`] when stored unencrypted.
    pub sha256: [u8; 32],
}

/// Writes a pack to `out` (a file of the staging). Blobs are written as they come; the
/// table goes at the end in [`PackWriter::finish`].
pub struct PackWriter<W: Write> {
    out: W,
    hasher: Sha256,
    entries: Vec<PackEntry>,
    ids: HashSet<ChunkId>,
    size: u64,
}

impl<W: Write> PackWriter<W> {
    /// Starts a pack (writes its header).
    pub fn new(mut out: W, header: PackHeader) -> Result<Self> {
        let bytes = header.encode();
        out.write_all(&bytes)?;
        let mut hasher = Sha256::new();
        hasher.update(bytes);
        Ok(Self {
            out,
            hasher,
            entries: Vec::new(),
            ids: HashSet::new(),
            size: HEADER_LEN as u64,
        })
    }

    /// Bytes written so far, without the table.
    pub fn size(&self) -> u64 {
        self.size
    }

    /// Size of the pack if it were closed now.
    pub fn closed_size(&self) -> u64 {
        self.size + (self.entries.len() * ENTRY_LEN + TRAILER_LEN) as u64
    }

    /// Whether the pack holds no chunk.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Whether the pack reached [`TARGET_SIZE`] and should be closed.
    pub fn is_full(&self) -> bool {
        self.closed_size() >= TARGET_SIZE
    }

    /// Whether the pack already holds `id`.
    pub fn contains(&self, id: &ChunkId) -> bool {
        self.ids.contains(id)
    }

    /// The entries so far.
    pub fn entries(&self) -> &[PackEntry] {
        &self.entries
    }

    /// Whether a blob of `stored_len` bytes still fits under [`MAX_SIZE`].
    pub fn fits(&self, stored_len: usize) -> bool {
        self.closed_size() + (stored_len + ENTRY_LEN) as u64 <= MAX_SIZE
    }

    /// Adds a chunk (compressing it with `compressor`).
    pub fn add(
        &mut self,
        compressor: &mut BlobCompressor,
        id: ChunkId,
        raw: &[u8],
    ) -> Result<PackEntry> {
        let blob = compressor.blob(raw)?;
        self.add_blob(id, &blob)
    }

    /// Adds an already prepared blob (compaction copies blobs without recompressing them).
    pub fn add_blob(&mut self, id: ChunkId, blob: &Blob) -> Result<PackEntry> {
        if self.ids.contains(&id) {
            return Err(DedupError::Invalid(format!("chunk {id} twice in a pack")));
        }
        chunk_len(blob.raw_len as usize)?;
        if blob.flags & !FLAG_ZSTD != 0
            || (blob.flags == 0 && blob.bytes.len() != blob.raw_len as usize)
            || blob.bytes.is_empty()
        {
            return Err(DedupError::Invalid("an inconsistent blob".into()));
        }
        if !self.fits(blob.bytes.len()) {
            return Err(DedupError::Invalid("the pack would exceed 64 MiB".into()));
        }
        let entry = PackEntry {
            id,
            kind: KIND_FILE_DATA,
            flags: blob.flags,
            offset: u32::try_from(self.size)
                .map_err(|_| DedupError::Invalid("pack too large".into()))?,
            stored_len: u32::try_from(blob.bytes.len())
                .map_err(|_| DedupError::Invalid("blob too large".into()))?,
            raw_len: blob.raw_len,
        };
        self.out.write_all(&blob.bytes)?;
        self.hasher.update(&blob.bytes);
        self.size += blob.bytes.len() as u64;
        self.entries.push(entry);
        self.ids.insert(id);
        Ok(entry)
    }

    /// Writes the table and returns the writer (flushed) and the summary of the pack.
    pub fn finish(mut self) -> Result<(W, PackSummary)> {
        let mut table = Vec::with_capacity(self.entries.len() * ENTRY_LEN + TRAILER_LEN);
        for e in &self.entries {
            e.encode(&mut table);
        }
        let count = u32::try_from(self.entries.len())
            .map_err(|_| DedupError::Invalid("too many chunks".into()))?;
        let table_len = u32::try_from(table.len() + TRAILER_LEN)
            .map_err(|_| DedupError::Invalid("table too large".into()))?;
        table.extend_from_slice(&count.to_le_bytes());
        table.extend_from_slice(&table_len.to_le_bytes());
        table.extend_from_slice(END_MAGIC);
        self.out.write_all(&table)?;
        self.out.flush()?;
        self.hasher.update(&table);
        let size = self.size + table.len() as u64;
        let mut sha256 = [0u8; 32];
        sha256.copy_from_slice(&self.hasher.finalize());
        Ok((
            self.out,
            PackSummary {
                entries: self.entries,
                size,
                sha256,
            },
        ))
    }
}

/// Reads a (decrypted) pack: validates its header and table when opening.
pub struct PackReader<R: Read + Seek> {
    inner: R,
    header: PackHeader,
    entries: Vec<PackEntry>,
    size: u64,
}

impl<R: Read + Seek> PackReader<R> {
    /// Opens a pack: header, trailer and table, with every check of format §5. A pack that
    /// passes has its blobs laid out exactly between the header and the table.
    pub fn open(mut inner: R) -> Result<Self> {
        const WHAT: &str = "pack";
        let size = inner.seek(SeekFrom::End(0))?;
        if size < (HEADER_LEN + TRAILER_LEN) as u64 {
            return Err(DedupError::corrupt(WHAT, "too short"));
        }
        if size > MAX_SIZE {
            return Err(DedupError::corrupt(WHAT, "larger than 64 MiB"));
        }
        inner.seek(SeekFrom::Start(0))?;
        let mut head = [0u8; HEADER_LEN];
        read_exact(&mut inner, &mut head, WHAT)?;
        let header = PackHeader::decode(&head)?;

        inner.seek(SeekFrom::Start(size - TRAILER_LEN as u64))?;
        let mut trailer = [0u8; TRAILER_LEN];
        read_exact(&mut inner, &mut trailer, WHAT)?;
        if &trailer[8..] != END_MAGIC {
            return Err(DedupError::corrupt(WHAT, "no table at the end (magic)"));
        }
        let count = u64::from(le_u32(&trailer[..4]));
        let table_len = u64::from(le_u32(&trailer[4..8]));
        if table_len != count * ENTRY_LEN as u64 + TRAILER_LEN as u64 {
            return Err(DedupError::corrupt(
                WHAT,
                "table length does not match its count",
            ));
        }
        if table_len > size - HEADER_LEN as u64 {
            return Err(DedupError::corrupt(WHAT, "table longer than the pack"));
        }
        let table_start = size - table_len;
        inner.seek(SeekFrom::Start(table_start))?;
        // `count × 48 ≤ 64 MiB`: the allocation is bounded by the size checked above.
        let mut table = vec![0u8; (count as usize) * ENTRY_LEN];
        read_exact(&mut inner, &mut table, WHAT)?;
        let entries = table
            .as_chunks::<ENTRY_LEN>()
            .0
            .iter()
            .map(|b| PackEntry::decode(b, WHAT))
            .collect::<Result<Vec<_>>>()?;
        check_layout(&entries, table_start, WHAT)?;
        Ok(Self {
            inner,
            header,
            entries,
            size,
        })
    }

    /// The header.
    pub fn header(&self) -> &PackHeader {
        &self.header
    }

    /// The table.
    pub fn entries(&self) -> &[PackEntry] {
        &self.entries
    }

    /// Size of the pack.
    pub fn size(&self) -> u64 {
        self.size
    }

    /// The blob of entry `index` as stored.
    pub fn read_blob(&mut self, index: usize) -> Result<Blob> {
        let entry = *self
            .entries
            .get(index)
            .ok_or_else(|| DedupError::Invalid(format!("no entry {index}")))?;
        self.inner.seek(SeekFrom::Start(u64::from(entry.offset)))?;
        let mut bytes = vec![0u8; entry.stored_len as usize];
        read_exact(&mut self.inner, &mut bytes, "pack")?;
        Ok(Blob {
            flags: entry.flags,
            bytes,
            raw_len: entry.raw_len,
        })
    }

    /// The bytes of the chunk of entry `index`; with `keys`, also checks its HMAC.
    pub fn read_chunk(&mut self, index: usize, keys: Option<&Keys>) -> Result<Vec<u8>> {
        let blob = self.read_blob(index)?;
        let entry = self.entries[index];
        let raw = decode_blob(&entry, &blob.bytes)?;
        if let Some(keys) = keys
            && !keys.verify(&entry.id, &raw)
        {
            return Err(DedupError::corrupt(
                "chunk",
                format!("{} does not match its content", entry.id),
            ));
        }
        Ok(raw)
    }

    /// Reads every chunk back (the check before uploading a pack, format §9): blobs,
    /// lengths, zstd checksums and, with `keys`, HMACs of the same epoch.
    pub fn verify(&mut self, keys: Option<&Keys>) -> Result<()> {
        let keys = keys.filter(|k| k.key_id() == self.header.key_id);
        for i in 0..self.entries.len() {
            self.read_chunk(i, keys)?;
        }
        Ok(())
    }
}

fn read_exact(r: &mut impl Read, buf: &mut [u8], what: &'static str) -> Result<()> {
    r.read_exact(buf).map_err(|e| match e.kind() {
        io::ErrorKind::UnexpectedEof => DedupError::corrupt(what, "truncated"),
        _ => DedupError::Io(e),
    })
}

/// SHA-256 of everything `reader` gives: the id of a stored pack.
pub fn pack_id_of(mut reader: impl Read) -> Result<crate::PackId> {
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 256 * 1024];
    loop {
        match reader.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => hasher.update(&buf[..n]),
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e.into()),
        }
    }
    let mut id = [0u8; 32];
    id.copy_from_slice(&hasher.finalize());
    Ok(crate::PackId(id))
}
