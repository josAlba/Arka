//! [`FileDigester`]: SHA-256 of a file of this computer, in a blocking thread.

use std::io::Read;
use std::path::{Path, PathBuf};

use arka_application::drill::ports::FileDigester;
use arka_application::ports::StoreError;
use async_trait::async_trait;
use sha2::Digest as _;

/// See the module docs.
#[derive(Debug, Clone, Copy, Default)]
pub struct Sha256FileDigester;

fn digest(path: &Path) -> Result<String, StoreError> {
    let mut file = std::fs::File::open(path)
        .map_err(|e| StoreError::Io(format!("{}: {e}", path.display())))?;
    let mut hasher = sha2::Sha256::new();
    let mut buf = vec![0u8; 256 * 1024];
    loop {
        let n = match file.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(StoreError::Io(format!("{}: {e}", path.display()))),
        };
        hasher.update(buf.get(..n).unwrap_or_default());
    }
    Ok(hex(&hasher.finalize()))
}

#[async_trait]
impl FileDigester for Sha256FileDigester {
    async fn sha256(&self, path: &Path) -> Result<String, StoreError> {
        let path: PathBuf = path.to_path_buf();
        tokio::task::spawn_blocking(move || digest(&path))
            .await
            .map_err(|e| StoreError::Io(format!("digest task: {e}")))?
    }
}

fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    bytes.iter().fold(String::with_capacity(64), |mut s, b| {
        let _ = write!(s, "{b:02x}");
        s
    })
}
