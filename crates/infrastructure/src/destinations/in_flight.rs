//! [`WritesInFlight`]: the deliveries a store has going on (SDD §10.6), so the cleanup of
//! leftovers (`remove_orphans`) never takes the files of a delivery that is still running —
//! its temporary file, or the `.sha256` and the index that go before the version — for the
//! leftovers of a crash.
//!
//! - `store` registers the version while it writes ([`WritesInFlight::writing`]); the guard
//!   is moved into the blocking thread that writes, so it stays even if the caller's future
//!   is dropped.
//! - `store_index` goes **before** the version (SDD §12.3): the version stays registered from
//!   the index until its own delivery ends, or [`PENDING_INDEX_TTL`] at most (a run that
//!   failed between them).
//! - The cleanup asks [`WritesInFlight::protects`] for every leftover just before removing it
//!   and then checks again that it is still a leftover: a delivery that ended in between has
//!   placed its version by then.
//!
//! The cloud store keeps its own list ([`super::CloudDestinationStore`]).

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use arka_domain::catalog::{RepositoryPath, SEALED_SUFFIX};

/// How long an index delivered before its version keeps the version registered.
pub(crate) const PENDING_INDEX_TTL: Duration = Duration::from_secs(6 * 60 * 60);

#[derive(Debug, Default, Clone, Copy)]
struct Slot {
    /// `store` and `store_index` calls going on.
    writers: usize,
    /// An index delivered before its version: protected until then.
    index_until: Option<Instant>,
}

impl Slot {
    fn live(&self, now: Instant) -> bool {
        self.writers > 0 || self.index_until.is_some_and(|until| until > now)
    }
}

/// See the module docs.
#[derive(Debug, Default)]
pub(crate) struct WritesInFlight {
    /// By the clear path of the version (`web-01/db-shop/2026-11-26_031500.zip`).
    versions: Mutex<HashMap<String, Slot>>,
}

fn clear_key(version: &RepositoryPath) -> String {
    let path = version.as_str();
    path.strip_suffix(SEALED_SUFFIX).unwrap_or(path).to_owned()
}

/// `web-01/db-shop/2026-11-26_031500.zip` → (`web-01/db-shop`, `2026-11-26_031500`).
fn folder_and_stem(key: &str) -> (&str, &str) {
    let (folder, name) = key.rsplit_once('/').unwrap_or(("", key));
    (folder, name.strip_suffix(".zip").unwrap_or(name))
}

impl WritesInFlight {
    fn slots(&self) -> std::sync::MutexGuard<'_, HashMap<String, Slot>> {
        self.versions.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn enter(self: &Arc<Self>, version: &RepositoryPath, index: bool) -> InFlightWrite {
        let key = clear_key(version);
        let mut slots = self.slots();
        let slot = slots.entry(key.clone()).or_default();
        slot.writers += 1;
        if index {
            slot.index_until = Some(Instant::now() + PENDING_INDEX_TTL);
        }
        InFlightWrite {
            set: self.clone(),
            key,
            version: !index,
        }
    }

    /// The delivery of `version` (its `.sha256` and the file).
    pub(crate) fn writing(self: &Arc<Self>, version: &RepositoryPath) -> InFlightWrite {
        self.enter(version, false)
    }

    /// The delivery of the index of `version`, before the version itself.
    pub(crate) fn indexing(self: &Arc<Self>, version: &RepositoryPath) -> InFlightWrite {
        self.enter(version, true)
    }

    /// Whether `name` (a file of `folder`, relative to the root of the store) belongs to a
    /// delivery going on: its name contains the stem of a version registered in that folder
    /// (`.x.zip.arka-….partial`, `x.zip.sha256`, `x.index.sqlite`…).
    pub(crate) fn protects(&self, folder: &str, name: &str) -> bool {
        let now = Instant::now();
        let folder = folder.trim_matches('/');
        let mut slots = self.slots();
        slots.retain(|_, slot| slot.live(now));
        slots.keys().any(|key| {
            let (dir, stem) = folder_and_stem(key);
            dir == folder && !stem.is_empty() && name.contains(stem)
        })
    }
}

/// One delivery registered in [`WritesInFlight`] until dropped.
#[derive(Debug)]
#[must_use = "the delivery stops being protected when the guard is dropped"]
pub(crate) struct InFlightWrite {
    set: Arc<WritesInFlight>,
    key: String,
    /// The version itself: ending it also ends the protection of its index.
    version: bool,
}

impl Drop for InFlightWrite {
    fn drop(&mut self) {
        let now = Instant::now();
        let mut slots = self.set.slots();
        if let Some(slot) = slots.get_mut(&self.key) {
            slot.writers = slot.writers.saturating_sub(1);
            if self.version {
                slot.index_until = None;
            }
            if !slot.live(now) {
                slots.remove(&self.key);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn path(p: &str) -> RepositoryPath {
        RepositoryPath::new(p).unwrap()
    }

    #[test]
    fn a_delivery_protects_its_files_until_it_ends() {
        let set = Arc::new(WritesInFlight::default());
        let guard = set.writing(&path("web-01/db-shop/2026-11-26_031500.zip"));
        for name in [
            "2026-11-26_031500.zip.sha256",
            ".2026-11-26_031500.zip.arka-1-2-3.partial",
            "2026-11-26_031500.zip.arka-copy",
            "2026-11-26_031500.index.sqlite",
        ] {
            assert!(set.protects("web-01/db-shop", name), "{name}");
        }
        assert!(!set.protects("web-01/db-shop", "2026-11-25_031500.zip.sha256"));
        assert!(!set.protects("web-01/other", "2026-11-26_031500.zip.sha256"));
        drop(guard);
        assert!(!set.protects("web-01/db-shop", "2026-11-26_031500.zip.sha256"));
    }

    #[test]
    fn an_index_keeps_its_version_registered_until_the_version_is_delivered() {
        let set = Arc::new(WritesInFlight::default());
        let version = path("web-01/db-shop/2026-11-26_031500.zip");
        drop(set.indexing(&version));
        assert!(set.protects("web-01/db-shop", "2026-11-26_031500.index.sqlite"));
        // The version is sealed (`.zip.age`) in an encrypted destination: the same key.
        drop(set.writing(&path("web-01/db-shop/2026-11-26_031500.zip.age")));
        assert!(!set.protects("web-01/db-shop", "2026-11-26_031500.index.sqlite"));
    }

    #[test]
    fn two_deliveries_of_the_same_version_count_separately() {
        let set = Arc::new(WritesInFlight::default());
        let version = path("a/b/x.zip");
        let one = set.writing(&version);
        let two = set.writing(&version);
        drop(one);
        assert!(set.protects("a/b", "x.zip.sha256"));
        drop(two);
        assert!(!set.protects("a/b", "x.zip.sha256"));
    }
}
