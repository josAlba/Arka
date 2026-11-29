//! Keyed FastCDC (format §4): content-defined chunking with normalization level 2 and a
//! gear table derived from the deduplication key.
//!
//! The cut points depend only on the bytes of the file and on the gear table, never on how
//! the file is read: [`Chunker`] keeps up to [`MAX`] bytes ahead of the current cut, so any
//! read size gives the same chunks.

use std::io::{self, Read};

use sha2::{Digest, Sha256};

use crate::keys::{ChunkId, Keys};

/// Minimum chunk size (except the last chunk of a file).
pub const MIN: usize = 512 * 1024;
/// Normal (average) chunk size.
pub const AVG: usize = 1024 * 1024;
/// Maximum chunk size.
pub const MAX: usize = 8 * 1024 * 1024;
/// Mask used before `AVG`: 22 high bits.
pub const MASK_S: u64 = 0xFFFF_FC00_0000_0000;
/// Mask used from `AVG` on: 18 high bits.
pub const MASK_L: u64 = 0xFFFF_C000_0000_0000;

/// The 256 64-bit values of the rolling gear hash.
#[derive(Clone, PartialEq, Eq)]
pub struct Gear([u64; 256]);

impl Gear {
    /// From the 2048 bytes of HKDF output (256 little-endian `u64`).
    pub fn from_bytes(bytes: &[u8; 2048]) -> Self {
        let mut table = [0u64; 256];
        let (words, _) = bytes.as_chunks::<8>();
        for (slot, word) in table.iter_mut().zip(words) {
            *slot = u64::from_le_bytes(*word);
        }
        Self(table)
    }

    /// The table.
    pub fn table(&self) -> &[u64; 256] {
        &self.0
    }

    /// The table back as its 2048 little-endian bytes (test vectors).
    pub fn to_bytes(&self) -> Vec<u8> {
        self.0.iter().flat_map(|v| v.to_le_bytes()).collect()
    }
}

/// Length of the next chunk at the start of `data` (what remains of the file from the
/// current cut, at most [`MAX`] bytes looked at). `data` must hold either at least `MAX`
/// bytes or the whole rest of the file; an empty `data` gives 0.
pub fn cut(gear: &Gear, data: &[u8]) -> usize {
    let mut n = data.len();
    if n <= MIN {
        return n;
    }
    if n > MAX {
        n = MAX;
    }
    let normal = AVG.min(n);
    let g = &gear.0;
    let mut fp: u64 = 0;
    let mut i = MIN;
    while i < normal {
        fp = (fp << 1).wrapping_add(g[usize::from(data[i])]);
        if fp & MASK_S == 0 {
            return i + 1;
        }
        i += 1;
    }
    while i < n {
        fp = (fp << 1).wrapping_add(g[usize::from(data[i])]);
        if fp & MASK_L == 0 {
            return i + 1;
        }
        i += 1;
    }
    n
}

/// The chunk lengths of a whole in-memory buffer.
pub fn cut_all(gear: &Gear, mut data: &[u8]) -> Vec<usize> {
    let mut out = Vec::new();
    while !data.is_empty() {
        let n = cut(gear, data);
        out.push(n);
        data = &data[n..];
    }
    out
}

/// Size of the read buffer: twice [`MAX`], so that sliding the window costs at most one
/// copy of `MAX` bytes per `MAX` bytes chunked.
const BUFFER: usize = 2 * MAX;
/// First allocation of the buffer: small files never allocate 16 MiB.
const FIRST_ALLOCATION: usize = 256 * 1024;

/// A streaming chunker. Reuse one per thread: its buffer (up to 16 MiB) is kept between
/// files.
pub struct Chunker {
    buf: Vec<u8>,
}

impl Default for Chunker {
    fn default() -> Self {
        Self::new()
    }
}

impl Chunker {
    /// A chunker with no buffer yet.
    pub fn new() -> Self {
        Self { buf: Vec::new() }
    }

    /// Cuts everything `reader` gives into chunks and calls `on_chunk` with each one, in
    /// order. Returns the number of bytes read. `on_chunk` may stop the process with an
    /// error (cancellation, a failed write…).
    pub fn chunk_reader<R, E>(
        &mut self,
        gear: &Gear,
        mut reader: R,
        mut on_chunk: impl FnMut(&[u8]) -> Result<(), E>,
    ) -> Result<u64, E>
    where
        R: Read,
        E: From<io::Error>,
    {
        let mut start = 0usize;
        let mut end = 0usize;
        let mut eof = false;
        let mut total = 0u64;
        loop {
            while !eof && end - start < MAX {
                if end == self.buf.len() {
                    if self.buf.len() < BUFFER {
                        let grown = (self.buf.len() * 2).clamp(FIRST_ALLOCATION, BUFFER);
                        self.buf.resize(grown, 0);
                    } else {
                        // `end - start < MAX` and the buffer holds 2 × MAX: `start > 0`.
                        self.buf.copy_within(start..end, 0);
                        end -= start;
                        start = 0;
                    }
                }
                match reader.read(&mut self.buf[end..]) {
                    Ok(0) => eof = true,
                    Ok(n) => end += n,
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                    Err(e) => return Err(E::from(e)),
                }
            }
            if start == end {
                return Ok(total);
            }
            let n = cut(gear, &self.buf[start..end]);
            on_chunk(&self.buf[start..start + n])?;
            start += n;
            total += n as u64;
        }
    }
}

/// A chunk of a file with its id.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChunkRef<'a> {
    /// `HMAC-SHA256(id_key, data)`.
    pub id: ChunkId,
    /// The bytes of the chunk.
    pub data: &'a [u8],
}

/// What chunking a whole file gives.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChunkedFile {
    /// Bytes read.
    pub size: u64,
    /// SHA-256 of the whole file (`files.sha256` of the tree).
    pub sha256: [u8; 32],
    /// Ids of its chunks, in order (`files.chunks` of the tree).
    pub chunks: Vec<ChunkId>,
}

/// Chunks a file, computing at the same time the id of each chunk and the SHA-256 of the
/// whole file; `on_chunk` sees every chunk (to pack the new ones).
pub fn chunk_file<R, E>(
    chunker: &mut Chunker,
    keys: &Keys,
    reader: R,
    mut on_chunk: impl FnMut(ChunkRef<'_>) -> Result<(), E>,
) -> Result<ChunkedFile, E>
where
    R: Read,
    E: From<io::Error>,
{
    let mut sha = Sha256::new();
    let mut chunks = Vec::new();
    let size = chunker.chunk_reader(keys.gear(), reader, |data| {
        sha.update(data);
        let id = keys.chunk_id(data);
        chunks.push(id);
        on_chunk(ChunkRef { id, data })
    })?;
    let mut sha256 = [0u8; 32];
    sha256.copy_from_slice(&sha.finalize());
    Ok(ChunkedFile {
        size,
        sha256,
        chunks,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::keys::DedupKey;

    fn gear() -> Gear {
        DedupKey::from_bytes([3; 32]).derive().gear().clone()
    }

    #[test]
    fn small_inputs_are_one_chunk() {
        let g = gear();
        assert_eq!(cut(&g, &[]), 0);
        assert_eq!(cut_all(&g, &[]), Vec::<usize>::new());
        assert_eq!(cut_all(&g, &[1; 10]), vec![10]);
        assert_eq!(cut_all(&g, &vec![9; MIN]), vec![MIN]);
    }

    #[test]
    fn zeros_are_cut_within_bounds() {
        let g = gear();
        let data = vec![0u8; 3 * MAX + 5];
        let cuts = cut_all(&g, &data);
        assert_eq!(cuts.iter().sum::<usize>(), data.len());
        for c in &cuts[..cuts.len() - 1] {
            assert!((MIN + 1..=MAX).contains(c), "{c}");
        }
    }

    #[test]
    fn gear_round_trips_its_bytes() {
        let g = gear();
        let bytes: [u8; 2048] = g.to_bytes().try_into().unwrap();
        assert!(Gear::from_bytes(&bytes) == g);
    }

    #[test]
    fn an_empty_file_has_no_chunks() {
        let keys = DedupKey::from_bytes([3; 32]).derive();
        let mut chunker = Chunker::new();
        let file =
            chunk_file::<_, io::Error>(&mut chunker, &keys, &[][..], |_| unreachable!()).unwrap();
        assert_eq!(file.size, 0);
        assert!(file.chunks.is_empty());
        assert_eq!(
            crate::hex::encode(&file.sha256),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
    }
}
