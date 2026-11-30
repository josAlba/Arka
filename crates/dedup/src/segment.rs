//! Index segments (format §6): which chunk lives in which pack, without opening the packs.
//!
//! ```text
//! header   "ARKAIDX1" · repo_id [16] · kind u8 · [0; 7] · created_at i64 · packs u32
//! per pack pack_id [32] · stored_size u64 · key_id [8] · entries u32 · entries × 48
//! end      "ARKAIEND" · sha256 [32]  (SHA-256 of every byte before it, magic included)
//! ```

use chrono::DateTime;
use sha2::{Digest, Sha256};

use crate::keys::{KeyId, PackId};
use crate::pack::{ENTRY_LEN, PackEntry, check_layout, le_u32, le_u64};
use crate::{DedupError, Result};

/// Magic at the start of a segment.
pub const MAGIC: &[u8; 8] = b"ARKAIDX1";
/// Magic before the checksum.
pub const END_MAGIC: &[u8; 8] = b"ARKAIEND";
/// Length of the header.
pub const HEADER_LEN: usize = 44;
/// Length of the fixed part of each pack record.
pub const PACK_RECORD_LEN: usize = 52;
/// Length of the end (magic + SHA-256).
pub const END_LEN: usize = 40;
/// Largest segment a reader accepts (a consolidated segment of ~1 PB of 1 MiB chunks would
/// be ~50 GB; 4 GiB covers ~80 TB).
pub const MAX_LEN: u64 = 4 * 1024 * 1024 * 1024;

const WHAT: &str = "index segment";

/// Why a segment was written.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SegmentKind {
    /// By a write (a run, a delivery, a transfer).
    Write,
    /// By a compaction: everything alive at that moment.
    Consolidated,
}

impl SegmentKind {
    fn byte(self) -> u8 {
        match self {
            Self::Write => 0,
            Self::Consolidated => 1,
        }
    }

    fn from_byte(b: u8) -> Result<Self> {
        match b {
            0 => Ok(Self::Write),
            1 => Ok(Self::Consolidated),
            other => Err(DedupError::corrupt(WHAT, format!("unknown kind {other}"))),
        }
    }
}

/// One pack described by a segment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SegmentPack {
    /// Its id (and name).
    pub pack_id: PackId,
    /// Size of the pack file as stored.
    pub stored_size: u64,
    /// Epoch of its chunks.
    pub key_id: KeyId,
    /// Its table.
    pub entries: Vec<PackEntry>,
}

/// An index segment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Segment {
    /// `repo_id` of the repository.
    pub repo_id: [u8; 16],
    /// Why it was written.
    pub kind: SegmentKind,
    /// Unix seconds (UTC).
    pub created_at: i64,
    /// The packs it describes.
    pub packs: Vec<SegmentPack>,
}

impl Segment {
    /// The plaintext bytes of the segment.
    pub fn encode(&self) -> Result<Vec<u8>> {
        let entries: usize = self.packs.iter().map(|p| p.entries.len()).sum();
        let mut out = Vec::with_capacity(
            HEADER_LEN + self.packs.len() * PACK_RECORD_LEN + entries * ENTRY_LEN + END_LEN,
        );
        out.extend_from_slice(MAGIC);
        out.extend_from_slice(&self.repo_id);
        out.push(self.kind.byte());
        out.extend_from_slice(&[0; 7]);
        out.extend_from_slice(&self.created_at.to_le_bytes());
        out.extend_from_slice(&count(self.packs.len())?.to_le_bytes());
        for p in &self.packs {
            out.extend_from_slice(&p.pack_id.0);
            out.extend_from_slice(&p.stored_size.to_le_bytes());
            out.extend_from_slice(&p.key_id.0);
            out.extend_from_slice(&count(p.entries.len())?.to_le_bytes());
            for e in &p.entries {
                e.encode(&mut out);
            }
        }
        out.extend_from_slice(END_MAGIC);
        let digest = Sha256::digest(&out);
        out.extend_from_slice(&digest);
        Ok(out)
    }

    /// A segment from its plaintext bytes, with every check: magic, checksum, sizes,
    /// entries and the layout of each pack's blobs.
    pub fn decode(bytes: &[u8]) -> Result<Self> {
        if (bytes.len() as u64) > MAX_LEN {
            return Err(DedupError::corrupt(WHAT, "too large"));
        }
        if bytes.len() < HEADER_LEN + END_LEN {
            return Err(DedupError::corrupt(WHAT, "too short"));
        }
        let (body, sum) = bytes.split_at(bytes.len() - 32);
        if Sha256::digest(body).as_slice() != sum {
            return Err(DedupError::corrupt(WHAT, "checksum mismatch"));
        }
        if &body[body.len() - 8..] != END_MAGIC {
            return Err(DedupError::corrupt(WHAT, "no end magic"));
        }
        if &body[..8] != MAGIC {
            return Err(DedupError::corrupt(WHAT, "not a segment (magic)"));
        }
        let mut repo_id = [0u8; 16];
        repo_id.copy_from_slice(&body[8..24]);
        let kind = SegmentKind::from_byte(body[24])?;
        if body[25..32] != [0; 7] {
            return Err(DedupError::corrupt(WHAT, "reserved header bytes"));
        }
        let created_at = i64::from_le_bytes(array8(&body[32..40]));
        let packs = le_u32(&body[40..44]) as usize;

        let records = &body[HEADER_LEN..body.len() - 8];
        let mut pos = 0usize;
        // Each pack needs at least 52 bytes: bound the allocation by what is there.
        let mut out = Vec::with_capacity(packs.min(records.len() / PACK_RECORD_LEN));
        for _ in 0..packs {
            let fixed = records
                .get(pos..pos + PACK_RECORD_LEN)
                .ok_or_else(|| DedupError::corrupt(WHAT, "truncated pack record"))?;
            let pack_id = PackId(array32(&fixed[..32]));
            let stored_size = le_u64(&fixed[32..40]);
            let key_id = KeyId(array8(&fixed[40..48]));
            let n = le_u32(&fixed[48..52]) as usize;
            pos += PACK_RECORD_LEN;
            let len = n
                .checked_mul(ENTRY_LEN)
                .ok_or_else(|| DedupError::corrupt(WHAT, "entry count overflows"))?;
            let table = records
                .get(pos..pos + len)
                .ok_or_else(|| DedupError::corrupt(WHAT, "truncated pack entries"))?;
            pos += len;
            let entries = table
                .as_chunks::<ENTRY_LEN>()
                .0
                .iter()
                .map(|b| PackEntry::decode(b, WHAT))
                .collect::<Result<Vec<_>>>()?;
            if let Some(last) = entries.last() {
                // The stored pack may be encrypted (larger than the plaintext): the blobs
                // must be contiguous and end before its stored size.
                check_layout(&entries, last.end(), WHAT)?;
                if last.end() > stored_size {
                    return Err(DedupError::corrupt(WHAT, "blobs beyond the pack"));
                }
            }
            out.push(SegmentPack {
                pack_id,
                stored_size,
                key_id,
                entries,
            });
        }
        if pos != records.len() {
            return Err(DedupError::corrupt(WHAT, "trailing bytes"));
        }
        Ok(Self {
            repo_id,
            kind,
            created_at,
            packs: out,
        })
    }
}

fn count(n: usize) -> Result<u32> {
    u32::try_from(n).map_err(|_| DedupError::Invalid("too many records in a segment".into()))
}

fn array8(b: &[u8]) -> [u8; 8] {
    let mut out = [0u8; 8];
    out.copy_from_slice(&b[..8]);
    out
}

fn array32(b: &[u8]) -> [u8; 32] {
    let mut out = [0u8; 32];
    out.copy_from_slice(&b[..32]);
    out
}

/// Name of a segment: `<YYYYMMDDThhmmssZ>-<uuid v7>.idx` (`.idx.age` if the destination
/// encrypts). `uuid` is the 16 bytes of a fresh UUID v7 (the caller has the clock and the
/// randomness).
pub fn file_name(created_at: i64, uuid: [u8; 16], encrypted: bool) -> String {
    let stamp = DateTime::from_timestamp(created_at, 0)
        .map(|d| d.format("%Y%m%dT%H%M%SZ").to_string())
        .unwrap_or_else(|| "00000000T000000Z".into());
    let h = crate::hex::encode(&uuid);
    format!(
        "{stamp}-{}-{}-{}-{}-{}.idx{}",
        &h[0..8],
        &h[8..12],
        &h[12..16],
        &h[16..20],
        &h[20..32],
        if encrypted { ".age" } else { "" }
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_sort_by_date() {
        let uuid = [
            0x01, 0x93, 0x7a, 0x2e, 0x5c, 0x1f, 0x7c, 0x3e, 0x9a, 0x10, 0x2b, 0x6f, 0x0d, 0x8e,
            0x4c, 0x11,
        ];
        assert_eq!(
            file_name(1_764_558_900, uuid, false),
            "20251201T031500Z-01937a2e-5c1f-7c3e-9a10-2b6f0d8e4c11.idx"
        );
        assert!(file_name(0, uuid, true).ends_with(".idx.age"));
    }
}
