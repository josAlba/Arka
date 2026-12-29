//! Retention per destination (SDD §7.4): the [`RetentionEvaluator`] applied to the copies of
//! one destination.

use arka_time::{TimeZone, Timestamp};

use super::{RetentionDecision, RetentionEvaluator};
use crate::catalog::BackupVersion;
use crate::shared::{DestinationId, VersionId};
use crate::tasks::RetentionPolicy;

/// Pure. For each pair (plan, destination):
///
/// - only the copies of that destination count (their status and size); pending or failed
///   copies hold no file there and are neither counted nor deleted;
/// - in the **primary**, a version with copies still pending elsewhere is protected (it is
///   their source), and so is the only available copy of such a version anywhere else (the
///   copy of the primary is being repaired from it), so no pending copy is ever left without its origin;
/// - pinned versions are protected in every destination, the newest available copy and
///   `just_created` are never deleted, and never fewer than `min_keep` available copies
///   stay (the rules of §7.2, which the evaluator guarantees on the view).
#[derive(Debug, Clone, Copy, Default)]
pub struct DestinationRetention;

impl DestinationRetention {
    #[must_use]
    pub fn evaluate_in(
        tz: &TimeZone,
        policy: &RetentionPolicy,
        versions: &[BackupVersion],
        destination: DestinationId,
        is_primary: bool,
        now: Timestamp,
        just_created: Option<VersionId>,
    ) -> RetentionDecision {
        let view: Vec<BackupVersion> = versions
            .iter()
            .filter(|v| !v.status().is_deleted())
            .filter_map(|v| {
                let source =
                    (is_primary && v.has_pending_copies()) || v.is_only_source(destination);
                v.as_seen_in(destination, source)
            })
            .collect();
        RetentionEvaluator::evaluate_in(tz, policy, &view, now, just_created)
    }

    /// [`Self::evaluate_in`] in UTC.
    #[must_use]
    pub fn evaluate(
        policy: &RetentionPolicy,
        versions: &[BackupVersion],
        destination: DestinationId,
        is_primary: bool,
        now: Timestamp,
        just_created: Option<VersionId>,
    ) -> RetentionDecision {
        Self::evaluate_in(
            &TimeZone::UTC,
            policy,
            versions,
            destination,
            is_primary,
            now,
            just_created,
        )
    }
}

#[cfg(test)]
mod tests {
    use std::num::NonZeroU32;

    use arka_time::SignedDuration;
    use proptest::prelude::*;

    use super::*;
    use crate::catalog::{ContentsSummary, DeletionReason, NewVersion, RepositoryPath};
    use crate::shared::{ByteSize, PlanId, RunId, ServerId, Sha256};
    use crate::tasks::{SourceKind, TargetRole};

    fn base() -> Timestamp {
        arka_time::utc_at(2026, 1, 1, 3, 0, 0).unwrap()
    }

    fn version(i: i64, primary: DestinationId) -> BackupVersion {
        let created = base() + SignedDuration::from_hours(i * 7);
        let mut v = BackupVersion::record_delivered(
            NewVersion {
                id: VersionId::new(),
                plan: PlanId::from_uuid(uuid::Uuid::nil()),
                server: ServerId::from_uuid(uuid::Uuid::nil()),
                run: RunId::new(),
                kind: SourceKind::Files,
                created_at: created,
                file: RepositoryPath::new(format!("s/files-x/{i}.zip")).unwrap(),
                original_size: ByteSize::new(100),
                stored_size: ByteSize::new(10),
                sha256: Sha256::new("a".repeat(64)).unwrap(),
                contents: ContentsSummary::Files {
                    files: 1,
                    directories: 0,
                    breakdown: vec![],
                },
                warnings: 0,
                dedup: None,
            },
            primary,
            (ByteSize::new(10), Sha256::new("a".repeat(64)).unwrap()),
            created,
        );
        v.pull_events();
        v
    }

    fn keep_last(n: u32, min_keep: u32) -> RetentionPolicy {
        RetentionPolicy::new(
            NonZeroU32::new(n),
            None,
            None,
            None,
            NonZeroU32::new(min_keep).unwrap(),
        )
        .unwrap()
    }

    #[test]
    fn the_only_copy_a_repair_reads_from_is_kept_whatever_its_role() {
        let (primary, usb) = (DestinationId::new(), DestinationId::new());
        let mut versions: Vec<BackupVersion> = (0..3).map(|i| version(i, primary)).collect();
        for v in &mut versions {
            v.copy_stored(
                usb,
                TargetRole::Copy,
                (ByteSize::new(10), Sha256::new("a".repeat(64)).unwrap()),
                base(),
            )
            .unwrap();
        }
        versions[0].mark_copy_missing(primary, base()).unwrap();
        versions[0].request_redelivery(primary, base()).unwrap();
        let decision = DestinationRetention::evaluate(
            &keep_last(1, 1),
            &versions,
            usb,
            false,
            base() + SignedDuration::from_hours(720),
            None,
        );
        let deleted: Vec<VersionId> = decision.delete.iter().map(|(id, _)| *id).collect();
        assert_eq!(deleted, vec![versions[1].id()]);
    }

    #[test]
    fn the_primary_keeps_the_source_of_pending_copies() {
        let (primary, usb) = (DestinationId::new(), DestinationId::new());
        let mut versions: Vec<BackupVersion> = (0..5).map(|i| version(i, primary)).collect();
        // The two oldest still wait for the pen drive.
        for v in &mut versions[..2] {
            v.copy_pending(usb, TargetRole::Copy, base()).unwrap();
        }
        let decision = DestinationRetention::evaluate(
            &keep_last(1, 1),
            &versions,
            primary,
            true,
            base() + SignedDuration::from_hours(720),
            None,
        );
        let deleted: Vec<VersionId> = decision.delete.iter().map(|(id, _)| *id).collect();
        assert_eq!(deleted, vec![versions[2].id(), versions[3].id()]);
        // And the aggregate refuses it anyway.
        let mut oldest = versions[0].clone();
        assert!(
            oldest
                .delete_copy(
                    primary,
                    DeletionReason::Manual,
                    base() + SignedDuration::from_hours(720)
                )
                .is_err()
        );
    }

    #[test]
    fn each_destination_counts_its_own_copies() {
        let (primary, usb) = (DestinationId::new(), DestinationId::new());
        let mut versions: Vec<BackupVersion> = (0..4).map(|i| version(i, primary)).collect();
        // Only the last two reached the pen drive.
        for v in &mut versions[2..] {
            v.copy_stored(
                usb,
                TargetRole::Copy,
                (ByteSize::new(12), Sha256::new("b".repeat(64)).unwrap()),
                base(),
            )
            .unwrap();
        }
        let decision = DestinationRetention::evaluate(
            &keep_last(1, 1),
            &versions,
            usb,
            false,
            base() + SignedDuration::from_hours(720),
            None,
        );
        assert_eq!(
            decision
                .delete
                .iter()
                .map(|(id, _)| *id)
                .collect::<Vec<_>>(),
            vec![versions[2].id()]
        );
        assert_eq!(decision.kept_size, ByteSize::new(12));
    }

    #[test]
    fn deleting_the_last_copy_deletes_the_version() {
        let (primary, usb) = (DestinationId::new(), DestinationId::new());
        let mut v = version(0, primary);
        v.copy_stored(
            usb,
            TargetRole::Copy,
            (ByteSize::new(10), Sha256::new("a".repeat(64)).unwrap()),
            base(),
        )
        .unwrap();
        v.delete_copy(primary, DeletionReason::Manual, base())
            .unwrap();
        assert!(v.status().is_available(), "still in the pen drive");
        assert_eq!(v.readable_in(), vec![usb]);
        v.delete_copy(usb, DeletionReason::Manual, base()).unwrap();
        assert!(v.status().is_deleted());
        let names: Vec<_> = v
            .pull_events()
            .iter()
            .map(crate::DomainEvent::name)
            .collect();
        assert_eq!(
            names,
            [
                "VersionCopyStored",
                "VersionCopyDeleted",
                "VersionCopyDeleted",
                "VersionDeleted"
            ]
        );
    }

    proptest! {
        /// For any set of versions, pending copies, pins and policy: no pending copy is left
        /// without its source in the primary, and no destination goes below `min_keep`
        /// available copies; pinned versions are never deleted.
        #[test]
        fn per_destination_retention_properties(
            n in 1usize..18,
            pending_mask in any::<u32>(),
            stored_mask in any::<u32>(),
            pinned_mask in any::<u32>(),
            keep in 1u32..6,
            min_keep in 1u32..4,
        ) {
            let (primary, usb) = (DestinationId::new(), DestinationId::new());
            let mut versions: Vec<BackupVersion> =
                (0..n).map(|i| version(i64::try_from(i).unwrap(), primary)).collect();
            for (i, v) in versions.iter_mut().enumerate() {
                if pinned_mask & (1 << i) != 0 {
                    v.pin(base()).unwrap();
                }
                if pending_mask & (1 << i) != 0 {
                    v.copy_pending(usb, TargetRole::Copy, base()).unwrap();
                } else if stored_mask & (1 << i) != 0 {
                    v.copy_stored(usb, TargetRole::Copy,
                        (ByteSize::new(10), Sha256::new("a".repeat(64)).unwrap()), base()).unwrap();
                }
            }
            let policy = keep_last(keep, min_keep);
            let now = base() + SignedDuration::from_hours(9600);
            for (destination, is_primary) in [(primary, true), (usb, false)] {
                let available_before = versions
                    .iter()
                    .filter(|v| v.copy(destination).is_some_and(|c| c.state().is_available()))
                    .count();
                let decision = DestinationRetention::evaluate(
                    &policy, &versions, destination, is_primary, now, None);
                for (id, reason) in &decision.delete {
                    let v = versions.iter_mut().find(|v| v.id() == *id).unwrap();
                    prop_assert!(!v.is_pinned());
                    if is_primary {
                        prop_assert!(!v.has_pending_copies());
                    }
                    // The aggregate accepts every decision.
                    v.delete_copy(destination, *reason, now).unwrap();
                }
                let available_after = versions
                    .iter()
                    .filter(|v| v.copy(destination).is_some_and(|c| c.state().is_available()))
                    .count();
                let floor = usize::try_from(min_keep).unwrap().min(available_before);
                prop_assert!(available_after >= floor);
            }
            // Every pending copy still has its source in the primary.
            for v in &versions {
                if v.has_pending_copies() {
                    prop_assert!(v.copy(primary).is_some_and(|c| c.state().is_available()));
                }
            }
        }
    }
}
