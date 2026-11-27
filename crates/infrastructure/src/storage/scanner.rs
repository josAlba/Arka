//! `RebuildCatalog` over every connected destination (RF-25, ADR-009): *Este Mac* first,
//! then each volume or server that answers. A version found in several places is reported
//! once, where it was found first.

use std::collections::HashSet;
use std::sync::Arc;

use arka_application::ops::ports::{RepositoryScan, RepositoryScanner};
use arka_application::ports::StoreError;
use arka_application::storage::ports::{DestinationRepository, DestinationStores};
use async_trait::async_trait;

/// See the module docs.
pub struct DestinationsScanner {
    this_mac: Arc<dyn RepositoryScanner>,
    destinations: Arc<dyn DestinationRepository>,
    stores: Arc<dyn DestinationStores>,
}

impl DestinationsScanner {
    #[must_use]
    pub fn new(
        this_mac: Arc<dyn RepositoryScanner>,
        destinations: Arc<dyn DestinationRepository>,
        stores: Arc<dyn DestinationStores>,
    ) -> Self {
        Self {
            this_mac,
            destinations,
            stores,
        }
    }
}

#[async_trait]
impl RepositoryScanner for DestinationsScanner {
    async fn scan(&self) -> Result<RepositoryScan, StoreError> {
        let mut out = self.this_mac.scan().await?;
        let mut seen: HashSet<String> = out
            .versions
            .iter()
            .map(|v| v.file.as_str().to_owned())
            .collect();
        let destinations = self
            .destinations
            .list()
            .await
            .map_err(|e| StoreError::Io(e.to_string()))?;
        for d in destinations
            .iter()
            .filter(|d| !d.is_default() && d.is_enabled())
        {
            let Ok(store) = self.stores.store(d).await else {
                continue;
            };
            if !store.status().await.is_ok_and(|s| s.mounted) {
                continue;
            }
            let scan = match store.scan().await {
                Ok(scan) => scan,
                Err(e) => {
                    tracing::info!(destination = %d.id(), error = %e, "destination not scanned");
                    continue;
                }
            };
            for mut v in scan.versions {
                if seen.insert(v.file.as_str().to_owned()) {
                    v.destination = Some(d.id());
                    out.versions.push(v);
                }
            }
            out.unreadable.extend(scan.unreadable);
        }
        Ok(out)
    }
}
