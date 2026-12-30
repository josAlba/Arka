//! What a deduplicated version read, reused and added (SDD §6.5, ADR-013).

use crate::shared::{ByteSize, DedupKeyId, DomainError, VersionId};

/// The statistics of a deduplicated version (`BackupVersion::dedup`).
///
/// Invariants: the new and the reused bytes fit in the logical size, and the new chunks
/// are among the chunks of the version.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct DedupStats {
    logical_bytes: ByteSize,
    new_raw_bytes: ByteSize,
    new_stored_bytes: ByteSize,
    reused_bytes: ByteSize,
    files_read: u64,
    files_reused: u64,
    chunks_total: u64,
    chunks_new: u64,
    key: DedupKeyId,
    parent: Option<VersionId>,
}

/// Input of [`DedupStats::new`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DedupStatsParts {
    /// What its files take without deduplicating (= `original_size` of the version).
    pub logical_bytes: ByteSize,
    /// New chunks, uncompressed.
    pub new_raw_bytes: ByteSize,
    /// What it added to the primary destination (packs and tree; = `stored_size`).
    pub new_stored_bytes: ByteSize,
    /// Files reused from the previous tree, or chunks that were already there.
    pub reused_bytes: ByteSize,
    pub files_read: u64,
    pub files_reused: u64,
    pub chunks_total: u64,
    pub chunks_new: u64,
    /// The epoch of the deduplication key.
    pub key: DedupKeyId,
    /// The previous tree used to detect changes (`None`: the first one, or a full read).
    pub parent: Option<VersionId>,
}

impl DedupStats {
    pub fn new(parts: DedupStatsParts) -> Result<Self, DomainError> {
        let DedupStatsParts {
            logical_bytes,
            new_raw_bytes,
            new_stored_bytes,
            reused_bytes,
            files_read,
            files_reused,
            chunks_total,
            chunks_new,
            key,
            parent,
        } = parts;
        if new_raw_bytes.saturating_add(reused_bytes) > logical_bytes {
            return Err(DomainError::invalid(
                "dedup_stats",
                "new and reused bytes cannot exceed the logical size",
            ));
        }
        if chunks_new > chunks_total {
            return Err(DomainError::invalid(
                "dedup_stats",
                "new chunks cannot exceed the chunks of the version",
            ));
        }
        Ok(Self {
            logical_bytes,
            new_raw_bytes,
            new_stored_bytes,
            reused_bytes,
            files_read,
            files_reused,
            chunks_total,
            chunks_new,
            key,
            parent,
        })
    }

    #[must_use]
    pub const fn parts(&self) -> DedupStatsParts {
        DedupStatsParts {
            logical_bytes: self.logical_bytes,
            new_raw_bytes: self.new_raw_bytes,
            new_stored_bytes: self.new_stored_bytes,
            reused_bytes: self.reused_bytes,
            files_read: self.files_read,
            files_reused: self.files_reused,
            chunks_total: self.chunks_total,
            chunks_new: self.chunks_new,
            key: self.key,
            parent: self.parent,
        }
    }

    #[must_use]
    pub const fn logical_bytes(&self) -> ByteSize {
        self.logical_bytes
    }

    #[must_use]
    pub const fn new_raw_bytes(&self) -> ByteSize {
        self.new_raw_bytes
    }

    #[must_use]
    pub const fn new_stored_bytes(&self) -> ByteSize {
        self.new_stored_bytes
    }

    #[must_use]
    pub const fn reused_bytes(&self) -> ByteSize {
        self.reused_bytes
    }

    #[must_use]
    pub const fn files_read(&self) -> u64 {
        self.files_read
    }

    #[must_use]
    pub const fn files_reused(&self) -> u64 {
        self.files_reused
    }

    #[must_use]
    pub const fn chunks_total(&self) -> u64 {
        self.chunks_total
    }

    #[must_use]
    pub const fn chunks_new(&self) -> u64 {
        self.chunks_new
    }

    #[must_use]
    pub const fn key(&self) -> DedupKeyId {
        self.key
    }

    #[must_use]
    pub const fn parent(&self) -> Option<VersionId> {
        self.parent
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parts() -> DedupStatsParts {
        DedupStatsParts {
            logical_bytes: ByteSize::new(1000),
            new_raw_bytes: ByteSize::new(100),
            new_stored_bytes: ByteSize::new(60),
            reused_bytes: ByteSize::new(900),
            files_read: 2,
            files_reused: 40,
            chunks_total: 50,
            chunks_new: 3,
            key: DedupKeyId::from_bytes([1; 8]),
            parent: None,
        }
    }

    #[test]
    fn validates_its_sums() {
        let stats = DedupStats::new(parts()).unwrap();
        assert_eq!(stats.parts(), parts());
        let mut p = parts();
        p.new_raw_bytes = ByteSize::new(1001);
        assert!(DedupStats::new(p).is_err());
        let mut p = parts();
        p.chunks_new = 51;
        assert!(DedupStats::new(p).is_err());
        // New plus reused cannot exceed the logical size (90 % new + 90 % reused is not one
        // version).
        let mut p = parts();
        p.new_raw_bytes = ByteSize::new(900);
        p.reused_bytes = ByteSize::new(900);
        assert!(DedupStats::new(p).is_err());
    }
}
