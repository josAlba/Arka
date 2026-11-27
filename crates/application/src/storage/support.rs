//! Helpers shared by the Storage handlers, the `Storing` phase and the synchronizer.

use std::path::Path;

use arka_domain::catalog::{BackupVersion, RepositoryPath};
use arka_domain::shared::{ByteSize, DestinationId, Sha256, VersionId};
use arka_domain::storage::{Destination, DestinationName};
use arka_domain::tasks::BackupPlan;

use super::StorageContext;
use super::ports::{CopyEncryptor, DestinationRepository};
use crate::error::{AppError, ConflictKind};
use crate::ports::{Delivery, DestinationStore, StoreError, TransferContext, VersionRepository};

pub(crate) async fn load_destination(
    repo: &dyn DestinationRepository,
    id: DestinationId,
) -> Result<Destination, AppError> {
    repo.get(id)
        .await?
        .filter(|d| !d.is_removed())
        .ok_or_else(|| AppError::not_found("destination", id))
}

pub(crate) async fn ensure_name_free(
    repo: &dyn DestinationRepository,
    name: &DestinationName,
    except: Option<DestinationId>,
) -> Result<(), AppError> {
    match repo.find_by_name(name).await? {
        Some(other) if Some(other.id()) != except => Err(AppError::Conflict(
            ConflictKind::NameTaken(name.as_str().to_owned()),
        )),
        _ => Ok(()),
    }
}

/// Delivers a verified staged file to one destination: encrypted first if the destination
/// asks for it (wave 2B-crypt), written atomically by the store. Returns the size and SHA-256
/// of the file as it is in the destination.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn deliver(
    encryptor: &dyn CopyEncryptor,
    destination: &Destination,
    store: &dyn DestinationStore,
    staged: &Path,
    target: &RepositoryPath,
    sha256: &Sha256,
    delivery: Delivery,
    ctx: &TransferContext,
) -> Result<(ByteSize, Sha256), StoreError> {
    match encryptor.seal(destination, staged).await? {
        None => {
            let stored = store.store(staged, target, sha256, delivery, ctx).await?;
            Ok((stored.size, sha256.clone()))
        }
        Some(sealed) => {
            let sealed_target =
                RepositoryPath::new(format!("{}{}", target.as_str(), sealed.suffix))
                    .map_err(|e| StoreError::Io(e.to_string()))?;
            let stored = store
                .store(
                    &sealed.path,
                    &sealed_target,
                    &sealed.sha256,
                    Delivery::Move,
                    ctx,
                )
                .await?;
            Ok((stored.size, sealed.sha256))
        }
    }
}

/// What the retention needs of a plan (the plan itself, or the snapshot of a run).
#[derive(Debug, Clone, Copy)]
pub(crate) struct PlanRef<'a> {
    pub id: arka_domain::shared::PlanId,
    pub targets: &'a arka_domain::tasks::PlanTargets,
    pub retention: &'a arka_domain::tasks::RetentionPolicy,
}

impl<'a> PlanRef<'a> {
    pub(crate) fn of(plan: &'a BackupPlan) -> Self {
        Self {
            id: plan.id(),
            targets: plan.targets(),
            retention: plan.retention(),
        }
    }
}

/// What the retention of one destination deleted.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RetentionOutcome {
    pub deleted: u32,
    pub freed: ByteSize,
    /// `max_total_size` still exceeded (`RetentionQuotaExceeded`).
    pub quota_exceeded: bool,
    pub kept: ByteSize,
}

/// Applies the retention of `destination` for `plan` (SDD §7.4): the files of the copies it
/// decides are deleted from the store and the copies marked `Deleted`. A copy that cannot be
/// deleted is skipped (and retried next time). Never deletes `just_created`.
pub(crate) async fn apply_retention(
    ctx: &StorageContext,
    versions_repo: &dyn VersionRepository,
    plan: PlanRef<'_>,
    destination: DestinationId,
    store: &dyn DestinationStore,
    just_created: Option<VersionId>,
) -> Result<RetentionOutcome, AppError> {
    let Some(target) = plan.targets.get(destination) else {
        return Ok(RetentionOutcome::default());
    };
    let policy = *target.retention_or(plan.retention);
    let mut outcome = RetentionOutcome::default();
    if !policy.may_delete() {
        return Ok(outcome);
    }
    let versions = versions_repo.list_by_plan(plan.id).await?;
    let now = ctx.clock.now();
    let decision = ctx.calendar.destination_retention(
        &policy,
        &versions,
        destination,
        target.is_primary(),
        now,
        just_created,
    );
    for (id, reason) in &decision.delete {
        if Some(*id) == just_created {
            continue;
        }
        // Re-read: `PinVersion` may have landed meanwhile.
        let mut version: BackupVersion = match versions_repo.get(*id).await {
            Ok(Some(v)) => v,
            Ok(None) => continue,
            Err(e) => {
                tracing::warn!(version_id = %id, error = %e, "retention: version not re-read");
                continue;
            }
        };
        let size = version
            .copy(destination)
            .and_then(arka_domain::catalog::VersionCopy::stored_size)
            .unwrap_or_else(|| version.stored_size());
        if let Err(e) = version.delete_copy(destination, *reason, now) {
            tracing::warn!(version_id = %id, error = %e, "retention cannot delete the copy");
            continue;
        }
        match store.delete(version.file()).await {
            Ok(()) | Err(StoreError::NotFound(_)) => {}
            Err(e) => {
                tracing::warn!(version_id = %id, %destination, error = %e, "retention: file not deleted");
                continue;
            }
        }
        if let Err(e) = versions_repo.save(&mut version).await {
            tracing::error!(version_id = %id, error = %e, "retention: not recorded");
            continue;
        }
        outcome.deleted += 1;
        outcome.freed = outcome.freed + size;
    }
    outcome.quota_exceeded = decision.quota_exceeded;
    outcome.kept = decision.kept_size;
    Ok(outcome)
}

/// Parses the location typed in the wizard. A remote access is built like a server access
/// (its secret references derive from the destination id); `existing` keeps the stored
/// secrets and trusted fingerprints when editing.
pub(crate) fn parse_location(
    input: &super::dto::DestinationLocationInput,
    id: DestinationId,
    existing: Option<&arka_domain::storage::DestinationLocation>,
) -> Result<
    (
        arka_domain::storage::DestinationLocation,
        Vec<(arka_domain::inventory::SecretRef, secrecy::SecretString)>,
    ),
    AppError,
> {
    use arka_domain::inventory::{AccessKind, Host};
    use arka_domain::shared::ServerId;
    use arka_domain::storage::{DestinationLocation, RelativePath, ShareUrl, VolumeUuid};
    use arka_domain::tasks::RemotePath;

    use super::dto::DestinationLocationInput as L;
    Ok(match input {
        L::ThisMac => (DestinationLocation::ThisMac, Vec::new()),
        L::Volume {
            volume_uuid,
            root,
            share,
        } => (
            DestinationLocation::Volume {
                volume: VolumeUuid::new(volume_uuid)?,
                root: RelativePath::new(root)?,
                share: share
                    .as_deref()
                    .filter(|s| !s.trim().is_empty())
                    .map(ShareUrl::new)
                    .transpose()?,
            },
            Vec::new(),
        ),
        L::Remote {
            host,
            access,
            root,
            host_key,
        } => {
            if !matches!(access.kind(), AccessKind::Sftp | AccessKind::Ftp) {
                return Err(arka_domain::DomainError::DestinationKindMismatch {
                    kind: "remote",
                    location: access.kind().as_str(),
                }
                .into());
            }
            access.check()?;
            let previous = match existing {
                Some(DestinationLocation::Remote { access: a, .. })
                    if a.kind() == access.kind() =>
                {
                    Some(a)
                }
                _ => None,
            };
            let draft = access.build(ServerId::from_uuid(*id.as_uuid()), previous)?;
            let key = host_key
                .as_deref()
                .filter(|k| !k.trim().is_empty())
                .map(crate::commands::inputs::fingerprint)
                .transpose()?;
            (
                DestinationLocation::Remote {
                    host: Host::parse(host)?,
                    access: with_host_key(draft.access, key),
                    root: RemotePath::new(root)?,
                },
                draft.secrets,
            )
        }
    })
}

/// The secret references of a location (to forget them when it is removed).
pub(crate) fn location_secrets(
    location: &arka_domain::storage::DestinationLocation,
) -> Vec<arka_domain::inventory::SecretRef> {
    match location {
        arka_domain::storage::DestinationLocation::Remote { access, .. } => {
            crate::ports::secret_refs(access)
        }
        _ => Vec::new(),
    }
}

/// Sets the trusted SSH host key (SFTP) or TLS certificate (FTP) of a remote access, when
/// `key` is given.
pub(crate) fn with_host_key(
    access: arka_domain::inventory::Access,
    key: Option<arka_domain::inventory::HostKeyFingerprint>,
) -> arka_domain::inventory::Access {
    use arka_domain::inventory::Access;
    let Some(key) = key else {
        return access;
    };
    match access {
        Access::Sftp {
            port, user, auth, ..
        } => Access::Sftp {
            port,
            user,
            auth,
            host_key: Some(key),
        },
        Access::Ftp {
            port,
            user,
            secret,
            security,
            ..
        } => Access::Ftp {
            port,
            user,
            secret,
            security,
            certificate: Some(key),
        },
        other => other,
    }
}
