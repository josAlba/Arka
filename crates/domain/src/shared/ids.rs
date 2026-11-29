//! UUID v7 identifiers of the aggregates.

use std::fmt;
use std::str::FromStr;

use uuid::Uuid;

use super::DomainError;

macro_rules! uuid_id {
    ($(#[$meta:meta])* $name:ident, $field:literal) => {
        $(#[$meta])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
        pub struct $name(Uuid);

        impl $name {
            /// Generates a new time-ordered (UUID v7) identifier.
            #[must_use]
            pub fn new() -> Self {
                Self(Uuid::now_v7())
            }

            /// Wraps an existing UUID (e.g. when rehydrating from storage).
            #[must_use]
            pub const fn from_uuid(uuid: Uuid) -> Self {
                Self(uuid)
            }

            #[must_use]
            pub const fn as_uuid(&self) -> &Uuid {
                &self.0
            }
        }

        impl Default for $name {
            fn default() -> Self {
                Self::new()
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                fmt::Display::fmt(&self.0, f)
            }
        }

        impl FromStr for $name {
            type Err = DomainError;

            fn from_str(s: &str) -> Result<Self, Self::Err> {
                Uuid::parse_str(s)
                    .map(Self)
                    .map_err(|e| DomainError::invalid($field, e.to_string()))
            }
        }

        impl From<Uuid> for $name {
            fn from(uuid: Uuid) -> Self {
                Self(uuid)
            }
        }
    };
}

uuid_id!(
    /// Identifier of a [`crate::inventory::Server`].
    ServerId,
    "server_id"
);
uuid_id!(
    /// Identifier of a [`crate::inventory::ServerGroup`].
    ServerGroupId,
    "server_group_id"
);
uuid_id!(
    /// Identifier of an image uploaded as the icon of a server or a group (SDD §6.10.1).
    ImageId,
    "image_id"
);
uuid_id!(
    /// Identifier of a [`crate::tasks::BackupPlan`].
    PlanId,
    "plan_id"
);
uuid_id!(
    /// Identifier of a [`crate::execution::BackupRun`].
    RunId,
    "run_id"
);
uuid_id!(
    /// Identifier of a [`crate::catalog::BackupVersion`].
    VersionId,
    "version_id"
);
uuid_id!(
    /// Identifier of a [`crate::restore::RestoreJob`].
    RestoreId,
    "restore_id"
);
uuid_id!(
    /// Identifier of a [`crate::restore::RestoreItem`].
    RestoreItemId,
    "restore_item_id"
);
uuid_id!(
    /// Identifier of a [`crate::source_control::GitRepository`].
    GitRepoId,
    "git_repo_id"
);
uuid_id!(
    /// Identifier of a storage destination (SDD §6.11). The space watch (SDD §10.9)
    /// and the alerts name it too.
    DestinationId,
    "destination_id"
);
uuid_id!(
    /// Identifier of a [`crate::storage::DestinationTransfer`] (SDD §6.11.2).
    TransferId,
    "transfer_id"
);
uuid_id!(
    /// Identifier of an [`crate::ops::Alert`] of the notification centre (SDD §10.10).
    AlertId,
    "alert_id"
);
uuid_id!(
    /// Identifier of a [`crate::drill::RestoreDrill`] (a restore drill, SDD §10.11).
    DrillId,
    "drill_id"
);
uuid_id!(
    /// Identifier of a deduplicated repository inside a destination (`repo_id` of its
    /// `repo.json`, ADR-013).
    DedupRepoId,
    "dedup_repo_id"
);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_are_v7_and_roundtrip() {
        let id = ServerId::new();
        assert_eq!(id.as_uuid().get_version_num(), 7);
        let parsed: ServerId = id.to_string().parse().unwrap();
        assert_eq!(parsed, id);
        assert_eq!(PlanId::from_uuid(*id.as_uuid()).as_uuid(), id.as_uuid());
    }

    #[test]
    fn invalid_id_is_rejected() {
        assert!("nope".parse::<RunId>().is_err());
    }
}
