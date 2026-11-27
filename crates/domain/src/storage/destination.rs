//! `Destination` aggregate (SDD §6.11, ADR-011).

use chrono::{DateTime, Utc};
use uuid::Uuid;

use super::{
    DestinationEncryption, DestinationKind, DestinationLocation, DestinationName,
    DestinationStatus, StorageEvent,
};
use crate::shared::{DestinationId, DomainError, DomainEvent};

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
/// public encryption data is kept (none until wave 2B-crypt).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Destination {
    id: DestinationId,
    name: DestinationName,
    kind: DestinationKind,
    location: DestinationLocation,
    encryption: Option<DestinationEncryption>,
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
        now: DateTime<Utc>,
    ) -> Result<Self, DomainError> {
        location.check_kind(kind)?;
        if kind == DestinationKind::ThisMac && id != THIS_MAC_DESTINATION {
            return Err(DomainError::InvalidTargets(
                "there is only one \"Este Mac\" destination",
            ));
        }
        let mut destination = Self {
            id,
            name,
            kind,
            location,
            encryption: None,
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
    pub fn this_mac(name: DestinationName, now: DateTime<Utc>) -> Self {
        let mut destination = Self {
            id: THIS_MAC_DESTINATION,
            name,
            kind: DestinationKind::ThisMac,
            location: DestinationLocation::ThisMac,
            encryption: None,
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
        now: DateTime<Utc>,
    ) -> Result<(), DomainError> {
        self.ensure_alive()?;
        location.check_kind(kind)?;
        if self.is_default() && kind != DestinationKind::ThisMac {
            return Err(DomainError::DestinationKindMismatch {
                kind: kind.as_str(),
                location: "thisMac",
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

    /// The volume was mounted, or the remote destination answered. Emits
    /// `DestinationConnected` when it was not connected.
    pub fn mark_connected(&mut self, now: DateTime<Utc>) -> Result<bool, DomainError> {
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
    pub fn mark_disconnected(&mut self, now: DateTime<Utc>) -> Result<bool, DomainError> {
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
        now: DateTime<Utc>,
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

    /// Removes the destination. `used_by_plans` = plans that have it as primary or copy.
    /// Emits `DestinationRemoved`.
    pub fn remove(&mut self, used_by_plans: usize, now: DateTime<Utc>) -> Result<(), DomainError> {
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
    use chrono::TimeZone;

    use super::*;
    use crate::storage::{RelativePath, VolumeUuid};

    fn now() -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 11, 27, 10, 0, 0).unwrap()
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
}
