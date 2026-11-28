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

// --- Transfers and the maximum space of a destination (SDD §6.11.2, §6.11.3) ---------------

/// A transfer from or to `destination` is queued or running: its retention (and its quota)
/// waits (SDD §6.11.2).
pub(crate) async fn retention_paused(ctx: &StorageContext, destination: DestinationId) -> bool {
    match ctx.transfers.active().await {
        Ok(active) => active.iter().any(|t| t.touches(destination)),
        Err(e) => {
            tracing::warn!(%destination, error = %e, "transfers not read: retention waits");
            true
        }
    }
}

/// The versions of every plan (the deleted plans too: their copies still use space) and
/// the `min_keep` of each plan in `destination` (its retention there, or the plan's).
pub(crate) async fn quota_inputs(
    ctx: &StorageContext,
    destination: DestinationId,
) -> Result<
    (
        Vec<BackupVersion>,
        std::collections::BTreeMap<arka_domain::shared::PlanId, u32>,
    ),
    AppError,
> {
    quota_inputs_of(&*ctx.plans, &*ctx.versions, destination).await
}

/// [`quota_inputs`] over the repositories (the space watch has no `StorageContext`).
pub(crate) async fn quota_inputs_of(
    plans_repo: &dyn crate::ports::PlanRepository,
    versions_repo: &dyn VersionRepository,
    destination: DestinationId,
) -> Result<
    (
        Vec<BackupVersion>,
        std::collections::BTreeMap<arka_domain::shared::PlanId, u32>,
    ),
    AppError,
> {
    let plans = plans_repo.list().await?;
    let mut min_keep = std::collections::BTreeMap::new();
    let mut versions = Vec::new();
    for plan in &plans {
        if let Some(target) = plan.targets().get(destination) {
            min_keep.insert(
                plan.id(),
                target.retention_or(plan.retention()).min_keep().get(),
            );
        }
        versions.extend(
            versions_repo
                .list_by_plan(plan.id())
                .await?
                .into_iter()
                .filter(|v| v.copy(destination).is_some()),
        );
    }
    Ok((versions, min_keep))
}

/// The size of the next version of a plan: the average of its last versions × 1.2 (SDD
/// §10.9), or `fallback` (the estimate of `Preparing`) when it never stored one.
pub(crate) fn next_version_estimate(versions: &[BackupVersion], fallback: ByteSize) -> ByteSize {
    let mut sizes: Vec<&BackupVersion> = versions
        .iter()
        .filter(|v| !v.status().is_deleted())
        .collect();
    sizes.sort_by_key(|v| std::cmp::Reverse(v.created_at()));
    let last: Vec<u64> = sizes
        .iter()
        .take(5)
        .map(|v| v.stored_size().bytes())
        .collect();
    if last.is_empty() {
        return fallback;
    }
    let average = last.iter().sum::<u64>() / u64::try_from(last.len()).unwrap_or(1);
    ByteSize::new(average.saturating_add(average / 5))
}

/// Whether a new version of `incoming` bytes fits in the maximum space of `destination`
/// (`None`: it has no maximum).
pub(crate) async fn quota_fit(
    ctx: &StorageContext,
    destination: &Destination,
    incoming: ByteSize,
) -> Result<Option<arka_domain::services::QuotaFit>, AppError> {
    let Some(quota) = destination.quota() else {
        return Ok(None);
    };
    let (versions, min_keep) = quota_inputs(ctx, destination.id()).await?;
    Ok(Some(
        arka_domain::services::DestinationQuotaEvaluator::fits(
            quota,
            &versions,
            destination.id(),
            &min_keep,
            incoming,
        ),
    ))
}

/// The message of a version refused by the maximum space (actionable Spanish).
pub(crate) fn quota_reached_message(destination: &Destination) -> String {
    let max = destination.quota().map_or_else(String::new, |q| {
        format!(" ({})", crate::format::bytes(q.max()))
    });
    format!(
        "{} ha llegado a su espacio máximo{max}: sube el límite o revisa la retención",
        destination.name()
    )
}

/// Records what the copies use now in `destination` (`DestinationQuotaExceeded` /
/// `DestinationQuotaRestored`); `refused`: a version did not fit.
pub(crate) async fn observe_quota(
    ctx: &StorageContext,
    destination: DestinationId,
    used: Option<ByteSize>,
    refused: bool,
) {
    for attempt in 0..2 {
        let Ok(Some(mut d)) = ctx.destinations.get(destination).await else {
            return;
        };
        if d.is_removed() || (d.quota().is_none() && !d.is_quota_exceeded()) {
            return;
        }
        let used = match used {
            Some(u) => u,
            None => match quota_inputs(ctx, destination).await {
                Ok((versions, _)) => {
                    arka_domain::services::DestinationQuotaEvaluator::usage(&versions, destination)
                }
                Err(e) => {
                    tracing::warn!(%destination, error = %e, "quota usage not read");
                    return;
                }
            },
        };
        let was = d.is_quota_exceeded();
        if let Err(e) = d.observe_quota_usage(used, refused, ctx.clock.now()) {
            tracing::warn!(%destination, error = %e, "quota not observed");
            return;
        }
        if was == d.is_quota_exceeded() {
            return;
        }
        match ctx.destinations.save(&mut d).await {
            Ok(()) => return,
            Err(e) if attempt == 0 => tracing::debug!(error = %e, "quota observation: retrying"),
            Err(e) => tracing::warn!(%destination, error = %e, "quota observation not saved"),
        }
    }
}

/// What the maximum space freed in a destination.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct QuotaOutcome {
    pub deleted: u32,
    pub freed: ByteSize,
    pub exceeded: bool,
}

/// Applies the maximum space of `destination` after its retention (SDD §6.11.3): with
/// `FreeOldest` the oldest copies the safeguards allow are deleted (`Deleted { Retention {
/// destination_quota } }`); then records whether it is still over it. Never called before
/// the new copy is stored and verified, nor after a failed run.
pub(crate) async fn enforce_quota(
    ctx: &StorageContext,
    destination: DestinationId,
    store: &dyn DestinationStore,
) -> Result<QuotaOutcome, AppError> {
    use arka_domain::catalog::RetentionRule;
    let Some(d) = ctx.destinations.get(destination).await? else {
        return Ok(QuotaOutcome::default());
    };
    let Some(quota) = d.quota().copied() else {
        if d.is_quota_exceeded() {
            observe_quota(ctx, destination, Some(ByteSize::ZERO), false).await;
        }
        return Ok(QuotaOutcome::default());
    };
    let (versions, min_keep) = quota_inputs(ctx, destination).await?;
    let decision = arka_domain::services::DestinationQuotaEvaluator::evaluate(
        &quota,
        &versions,
        destination,
        &min_keep,
    );
    let mut outcome = QuotaOutcome::default();
    let mut used = decision.used;
    let now = ctx.clock.now();
    let reason = arka_domain::catalog::DeletionReason::Retention {
        rule: RetentionRule::DestinationQuota,
    };
    for (id, _, size) in &decision.delete {
        let mut version = match ctx.versions.get(*id).await {
            Ok(Some(v)) => v,
            Ok(None) => continue,
            Err(e) => {
                tracing::warn!(version_id = %id, error = %e, "quota: version not re-read");
                continue;
            }
        };
        if let Err(e) = version.delete_copy(destination, reason, now) {
            tracing::warn!(version_id = %id, error = %e, "quota cannot free the copy");
            continue;
        }
        match store.delete(version.file()).await {
            Ok(()) | Err(StoreError::NotFound(_)) => {}
            Err(e) => {
                tracing::warn!(version_id = %id, %destination, error = %e, "quota: file not deleted");
                continue;
            }
        }
        if let Err(e) = ctx.versions.save(&mut version).await {
            tracing::error!(version_id = %id, error = %e, "quota: not recorded");
            continue;
        }
        outcome.deleted += 1;
        outcome.freed = outcome.freed + *size;
        used = used.saturating_sub(*size);
    }
    outcome.exceeded = quota.is_exceeded(used);
    if outcome.deleted > 0 {
        tracing::info!(%destination, deleted = outcome.deleted, freed = %outcome.freed, "maximum space applied");
    }
    observe_quota(ctx, destination, Some(used), false).await;
    Ok(outcome)
}

pub(crate) async fn load_transfer(
    ctx: &StorageContext,
    id: arka_domain::shared::TransferId,
) -> Result<arka_domain::storage::DestinationTransfer, AppError> {
    ctx.transfers
        .get(id)
        .await?
        .ok_or_else(|| AppError::not_found("transfer", id))
}

/// No other transfer (queued or running) uses any of `destinations`.
pub(crate) async fn ensure_transfer_free(
    ctx: &StorageContext,
    destinations: &[DestinationId],
    except: Option<arka_domain::shared::TransferId>,
) -> Result<(), AppError> {
    let busy = ctx
        .transfers
        .active()
        .await?
        .iter()
        .any(|t| Some(t.id()) != except && destinations.iter().any(|d| t.touches(*d)));
    if busy {
        Err(AppError::Conflict(crate::error::ConflictKind::TransferBusy))
    } else {
        Ok(())
    }
}

/// The destination answers now (its store, mounted).
pub(crate) async fn is_connected(ctx: &StorageContext, destination: &Destination) -> bool {
    match ctx.stores.store(destination).await {
        Ok(store) => store.status().await.is_ok_and(|s| s.mounted),
        Err(_) => false,
    }
}

pub(crate) async fn ensure_connected(
    ctx: &StorageContext,
    destination: &Destination,
) -> Result<(), AppError> {
    if is_connected(ctx, destination).await {
        Ok(())
    } else {
        Err(AppError::Unavailable(format!(
            "{} no está conectado",
            destination.name()
        )))
    }
}

/// Both destinations are the same place: the same volume and folder (or one inside the
/// other), the same server and path, or both *Este Mac*.
pub(crate) fn same_location(a: &Destination, b: &Destination) -> bool {
    use arka_domain::storage::DestinationLocation as L;
    match (a.location(), b.location()) {
        (L::ThisMac, L::ThisMac) => true,
        (
            L::Volume {
                volume: va,
                root: ra,
                ..
            },
            L::Volume {
                volume: vb,
                root: rb,
                ..
            },
        ) => va == vb && (ra.is_within(rb) || rb.is_within(ra)),
        (
            L::Remote {
                host: ha,
                access: aa,
                root: ra,
            },
            L::Remote {
                host: hb,
                access: ab,
                root: rb,
            },
        ) => {
            ha == hb
                && aa.kind() == ab.kind()
                && (nested(ra.as_str(), rb.as_str()) || nested(rb.as_str(), ra.as_str()))
        }
        _ => false,
    }
}

/// `inner` is `outer` or inside it (by path segments).
fn nested(inner: &str, outer: &str) -> bool {
    let outer = outer.trim_end_matches('/');
    inner == outer || outer.is_empty() || inner.starts_with(&format!("{outer}/"))
}
