//! `ChangeDetector` (ADR-013 §9, SDD §10.15): whether an incremental copy reuses the row of
//! a file from the previous tree or reads the file again.

use arka_time::{SignedDuration, Timestamp};

use crate::shared::{ByteSize, DedupKeyId};

/// The precision of the modification times of a source.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TimePrecision {
    /// Local files: nanoseconds.
    Nanoseconds,
    /// SFTP, and FTP with `MLSD`: seconds.
    Seconds,
    /// FTP without `MLSD` (minutes or days): never good enough to skip a file.
    Coarse,
}

/// What only a local source knows about a file: its inode, its device and its `ctime`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct LocalIdentity {
    pub inode: u64,
    pub device: u64,
    pub ctime: Timestamp,
}

/// A file as the listing of the source sees it now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ObservedFile {
    pub size: ByteSize,
    pub mtime: Option<Timestamp>,
    /// Only local sources.
    pub local: Option<LocalIdentity>,
}

/// The row of the same path in the previous tree of the plan.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PreviousFile {
    /// The file was stored (`stored` or `changed`); a vanished, unreadable or skipped file
    /// has no content to reuse.
    pub stored: bool,
    pub size: ByteSize,
    pub mtime: Option<Timestamp>,
    pub local: Option<LocalIdentity>,
    /// Its row has no nanoseconds (a tree written before Arka kept them): its times are
    /// compared by seconds, however precise the source is.
    pub whole_seconds: bool,
    /// The epoch of the key its chunks were made with.
    pub key: DedupKeyId,
    /// Some of its chunks are marked as lost in the cache (a damaged pack, SDD §10.8).
    pub chunks_lost: bool,
}

/// What is the same for every file of one listing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DetectionContext {
    /// The epoch of the key of this run.
    pub key: DedupKeyId,
    pub precision: TimePrecision,
    /// When the listing started: a file modified less than 2 s before is being written.
    pub listing_started_at: Timestamp,
    /// The periodic full read is due (`full_read_every`, or "Leer todo en la próxima
    /// copia").
    pub full_read: bool,
}

/// Why a file is read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ReadReason {
    /// Not in the previous tree.
    New,
    /// It was not stored last time (vanished, unreadable, skipped).
    NotStored,
    /// Its chunks are of another epoch of the key (the first copy after a new key).
    OtherEpoch,
    /// Some of its chunks are lost (self-repair).
    LostChunks,
    FullRead,
    /// The timestamps of the source are too coarse to trust.
    CoarseTimestamps,
    /// No modification time in the listing or in the previous row.
    NoMtime,
    /// Modified less than 2 s before the listing started (it may be being written).
    Racy,
    SizeChanged,
    MtimeChanged,
    /// Local only: inode, device or `ctime` changed.
    IdentityChanged,
}

/// What to do with a file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ChangeDecision {
    /// Copy the row of the previous tree (chunks, SHA-256 and metadata) without opening it.
    Reuse,
    Read(ReadReason),
}

impl ChangeDecision {
    #[must_use]
    pub const fn is_reuse(self) -> bool {
        matches!(self, Self::Reuse)
    }
}

/// Pure. Reuses the previous row only if it exists, was stored, is of the same epoch, has no
/// lost chunk, and its size and modification time are the same at the precision of the
/// source (and, for local files, the inode, the device and the `ctime`). Reads always when
/// the full read is due, with coarse timestamps, or for a file modified less than 2 s
/// before the listing started.
#[derive(Debug, Clone, Copy, Default)]
pub struct ChangeDetector;

impl ChangeDetector {
    /// How close to the start of the listing a modification makes a file "being written".
    pub const RACY_WINDOW: SignedDuration = SignedDuration::from_secs(2);

    #[must_use]
    pub fn decide(
        context: &DetectionContext,
        observed: &ObservedFile,
        previous: Option<&PreviousFile>,
    ) -> ChangeDecision {
        use ReadReason as R;
        let Some(previous) = previous else {
            return ChangeDecision::Read(R::New);
        };
        let precision = match context.precision {
            TimePrecision::Nanoseconds if previous.whole_seconds => TimePrecision::Seconds,
            other => other,
        };
        let reason = if !previous.stored {
            R::NotStored
        } else if previous.key != context.key {
            R::OtherEpoch
        } else if previous.chunks_lost {
            R::LostChunks
        } else if context.full_read {
            R::FullRead
        } else if context.precision == TimePrecision::Coarse {
            R::CoarseTimestamps
        } else if observed.size != previous.size {
            R::SizeChanged
        } else {
            let (Some(now), Some(before)) = (observed.mtime, previous.mtime) else {
                return ChangeDecision::Read(R::NoMtime);
            };
            if now > context.listing_started_at - Self::RACY_WINDOW {
                R::Racy
            } else if !same_time(now, before, precision) {
                R::MtimeChanged
            } else if let Some(local) = observed.local {
                match previous.local {
                    Some(prev)
                        if prev.inode == local.inode
                            && prev.device == local.device
                            && same_time(prev.ctime, local.ctime, precision) =>
                    {
                        return ChangeDecision::Reuse;
                    }
                    _ => R::IdentityChanged,
                }
            } else {
                return ChangeDecision::Reuse;
            }
        };
        ChangeDecision::Read(reason)
    }
}

fn same_time(a: Timestamp, b: Timestamp, precision: TimePrecision) -> bool {
    match precision {
        TimePrecision::Nanoseconds => a == b,
        TimePrecision::Seconds => a.as_second() == b.as_second(),
        TimePrecision::Coarse => false,
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    const KEY: DedupKeyId = DedupKeyId::from_bytes([7; 8]);

    fn started() -> Timestamp {
        arka_time::utc_at(2026, 12, 1, 3, 15, 0).unwrap()
    }

    fn context(precision: TimePrecision) -> DetectionContext {
        DetectionContext {
            key: KEY,
            precision,
            listing_started_at: started(),
            full_read: false,
        }
    }

    fn yesterday() -> Timestamp {
        started() - SignedDuration::from_hours(24)
    }

    fn file(size: u64, mtime: Timestamp) -> ObservedFile {
        ObservedFile {
            size: ByteSize::new(size),
            mtime: Some(mtime),
            local: None,
        }
    }

    fn previous(size: u64, mtime: Timestamp) -> PreviousFile {
        PreviousFile {
            stored: true,
            size: ByteSize::new(size),
            mtime: Some(mtime),
            local: None,
            whole_seconds: false,
            key: KEY,
            chunks_lost: false,
        }
    }

    #[test]
    fn an_unchanged_file_is_reused() {
        let ctx = context(TimePrecision::Seconds);
        let prev = previous(10, yesterday());
        assert_eq!(
            ChangeDetector::decide(&ctx, &file(10, yesterday()), Some(&prev)),
            ChangeDecision::Reuse
        );
        // Seconds: a sub-second difference is invisible to SFTP.
        let later = yesterday() + SignedDuration::from_millis(400);
        assert!(ChangeDetector::decide(&ctx, &file(10, later), Some(&prev)).is_reuse());
        assert_eq!(
            ChangeDetector::decide(
                &context(TimePrecision::Nanoseconds),
                &file(10, later),
                Some(&prev)
            ),
            ChangeDecision::Read(ReadReason::MtimeChanged)
        );
        // A row of an older tree has no nanoseconds: compared by seconds.
        let old = PreviousFile {
            whole_seconds: true,
            ..prev
        };
        assert!(
            ChangeDetector::decide(
                &context(TimePrecision::Nanoseconds),
                &file(10, later),
                Some(&old)
            )
            .is_reuse()
        );
    }

    #[test]
    fn every_reason_to_read() {
        use ReadReason as R;
        let ctx = context(TimePrecision::Seconds);
        let f = file(10, yesterday());
        let read = |ctx: &DetectionContext, f: &ObservedFile, p: Option<&PreviousFile>| {
            ChangeDetector::decide(ctx, f, p)
        };
        assert_eq!(read(&ctx, &f, None), ChangeDecision::Read(R::New));
        let mut p = previous(10, yesterday());
        p.stored = false;
        assert_eq!(read(&ctx, &f, Some(&p)), ChangeDecision::Read(R::NotStored));
        let mut p = previous(10, yesterday());
        p.key = DedupKeyId::from_bytes([8; 8]);
        assert_eq!(
            read(&ctx, &f, Some(&p)),
            ChangeDecision::Read(R::OtherEpoch)
        );
        let mut p = previous(10, yesterday());
        p.chunks_lost = true;
        assert_eq!(
            read(&ctx, &f, Some(&p)),
            ChangeDecision::Read(R::LostChunks)
        );
        let p = previous(10, yesterday());
        let full = DetectionContext {
            full_read: true,
            ..ctx
        };
        assert_eq!(read(&full, &f, Some(&p)), ChangeDecision::Read(R::FullRead));
        assert_eq!(
            read(&context(TimePrecision::Coarse), &f, Some(&p)),
            ChangeDecision::Read(R::CoarseTimestamps)
        );
        assert_eq!(
            read(&ctx, &file(11, yesterday()), Some(&p)),
            ChangeDecision::Read(R::SizeChanged)
        );
        let no_mtime = ObservedFile { mtime: None, ..f };
        assert_eq!(
            read(&ctx, &no_mtime, Some(&p)),
            ChangeDecision::Read(R::NoMtime)
        );
        let racy = started() - SignedDuration::from_secs(1);
        let p_racy = previous(10, racy);
        assert_eq!(
            read(&ctx, &file(10, racy), Some(&p_racy)),
            ChangeDecision::Read(R::Racy)
        );
        assert_eq!(
            read(
                &ctx,
                &file(10, yesterday() + SignedDuration::from_secs(1)),
                Some(&p)
            ),
            ChangeDecision::Read(R::MtimeChanged)
        );
    }

    #[test]
    fn local_files_compare_their_identity() {
        let ctx = context(TimePrecision::Nanoseconds);
        let id = LocalIdentity {
            inode: 42,
            device: 1,
            ctime: yesterday(),
        };
        let observed = ObservedFile {
            local: Some(id),
            ..file(10, yesterday())
        };
        let mut p = previous(10, yesterday());
        p.local = Some(id);
        assert!(ChangeDetector::decide(&ctx, &observed, Some(&p)).is_reuse());
        p.local = Some(LocalIdentity { inode: 43, ..id });
        assert_eq!(
            ChangeDetector::decide(&ctx, &observed, Some(&p)),
            ChangeDecision::Read(ReadReason::IdentityChanged)
        );
        p.local = None;
        assert_eq!(
            ChangeDetector::decide(&ctx, &observed, Some(&p)),
            ChangeDecision::Read(ReadReason::IdentityChanged)
        );
    }

    fn precision() -> impl Strategy<Value = TimePrecision> {
        prop_oneof![
            Just(TimePrecision::Nanoseconds),
            Just(TimePrecision::Seconds),
            Just(TimePrecision::Coarse),
        ]
    }

    proptest! {
        /// Never reuses a row with another size, another modification time (at the
        /// precision of the source) or another epoch of the key.
        #[test]
        fn never_reuses_a_different_file(
            precision in precision(),
            size_a in 0u64..4,
            size_b in 0u64..4,
            mtime_a in -5_000_000_000i64..5_000_000_000,
            mtime_b in -5_000_000_000i64..5_000_000_000,
            key_a in 0u8..3,
            key_b in 0u8..3,
            full_read in any::<bool>(),
            stored in any::<bool>(),
            lost in any::<bool>(),
        ) {
            let base = yesterday();
            let ctx = DetectionContext {
                key: DedupKeyId::from_bytes([key_a; 8]),
                precision,
                listing_started_at: started(),
                full_read,
            };
            let observed = file(size_a, base + SignedDuration::from_nanos(mtime_a));
            let prev = PreviousFile {
                stored,
                size: ByteSize::new(size_b),
                mtime: Some(base + SignedDuration::from_nanos(mtime_b)),
                local: None,
                whole_seconds: false,
                key: DedupKeyId::from_bytes([key_b; 8]),
                chunks_lost: lost,
            };
            let decision = ChangeDetector::decide(&ctx, &observed, Some(&prev));
            if decision.is_reuse() {
                prop_assert_eq!(size_a, size_b);
                prop_assert_eq!(key_a, key_b);
                prop_assert!(stored && !lost && !full_read);
                prop_assert!(precision != TimePrecision::Coarse);
                let (a, b) = (observed.mtime.unwrap(), prev.mtime.unwrap());
                match precision {
                    TimePrecision::Nanoseconds => prop_assert_eq!(a, b),
                    _ => prop_assert_eq!(a.as_second(), b.as_second()),
                }
            }
        }
    }
}
