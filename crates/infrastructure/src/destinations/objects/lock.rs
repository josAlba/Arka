//! [`ObjectLocks`]: the lock of a deduplicated repository (ADR-013 §3, format §9) over any
//! [`RepositoryObjects`]: `.arka/dedup/locks/<install-id>.json` ([`LockFile`]), renewed every
//! 5 minutes and stale after 30.
//!
//! Taking it: if another installation has a live lock, it is held; stale or unreadable locks
//! of others are removed; then this installation writes its own and lists again: if a live
//! lock of another installation appeared meanwhile, it gives up (removes its own). Two
//! installations racing may both give up, but never both hold the lock (each one lists
//! after its own write, so the later writer always sees the earlier one).

use arka_application::ports::{StoreError, TransferContext};
use arka_application::storage::objects::{
    LockHolder, LockOutcome, LockOwner, ObjectKey, ObjectPrefix, RepositoryLockKind,
    RepositoryLocks, RepositoryObjects,
};
use arka_dedup::repo::{LOCKS_DIR, LockFile, LockKind, lock_path};
use async_trait::async_trait;
use chrono::{DateTime, Utc};
use futures::io::AsyncReadExt;
use tokio_util::sync::CancellationToken;

/// Biggest lock file read.
const LOCK_LIMIT: u64 = 64 * 1024;

/// See the module docs.
#[derive(Debug, Default, Clone, Copy)]
pub struct ObjectLocks;

const fn kind_of(kind: RepositoryLockKind) -> LockKind {
    match kind {
        RepositoryLockKind::Write => LockKind::Write,
        RepositoryLockKind::Prune => LockKind::Prune,
    }
}

fn date(text: &str) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(text)
        .ok()
        .map(|d| d.with_timezone(&Utc))
}

fn holder(lock: &LockFile) -> LockHolder {
    LockHolder {
        install_id: lock.install_id.clone(),
        host: lock.host.clone(),
        kind: match lock.kind {
            LockKind::Write => RepositoryLockKind::Write,
            LockKind::Prune => RepositoryLockKind::Prune,
        },
        acquired_at: date(&lock.acquired_at),
        refreshed_at: date(&lock.refreshed_at),
    }
}

fn own_key(owner: &LockOwner) -> Result<ObjectKey, StoreError> {
    let valid = !owner.install_id.is_empty()
        && owner.install_id.len() <= 64
        && owner
            .install_id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-');
    if !valid {
        return Err(StoreError::Io(format!(
            "invalid installation id: {:?}",
            owner.install_id
        )));
    }
    ObjectKey::new(lock_path(&owner.install_id))
}

async fn read(
    objects: &dyn RepositoryObjects,
    key: &ObjectKey,
) -> Result<Option<LockFile>, StoreError> {
    let ctx = TransferContext::detached(CancellationToken::new());
    let mut reader = match objects.get(key, &ctx).await {
        Ok(reader) => reader,
        Err(StoreError::NotFound(_)) => return Ok(None),
        Err(e) => return Err(e),
    };
    let mut bytes = Vec::new();
    (&mut reader)
        .take(LOCK_LIMIT)
        .read_to_end(&mut bytes)
        .await
        .map_err(|e| StoreError::Io(format!("{key}: {e}")))?;
    match LockFile::from_json(&bytes) {
        Ok(lock) => Ok(Some(lock)),
        Err(e) => {
            tracing::warn!(lock = %key, error = %e, "unreadable repository lock (taken as stale)");
            Ok(None)
        }
    }
}

/// The live locks of other installations; with `tidy`, the stale or unreadable ones are
/// removed.
async fn others_live(
    objects: &dyn RepositoryObjects,
    own: &ObjectKey,
    now: DateTime<Utc>,
    tidy: bool,
) -> Result<Option<LockFile>, StoreError> {
    let prefix = ObjectPrefix::new(LOCKS_DIR)?;
    let mut live: Option<LockFile> = None;
    for object in objects.list(&prefix).await? {
        if object.key == *own || !object.key.file_name().ends_with(".json") {
            continue;
        }
        match read(objects, &object.key).await? {
            Some(lock) if lock.is_live(now) => {
                if live.is_none() {
                    live = Some(lock);
                }
            }
            _ if tidy => {
                objects.delete(&object.key).await?;
                tracing::info!(lock = %object.key, "stale repository lock removed");
            }
            _ => {}
        }
    }
    Ok(live)
}

impl ObjectLocks {
    async fn take(
        objects: &dyn RepositoryObjects,
        owner: &LockOwner,
        kind: RepositoryLockKind,
        now: DateTime<Utc>,
        keep_acquired: bool,
    ) -> Result<LockOutcome, StoreError> {
        let own = own_key(owner)?;
        if let Some(other) = others_live(objects, &own, now, true).await? {
            if keep_acquired {
                // It let its lock expire and another installation took it: stop.
                objects.delete(&own).await?;
            }
            return Ok(LockOutcome::Held(holder(&other)));
        }
        let mut lock = LockFile::new(&owner.install_id, &owner.host, kind_of(kind), now);
        if keep_acquired
            && let Some(previous) = read(objects, &own).await?
            && previous.install_id == owner.install_id
        {
            lock.acquired_at = previous.acquired_at;
        }
        let json = lock
            .to_json()
            .map_err(|e| StoreError::Io(format!("lock file: {e}")))?;
        objects.put_bytes(&own, json).await?;
        // Someone may have written theirs between the check and the write.
        if let Some(other) = others_live(objects, &own, now, false).await? {
            objects.delete(&own).await?;
            return Ok(LockOutcome::Held(holder(&other)));
        }
        Ok(LockOutcome::Acquired)
    }
}

#[async_trait]
impl RepositoryLocks for ObjectLocks {
    async fn acquire(
        &self,
        objects: &dyn RepositoryObjects,
        owner: &LockOwner,
        kind: RepositoryLockKind,
        now: DateTime<Utc>,
    ) -> Result<LockOutcome, StoreError> {
        Self::take(objects, owner, kind, now, false).await
    }

    async fn refresh(
        &self,
        objects: &dyn RepositoryObjects,
        owner: &LockOwner,
        kind: RepositoryLockKind,
        now: DateTime<Utc>,
    ) -> Result<LockOutcome, StoreError> {
        Self::take(objects, owner, kind, now, true).await
    }

    async fn release(
        &self,
        objects: &dyn RepositoryObjects,
        owner: &LockOwner,
    ) -> Result<(), StoreError> {
        objects.delete(&own_key(owner)?).await
    }
}
