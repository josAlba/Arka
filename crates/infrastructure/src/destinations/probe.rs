//! [`SpeedProbe`] ("Probar", SDD §6.11.1): writes a temporary file of random bytes to the
//! destination with its own atomic write, reads it back and deletes it. The whole measure
//! has 30 s; the cleanup runs in a task of its own, so it happens even if the caller is
//! cancelled.

use std::io::Write as _;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use arka_application::ports::{Delivery, DestinationStore, StoreError, TransferContext};
use arka_application::storage::ports::{ProbeMeasure, SpeedProbe};
use arka_domain::catalog::RepositoryPath;
use arka_domain::shared::{ByteSize, Sha256};
use async_trait::async_trait;
use sha2::Digest as _;
use tokio_util::sync::CancellationToken;

/// The whole measure (write and read).
const LIMIT: Duration = Duration::from_secs(30);

/// See the module docs.
#[derive(Debug, Clone)]
pub struct FileSpeedProbe {
    /// Private folder where the temporary file is prepared.
    scratch: PathBuf,
}

impl FileSpeedProbe {
    #[must_use]
    pub const fn new(scratch: PathBuf) -> Self {
        Self { scratch }
    }
}

/// `bytes` of pseudo-random data (xorshift: nothing compresses it) and their SHA-256.
fn prepare(path: &std::path::Path, bytes: u64) -> Result<Sha256, StoreError> {
    if let Some(dir) = path.parent() {
        crate::repository::fs_ops::create_private_dirs(dir)?;
    }
    let file = std::fs::File::create(path).map_err(|e| StoreError::Io(e.to_string()))?;
    let mut out = std::io::BufWriter::with_capacity(1 << 20, file);
    let mut hasher = sha2::Sha256::new();
    let mut state: u64 = 0x9E37_79B9_7F4A_7C15
        ^ u64::from(
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.subsec_nanos())
                .unwrap_or(1),
        );
    let mut chunk = vec![0u8; 1 << 16];
    let mut left = bytes;
    while left > 0 {
        for word in chunk.chunks_mut(8) {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            let b = state.to_le_bytes();
            word.copy_from_slice(b.get(..word.len()).unwrap_or_default());
        }
        let n = usize::try_from(left.min(chunk.len() as u64)).unwrap_or(chunk.len());
        let part = chunk.get(..n).unwrap_or_default();
        out.write_all(part)
            .map_err(|e| StoreError::Io(e.to_string()))?;
        hasher.update(part);
        left -= n as u64;
    }
    out.flush().map_err(|e| StoreError::Io(e.to_string()))?;
    let digest = hasher.finalize();
    Sha256::new(
        digest
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>(),
    )
    .map_err(|e| StoreError::Io(e.to_string()))
}

async fn run(
    store: Arc<dyn DestinationStore>,
    local: PathBuf,
    target: RepositoryPath,
    bytes: ByteSize,
) -> Result<ProbeMeasure, StoreError> {
    let prepared = {
        let local = local.clone();
        tokio::task::spawn_blocking(move || prepare(&local, bytes.bytes()))
            .await
            .map_err(|e| StoreError::Io(e.to_string()))??
    };
    let started = Instant::now();
    let ctx = TransferContext::detached(CancellationToken::new());
    store
        .store(&local, &target, &prepared, Delivery::Copy, &ctx)
        .await?;
    let write_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
    let read_started = Instant::now();
    let read = async {
        let mut reader = store.open(&target).await?;
        let mut sink = futures::io::sink();
        futures::io::copy(&mut reader, &mut sink)
            .await
            .map_err(|e| StoreError::Io(e.to_string()))
    }
    .await;
    let read_ms = read
        .ok()
        .map(|_| u64::try_from(read_started.elapsed().as_millis()).unwrap_or(u64::MAX));
    Ok(ProbeMeasure {
        bytes,
        write_ms,
        read_ms,
    })
}

#[async_trait]
impl SpeedProbe for FileSpeedProbe {
    async fn measure(
        &self,
        store: Arc<dyn DestinationStore>,
        bytes: ByteSize,
    ) -> Result<ProbeMeasure, StoreError> {
        let id = uuid::Uuid::now_v7().simple().to_string();
        let local = self.scratch.join(format!("{id}.probe"));
        let target = RepositoryPath::new(format!(".arka/probe/{id}.bin"))
            .map_err(|e| StoreError::Io(e.to_string()))?;
        let task = tokio::spawn(async move {
            let result = tokio::time::timeout(
                LIMIT,
                run(store.clone(), local.clone(), target.clone(), bytes),
            )
            .await
            .unwrap_or_else(|_| {
                Err(StoreError::Unavailable(
                    "the measure took more than 30 s".into(),
                ))
            });
            // Always: the file in the destination (and its sidecar) and the local one.
            match store.delete(&target).await {
                Ok(()) | Err(StoreError::NotFound(_)) => {}
                Err(e) => {
                    tracing::warn!(error = %e, "speed probe not deleted from the destination")
                }
            }
            let _ = tokio::fs::remove_file(&local).await;
            result
        });
        task.await
            .map_err(|e| StoreError::Io(format!("speed probe failed: {e}")))?
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn measures_and_always_cleans_up() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("Arka");
        let store: Arc<dyn DestinationStore> =
            Arc::new(crate::repository::VolumeDestination::new(Arc::new(
                crate::repository::LocalStorage::new(crate::repository::StoreConfig {
                    root: root.clone(),
                    staging_root: dir.path().join("staging"),
                    volumes_dir: dir.path().join("Volumes"),
                }),
            )));
        let probe = FileSpeedProbe::new(dir.path().join("scratch"));
        let m = probe
            .measure(store.clone(), ByteSize::new(2 * 1024 * 1024))
            .await
            .unwrap();
        assert_eq!(m.bytes, ByteSize::new(2 * 1024 * 1024));
        assert!(m.read_ms.is_some());
        let probe_dir = root.join(".arka").join("probe");
        let left: Vec<_> = std::fs::read_dir(&probe_dir)
            .map(|r| r.filter_map(Result::ok).collect())
            .unwrap_or_default();
        assert!(left.is_empty(), "{left:?}");
        let scratch: Vec<_> = std::fs::read_dir(dir.path().join("scratch"))
            .map(|r| r.filter_map(Result::ok).collect())
            .unwrap_or_default();
        assert!(scratch.is_empty());
    }
}
