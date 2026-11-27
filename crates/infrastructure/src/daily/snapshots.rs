//! [`SourceSnapshots`] (SDD §11.7, RF-59): on Windows a local file source is read from a VSS
//! snapshot of its volume while its run lasts. The snapshots alive are registered here and
//! the local connector reads through [`read_path`] (only reads: writes never go to a
//! snapshot). On other systems nothing is needed.

use std::sync::{Arc, Mutex, PoisonError};

use arka_application::daily::ports::{SnapshotGuard, SnapshotOutcome, SourceSnapshots};
use arka_domain::tasks::RemotePath;
use arka_platform::vss::{VolumeSnapshot, VssError, volume_root};
use async_trait::async_trait;

/// A snapshot alive and how many runs read from it.
struct Active {
    snapshot: Arc<VolumeSnapshot>,
    users: usize,
}

static ACTIVE: Mutex<Vec<Active>> = Mutex::new(Vec::new());

fn active() -> std::sync::MutexGuard<'static, Vec<Active>> {
    ACTIVE.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Where the local connector reads `native` from: inside a live snapshot of its volume, or
/// the path itself.
#[must_use]
pub fn read_path(native: &str) -> Option<String> {
    let list = active();
    if list.is_empty() {
        return None;
    }
    let volume = volume_root(native)?;
    list.iter()
        .find(|a| a.snapshot.volume() == volume)
        .and_then(|a| a.snapshot.translate(native))
}

/// Releases a registration when the run ends (`Cleanup` drops it).
struct Registration(String);

impl Drop for Registration {
    fn drop(&mut self) {
        let mut list = active();
        if let Some(i) = list.iter().position(|a| a.snapshot.volume() == self.0) {
            list[i].users -= 1;
            if list[i].users == 0 {
                let gone = list.remove(i);
                tracing::info!(volume = %self.0, "volume snapshot released");
                drop(gone);
            }
        }
    }
}

fn register(snapshot: VolumeSnapshot) -> SnapshotGuard {
    let volume = snapshot.volume().to_owned();
    let mut list = active();
    match list.iter_mut().find(|a| a.snapshot.volume() == volume) {
        // A run on the same volume already has one: share it (the newer is dropped).
        Some(existing) => existing.users += 1,
        None => list.push(Active {
            snapshot: Arc::new(snapshot),
            users: 1,
        }),
    }
    SnapshotGuard(Box::new(Registration(volume)))
}

/// The adapter of this system.
#[derive(Debug, Clone, Copy, Default)]
pub struct HostSourceSnapshots;

#[async_trait]
impl SourceSnapshots for HostSourceSnapshots {
    async fn snapshot(&self, root: &RemotePath) -> SnapshotOutcome {
        if !cfg!(target_os = "windows") {
            return SnapshotOutcome::NotNeeded;
        }
        let Some(volume) = volume_root(root.as_str()) else {
            return SnapshotOutcome::NotNeeded;
        };
        {
            let mut list = active();
            if let Some(existing) = list.iter_mut().find(|a| a.snapshot.volume() == volume) {
                existing.users += 1;
                return SnapshotOutcome::Taken(SnapshotGuard(Box::new(Registration(volume))));
            }
        }
        let taken = tokio::task::spawn_blocking({
            let volume = volume.clone();
            move || VolumeSnapshot::take(&volume)
        })
        .await;
        match taken {
            Ok(Ok(snapshot)) => {
                tracing::info!(%volume, device = snapshot.device(), "volume snapshot taken");
                SnapshotOutcome::Taken(register(snapshot))
            }
            Ok(Err(VssError::NotAdmin)) => {
                SnapshotOutcome::Unavailable("VSS necesita permisos de administrador".to_owned())
            }
            Ok(Err(e)) => SnapshotOutcome::Unavailable(e.to_string()),
            Err(e) => SnapshotOutcome::Unavailable(e.to_string()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn not_needed_outside_windows_and_reads_stay_put() {
        let outcome = HostSourceSnapshots
            .snapshot(&RemotePath::new("/C:/Users/ana").unwrap())
            .await;
        if cfg!(target_os = "windows") {
            assert!(!matches!(outcome, SnapshotOutcome::NotNeeded));
        } else {
            assert!(matches!(outcome, SnapshotOutcome::NotNeeded));
            assert_eq!(read_path(r"C:\Users\ana\a.txt"), None);
        }
    }
}
