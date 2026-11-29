//! [`SourceSnapshots`] (SDD §11.7, RF-59): on Windows a local file source is read from a VSS
//! snapshot of its volume while its run lasts. On other systems nothing is needed.
//!
//! **Each run takes its own snapshot** and reads only from it: the guard goes with the run
//! to the local connector ([`ResolvedAccess::reading_through`]), which asks it where to read
//! ([`ResolvedAccess::snapshot_read_path`]). Nothing is shared or looked up by volume: a run
//! that joined the snapshot of another would read the files as they were *before it
//! started* (a folder put back in the meantime would still be missing), and a preview or a
//! listing outside any run would read someone else's snapshot. Snapshots are cheap enough
//! for this: runs are bounded by the executor (4 by default) and VSS keeps up to 64 per
//! volume.
//!
//! [`ResolvedAccess::reading_through`]: arka_application::ports::ResolvedAccess::reading_through
//! [`ResolvedAccess::snapshot_read_path`]: arka_application::ports::ResolvedAccess::snapshot_read_path

use std::sync::Arc;

use arka_application::daily::ports::{
    SnapshotGuard, SnapshotOutcome, SnapshotView, SourceSnapshots,
};
use arka_domain::tasks::RemotePath;
use arka_platform::vss::{VolumeSnapshot, VssError, volume_root};
use async_trait::async_trait;

/// A live snapshot of one volume, as the guard of a run needs it.
trait Shadow: Send + Sync + 'static {
    fn volume(&self) -> &str;
    fn device(&self) -> &str;
    /// `native` inside the snapshot, `None` if it is on another volume.
    fn translate(&self, native: &str) -> Option<String>;
}

impl Shadow for VolumeSnapshot {
    fn volume(&self) -> &str {
        Self::volume(self)
    }
    fn device(&self) -> &str {
        Self::device(self)
    }
    fn translate(&self, native: &str) -> Option<String> {
        Self::translate(self, native)
    }
}

/// The snapshot of one run; dropping it (the run's `Cleanup`) releases it.
struct RunSnapshot<S: Shadow>(S);

impl<S: Shadow> SnapshotView for RunSnapshot<S> {
    fn read_path(&self, native: &str) -> Option<String> {
        self.0.translate(native)
    }
}

impl<S: Shadow> Drop for RunSnapshot<S> {
    fn drop(&mut self) {
        tracing::info!(volume = %self.0.volume(), "volume snapshot released");
    }
}

/// Takes a new snapshot of the volume of `root` with `take` (blocking, off the runtime).
async fn snapshot_with<S, F>(root: &RemotePath, take: F) -> SnapshotOutcome
where
    S: Shadow,
    F: FnOnce(&str) -> Result<S, VssError> + Send + 'static,
{
    let Some(volume) = volume_root(root.as_str()) else {
        return SnapshotOutcome::NotNeeded;
    };
    let taken = tokio::task::spawn_blocking({
        let volume = volume.clone();
        move || take(&volume)
    })
    .await;
    match taken {
        Ok(Ok(snapshot)) => {
            tracing::info!(%volume, device = snapshot.device(), "volume snapshot taken");
            SnapshotOutcome::Taken(SnapshotGuard(Arc::new(RunSnapshot(snapshot))))
        }
        Ok(Err(VssError::NotAdmin)) => {
            SnapshotOutcome::Unavailable("VSS necesita permisos de administrador".to_owned())
        }
        Ok(Err(e)) => SnapshotOutcome::Unavailable(e.to_string()),
        Err(e) => SnapshotOutcome::Unavailable(e.to_string()),
    }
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
        snapshot_with(root, VolumeSnapshot::take).await
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Duration;

    use arka_application::ports::ResolvedAccess;
    use arka_domain::inventory::{Access, Host};
    use arka_domain::shared::ServerId;
    use arka_platform::vss::in_snapshot;

    use super::*;

    /// A fake snapshot: the `n`-th taken is `\\?\…ShadowCopyN`; its drop is counted.
    struct Fake {
        volume: String,
        device: String,
        released: Arc<AtomicUsize>,
    }

    impl Shadow for Fake {
        fn volume(&self) -> &str {
            &self.volume
        }
        fn device(&self) -> &str {
            &self.device
        }
        fn translate(&self, native: &str) -> Option<String> {
            in_snapshot(&self.device, &self.volume, native)
        }
    }

    impl Drop for Fake {
        fn drop(&mut self) {
            self.released.fetch_add(1, Ordering::SeqCst);
        }
    }

    struct Taker {
        taken: Arc<AtomicUsize>,
        released: Arc<AtomicUsize>,
    }

    impl Taker {
        fn new() -> Self {
            Self {
                taken: Arc::new(AtomicUsize::new(0)),
                released: Arc::new(AtomicUsize::new(0)),
            }
        }

        async fn take(&self, root: &str) -> SnapshotOutcome {
            let taken = Arc::clone(&self.taken);
            let released = Arc::clone(&self.released);
            snapshot_with(&RemotePath::new(root).unwrap(), move |volume: &str| {
                let n = taken.fetch_add(1, Ordering::SeqCst) + 1;
                Ok(Fake {
                    volume: volume.to_owned(),
                    device: format!(r"\\?\GLOBALROOT\Device\HarddiskVolumeShadowCopy{n}"),
                    released,
                })
            })
            .await
        }
    }

    fn guard(outcome: SnapshotOutcome) -> SnapshotGuard {
        match outcome {
            SnapshotOutcome::Taken(guard) => guard,
            other => panic!("expected a snapshot, got {other:?}"),
        }
    }

    fn local() -> ResolvedAccess {
        ResolvedAccess::new(
            ServerId::new(),
            Host::localhost(),
            Access::local(),
            Duration::from_secs(5),
            Vec::new(),
        )
    }

    #[tokio::test]
    async fn every_run_reads_its_own_snapshot_of_the_same_volume() {
        let taker = Taker::new();
        let first = guard(taker.take("/C:/site").await);
        // A run that starts later never joins the older snapshot: it takes a new one.
        let second = guard(taker.take("/C:/site").await);
        assert_eq!(taker.taken.load(Ordering::SeqCst), 2);
        let a = local().reading_through(&first);
        let b = local().reading_through(&second);
        assert_eq!(
            a.snapshot_read_path(r"C:\site\index.php").as_deref(),
            Some(r"\\?\GLOBALROOT\Device\HarddiskVolumeShadowCopy1\site\index.php")
        );
        assert_eq!(
            b.snapshot_read_path(r"C:\site\index.php").as_deref(),
            Some(r"\\?\GLOBALROOT\Device\HarddiskVolumeShadowCopy2\site\index.php")
        );
        // Another volume, and an access without a run snapshot, read in place.
        assert_eq!(a.snapshot_read_path(r"D:\other\a.txt"), None);
        assert_eq!(local().snapshot_read_path(r"C:\site\index.php"), None);
    }

    #[tokio::test]
    async fn the_snapshot_is_released_with_the_guard_of_its_run_only() {
        let taker = Taker::new();
        let first = guard(taker.take("/C:/site").await);
        let second = guard(taker.take("/C:/data").await);
        let conn = local().reading_through(&first);
        drop(first);
        assert_eq!(taker.released.load(Ordering::SeqCst), 1);
        // The access does not keep it alive: once released, the path is read where it is.
        assert_eq!(conn.snapshot_read_path(r"C:\site\index.php"), None);
        assert!(
            local()
                .reading_through(&second)
                .snapshot_read_path(r"C:\data\a.txt")
                .is_some()
        );
        drop(second);
        assert_eq!(taker.released.load(Ordering::SeqCst), 2);
    }

    #[tokio::test]
    async fn shares_and_failures_take_nothing() {
        let taker = Taker::new();
        assert!(matches!(
            taker.take("/srv/www").await,
            SnapshotOutcome::NotNeeded
        ));
        assert_eq!(taker.taken.load(Ordering::SeqCst), 0);
        let refused = snapshot_with(&RemotePath::new("/C:/site").unwrap(), |_: &str| {
            Err::<Fake, _>(VssError::NotAdmin)
        })
        .await;
        assert!(matches!(refused, SnapshotOutcome::Unavailable(_)));
    }

    #[tokio::test]
    async fn not_needed_outside_windows() {
        let outcome = HostSourceSnapshots
            .snapshot(&RemotePath::new("/C:/Users/ana").unwrap())
            .await;
        if cfg!(target_os = "windows") {
            assert!(!matches!(outcome, SnapshotOutcome::NotNeeded));
        } else {
            assert!(matches!(outcome, SnapshotOutcome::NotNeeded));
        }
    }
}
