//! The snapshots every destination keeps of this Arka (SDD §16.2): with only the disk (or the
//! server) and one password everything can be recovered on another computer.
//!
//! - `.arka/config/arka-config.xml`: the configuration (§9.5), **without secrets**, in a
//!   destination that keeps its copies in clear.
//! - `.arka/config/arka-config.xml.age` + `.arka/config/config-password.age` in a destination
//!   that encrypts: the configuration **with** the passwords of the servers, sealed with a
//!   random password, and that password; both encrypted with the **public** key of the
//!   destination (no password needed to write them; its identity opens them). Each one has
//!   a `.mac` next to it (format §3.1), with a key derived from the identity and kept in the
//!   keychain, so a recovery can tell them from files someone else sealed to the public key.
//! - `.arka/catalog.json`: ids, sizes and hashes of the versions kept there (an encrypted copy
//!   cannot be described from its manifest without the password).
//!
//! Refreshed after every change of the configuration and after every run (the composition
//! root debounces the triggers).

use std::sync::Arc;

use arka_domain::storage::Destination;

use super::StorageContext;
use super::crypto::write_authenticated;
use super::ports::{CatalogSnapshotCodec, SnapshotEntry};
use crate::context::AppContext;
use crate::error::AppError;
use crate::ops::OpsContext;
use crate::ops::config::SecretsMode;
use crate::ops::config::export::{ExportSources, export_document};
use crate::ops::dto::ConfigSelectionInput;
use crate::ports::DestinationStore;

/// The configuration snapshot of a destination in clear.
pub const CONFIG_FILE: &str = "config/arka-config.xml";
/// The configuration snapshot of a destination that encrypts.
pub const SEALED_CONFIG_FILE: &str = "config/arka-config.xml.age";
/// The password of the secrets of the sealed snapshot, sealed too.
pub const SEALED_PASSWORD_FILE: &str = "config/config-password.age";
/// The versions kept in the destination.
pub const CATALOG_FILE: &str = "catalog.json";

/// See the module docs.
pub struct ConfigSnapshots {
    app: AppContext,
    ops: OpsContext,
    storage: StorageContext,
    catalog: Arc<dyn CatalogSnapshotCodec>,
}

impl ConfigSnapshots {
    #[must_use]
    pub fn new(
        app: AppContext,
        ops: OpsContext,
        storage: StorageContext,
        catalog: Arc<dyn CatalogSnapshotCodec>,
    ) -> Self {
        Self {
            app,
            ops,
            storage,
            catalog,
        }
    }

    async fn export(&self, secrets: &SecretsMode) -> Result<String, AppError> {
        let sources = ExportSources {
            servers: &*self.app.servers,
            groups: &*self.app.server_groups,
            plans: &*self.app.plans,
            images: &*self.app.images,
            settings: &*self.app.settings,
            destinations: &*self.storage.destinations,
            daily: &*self.ops.daily,
            secrets: &*self.app.secrets,
            cipher: &*self.ops.cipher,
            clock: &*self.app.clock,
        };
        let (document, _) =
            export_document(&sources, &ConfigSelectionInput::everything(), secrets).await?;
        Ok(self.ops.codec.encode(&document)?)
    }

    /// Writes the snapshots into every connected destination. Returns how many were written;
    /// a destination that fails is only logged.
    pub async fn refresh_all(&self) -> Result<u32, AppError> {
        let destinations: Vec<Destination> = self
            .storage
            .destinations
            .list()
            .await?
            .into_iter()
            .filter(|d| d.is_enabled() && !d.is_removed())
            .collect();
        if destinations.is_empty() {
            return Ok(0);
        }
        // One export in clear and, if some destination encrypts, one with the secrets.
        let clear = self.export(&SecretsMode::Exclude).await?;
        let sealed = if destinations.iter().any(|d| d.encryption().is_some()) {
            let password = self.storage.keys.encryptor().random_secret();
            let xml = self.export(&SecretsMode::Encrypt(password.clone())).await?;
            Some((xml, password))
        } else {
            None
        };
        let mut written = 0;
        for destination in &destinations {
            let Ok(store) = self.storage.stores.store(destination).await else {
                continue;
            };
            if !store.status().await.is_ok_and(|s| s.mounted) {
                continue;
            }
            match self
                .write(destination, &*store, &clear, sealed.as_ref())
                .await
            {
                Ok(()) => written += 1,
                Err(e) => {
                    tracing::info!(destination = %destination.id(), error = %e, "configuration snapshot not written");
                }
            }
        }
        Ok(written)
    }

    async fn write(
        &self,
        destination: &Destination,
        store: &dyn DestinationStore,
        clear: &str,
        sealed: Option<&(String, secrecy::SecretString)>,
    ) -> Result<(), AppError> {
        use secrecy::ExposeSecret;
        // The snapshots of another Arka (a destination being recovered): never overwritten
        // until this one knows its versions (after `RebuildCatalog`).
        if self.belongs_to_another_arka(store).await? {
            tracing::info!(destination = %destination.id(), "snapshots of another Arka kept: recover them first");
            return Ok(());
        }
        match (destination.encryption(), sealed) {
            (Some(encryption), Some((xml, password))) => {
                let encryptor = self.storage.keys.encryptor();
                let config = encryptor
                    .encrypt_bytes(&encryption.recipient, xml.as_bytes().to_vec())
                    .await?;
                let key = encryptor
                    .encrypt_bytes(
                        &encryption.recipient,
                        password.expose_secret().as_bytes().to_vec(),
                    )
                    .await?;
                // Authenticated with a key of the identity (§16.2): the public key is in
                // clear in the destination, so anyone could seal other files to it.
                let mac_key = self.storage.keys.mac_key(destination.id()).await;
                if mac_key.is_none() {
                    tracing::info!(destination = %destination.id(), "snapshot written without MAC: unlock the destination once");
                }
                write_authenticated(
                    store,
                    &**encryptor,
                    mac_key.as_ref(),
                    SEALED_PASSWORD_FILE,
                    key,
                )
                .await?;
                write_authenticated(
                    store,
                    &**encryptor,
                    mac_key.as_ref(),
                    SEALED_CONFIG_FILE,
                    config,
                )
                .await?;
                // A snapshot in clear from before the encryption would show the names.
                store.remove_meta(CONFIG_FILE).await?;
            }
            _ => {
                store
                    .write_meta(CONFIG_FILE, clear.as_bytes().to_vec())
                    .await?;
            }
        }
        let entries = self.entries(destination).await?;
        store
            .write_meta(CATALOG_FILE, self.catalog.encode(&entries)?)
            .await?;
        Ok(())
    }

    /// Its catalog lists versions and this Arka knows none of them.
    async fn belongs_to_another_arka(
        &self,
        store: &dyn DestinationStore,
    ) -> Result<bool, AppError> {
        let Some(bytes) = store.read_meta(CATALOG_FILE).await? else {
            return Ok(false);
        };
        let Ok(entries) = self.catalog.decode(&bytes) else {
            return Ok(false);
        };
        if entries.is_empty() {
            return Ok(false);
        }
        for entry in &entries {
            if self.app.versions.get(entry.version_id).await?.is_some() {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// The versions with a file in `destination`.
    async fn entries(&self, destination: &Destination) -> Result<Vec<SnapshotEntry>, AppError> {
        let mut out = Vec::new();
        for plan in self.app.plans.list().await? {
            for v in self.app.versions.list_by_plan(plan.id()).await? {
                if v.status().is_deleted() {
                    continue;
                }
                let Some(copy) = v.copy(destination.id()).filter(|c| c.state().holds_file()) else {
                    continue;
                };
                out.push(SnapshotEntry {
                    file: v.file().clone(),
                    version_id: v.id(),
                    run_id: v.run_id(),
                    plan_id: v.plan_id(),
                    server_id: v.server_id(),
                    kind: v.kind(),
                    created_at: v.created_at(),
                    original_size: v.original_size(),
                    stored_size: v.stored_size(),
                    sha256: v.sha256().clone(),
                    warnings: v.warnings(),
                    key: copy.key().cloned(),
                    copy_size: copy.stored_size().unwrap_or_else(|| v.stored_size()),
                    copy_sha256: copy.sha256().cloned().unwrap_or_else(|| v.sha256().clone()),
                });
            }
        }
        Ok(out)
    }
}
