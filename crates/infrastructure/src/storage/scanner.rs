//! `RebuildCatalog` over every connected destination (RF-25, ADR-009): *Este Mac* first,
//! then each volume or server that answers. A version found in several places is reported
//! once, where it was found first.

use std::collections::HashSet;
use std::sync::Arc;

use arka_application::ops::ports::{RepositoryScan, RepositoryScanner};
use arka_application::ports::{PlanRepository, StoreError};
use arka_application::storage::dedup::DedupRepositories;
use arka_application::storage::ports::{DestinationRepository, DestinationStores};
use async_trait::async_trait;

/// See the module docs.
pub struct DestinationsScanner {
    this_mac: Arc<dyn RepositoryScanner>,
    destinations: Arc<dyn DestinationRepository>,
    stores: Arc<dyn DestinationStores>,
    /// The trees of the deduplicated versions (ADR-013 §7), looked for in the folder of
    /// every plan.
    dedup: Option<(Arc<dyn DedupRepositories>, Arc<dyn PlanRepository>)>,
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
            dedup: None,
        }
    }

    /// Also finds the trees of the deduplicated versions in the folders of the plans.
    #[must_use]
    pub fn with_dedup(
        mut self,
        dedup: Arc<dyn DedupRepositories>,
        plans: Arc<dyn PlanRepository>,
    ) -> Self {
        self.dedup = Some((dedup, plans));
        self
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
        // The trees (`.tree.zst`) of every connected destination, *Este Mac* included.
        if let Some((dedup, plans)) = &self.dedup {
            let folders: Vec<String> = plans
                .list()
                .await
                .map_err(|e| StoreError::Io(e.to_string()))?
                .iter()
                .map(|p| p.repo_subdir().as_str().to_owned())
                .collect();
            for d in destinations.iter().filter(|d| d.is_enabled()) {
                let Ok(store) = self.stores.store(d).await else {
                    continue;
                };
                if !store.status().await.is_ok_and(|s| s.mounted) {
                    continue;
                }
                match dedup.scan(d, &folders).await {
                    Ok(scan) => {
                        for v in scan.versions {
                            if seen.insert(v.file.as_str().to_owned()) {
                                out.versions.push(v);
                            }
                        }
                        out.unreadable.extend(scan.unreadable);
                    }
                    Err(e) => {
                        tracing::info!(destination = %d.id(), error = %e, "trees not scanned");
                    }
                }
            }
        }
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
