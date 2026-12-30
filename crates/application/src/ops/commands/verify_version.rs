//! `VerifyVersion` (RF-22, "Verificar ahora"): re-hashes the stored file of a version (and
//! checks its sidecar index) and marks it `Available`, `Corrupt` or `Missing`.

use std::collections::BTreeSet;
use std::sync::Arc;

use arka_domain::DomainError;
use arka_domain::catalog::BackupVersion;
use arka_domain::shared::{DestinationId, VersionId};
use async_trait::async_trait;
use tokio_util::sync::CancellationToken;

use crate::bus::{Command, CommandHandler};
use crate::context::AppContext;
use crate::dto::{VersionStatusDto, timestamp};
use crate::error::AppError;
use crate::ops::OpsContext;
use crate::ops::dto::{IndexIntegrityDto, VersionIntegrityDto};
use crate::ops::ports::{IndexIntegrity, IntegrityOutcome, VersionVerifier};
use crate::ports::{Clock, TransferContext, VersionRepository};
use crate::support::{load_version, parse_id};

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct VerifyVersion {
    pub version_id: String,
}

impl Command for VerifyVersion {
    type Output = VersionIntegrityDto;
    const NAME: &'static str = "VerifyVersion";
    /// File I/O (a re-hash of up to several GB): not inside a database transaction.
    const TRANSACTIONAL: bool = false;

    fn validate(&self) -> Result<(), AppError> {
        parse_id::<VersionId>(&self.version_id).map(drop)
    }
}

/// Which copies a check looks at.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Scope {
    /// Every copy that holds a file ("Verificar ahora", the periodic pass).
    All,
    /// Only the missing and corrupt ones ("Reparar", SDD §10.8). A remote one whose file is
    /// there is downloaded and hashed: its presence alone does not say it is sound.
    Damaged,
}

pub struct VerifyVersionHandler {
    versions: Arc<dyn VersionRepository>,
    verifier: Arc<dyn VersionVerifier>,
    clock: Arc<dyn Clock>,
    /// With destinations: every connected copy is checked (SDD §10.8).
    storage: Option<crate::storage::StorageContext>,
}

impl VerifyVersionHandler {
    #[must_use]
    pub fn new(ctx: &AppContext, ops: &OpsContext) -> Self {
        Self {
            versions: ctx.versions.clone(),
            verifier: ops.verifier.clone(),
            clock: ctx.clock.clone(),
            storage: None,
        }
    }

    #[must_use]
    pub fn with_storage(mut self, storage: crate::storage::StorageContext) -> Self {
        self.storage = Some(storage);
        self
    }

    /// Checks every copy that holds a file in a connected destination. *Este Mac* through
    /// [`VersionVerifier::verify`], other volumes through `verify_file`, remote copies by
    /// their presence. Returns the outcome of each and the index of the first one.
    async fn verify_copies(
        &self,
        storage: &crate::storage::StorageContext,
        version: &arka_domain::catalog::BackupVersion,
        scope: Scope,
        ctx: &TransferContext,
    ) -> Result<
        (
            Vec<(arka_domain::shared::DestinationId, IntegrityOutcome)>,
            IndexIntegrity,
        ),
        AppError,
    > {
        let mut outcomes = Vec::new();
        let mut index = None;
        for copy in version.copies().iter().filter(|c| {
            c.state().holds_file() && (scope == Scope::All || !c.state().is_available())
        }) {
            let id = copy.destination();
            let expected = copy.sha256().unwrap_or_else(|| version.sha256()).clone();
            let Some(destination) = storage.destinations.get(id).await? else {
                continue;
            };
            // One destination away does not stop the repair of the others.
            if scope == Scope::Damaged && !is_connected(storage, &destination).await {
                continue;
            }
            // An encrypted copy is checked by the SHA-256 of the encrypted file: no password
            // is needed (SDD §16.1.6); its index stays inside the encrypted zip.
            let file = version.copy_file(id);
            // A deduplicated copy is its tree: checked against its SHA-256, and every chunk
            // it names must be in a present pack (SDD §10.8).
            if version.format().is_dedup() {
                if !destination.is_default() && !is_connected(storage, &destination).await {
                    continue;
                }
                match storage
                    .repositories
                    .verify_tree(&destination, &file, &expected, ctx)
                    .await
                {
                    Ok(Some(health)) => {
                        outcomes.push((id, tree_outcome(health, &expected)));
                        continue;
                    }
                    Ok(None) => {}
                    Err(e) => {
                        tracing::warn!(destination = %id, error = %e, "deduplicated copy not verified");
                        continue;
                    }
                }
            }
            let report = if destination.is_default() && !copy.is_sealed() {
                Some(self.verifier.verify(version.file(), &expected, ctx).await?)
            } else if destination.is_default() {
                match storage.this_mac.local_file(&file) {
                    Some(local) => Some(self.verifier.verify_file(&local, &expected, ctx).await?),
                    None => None,
                }
            } else {
                let Ok(store) = storage.stores.store(&destination).await else {
                    continue;
                };
                if !store.status().await.is_ok_and(|s| s.mounted) {
                    continue;
                }
                match store.local_file(&file) {
                    Some(local) => Some(self.verifier.verify_file(&local, &expected, ctx).await?),
                    None => match store.exists(&file).await {
                        Ok(false) => Some(crate::ops::ports::IntegrityReport {
                            outcome: IntegrityOutcome::Missing,
                            index: IndexIntegrity::Absent,
                        }),
                        Ok(true) if scope == Scope::Damaged => {
                            remote_content(storage, &*store, &file, &expected).await
                        }
                        _ => None,
                    },
                }
            };
            if let Some(report) = report {
                index.get_or_insert(report.index.clone());
                outcomes.push((id, report.outcome));
            }
        }
        Ok((outcomes, index.unwrap_or(IndexIntegrity::Absent)))
    }
}

/// The copy of a remote destination, downloaded to the staging area and hashed.
async fn remote_content(
    storage: &crate::storage::StorageContext,
    store: &dyn crate::ports::DestinationStore,
    file: &arka_domain::catalog::RepositoryPath,
    expected: &arka_domain::shared::Sha256,
) -> Option<crate::ops::ports::IntegrityReport> {
    let run = arka_domain::shared::RunId::new();
    let staging = &*storage.staging;
    let path = crate::storage::sync::download(staging, store, file, run, file.file_name()).await?;
    let actual = staging.sha256(&path).await;
    if let Err(e) = staging.cleanup(run).await {
        tracing::warn!(error = %e, "downloaded copy not removed");
    }
    let actual = actual.ok()?;
    Some(crate::ops::ports::IntegrityReport {
        outcome: if actual == *expected {
            IntegrityOutcome::Intact
        } else {
            IntegrityOutcome::Corrupt { actual }
        },
        index: IndexIntegrity::Absent,
    })
}

impl VerifyVersionHandler {
    /// Checks again the missing and corrupt copies of `version` whose destination answers
    /// ("Reparar", SDD §10.8). Returns the version with what it found and the destinations it
    /// could look at: a copy of any other one may still be sound.
    pub(crate) async fn recheck_damaged(
        &self,
        storage: &crate::storage::StorageContext,
        version: &BackupVersion,
    ) -> Result<(BackupVersion, BTreeSet<DestinationId>), AppError> {
        let ctx = TransferContext::detached(CancellationToken::new());
        let (outcomes, _) = self
            .verify_copies(storage, version, Scope::Damaged, &ctx)
            .await?;
        let looked_at = outcomes.iter().map(|(id, _)| *id).collect();
        let version = self
            .record(version.id(), &outcomes, self.clock.now())
            .await?;
        Ok((version, looked_at))
    }

    /// Records what a check found. The latest stored state decides, re-read on a concurrent
    /// change (SDD §6.5).
    async fn record(
        &self,
        id: VersionId,
        outcomes: &[(arka_domain::shared::DestinationId, IntegrityOutcome)],
        now: arka_time::Timestamp,
    ) -> Result<BackupVersion, AppError> {
        crate::catalog_update::update_version(&*self.versions, id, |fresh| {
            if fresh.status().is_deleted() {
                return Err(DomainError::VersionDeleted.into());
            }
            for (id, outcome) in outcomes {
                let marked = match outcome {
                    IntegrityOutcome::Intact => fresh.mark_copy_verified(*id, now),
                    IntegrityOutcome::Corrupt { .. } => fresh.mark_copy_corrupt(*id, now),
                    IntegrityOutcome::Missing => fresh.mark_copy_missing(*id, now),
                };
                if let Err(e) = marked {
                    tracing::debug!(destination = %id, error = %e, "copy changed while verified");
                }
            }
            Ok(Some(()))
        })
        .await?
        .map(|(fresh, ())| fresh)
        .ok_or_else(|| DomainError::VersionDeleted.into())
    }
}

#[async_trait]
impl CommandHandler<VerifyVersion> for VerifyVersionHandler {
    async fn handle(&self, cmd: VerifyVersion) -> Result<VersionIntegrityDto, AppError> {
        let version = load_version(&*self.versions, parse_id(&cmd.version_id)?).await?;
        if version.status().is_deleted() {
            return Err(DomainError::VersionDeleted.into());
        }
        let ctx = TransferContext::detached(CancellationToken::new());
        if let Some(storage) = &self.storage
            && !version.copies().is_empty()
        {
            let (outcomes, index) = self
                .verify_copies(storage, &version, Scope::All, &ctx)
                .await?;
            let now = self.clock.now();
            let fresh = self.record(version.id(), &outcomes, now).await?;
            return Ok(VersionIntegrityDto {
                version_id: fresh.id().to_string(),
                status: VersionStatusDto::from(&fresh.status()),
                index: index_dto(index),
                checked_at: timestamp(now),
            });
        }
        let report = self
            .verifier
            .verify(version.file(), version.sha256(), &ctx)
            .await?;
        // The file may have changed while it was read: the latest stored state decides,
        // re-read on a concurrent change (SDD §6.5).
        let now = self.clock.now();
        let version = crate::catalog_update::update_version(
            &*self.versions,
            version.id(),
            |version| {
                if version.status().is_deleted() {
                    return Err(DomainError::VersionDeleted.into());
                }
                match &report.outcome {
                    IntegrityOutcome::Intact => version.mark_verified(now)?,
                    IntegrityOutcome::Corrupt { actual } => {
                        tracing::warn!(version_id = %version.id(), expected = %version.sha256(), %actual, "corrupt version");
                        version.mark_corrupt(now)?;
                    }
                    IntegrityOutcome::Missing => version.mark_missing(now)?,
                }
                Ok(Some(()))
            },
        )
        .await?
        .map(|(version, ())| version)
        .ok_or(DomainError::VersionDeleted)?;
        let index = match report.index {
            IndexIntegrity::Absent => IndexIntegrityDto::Absent,
            IndexIntegrity::Intact => IndexIntegrityDto::Ok,
            IndexIntegrity::Repaired => {
                tracing::info!(version_id = %version.id(), "sidecar index regenerated");
                IndexIntegrityDto::Repaired
            }
            IndexIntegrity::Unrepairable(reason) => {
                tracing::warn!(version_id = %version.id(), reason, "sidecar index damaged");
                IndexIntegrityDto::Unrepairable
            }
        };
        Ok(VersionIntegrityDto {
            version_id: version.id().to_string(),
            status: VersionStatusDto::from(&version.status()),
            index,
            checked_at: timestamp(now),
        })
    }
}

/// The outcome of a deduplicated copy: a tree whose chunks cannot all be read is corrupt.
fn tree_outcome(
    health: crate::storage::dedup::TreeHealth,
    expected: &arka_domain::shared::Sha256,
) -> IntegrityOutcome {
    use crate::storage::dedup::TreeHealth;
    match health {
        TreeHealth::Intact => IntegrityOutcome::Intact,
        TreeHealth::Missing => IntegrityOutcome::Missing,
        TreeHealth::Corrupt { actual } => IntegrityOutcome::Corrupt { actual },
        TreeHealth::Damaged { lost_chunks } => {
            tracing::warn!(lost_chunks, "the tree names chunks no pack holds");
            IntegrityOutcome::Corrupt {
                actual: expected.clone(),
            }
        }
    }
}

/// The destination answers now.
async fn is_connected(
    storage: &crate::storage::StorageContext,
    destination: &arka_domain::storage::Destination,
) -> bool {
    match storage.stores.store(destination).await {
        Ok(store) => store.status().await.is_ok_and(|s| s.mounted),
        Err(_) => false,
    }
}

fn index_dto(index: IndexIntegrity) -> IndexIntegrityDto {
    match index {
        IndexIntegrity::Absent => IndexIntegrityDto::Absent,
        IndexIntegrity::Intact => IndexIntegrityDto::Ok,
        IndexIntegrity::Repaired => IndexIntegrityDto::Repaired,
        IndexIntegrity::Unrepairable(_) => IndexIntegrityDto::Unrepairable,
    }
}

#[cfg(test)]
mod tests {
    use arka_domain::catalog::VersionStatus;
    use arka_time::SignedDuration;
    use futures::executor::block_on;
    use pretty_assertions::assert_eq;

    use super::*;
    use crate::ops::testing::OpsFakes;
    use crate::testing::{TestEnv, mysql_access};

    #[test]
    fn intact_corrupt_and_missing() {
        let env = TestEnv::new();
        let ops = OpsFakes::new();
        let bus = ops.commands(&env);
        let server = env.seed_server("web-01", vec![mysql_access()]);
        let plan = env.seed_db_plan(&server, "shop");
        let v = env.seed_version(&plan, env.clock.now(), 100);
        env.clock.advance(SignedDuration::from_hours(168));
        let verify = || {
            block_on(bus.dispatch(VerifyVersion {
                version_id: v.id().to_string(),
            }))
            .unwrap()
        };
        let ok = verify();
        assert_eq!(ok.status, VersionStatusDto::Available);
        assert_eq!(ok.index, IndexIntegrityDto::Absent);
        assert_eq!(
            env.version(v.id()).last_verified_at(),
            Some(env.clock.now())
        );
        assert_eq!(env.events_named("VersionVerified"), 0, "intact: quiet");

        ops.verifier.corrupt(v.file().as_str());
        assert_eq!(verify().status, VersionStatusDto::Corrupt);
        assert_eq!(env.version(v.id()).status(), VersionStatus::Corrupt);
        assert_eq!(env.events_named("VersionCorruptDetected"), 1);

        ops.verifier.remove(v.file().as_str());
        assert_eq!(verify().status, VersionStatusDto::Missing);
        assert_eq!(env.events_named("VersionMissingDetected"), 1);

        ops.verifier.restore(v.file().as_str());
        ops.verifier
            .index(v.file().as_str(), IndexIntegrity::Repaired);
        let back = verify();
        assert_eq!(back.status, VersionStatusDto::Available);
        assert_eq!(back.index, IndexIntegrityDto::Repaired);
        assert_eq!(env.events_named("VersionVerified"), 1);
    }

    #[test]
    fn deleted_versions_are_not_verified() {
        let env = TestEnv::new();
        let ops = OpsFakes::new();
        let server = env.seed_server("web-01", vec![mysql_access()]);
        let plan = env.seed_db_plan(&server, "shop");
        let v = env.seed_version(&plan, env.clock.now(), 100);
        env.seed_deleted(&v);
        let err = block_on(ops.commands(&env).dispatch(VerifyVersion {
            version_id: v.id().to_string(),
        }))
        .unwrap_err();
        assert_eq!(err.message_key(), "errors.validation.versionDeleted");
        let err = block_on(ops.commands(&env).dispatch(VerifyVersion {
            version_id: "nope".into(),
        }))
        .unwrap_err();
        assert_eq!(err.code(), "validation");
    }
}
