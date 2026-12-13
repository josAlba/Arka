//! Helpers shared by the Storage handlers, the `Storing` phase and the synchronizer.

use arka_time::Timestamp;
use std::path::Path;

use arka_domain::catalog::{BackupVersion, RepositoryPath};
use arka_domain::shared::{ByteSize, DestinationId, Sha256, VersionId};
use arka_domain::storage::{Destination, DestinationName, KeyId};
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

/// What a delivery left in a destination.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Delivered {
    /// The file in the destination (`.zip.age` when it encrypts).
    pub path: RepositoryPath,
    pub size: ByteSize,
    /// SHA-256 of the file as it is in the destination.
    pub sha256: Sha256,
    /// The key of an encrypted copy.
    pub key: Option<KeyId>,
    /// How long the write took (the speed statistics, SDD §6.11.1).
    pub elapsed_ms: u64,
}

impl Delivered {
    /// `(size, sha256)` as the copies record them.
    pub(crate) fn stored(&self) -> (ByteSize, Sha256) {
        (self.size, self.sha256.clone())
    }
}

/// Delivers a verified staged file to one destination: encrypted first if the destination
/// asks for it (SDD §16.1), written atomically by the store.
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
) -> Result<Delivered, StoreError> {
    match encryptor.seal(destination, staged).await? {
        None => {
            let started = std::time::Instant::now();
            let stored = store.store(staged, target, sha256, delivery, ctx).await?;
            Ok(Delivered {
                path: target.clone(),
                size: stored.size,
                sha256: sha256.clone(),
                key: None,
                elapsed_ms: elapsed_ms(started),
            })
        }
        Some(sealed) => {
            let sealed_target = target.sealed();
            let started = std::time::Instant::now();
            let stored = store
                .store(
                    &sealed.path,
                    &sealed_target,
                    &sealed.sha256,
                    Delivery::Move,
                    ctx,
                )
                .await;
            let stored = match stored {
                Ok(stored) => stored,
                Err(e) => {
                    discard(&sealed.path).await;
                    return Err(e);
                }
            };
            Ok(Delivered {
                path: sealed_target,
                size: stored.size,
                sha256: sealed.sha256,
                key: Some(sealed.key),
                elapsed_ms: elapsed_ms(started),
            })
        }
    }
}

/// A sealed temporary file that was not moved (the staging area is cleaned up anyway).
async fn discard(path: &Path) {
    tracing::debug!(path = %path.display(), "sealed copy not delivered: left for the cleanup");
}

pub(crate) fn elapsed_ms(started: std::time::Instant) -> u64 {
    u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX)
}

/// Delivers the index of a version next to it (`store_index`); a destination that encrypts
/// gets it encrypted too (`<version>.index.sqlite.age`, SDD §12.3). A failure is only logged:
/// the index travels inside the zip.
pub(crate) async fn deliver_index(
    encryptor: &dyn CopyEncryptor,
    destination: &Destination,
    store: &dyn DestinationStore,
    index: &Path,
    target: &RepositoryPath,
) {
    let result = match encryptor.seal(destination, index).await {
        Ok(None) => store.store_index(index, target, Delivery::Copy).await,
        Ok(Some(sealed)) => {
            store
                .store_index(&sealed.path, &target.sealed(), Delivery::Move)
                .await
        }
        Err(e) => Err(e),
    };
    if let Err(e) = result {
        tracing::warn!(version = %target, error = %e, "version index not delivered (it stays inside the zip)");
    }
}

/// Appends a measured transfer to the speed statistics of a destination (SDD §6.11.1).
/// Small transfers say nothing about the sustained speed and are not recorded (the quick
/// measure always is), and neither are the ones a bandwidth limit slowed down (`throttled`,
/// SDD §10.17): they would measure the limit, not the destination.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn record_speed(
    outbox: &dyn crate::ports::OutboxWriter,
    destination: DestinationId,
    direction: arka_domain::storage::SpeedDirection,
    origin: arka_domain::storage::SpeedOrigin,
    bytes: ByteSize,
    elapsed_ms: u64,
    open_ms: Option<u64>,
    throttled: bool,
    now: Timestamp,
) {
    if throttled {
        tracing::debug!(%destination, "speed sample discarded: a bandwidth limit slowed it down");
        return;
    }
    let sample = arka_domain::storage::SpeedSample {
        at: now,
        direction,
        origin,
        bytes,
        elapsed_ms,
        open_ms,
    };
    if !sample.counts() {
        return;
    }
    let event = arka_domain::shared::DomainEvent::Storage(
        arka_domain::storage::StorageEvent::DestinationSpeedMeasured {
            destination_id: destination,
            direction,
            origin,
            bytes,
            elapsed_ms,
            open_ms,
            occurred_at: now,
        },
    );
    if let Err(e) = outbox.append(vec![event]).await {
        tracing::warn!(%destination, error = %e, "speed sample not recorded");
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
    let mut trees_deleted = 0u32;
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
        let Some(deleted) = release_copy(
            ctx,
            versions_repo,
            *id,
            destination,
            store,
            *reason,
            "retention",
        )
        .await
        else {
            continue;
        };
        outcome.deleted += 1;
        if deleted.tree {
            // Its chunks are freed by the compaction (SDD §7.5).
            trees_deleted += 1;
        } else {
            outcome.freed = outcome.freed + deleted.size;
        }
    }
    if trees_deleted > 0 {
        ctx.compaction
            .compact(destination, super::ports::CompactionReason::AfterRetention);
    }
    outcome.quota_exceeded = decision.quota_exceeded;
    outcome.kept = decision.kept_size;
    Ok(outcome)
}

/// A copy released by [`release_copy`].
pub(crate) struct ReleasedCopy {
    /// It was the tree of a deduplicated version (its chunks go with the compaction).
    pub tree: bool,
    /// What the copy took in the destination.
    pub size: ByteSize,
}

/// Deletes the copy of `id` in `destination` for the retention (or the maximum space): first
/// marks it `Deleted` in the registry, re-reading the version and deciding again if it
/// changed meanwhile (a version pinned meanwhile is never touched, SDD §6.5, §7.4), and only
/// then deletes its file. A file that cannot be deleted stays for the synchronizer, which
/// purges the files of deleted copies (SDD §10.6); it is poked now. `None`: nothing deleted.
pub(crate) async fn release_copy(
    ctx: &StorageContext,
    versions_repo: &dyn VersionRepository,
    id: VersionId,
    destination: DestinationId,
    store: &dyn DestinationStore,
    reason: arka_domain::catalog::DeletionReason,
    what: &'static str,
) -> Option<ReleasedCopy> {
    let now = ctx.clock.now();
    let marked = crate::catalog_update::update_version(versions_repo, id, |version| {
        let size = version
            .copy(destination)
            .and_then(arka_domain::catalog::VersionCopy::stored_size)
            .unwrap_or_else(|| version.stored_size());
        let file = version.copy_file(destination);
        if let Err(e) = version.delete_copy(destination, reason, now) {
            tracing::warn!(version_id = %id, error = %e, what, "the copy cannot be deleted");
            return Ok(None);
        }
        Ok(Some((size, file)))
    })
    .await;
    let (version, (size, file)) = match marked {
        Ok(Some(marked)) => marked,
        Ok(None) => return None,
        Err(e) => {
            tracing::error!(version_id = %id, error = %e, what, "copy deletion not recorded");
            return None;
        }
    };
    let tree = match delete_copy_file(ctx, destination, store, &version, &file).await {
        Ok(tree) => tree,
        Err(e) => {
            tracing::warn!(version_id = %id, %destination, error = %e, what, "file not deleted: the synchronizer purges it");
            ctx.sync.deliver_now(Some(destination));
            false
        }
    };
    Some(ReleasedCopy { tree, size })
}

/// Deletes the file of a copy (`file`, the name it has in `destination`). The copy of a
/// deduplicated version is its tree, deleted through the repository so its references are
/// uncounted (its chunks stay until the compaction, SDD §7.5); anything else goes through
/// the store. Absent is fine. Returns whether it was a tree.
pub(crate) async fn delete_copy_file(
    ctx: &StorageContext,
    destination: DestinationId,
    store: &dyn DestinationStore,
    version: &BackupVersion,
    file: &RepositoryPath,
) -> Result<bool, StoreError> {
    if version.format().is_dedup()
        && let Ok(Some(d)) = ctx.destinations.get(destination).await
        && ctx.repositories.delete_tree(&d, file).await?
    {
        return Ok(true);
    }
    match store.delete(file).await {
        Ok(()) | Err(StoreError::NotFound(_)) => Ok(false),
        Err(e) => Err(e),
    }
}

/// The shared space of the deduplicated repository of `destination` (`None`: none of
/// `versions` is a deduplicated copy there, or it cannot be read): what the maximum space
/// counts instead of the stored sizes of those copies (ADR-013 §5).
pub(crate) async fn shared_space_of(
    repositories: &dyn super::dedup::DedupRepositories,
    destination: &Destination,
    versions: &[BackupVersion],
) -> Option<arka_domain::services::RepositorySpace> {
    let id = destination.id();
    let dedup: Vec<&BackupVersion> = versions
        .iter()
        .filter(|v| v.format().is_dedup() && v.copy(id).is_some())
        .collect();
    if dedup.is_empty() {
        return None;
    }
    let trees: std::collections::HashMap<String, (VersionId, arka_domain::shared::PlanId)> = dedup
        .iter()
        .filter(|v| v.copy(id).is_some_and(|c| c.state().holds_file()))
        .map(|v| (v.copy_file(id).as_str().to_owned(), (v.id(), v.plan_id())))
        .collect();
    match repositories.space(destination, &trees).await {
        Ok(space) => space,
        Err(e) => {
            tracing::warn!(destination = %id, error = %e, "shared space not read: counted by copies");
            None
        }
    }
}

/// [`shared_space_of`] with the repositories of the context.
pub(crate) async fn shared_space(
    ctx: &StorageContext,
    destination: &Destination,
    versions: &[BackupVersion],
) -> Option<arka_domain::services::RepositorySpace> {
    shared_space_of(&*ctx.repositories, destination, versions).await
}

/// What the copies use in `destination`, the shared repository counted once.
pub(crate) fn quota_usage(
    versions: &[BackupVersion],
    destination: DestinationId,
    space: Option<&arka_domain::services::RepositorySpace>,
) -> ByteSize {
    use arka_domain::services::DestinationQuotaEvaluator as Q;
    match space {
        Some(space) => Q::usage_shared(versions, destination, space),
        None => Q::usage(versions, destination),
    }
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
        L::S3 {
            provider,
            endpoint,
            region,
            bucket,
            prefix,
            path_style,
            access_key,
            secret_key,
        } => {
            use arka_domain::storage::{AccessKeyId, BucketName, HttpsUrl, S3Region};
            let previous = match existing {
                Some(DestinationLocation::S3 { secret, .. }) => Some(secret.clone()),
                _ => None,
            };
            let (secret, secrets) = cloud_secret(id, "s3", "secret", secret_key, previous)?;
            let bucket = BucketName::new(bucket)?;
            let endpoint = endpoint
                .as_deref()
                .filter(|e| !e.trim().is_empty())
                .map(HttpsUrl::new)
                .transpose()?;
            (
                DestinationLocation::S3 {
                    provider: (*provider).into(),
                    endpoint,
                    region: S3Region::new(region)?,
                    // Dots or capitals in the name break virtual-hosted URLs.
                    path_style: *path_style || !bucket.dns_safe(),
                    bucket,
                    prefix: RelativePath::new(prefix)?,
                    access_key: AccessKeyId::new(access_key)?,
                    secret,
                },
                secrets,
            )
        }
        L::WebDav {
            url,
            root,
            user,
            password,
        } => {
            let previous = match existing {
                Some(DestinationLocation::WebDav { secret, .. }) => Some(secret.clone()),
                _ => None,
            };
            let (secret, secrets) = cloud_secret(id, "webdav", "password", password, previous)?;
            (
                DestinationLocation::WebDav {
                    url: arka_domain::storage::HttpsUrl::new(url)?,
                    root: RelativePath::new(root)?,
                    user: arka_domain::inventory::Username::new(user)?,
                    secret,
                },
                secrets,
            )
        }
    })
}

/// The keychain reference of the secret of a cloud destination (`arka/<id>/<kind>/<purpose>`,
/// like the accesses) and the secret to store: a new one replaces the stored one; none
/// keeps the previous reference (editing) and is required for a new destination.
#[allow(clippy::type_complexity)]
fn cloud_secret(
    id: DestinationId,
    kind: &str,
    purpose: &str,
    given: &Option<secrecy::SecretString>,
    previous: Option<arka_domain::inventory::SecretRef>,
) -> Result<
    (
        arka_domain::inventory::SecretRef,
        Vec<(arka_domain::inventory::SecretRef, secrecy::SecretString)>,
    ),
    AppError,
> {
    use secrecy::ExposeSecret as _;
    let given = given
        .as_ref()
        .filter(|s| !s.expose_secret().trim().is_empty());
    match (given, previous) {
        (Some(secret), _) => {
            let reference =
                arka_domain::inventory::SecretRef::new(format!("arka/{id}/{kind}/{purpose}"))?;
            Ok((reference.clone(), vec![(reference, secret.clone())]))
        }
        (None, Some(reference)) => Ok((reference, Vec::new())),
        (None, None) => Err(arka_domain::DomainError::InvalidValue {
            field: "secret",
            reason: format!("the {purpose} is required"),
        }
        .into()),
    }
}

/// The secret references of a location (to forget them when it is removed).
pub(crate) fn location_secrets(
    location: &arka_domain::storage::DestinationLocation,
) -> Vec<arka_domain::inventory::SecretRef> {
    match location {
        arka_domain::storage::DestinationLocation::Remote { access, .. } => {
            crate::ports::secret_refs(access)
        }
        arka_domain::storage::DestinationLocation::S3 { secret, .. }
        | arka_domain::storage::DestinationLocation::WebDav { secret, .. } => {
            vec![secret.clone()]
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
            port,
            user,
            auth,
            jump,
            ..
        } => Access::Sftp {
            port,
            user,
            auth,
            host_key: Some(key),
            jump,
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
    for plan in &plans {
        if let Some(target) = plan.targets().get(destination) {
            min_keep.insert(
                plan.id(),
                target.retention_or(plan.retention()).min_keep().get(),
            );
        }
    }
    // One query filtered by destination, without deleted versions: never one listing per plan.
    let versions = versions_repo.list_by_destination(destination).await?;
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
    let space = shared_space(ctx, destination, &versions).await;
    Ok(Some(match &space {
        Some(space) => arka_domain::services::DestinationQuotaEvaluator::fits_shared(
            quota,
            &versions,
            destination.id(),
            &min_keep,
            incoming,
            space,
        ),
        None => arka_domain::services::DestinationQuotaEvaluator::fits(
            quota,
            &versions,
            destination.id(),
            &min_keep,
            incoming,
        ),
    }))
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
                    let space = shared_space(ctx, &d, &versions).await;
                    quota_usage(&versions, destination, space.as_ref())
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
    let space = shared_space(ctx, &d, &versions).await;
    let decision = match &space {
        Some(space) => arka_domain::services::DestinationQuotaEvaluator::evaluate_shared(
            &quota,
            &versions,
            destination,
            &min_keep,
            space,
        ),
        None => arka_domain::services::DestinationQuotaEvaluator::evaluate(
            &quota,
            &versions,
            destination,
            &min_keep,
        ),
    };
    let mut outcome = QuotaOutcome::default();
    // What the planner says is left once everything it can free is freed: it already
    // discounts the garbage of the repository and the trees a compaction releases. Only a
    // deletion that fails has to be added back.
    let mut used = decision.used_after;
    let reason = arka_domain::catalog::DeletionReason::Retention {
        rule: RetentionRule::DestinationQuota,
    };
    for (id, _, frees) in &decision.delete {
        let Some(deleted) = release_copy(
            ctx,
            &*ctx.versions,
            *id,
            destination,
            store,
            reason,
            "quota",
        )
        .await
        else {
            used = used + *frees;
            continue;
        };
        let tree = deleted.tree;
        outcome.deleted += 1;
        // A tree frees its chunks only when the compaction deletes them: until then the
        // destination still uses them (ADR-013 §5).
        if !tree {
            outcome.freed = outcome.freed + *frees;
        }
    }
    if decision.compact {
        ctx.compaction
            .compact(destination, super::ports::CompactionReason::Quota);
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
        (
            L::S3 {
                endpoint: ea,
                region: rga,
                bucket: ba,
                prefix: pa,
                ..
            },
            L::S3 {
                endpoint: eb,
                region: rgb,
                bucket: bb,
                prefix: pb,
                ..
            },
        ) => {
            ea.as_ref().map(arka_domain::storage::HttpsUrl::host)
                == eb.as_ref().map(arka_domain::storage::HttpsUrl::host)
                && (ea.is_some() || rga == rgb)
                && ba == bb
                && (pa.is_within(pb) || pb.is_within(pa))
        }
        (
            L::WebDav {
                url: ua, root: ra, ..
            },
            L::WebDav {
                url: ub, root: rb, ..
            },
        ) => {
            let a = format!("{}{}", ua.host(), ua.path());
            let b = format!("{}{}", ub.host(), ub.path());
            let ra = format!("{}/{}", a, ra.as_str());
            let rb = format!("{}/{}", b, rb.as_str());
            nested(ra.trim_end_matches('/'), rb.trim_end_matches('/'))
                || nested(rb.trim_end_matches('/'), ra.trim_end_matches('/'))
        }
        _ => false,
    }
}

/// `inner` is `outer` or inside it (by path segments).
fn nested(inner: &str, outer: &str) -> bool {
    let outer = outer.trim_end_matches('/');
    inner == outer || outer.is_empty() || inner.starts_with(&format!("{outer}/"))
}

/// The store of a destination that must be reachable now (`Unavailable` otherwise).
pub(crate) async fn connected_store(
    ctx: &StorageContext,
    destination: &Destination,
) -> Result<std::sync::Arc<dyn DestinationStore>, AppError> {
    let store = ctx.stores.store(destination).await?;
    if !store.status().await.is_ok_and(|s| s.mounted) {
        return Err(AppError::Unavailable(format!(
            "{} no está conectado",
            destination.name()
        )));
    }
    Ok(store)
}

/// Seals `identity` with the password and (when given) the recovery key, and writes the
/// key files of the destination (SDD §16.1): `identity.age`, `identity.recovery.age` and
/// `recipients.txt`.
pub(crate) async fn write_keys(
    ctx: &StorageContext,
    destination: &Destination,
    store: &dyn DestinationStore,
    identity: &super::crypto::UnlockedIdentity,
    password: &secrecy::SecretString,
    recovery_key: Option<&secrecy::SecretString>,
) -> Result<(), AppError> {
    use super::crypto::{IDENTITY_FILE, RECIPIENTS_FILE, RECOVERY_FILE, recipients_file};
    let encryptor = ctx.keys.encryptor();
    let by_password = encryptor.seal_identity(identity, password).await?;
    let by_recovery = match recovery_key {
        Some(key) => Some(encryptor.seal_identity(identity, key).await?),
        None => None,
    };
    let keys = encryptor.keys_of(identity)?;
    // The recovery copy first: a password file that opens keys the recovery file does not
    // know would leave the recovery key behind.
    if let Some(bytes) = by_recovery {
        store.write_meta(RECOVERY_FILE, bytes).await?;
    }
    store.write_meta(IDENTITY_FILE, by_password).await?;
    store
        .write_meta(
            RECIPIENTS_FILE,
            recipients_file(destination.name().as_str(), &keys),
        )
        .await?;
    Ok(())
}

/// A version can be read now (SDD §16.1): a copy in clear holds it, or an encrypted copy
/// whose destination is unlocked (or remembers its password). Otherwise
/// `destination_locked` with the first destination to unlock.
pub(crate) async fn ensure_readable(
    ctx: &StorageContext,
    version: &BackupVersion,
) -> Result<(), AppError> {
    let available: Vec<_> = version
        .copies()
        .iter()
        .filter(|c| c.state().is_available())
        .collect();
    if available.is_empty() || available.iter().any(|c| !c.is_sealed()) {
        return Ok(());
    }
    let mut first_locked = None;
    for copy in available {
        let Some(destination) = ctx.destinations.get(copy.destination()).await? else {
            continue;
        };
        let Ok(store) = ctx.stores.store(&destination).await else {
            continue;
        };
        if ctx.keys.identity(&destination, &*store).await?.is_some() {
            return Ok(());
        }
        first_locked.get_or_insert(destination.id());
    }
    match first_locked {
        Some(id) => Err(AppError::Crypto(crate::error::CryptoProblem::Locked(
            id.to_string(),
        ))),
        None => Ok(()),
    }
}

#[cfg(test)]
mod location_tests {
    use secrecy::{ExposeSecret as _, SecretString};

    use super::*;
    use crate::commands::inputs::{AccessInput, SshAuthInput};
    use crate::storage::dto::DestinationLocationInput;
    use arka_domain::inventory::{Access, SshAuth};
    use arka_domain::shared::DestinationId;
    use arka_domain::storage::DestinationLocation;

    fn remote(access: AccessInput) -> DestinationLocationInput {
        DestinationLocationInput::Remote {
            host: "nas.local".into(),
            access,
            root: "/backups/arka".into(),
            host_key: None,
        }
    }

    fn sftp(auth: SshAuthInput) -> DestinationLocationInput {
        remote(AccessInput::Sftp {
            port: Some(2222),
            user: "arka".into(),
            auth,
            jump: None,
        })
    }

    #[test]
    fn an_sftp_destination_maps_a_password_login() {
        let id = DestinationId::new();
        let (location, secrets) = parse_location(
            &sftp(SshAuthInput::Password {
                password: Some(SecretString::from("s3cret")),
            }),
            id,
            None,
        )
        .unwrap();
        let DestinationLocation::Remote { access, .. } = location else {
            panic!("a remote location");
        };
        let Access::Sftp { auth, .. } = access else {
            panic!("an SFTP access");
        };
        let SshAuth::Password(reference) = auth else {
            panic!("a password");
        };
        let stored = secrets
            .iter()
            .find(|(r, _)| *r == reference)
            .map(|(_, s)| s)
            .expect("the password is stored under its reference");
        assert_eq!(stored.expose_secret(), "s3cret");
        assert!(reference.as_str().starts_with(&format!("arka/{id}/sftp/")));
    }

    #[test]
    fn an_sftp_destination_maps_a_key_login_with_its_passphrase() {
        let id = DestinationId::new();
        let (location, secrets) = parse_location(
            &sftp(SshAuthInput::PrivateKey {
                key_path: "~/.ssh/id_ed25519".into(),
                passphrase: Some(SecretString::from("pp")),
            }),
            id,
            None,
        )
        .unwrap();
        let DestinationLocation::Remote { access, .. } = location else {
            panic!("a remote location");
        };
        let Access::Sftp { auth, .. } = access else {
            panic!("an SFTP access");
        };
        let SshAuth::PrivateKey { path, passphrase } = auth else {
            panic!("a key");
        };
        assert_eq!(path.as_str(), "~/.ssh/id_ed25519");
        let reference = passphrase.expect("the passphrase reference");
        let stored = secrets
            .iter()
            .find(|(r, _)| *r == reference)
            .map(|(_, s)| s)
            .expect("the passphrase is stored under its reference");
        assert_eq!(stored.expose_secret(), "pp");
        assert!(reference.as_str().starts_with(&format!("arka/{id}/sftp/")));
    }
}
