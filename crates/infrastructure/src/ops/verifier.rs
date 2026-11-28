//! [`VersionVerifier`] over the repository of a volume (RF-22): re-hashes the version file
//! (SHA-256, the `.sha256` of the registry) and checks the sidecar index against the copy
//! inside the zip, regenerating it when they differ. Runs in a blocking thread, yielding
//! often (low priority), and honours the cancellation.

use std::fs::File;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use arka_application::ops::ports::{
    IndexIntegrity, IntegrityOutcome, IntegrityReport, VersionVerifier,
};
use arka_application::ports::{
    INDEX_ZIP_ENTRY, StoreError, Transfer, TransferContext, index_sidecar_name,
};
use arka_domain::catalog::RepositoryPath;
use arka_domain::shared::Sha256;
use async_trait::async_trait;
use sha2::Digest as _;

use crate::repository::{VolumeDestination, native_join};

const CHUNK: usize = 256 * 1024;

fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    bytes.iter().fold(String::with_capacity(64), |mut s, b| {
        let _ = write!(s, "{b:02x}");
        s
    })
}

fn io_err(e: &io::Error, path: &Path) -> StoreError {
    StoreError::Io(format!("{}: {e}", path.display()))
}

/// SHA-256 of a reader, yielding every chunk and checking the cancellation.
fn hash(mut reader: impl Read, ctx: &TransferContext, path: &Path) -> Result<String, StoreError> {
    let mut hasher = sha2::Sha256::new();
    let mut buf = vec![0u8; CHUNK];
    let mut done = 0u64;
    loop {
        if ctx.cancel.is_cancelled() {
            return Err(StoreError::Io("cancelled".into()));
        }
        let n = match reader.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(io_err(&e, path)),
        };
        hasher.update(buf.get(..n).unwrap_or_default());
        done += n as u64;
        ctx.report(Transfer {
            bytes: done,
            ..Transfer::default()
        });
        // Low priority: let the runs and the UI go first.
        std::thread::yield_now();
    }
    Ok(hex(&hasher.finalize()))
}

/// SHA-256 of the index inside the zip (`None`: the version has none).
fn inner_index_hash(zip: &Path, ctx: &TransferContext) -> Result<Option<String>, String> {
    let file = File::open(zip).map_err(|e| e.to_string())?;
    let mut archive = zip::ZipArchive::new(io::BufReader::new(file)).map_err(|e| e.to_string())?;
    let entry = match archive.by_name(INDEX_ZIP_ENTRY) {
        Ok(entry) => entry,
        Err(zip::result::ZipError::FileNotFound) => return Ok(None),
        Err(e) => return Err(e.to_string()),
    };
    hash(entry, ctx, zip).map(Some).map_err(|e| e.to_string())
}

fn check_index(zip: &Path, sidecar: &Path, ctx: &TransferContext) -> IndexIntegrity {
    let Ok(file) = File::open(sidecar) else {
        return IndexIntegrity::Absent;
    };
    let outer = match hash(io::BufReader::new(file), ctx, sidecar) {
        Ok(h) => h,
        Err(e) => return IndexIntegrity::Unrepairable(e.to_string()),
    };
    let inner = match inner_index_hash(zip, ctx) {
        Ok(Some(h)) => h,
        Ok(None) => return IndexIntegrity::Unrepairable("the zip has no index".into()),
        Err(e) => return IndexIntegrity::Unrepairable(e),
    };
    if inner == outer {
        return IndexIntegrity::Intact;
    }
    // Regenerate it from the copy inside the zip: temporary name, then rename.
    let tmp = sidecar.with_extension("sqlite.regen");
    let regenerated = arka_engines::archive::extract_entry(zip, INDEX_ZIP_ENTRY, &tmp)
        .map_err(|e| e.to_string())
        .and_then(|found| {
            if found {
                std::fs::rename(&tmp, sidecar).map_err(|e| e.to_string())
            } else {
                Err("the zip has no index".into())
            }
        });
    match regenerated {
        Ok(()) => IndexIntegrity::Repaired,
        Err(e) => {
            let _ = std::fs::remove_file(&tmp);
            IndexIntegrity::Unrepairable(e)
        }
    }
}

fn verify(
    zip: &Path,
    sidecar: &Path,
    expected: &str,
    ctx: &TransferContext,
) -> Result<IntegrityReport, StoreError> {
    let file = match File::open(zip) {
        Ok(f) => f,
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            return Ok(IntegrityReport {
                outcome: IntegrityOutcome::Missing,
                index: IndexIntegrity::Absent,
            });
        }
        Err(e) => return Err(io_err(&e, zip)),
    };
    let actual = hash(io::BufReader::with_capacity(CHUNK, file), ctx, zip)?;
    if actual != expected {
        return Ok(IntegrityReport {
            outcome: IntegrityOutcome::Corrupt {
                actual: Sha256::new(&actual).map_err(|e| StoreError::Io(e.to_string()))?,
            },
            // A corrupt zip cannot vouch for its index.
            index: IndexIntegrity::Absent,
        });
    }
    // An encrypted copy (`.zip.age`) is checked by the hash of the encrypted file only: its
    // index travels inside it (SDD §16.1.6).
    let sealed = zip
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("age"));
    Ok(IntegrityReport {
        outcome: IntegrityOutcome::Intact,
        index: if sealed {
            IndexIntegrity::Absent
        } else {
            check_index(zip, sidecar, ctx)
        },
    })
}

/// See the module docs.
#[derive(Debug, Clone)]
pub struct VolumeVerifier {
    store: Arc<VolumeDestination>,
}

impl VolumeVerifier {
    #[must_use]
    pub const fn new(store: Arc<VolumeDestination>) -> Self {
        Self { store }
    }

    fn paths(&self, file: &RepositoryPath) -> (PathBuf, PathBuf) {
        let root = self.store.config().root.clone();
        let zip = native_join(&root, file.as_str());
        let sidecar = zip.with_file_name(index_sidecar_name(file.file_name(), false));
        (zip, sidecar)
    }
}

#[async_trait]
impl VersionVerifier for VolumeVerifier {
    async fn verify(
        &self,
        file: &RepositoryPath,
        expected: &Sha256,
        ctx: &TransferContext,
    ) -> Result<IntegrityReport, StoreError> {
        let root = self.store.config().root.clone();
        if !root.exists() {
            // An unmounted volume is not a missing version.
            return Err(StoreError::Unavailable(format!(
                "{} is not connected",
                root.display()
            )));
        }
        let (zip, sidecar) = self.paths(file);
        let expected = expected.as_str().to_owned();
        let ctx = ctx.clone();
        tokio::task::spawn_blocking(move || verify(&zip, &sidecar, &expected, &ctx))
            .await
            .map_err(|e| StoreError::Io(format!("verification task failed: {e}")))?
    }

    /// A copy on another volume of this computer (a disk, a pen drive, a mounted NAS).
    async fn verify_file(
        &self,
        file: &Path,
        expected: &Sha256,
        ctx: &TransferContext,
    ) -> Result<IntegrityReport, StoreError> {
        let zip = file.to_path_buf();
        let name = zip
            .file_name()
            .and_then(|n| n.to_str())
            .map(|n| index_sidecar_name(n, false))
            .ok_or_else(|| StoreError::Io(format!("{}: no file name", zip.display())))?;
        let sidecar = zip.with_file_name(name);
        let expected = expected.as_str().to_owned();
        let ctx = ctx.clone();
        tokio::task::spawn_blocking(move || verify(&zip, &sidecar, &expected, &ctx))
            .await
            .map_err(|e| StoreError::Io(format!("verification task failed: {e}")))?
    }
}
