//! `Destination` aggregate (SDD §6.11, ADR-011).

use arka_time::Timestamp;
use uuid::Uuid;

use super::{
    AgeRecipient, DestinationEncryption, DestinationKind, DestinationLocation, DestinationName,
    DestinationQuota, DestinationStatus, KeyId, StorageEvent,
};
use crate::shared::{
    BandwidthPolicy, ByteSize, DedupKeyId, DedupRepoId, DestinationId, DomainError, DomainEvent,
    PackId,
};

/// Id of the default destination, *Este Mac* (the repository of the settings). Fixed so the
/// migration of existing data and every install agree on it.
pub const THIS_MAC_DESTINATION: DestinationId =
    DestinationId::from_uuid(Uuid::from_u128(0x0000_0000_0000_7000_8000_0000_0000_0001));

/// A place where versions are kept: this Mac, a disk, a pen drive, a NAS or a server. The
/// version is always built and verified in the staging area of this Mac; a destination only
/// receives it.
///
/// Invariants: the name is unique (checked by the application); the kind fits the location;
/// the default destination (*Este Mac*) cannot be removed nor relocated to another kind; a
/// destination used by plans cannot be removed (the caller passes how many use it); only
/// public encryption data is kept (SDD §16.1).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Destination {
    id: DestinationId,
    name: DestinationName,
    kind: DestinationKind,
    location: DestinationLocation,
    encryption: Option<DestinationEncryption>,
    /// The maximum space Arka may use here (SDD §6.11.3).
    quota: Option<DestinationQuota>,
    /// The copies are over the quota (`DestinationQuotaExceeded` was emitted).
    quota_exceeded: bool,
    /// The bandwidth limit of its reads and writes (SDD §10.17); `None` = no limit.
    bandwidth: Option<BandwidthPolicy>,
    status: DestinationStatus,
    enabled: bool,
    removed: bool,
    version: u64,
    events: Vec<DomainEvent>,
}

/// Raw state of a [`Destination`], used only by repositories to rehydrate it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DestinationParts {
    pub id: DestinationId,
    pub name: DestinationName,
    pub kind: DestinationKind,
    pub location: DestinationLocation,
    pub encryption: Option<DestinationEncryption>,
    pub quota: Option<DestinationQuota>,
    pub quota_exceeded: bool,
    pub bandwidth: Option<BandwidthPolicy>,
    pub status: DestinationStatus,
    pub enabled: bool,
    pub removed: bool,
    pub version: u64,
}

impl Destination {
    /// Adds a destination. Emits `DestinationAdded`.
    pub fn add(
        id: DestinationId,
        name: DestinationName,
        kind: DestinationKind,
        location: DestinationLocation,
        now: Timestamp,
    ) -> Result<Self, DomainError> {
        location.check_kind(kind)?;
        if kind == DestinationKind::ThisMac && id != THIS_MAC_DESTINATION {
            return Err(DomainError::InvalidTargets(
                "there is only one destination of this computer",
            ));
        }
        let mut destination = Self {
            id,
            name,
            kind,
            location,
            encryption: None,
            quota: None,
            quota_exceeded: false,
            bandwidth: None,
            status: DestinationStatus::Unknown,
            enabled: true,
            removed: false,
            version: 0,
            events: Vec::new(),
        };
        destination.push(StorageEvent::DestinationAdded {
            destination_id: id,
            name: destination.name.clone(),
            kind,
            occurred_at: now,
        });
        Ok(destination)
    }

    /// The default destination: the repository of this Mac. Emits `DestinationAdded`.
    pub fn this_mac(name: DestinationName, now: Timestamp) -> Self {
        let mut destination = Self {
            id: THIS_MAC_DESTINATION,
            name,
            kind: DestinationKind::ThisMac,
            location: DestinationLocation::ThisMac,
            encryption: None,
            quota: None,
            quota_exceeded: false,
            bandwidth: None,
            status: DestinationStatus::Unknown,
            enabled: true,
            removed: false,
            version: 0,
            events: Vec::new(),
        };
        destination.push(StorageEvent::DestinationAdded {
            destination_id: THIS_MAC_DESTINATION,
            name: destination.name.clone(),
            kind: DestinationKind::ThisMac,
            occurred_at: now,
        });
        destination
    }

    /// Rehydrates a destination. **Only for repositories**: emits no events.
    #[must_use]
    pub fn restore(parts: DestinationParts) -> Self {
        let DestinationParts {
            id,
            name,
            kind,
            location,
            encryption,
            quota,
            quota_exceeded,
            bandwidth,
            status,
            enabled,
            removed,
            version,
        } = parts;
        Self {
            id,
            name,
            kind,
            location,
            encryption,
            quota,
            quota_exceeded,
            bandwidth,
            status,
            enabled,
            removed,
            version,
            events: Vec::new(),
        }
    }

    /// Renames it, corrects its kind (a detected pen drive that is really a disk) or moves
    /// its root (`MoveDestinationRoot`, after the versions were moved). Emits
    /// `DestinationUpdated` when something changed.
    pub fn update(
        &mut self,
        name: DestinationName,
        kind: DestinationKind,
        location: DestinationLocation,
        now: Timestamp,
    ) -> Result<(), DomainError> {
        self.ensure_alive()?;
        location.check_kind(kind)?;
        if self.is_default() && kind != DestinationKind::ThisMac {
            return Err(DomainError::DestinationKindMismatch {
                kind: kind.as_str(),
                location: "thisMac",
            });
        }
        // Only the default destination is *Este Mac*: another one cannot become it (the
        // check of `add`, kept here for every caller, imports included).
        if !self.is_default() && kind == DestinationKind::ThisMac {
            return Err(DomainError::DestinationKindMismatch {
                kind: kind.as_str(),
                location: "notThisMac",
            });
        }
        if self.name != name || self.kind != kind || self.location != location {
            self.name = name;
            self.kind = kind;
            self.location = location;
            self.push(StorageEvent::DestinationUpdated {
                destination_id: self.id,
                name: self.name.clone(),
                kind,
                occurred_at: now,
            });
        }
        Ok(())
    }

    /// Sets (or removes, with `None`) the maximum space Arka may use here. Emits
    /// `DestinationQuotaChanged` when it changes; removing it clears the "over the quota"
    /// state.
    pub fn set_quota(
        &mut self,
        quota: Option<DestinationQuota>,
        now: Timestamp,
    ) -> Result<bool, DomainError> {
        self.ensure_alive()?;
        if self.quota == quota {
            return Ok(false);
        }
        let from = std::mem::replace(&mut self.quota, quota);
        if self.quota.is_none() {
            self.quota_exceeded = false;
        }
        self.push(StorageEvent::DestinationQuotaChanged {
            destination_id: self.id,
            name: self.name.clone(),
            from,
            to: quota,
            occurred_at: now,
        });
        Ok(true)
    }

    /// Sets (or removes, with `None`) the bandwidth limit of the destination (SDD §10.17).
    /// A policy without any limit is the same as none. Emits `DestinationBandwidthChanged`
    /// when it changes; returns whether it changed.
    pub fn set_bandwidth(
        &mut self,
        bandwidth: Option<BandwidthPolicy>,
        now: Timestamp,
    ) -> Result<bool, DomainError> {
        self.ensure_alive()?;
        let bandwidth = bandwidth.filter(|b| !b.is_unlimited());
        if self.bandwidth == bandwidth {
            return Ok(false);
        }
        let from = std::mem::replace(&mut self.bandwidth, bandwidth.clone());
        self.push(StorageEvent::DestinationBandwidthChanged {
            destination_id: self.id,
            name: self.name.clone(),
            from,
            to: bandwidth,
            occurred_at: now,
        });
        Ok(true)
    }

    /// The first incremental write created the deduplicated repository of this destination
    /// (ADR-013). Emits `DedupRepositoryInitialized`.
    pub fn dedup_repository_initialized(
        &mut self,
        repo_id: DedupRepoId,
        key: DedupKeyId,
        now: Timestamp,
    ) -> Result<(), DomainError> {
        self.ensure_alive()?;
        self.push(StorageEvent::DedupRepositoryInitialized {
            destination_id: self.id,
            name: self.name.clone(),
            repo_id,
            key,
            occurred_at: now,
        });
        Ok(())
    }

    /// A compaction of its deduplicated repository ended (SDD §10.16). Emits
    /// `DedupRepositoryPruned` when it deleted or rewrote something.
    pub fn dedup_repository_pruned(
        &mut self,
        packs_deleted: u32,
        packs_repacked: u32,
        bytes_freed: ByteSize,
        bytes_rewritten: ByteSize,
        now: Timestamp,
    ) -> Result<(), DomainError> {
        self.ensure_alive()?;
        if packs_deleted == 0 && packs_repacked == 0 && bytes_freed.is_zero() {
            return Ok(());
        }
        self.push(StorageEvent::DedupRepositoryPruned {
            destination_id: self.id,
            name: self.name.clone(),
            packs_deleted,
            packs_repacked,
            bytes_freed,
            bytes_rewritten,
            occurred_at: now,
        });
        Ok(())
    }

    /// Packs of its deduplicated repository are missing or do not match their name
    /// (SDD §10.8). Emits `DedupRepositoryDamaged` (sorted, without repetitions) when there
    /// is any.
    pub fn dedup_repository_damaged(
        &mut self,
        mut packs: Vec<PackId>,
        now: Timestamp,
    ) -> Result<(), DomainError> {
        self.ensure_alive()?;
        packs.sort_unstable();
        packs.dedup();
        if packs.is_empty() {
            return Ok(());
        }
        self.push(StorageEvent::DedupRepositoryDamaged {
            destination_id: self.id,
            name: self.name.clone(),
            packs,
            occurred_at: now,
        });
        Ok(())
    }

    /// What the copies of Arka use now (after a delivery and its retention), and whether a
    /// copy was just refused because it did not fit (`StopAndWarn`). Emits
    /// `DestinationQuotaExceeded` when it goes over the quota and `DestinationQuotaRestored`
    /// when it is back under it. Returns whether it is over the quota.
    pub fn observe_quota_usage(
        &mut self,
        used: ByteSize,
        refused: bool,
        now: Timestamp,
    ) -> Result<bool, DomainError> {
        self.ensure_alive()?;
        let Some(quota) = self.quota else {
            self.quota_exceeded = false;
            return Ok(false);
        };
        let over = refused || quota.is_exceeded(used);
        if over && !self.quota_exceeded {
            self.quota_exceeded = true;
            self.push(StorageEvent::DestinationQuotaExceeded {
                destination_id: self.id,
                name: self.name.clone(),
                used,
                max: quota.max(),
                occurred_at: now,
            });
        } else if !over && self.quota_exceeded {
            self.quota_exceeded = false;
            self.push(StorageEvent::DestinationQuotaRestored {
                destination_id: self.id,
                name: self.name.clone(),
                used,
                max: quota.max(),
                occurred_at: now,
            });
        }
        Ok(over)
    }

    /// The next copies are encrypted with `age` to `recipient` (SDD §16.1). The identity was
    /// sealed with the password in the destination before; only **public** data is kept
    /// here. `previous`: older keys of this destination (a re-activation keeps them).
    /// Emits `DestinationEncryptionEnabled`.
    pub fn enable_encryption(
        &mut self,
        recipient: AgeRecipient,
        key: KeyId,
        previous: Vec<(KeyId, AgeRecipient)>,
        now: Timestamp,
    ) -> Result<(), DomainError> {
        self.ensure_alive()?;
        if self.encryption.is_some() {
            return Err(DomainError::EncryptionState("already encrypted"));
        }
        let previous = previous.into_iter().filter(|(k, _)| *k != key).collect();
        self.encryption = Some(DestinationEncryption {
            recipient,
            key: key.clone(),
            previous,
            enabled_at: now,
        });
        self.push(StorageEvent::DestinationEncryptionEnabled {
            destination_id: self.id,
            name: self.name.clone(),
            key,
            occurred_at: now,
        });
        Ok(())
    }

    /// The next copies go in clear; the encrypted copies and the keys in the destination
    /// stay (they are needed to open them). Emits `DestinationEncryptionDisabled`.
    pub fn disable_encryption(&mut self, now: Timestamp) -> Result<(), DomainError> {
        self.ensure_alive()?;
        if self.encryption.take().is_none() {
            return Err(DomainError::EncryptionState("not encrypted"));
        }
        self.push(StorageEvent::DestinationEncryptionDisabled {
            destination_id: self.id,
            name: self.name.clone(),
            occurred_at: now,
        });
        Ok(())
    }

    /// The identity was sealed again with a new password; nothing else changes. Emits
    /// `DestinationPasswordChanged`.
    pub fn password_changed(
        &mut self,
        with_recovery_key: bool,
        now: Timestamp,
    ) -> Result<(), DomainError> {
        self.ensure_alive()?;
        if self.encryption.is_none() {
            return Err(DomainError::EncryptionState("not encrypted"));
        }
        self.push(StorageEvent::DestinationPasswordChanged {
            destination_id: self.id,
            name: self.name.clone(),
            with_recovery_key,
            occurred_at: now,
        });
        Ok(())
    }

    /// A new identity encrypts the next copies; the current key goes to `previous` (the
    /// copies already made keep theirs). Emits `DestinationKeyRotated`.
    pub fn rotate_key(
        &mut self,
        recipient: AgeRecipient,
        key: KeyId,
        now: Timestamp,
    ) -> Result<(), DomainError> {
        self.ensure_alive()?;
        let Some(current) = self.encryption.as_mut() else {
            return Err(DomainError::EncryptionState("not encrypted"));
        };
        if current.key == key || current.recipient == recipient {
            return Err(DomainError::EncryptionState(
                "the new key is the current one",
            ));
        }
        let from = std::mem::replace(&mut current.key, key.clone());
        let old_recipient = std::mem::replace(&mut current.recipient, recipient);
        current.previous.insert(0, (from.clone(), old_recipient));
        self.push(StorageEvent::DestinationKeyRotated {
            destination_id: self.id,
            name: self.name.clone(),
            from,
            to: key,
            occurred_at: now,
        });
        Ok(())
    }

    /// The volume was mounted, or the remote destination answered. Emits
    /// `DestinationConnected` when it was not connected.
    pub fn mark_connected(&mut self, now: Timestamp) -> Result<bool, DomainError> {
        self.ensure_alive()?;
        if self.status.is_connected() {
            return Ok(false);
        }
        self.status = DestinationStatus::Connected { since: now };
        self.push(StorageEvent::DestinationConnected {
            destination_id: self.id,
            name: self.name.clone(),
            kind: self.kind,
            occurred_at: now,
        });
        Ok(true)
    }

    /// The volume was unmounted, or the remote destination does not answer. Emits
    /// `DestinationDisconnected` when it was connected or unknown.
    pub fn mark_disconnected(&mut self, now: Timestamp) -> Result<bool, DomainError> {
        self.ensure_alive()?;
        if matches!(self.status, DestinationStatus::Disconnected { .. }) {
            return Ok(false);
        }
        self.status = DestinationStatus::Disconnected { since: now };
        self.push(StorageEvent::DestinationDisconnected {
            destination_id: self.id,
            name: self.name.clone(),
            kind: self.kind,
            occurred_at: now,
        });
        Ok(true)
    }

    /// The destination answers but cannot be used. Emits `DestinationError` when the reason
    /// changes.
    pub fn mark_unavailable(
        &mut self,
        code: impl Into<String>,
        message: impl Into<String>,
        now: Timestamp,
    ) -> Result<bool, DomainError> {
        self.ensure_alive()?;
        let message = message.into();
        if matches!(&self.status, DestinationStatus::Unavailable { reason, .. } if *reason == message)
        {
            return Ok(false);
        }
        self.status = DestinationStatus::Unavailable {
            reason: message.clone(),
            since: now,
        };
        self.push(StorageEvent::DestinationError {
            destination_id: self.id,
            name: self.name.clone(),
            kind: self.kind,
            code: code.into(),
            message,
            occurred_at: now,
        });
        Ok(true)
    }

    /// Turns the destination on or off (an imported configuration keeps what it said). The
    /// default destination is always on. Emits `DestinationUpdated` when it changes.
    pub fn set_enabled(&mut self, enabled: bool, now: Timestamp) -> Result<(), DomainError> {
        self.ensure_alive()?;
        if !enabled && self.is_default() {
            return Err(DomainError::DefaultDestination);
        }
        if self.enabled != enabled {
            self.enabled = enabled;
            self.push(StorageEvent::DestinationUpdated {
                destination_id: self.id,
                name: self.name.clone(),
                kind: self.kind,
                occurred_at: now,
            });
        }
        Ok(())
    }

    /// Removes the destination. `used_by_plans` = plans that have it as primary or copy.
    /// Emits `DestinationRemoved`.
    pub fn remove(&mut self, used_by_plans: usize, now: Timestamp) -> Result<(), DomainError> {
        self.ensure_alive()?;
        if self.is_default() {
            return Err(DomainError::DefaultDestination);
        }
        if used_by_plans > 0 {
            return Err(DomainError::DestinationInUse {
                plans: used_by_plans,
            });
        }
        self.removed = true;
        self.enabled = false;
        self.push(StorageEvent::DestinationRemoved {
            destination_id: self.id,
            name: self.name.clone(),
            occurred_at: now,
        });
        Ok(())
    }

    pub fn pull_events(&mut self) -> Vec<DomainEvent> {
        std::mem::take(&mut self.events)
    }

    fn push(&mut self, event: StorageEvent) {
        self.events.push(DomainEvent::Storage(event));
    }

    fn ensure_alive(&self) -> Result<(), DomainError> {
        if self.removed {
            Err(DomainError::InvalidTransition {
                from: "removed",
                action: "change a destination",
            })
        } else {
            Ok(())
        }
    }

    // --- Getters -------------------------------------------------------------------------

    #[must_use]
    pub const fn id(&self) -> DestinationId {
        self.id
    }

    #[must_use]
    pub const fn name(&self) -> &DestinationName {
        &self.name
    }

    #[must_use]
    pub const fn kind(&self) -> DestinationKind {
        self.kind
    }

    #[must_use]
    pub const fn location(&self) -> &DestinationLocation {
        &self.location
    }

    #[must_use]
    pub const fn encryption(&self) -> Option<&DestinationEncryption> {
        self.encryption.as_ref()
    }

    /// The bandwidth limit of the destination (`None` = no limit).
    #[must_use]
    pub const fn bandwidth(&self) -> Option<&BandwidthPolicy> {
        self.bandwidth.as_ref()
    }

    #[must_use]
    pub const fn quota(&self) -> Option<&DestinationQuota> {
        self.quota.as_ref()
    }

    /// The copies were over the quota the last time it was observed.
    #[must_use]
    pub const fn is_quota_exceeded(&self) -> bool {
        self.quota_exceeded
    }

    #[must_use]
    pub const fn status(&self) -> &DestinationStatus {
        &self.status
    }

    #[must_use]
    pub const fn is_enabled(&self) -> bool {
        self.enabled
    }

    #[must_use]
    pub const fn is_removed(&self) -> bool {
        self.removed
    }

    /// The *Este Mac* destination.
    #[must_use]
    pub fn is_default(&self) -> bool {
        self.id == THIS_MAC_DESTINATION
    }

    #[must_use]
    pub const fn version(&self) -> u64 {
        self.version
    }
}

#[cfg(test)]
mod tests {

    use super::*;
    use crate::storage::{RelativePath, VolumeUuid};

    fn now() -> Timestamp {
        arka_time::utc_at(2026, 11, 27, 10, 0, 0).unwrap()
    }

    fn usb() -> Destination {
        Destination::add(
            DestinationId::new(),
            DestinationName::new("Pendrive azul").unwrap(),
            DestinationKind::UsbStick,
            DestinationLocation::Volume {
                volume: VolumeUuid::new("1234-ABCD").unwrap(),
                root: RelativePath::new("Arka").unwrap(),
                share: None,
            },
            now(),
        )
        .unwrap()
    }

    #[test]
    fn a_destination_can_be_turned_off_but_not_the_default() {
        let mut d = usb();
        d.pull_events();
        d.set_enabled(false, now()).unwrap();
        assert!(!d.is_enabled());
        assert_eq!(d.pull_events().len(), 1);
        d.set_enabled(false, now()).unwrap();
        assert!(d.pull_events().is_empty(), "no change, no event");
        let mut mac = Destination::this_mac(DestinationName::new("Este Mac").unwrap(), now());
        assert!(matches!(
            mac.set_enabled(false, now()),
            Err(DomainError::DefaultDestination)
        ));
    }

    #[test]
    fn kind_must_fit_the_location() {
        let err = Destination::add(
            DestinationId::new(),
            DestinationName::new("x").unwrap(),
            DestinationKind::Sftp,
            DestinationLocation::Volume {
                volume: VolumeUuid::new("A").unwrap(),
                root: RelativePath::root(),
                share: None,
            },
            now(),
        )
        .unwrap_err();
        assert!(matches!(err, DomainError::DestinationKindMismatch { .. }));
        assert!(
            Destination::add(
                DestinationId::new(),
                DestinationName::new("x").unwrap(),
                DestinationKind::ThisMac,
                DestinationLocation::ThisMac,
                now(),
            )
            .is_err()
        );
    }

    #[test]
    fn only_the_default_destination_is_this_mac() {
        let mut d = usb();
        let err = d
            .update(
                d.name().clone(),
                DestinationKind::ThisMac,
                DestinationLocation::ThisMac,
                now(),
            )
            .unwrap_err();
        assert!(matches!(err, DomainError::DestinationKindMismatch { .. }));
        // The default one stays this Mac and can be updated as such.
        let mut mac = Destination::this_mac(DestinationName::new("Este Mac").unwrap(), now());
        mac.update(
            DestinationName::new("Este Mac").unwrap(),
            DestinationKind::ThisMac,
            DestinationLocation::ThisMac,
            now(),
        )
        .unwrap();
    }

    #[test]
    fn connection_changes_emit_events_once() {
        let mut d = usb();
        d.pull_events();
        assert!(d.mark_connected(now()).unwrap());
        assert!(!d.mark_connected(now()).unwrap());
        assert!(d.mark_disconnected(now()).unwrap());
        assert!(!d.mark_disconnected(now()).unwrap());
        assert!(d.mark_unavailable("Auth", "Credenciales", now()).unwrap());
        assert!(!d.mark_unavailable("Auth", "Credenciales", now()).unwrap());
        let names: Vec<_> = d.pull_events().iter().map(DomainEvent::name).collect();
        assert_eq!(
            names,
            [
                "DestinationConnected",
                "DestinationDisconnected",
                "DestinationError"
            ]
        );
    }

    #[test]
    fn quota_changes_and_transitions() {
        use crate::storage::QuotaPolicy;
        let mut d = usb();
        d.pull_events();
        let q = DestinationQuota::new(ByteSize::new(10_000_000_000), QuotaPolicy::FreeOldest, 90)
            .unwrap();
        assert!(d.set_quota(Some(q), now()).unwrap());
        assert!(!d.set_quota(Some(q), now()).unwrap());
        assert!(
            !d.observe_quota_usage(ByteSize::new(9_000_000_000), false, now())
                .unwrap()
        );
        assert!(
            d.observe_quota_usage(ByteSize::new(11_000_000_000), false, now())
                .unwrap()
        );
        assert!(
            d.observe_quota_usage(ByteSize::new(12_000_000_000), false, now())
                .unwrap()
        );
        assert!(d.is_quota_exceeded());
        assert!(
            !d.observe_quota_usage(ByteSize::new(8_000_000_000), false, now())
                .unwrap()
        );
        assert!(
            d.observe_quota_usage(ByteSize::new(8_000_000_000), true, now())
                .unwrap()
        );
        d.set_quota(None, now()).unwrap();
        assert!(!d.is_quota_exceeded());
        let names: Vec<_> = d.pull_events().iter().map(DomainEvent::name).collect();
        assert_eq!(
            names,
            [
                "DestinationQuotaChanged",
                "DestinationQuotaExceeded",
                "DestinationQuotaRestored",
                "DestinationQuotaExceeded",
                "DestinationQuotaChanged"
            ]
        );
    }

    #[test]
    fn encryption_lifecycle() {
        let mut d = usb();
        d.pull_events();
        let r1 = AgeRecipient::new(format!("age1{}", "q".repeat(58))).unwrap();
        let r2 = AgeRecipient::new(format!("age1{}", "p".repeat(58))).unwrap();
        let (k1, k2) = (KeyId::new("k1").unwrap(), KeyId::new("k2").unwrap());
        assert!(d.password_changed(false, now()).is_err());
        assert!(d.rotate_key(r2.clone(), k2.clone(), now()).is_err());
        d.enable_encryption(r1.clone(), k1.clone(), vec![], now())
            .unwrap();
        assert!(
            d.enable_encryption(r1.clone(), k1.clone(), vec![], now())
                .is_err()
        );
        d.password_changed(true, now()).unwrap();
        assert!(d.rotate_key(r1.clone(), k2.clone(), now()).is_err());
        d.rotate_key(r2.clone(), k2.clone(), now()).unwrap();
        let enc = d.encryption().unwrap();
        assert_eq!(enc.key, k2);
        assert_eq!(enc.previous, vec![(k1, r1)]);
        d.disable_encryption(now()).unwrap();
        assert!(d.encryption().is_none());
        assert!(d.disable_encryption(now()).is_err());
        let names: Vec<_> = d.pull_events().iter().map(DomainEvent::name).collect();
        assert_eq!(
            names,
            [
                "DestinationEncryptionEnabled",
                "DestinationPasswordChanged",
                "DestinationKeyRotated",
                "DestinationEncryptionDisabled"
            ]
        );
    }

    #[test]
    fn removal_rules() {
        let mut d = usb();
        assert_eq!(
            d.remove(2, now()),
            Err(DomainError::DestinationInUse { plans: 2 })
        );
        d.remove(0, now()).unwrap();
        assert!(d.is_removed());
        assert!(d.mark_connected(now()).is_err());
        let mut mac = Destination::this_mac(DestinationName::new("Este Mac").unwrap(), now());
        assert_eq!(mac.remove(0, now()), Err(DomainError::DefaultDestination));
        assert!(
            mac.update(
                DestinationName::new("Mac").unwrap(),
                DestinationKind::UsbStick,
                DestinationLocation::ThisMac,
                now()
            )
            .is_err()
        );
    }

    #[test]
    fn bandwidth_and_dedup_repository_events() {
        use crate::shared::{BandwidthPolicy, DedupKeyId, DedupRepoId, PackId, RateLimit};
        let mut d = usb();
        d.pull_events();
        let limit =
            BandwidthPolicy::new(Some(RateLimit::new(2_000_000).unwrap()), None, vec![]).unwrap();
        assert!(d.set_bandwidth(Some(limit.clone()), now()).unwrap());
        assert!(!d.set_bandwidth(Some(limit.clone()), now()).unwrap());
        assert_eq!(d.bandwidth(), Some(&limit));
        // A policy without any limit is no policy.
        assert!(
            d.set_bandwidth(Some(BandwidthPolicy::UNLIMITED), now())
                .unwrap()
        );
        assert_eq!(d.bandwidth(), None);
        assert!(!d.set_bandwidth(None, now()).unwrap());
        let names: Vec<_> = d.pull_events().iter().map(DomainEvent::name).collect();
        assert_eq!(
            names,
            vec!["DestinationBandwidthChanged", "DestinationBandwidthChanged"]
        );

        d.dedup_repository_initialized(DedupRepoId::new(), DedupKeyId::from_bytes([1; 8]), now())
            .unwrap();
        d.dedup_repository_pruned(0, 0, ByteSize::ZERO, ByteSize::ZERO, now())
            .unwrap();
        d.dedup_repository_pruned(3, 1, ByteSize::new(10), ByteSize::new(4), now())
            .unwrap();
        d.dedup_repository_damaged(vec![], now()).unwrap();
        let pack = PackId::from_bytes([9; 32]);
        d.dedup_repository_damaged(vec![pack, pack], now()).unwrap();
        let events = d.pull_events();
        let names: Vec<_> = events.iter().map(DomainEvent::name).collect();
        assert_eq!(
            names,
            vec![
                "DedupRepositoryInitialized",
                "DedupRepositoryPruned",
                "DedupRepositoryDamaged"
            ]
        );
        assert!(matches!(
            &events[2],
            DomainEvent::Storage(StorageEvent::DedupRepositoryDamaged { packs, .. }) if packs == &vec![pack]
        ));
    }
}
