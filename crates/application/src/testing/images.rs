//! In-memory images: a repository that knows the references of the fake server and group
//! repositories, and a normaliser that only hashes.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use arka_domain::inventory::{ImageFormat, NORMALIZED_SIZE};
use arka_domain::shared::ImageId;
use async_trait::async_trait;
use chrono::{DateTime, Utc};

use super::{MemoryServerGroupRepository, MemoryServerRepository, fake_sha256, lock};
use crate::ports::{
    ImageError, ImageNormalizer, ImageRepository, NormalizedImage, RepoError, StoredImage,
};

pub struct MemoryImageRepository {
    items: Mutex<Vec<StoredImage>>,
    servers: Arc<MemoryServerRepository>,
    groups: Arc<MemoryServerGroupRepository>,
}

impl MemoryImageRepository {
    #[must_use]
    pub fn new(
        servers: Arc<MemoryServerRepository>,
        groups: Arc<MemoryServerGroupRepository>,
    ) -> Self {
        Self {
            items: Mutex::default(),
            servers,
            groups,
        }
    }

    #[must_use]
    pub fn contains(&self, id: ImageId) -> bool {
        lock(&self.items).iter().any(|i| i.id == id)
    }

    #[must_use]
    pub fn len(&self) -> usize {
        lock(&self.items).len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    fn referenced(&self, id: ImageId) -> bool {
        self.servers
            .all()
            .iter()
            .any(|s| s.appearance().image() == Some(id))
            || self
                .groups
                .all()
                .iter()
                .any(|g| g.appearance().image() == Some(id))
    }
}

#[async_trait]
impl ImageRepository for MemoryImageRepository {
    async fn store(
        &self,
        id: ImageId,
        image: &NormalizedImage,
        now: DateTime<Utc>,
    ) -> Result<ImageId, RepoError> {
        let mut items = lock(&self.items);
        if let Some(existing) = items.iter().find(|i| i.sha256 == image.sha256) {
            return Ok(existing.id);
        }
        items.push(StoredImage {
            id,
            sha256: image.sha256.clone(),
            mime: "image/png".into(),
            size: image.size,
            bytes: image.png.clone(),
            created_at: now,
        });
        Ok(id)
    }

    async fn get(&self, id: ImageId) -> Result<Option<StoredImage>, RepoError> {
        Ok(lock(&self.items).iter().find(|i| i.id == id).cloned())
    }

    async fn exists(&self, id: ImageId) -> Result<bool, RepoError> {
        Ok(self.contains(id))
    }

    async fn delete_if_unreferenced(&self, id: ImageId) -> Result<bool, RepoError> {
        if self.referenced(id) {
            return Ok(false);
        }
        let mut items = lock(&self.items);
        let before = items.len();
        items.retain(|i| i.id != id);
        Ok(items.len() < before)
    }

    async fn purge_unreferenced(&self, before: DateTime<Utc>) -> Result<u64, RepoError> {
        let candidates: Vec<_> = lock(&self.items)
            .iter()
            .filter(|i| i.created_at < before)
            .map(|i| i.id)
            .collect();
        let mut purged = 0;
        for id in candidates {
            if self.delete_if_unreferenced(id).await? {
                purged += 1;
            }
        }
        Ok(purged)
    }
}

/// "Normalises" by hashing the bytes (no decoding). `fail_next` makes the next call fail as
/// unreadable data.
#[derive(Default)]
pub struct FakeImageNormalizer {
    fail: AtomicBool,
}

impl FakeImageNormalizer {
    pub fn fail_next(&self) {
        self.fail.store(true, Ordering::SeqCst);
    }
}

#[async_trait]
impl ImageNormalizer for FakeImageNormalizer {
    async fn normalize(
        &self,
        bytes: Vec<u8>,
        _format: ImageFormat,
    ) -> Result<NormalizedImage, ImageError> {
        if self.fail.swap(false, Ordering::SeqCst) {
            return Err(ImageError::Unreadable("truncated".into()));
        }
        Ok(NormalizedImage {
            sha256: fake_sha256(&bytes),
            png: bytes,
            size: NORMALIZED_SIZE,
        })
    }
}
