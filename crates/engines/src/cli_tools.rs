//! Client tools of this computer other than PostgreSQL's (`mongodump`, `mongorestore`,
//! `redis-cli`): where they are and which version they have (SDD §11.2, §11.7).
//!
//! Like `pg_dump`, a desktop app does not inherit the `PATH` of the user's shell, so besides
//! the folder of an environment variable (`ARKA_MONGO_BIN_DIR`, `ARKA_REDIS_BIN_DIR`) and
//! `PATH`, the usual places are searched: Homebrew (Apple silicon and Intel), MacPorts, the
//! Linux packages and the Windows installers.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use crate::common::{EngineError, Result};

/// A client tool and the first line of its `--version`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CliTool {
    pub path: PathBuf,
    /// `mongodump version: 100.10.0`, `redis-cli 7.4.1`.
    pub version_text: String,
}

/// Which tool and where to look for it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ToolSpec {
    pub name: &'static str,
    /// Folder searched first.
    pub env_dir: &'static str,
    /// Homebrew formulas whose `bin` may hold it (`opt/<formula>/bin`).
    pub formulas: &'static [&'static str],
    /// Windows install roots (`<root>\*\bin`).
    pub windows_roots: &'static [&'static str],
    /// How to install it, for the error.
    pub install_hint: &'static str,
}

pub const MONGODUMP: ToolSpec = ToolSpec {
    name: "mongodump",
    env_dir: "ARKA_MONGO_BIN_DIR",
    formulas: &["mongodb-database-tools"],
    windows_roots: &[r"C:\Program Files\MongoDB\Tools"],
    install_hint: if cfg!(target_os = "macos") {
        "Install the MongoDB Database Tools (Homebrew: `brew install \
         mongodb/brew/mongodb-database-tools`)"
    } else {
        "Install the MongoDB Database Tools (mongodb.com/try/download/database-tools)"
    },
};

pub const MONGORESTORE: ToolSpec = ToolSpec {
    name: "mongorestore",
    ..MONGODUMP
};

pub const REDIS_CLI: ToolSpec = ToolSpec {
    name: "redis-cli",
    env_dir: "ARKA_REDIS_BIN_DIR",
    formulas: &["redis", "valkey"],
    windows_roots: &[r"C:\Program Files\Redis", r"C:\Program Files\Memurai"],
    install_hint: if cfg!(target_os = "macos") {
        "Install the Redis client (Homebrew: `brew install redis`)"
    } else if cfg!(windows) {
        "Install Redis or Memurai"
    } else {
        "Install the Redis client (for example, `sudo apt install redis-tools`)"
    },
};

const VERSION_TIMEOUT: Duration = Duration::from_secs(5);
const CACHE_TTL: Duration = Duration::from_secs(60);

fn exe(name: &str) -> String {
    if cfg!(windows) {
        format!("{name}.exe")
    } else {
        name.to_owned()
    }
}

async fn subdirs(parent: &Path, suffix: &str) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let Ok(mut rd) = tokio::fs::read_dir(parent).await else {
        return out;
    };
    while let Ok(Some(entry)) = rd.next_entry().await {
        out.push(entry.path().join(suffix));
    }
    out.sort();
    out.reverse();
    out
}

/// Folders searched, in order (duplicates are harmless).
async fn candidate_dirs(spec: &ToolSpec) -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = Vec::new();
    if let Some(custom) = std::env::var_os(spec.env_dir) {
        dirs.push(PathBuf::from(custom));
    }
    if let Some(path) = std::env::var_os("PATH") {
        dirs.extend(std::env::split_paths(&path));
    }
    for prefix in ["/opt/homebrew", "/usr/local"] {
        for formula in spec.formulas {
            dirs.push(Path::new(prefix).join("opt").join(formula).join("bin"));
        }
        dirs.push(Path::new(prefix).join("bin"));
    }
    dirs.push(PathBuf::from("/opt/local/bin"));
    dirs.push(PathBuf::from("/usr/bin"));
    if cfg!(windows) {
        for root in spec.windows_roots {
            dirs.push(Path::new(root).join("bin"));
            dirs.extend(subdirs(Path::new(root), "bin").await);
        }
    }
    dirs
}

async fn version_of(path: &Path) -> Option<CliTool> {
    let output = tokio::time::timeout(
        VERSION_TIMEOUT,
        crate::process::command(path)
            .arg("--version")
            .stdin(Stdio::null())
            .kill_on_drop(true)
            .output(),
    )
    .await
    .ok()?
    .ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&output.stdout);
    let first = text
        .lines()
        .find(|l| !l.trim().is_empty())?
        .trim()
        .to_owned();
    Some(CliTool {
        path: path.to_path_buf(),
        version_text: first,
    })
}

type Cache = Vec<(&'static str, Instant, Option<CliTool>)>;
static CACHE: Mutex<Cache> = Mutex::new(Vec::new());

/// The first copy of the tool found, or an actionable `NotFound`.
pub async fn find(spec: &ToolSpec) -> Result<CliTool> {
    let cached = CACHE.lock().ok().and_then(|cache| {
        cache
            .iter()
            .find(|(n, at, _)| *n == spec.name && at.elapsed() < CACHE_TTL)
            .map(|(_, _, tool)| tool.clone())
    });
    let tool = match cached {
        Some(tool) => tool,
        None => {
            let mut found = None;
            for dir in candidate_dirs(spec).await {
                let path = dir.join(exe(spec.name));
                if tokio::fs::metadata(&path).await.is_ok_and(|m| m.is_file())
                    && let Some(tool) = version_of(&path).await
                {
                    found = Some(tool);
                    break;
                }
            }
            if let Ok(mut cache) = CACHE.lock() {
                cache.retain(|(n, _, _)| *n != spec.name);
                cache.push((spec.name, Instant::now(), found.clone()));
            }
            found
        }
    };
    tool.ok_or_else(|| {
        EngineError::NotFound(format!(
            "{} is not installed on this computer. {} and try again; Arka looks in PATH, \
             {} and {}",
            spec.name,
            spec.install_hint,
            if cfg!(windows) {
                "Program Files"
            } else if cfg!(target_os = "macos") {
                "Homebrew"
            } else {
                "/usr/bin"
            },
            spec.env_dir
        ))
    })
}

/// A private folder for a file that holds a secret or a download (`0700`), removed with
/// everything inside when dropped.
#[derive(Debug)]
pub struct PrivateDir {
    path: PathBuf,
}

impl PrivateDir {
    pub async fn new(prefix: &str) -> Result<Self> {
        // `create_dir` (not `create_dir_all`) fails when the name exists: a symlink planted
        // in the temporary folder cannot make us write the secret somewhere else.
        let mut last = None;
        for _ in 0..8 {
            let path = std::env::temp_dir().join(format!(
                "{prefix}-{}-{}",
                std::process::id(),
                unique_suffix()
            ));
            match tokio::fs::create_dir(&path).await {
                Ok(()) => {
                    #[cfg(unix)]
                    {
                        use std::os::unix::fs::PermissionsExt;
                        tokio::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700))
                            .await
                            .map_err(|e| EngineError::from_io(&e, "private temp dir"))?;
                    }
                    return Ok(Self { path });
                }
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => last = Some(e),
                Err(e) => return Err(EngineError::from_io(&e, "private temp dir")),
            }
        }
        Err(EngineError::from_io(
            &last.unwrap_or_else(|| std::io::Error::other("no private temp dir")),
            "private temp dir",
        ))
    }

    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Writes a file only the user can read (`0600`).
    pub async fn write_private(&self, name: &str, contents: &[u8]) -> Result<PathBuf> {
        let path = self.path.join(name);
        let mut options = tokio::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        options.mode(0o600);
        let mut file = options
            .open(&path)
            .await
            .map_err(|e| EngineError::from_io(&e, "private file"))?;
        tokio::io::AsyncWriteExt::write_all(&mut file, contents)
            .await
            .map_err(|e| EngineError::from_io(&e, "private file"))?;
        tokio::io::AsyncWriteExt::flush(&mut file)
            .await
            .map_err(|e| EngineError::from_io(&e, "private file"))?;
        Ok(path)
    }
}

impl Drop for PrivateDir {
    fn drop(&mut self) {
        // Small files: removing them synchronously is fine (and must also happen on panic).
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

fn unique_suffix() -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.subsec_nanos())
        .unwrap_or(0);
    format!("{nanos:x}{n:x}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_missing_tool_has_an_actionable_error() {
        let spec = ToolSpec {
            name: "arka-no-such-tool",
            ..MONGODUMP
        };
        let err = find(&spec).await.unwrap_err();
        assert!(
            matches!(err, EngineError::NotFound(ref m) if m.contains(MONGODUMP.install_hint) && m.contains("ARKA_MONGO_BIN_DIR"))
        );
    }

    #[tokio::test]
    async fn private_files_are_private_and_removed() {
        let dir = PrivateDir::new("arka-test").await.unwrap();
        let path = dir
            .write_private("secret.yaml", b"password: x\n")
            .await
            .unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"password: x\n");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
            let mode = std::fs::metadata(dir.path()).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o700);
        }
        let root = dir.path().to_path_buf();
        drop(dir);
        assert!(!root.exists());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_planted_symlink_is_not_followed() {
        let dir = PrivateDir::new("arka-test").await.unwrap();
        let target = dir.path().join("outside");
        std::os::unix::fs::symlink("/etc/passwd", &target).unwrap();
        // `create_new` refuses an existing name (and an O_EXCL create never follows a
        // symlink): the secret is not written over its target.
        assert!(dir.write_private("outside", b"secret").await.is_err());
    }
}
