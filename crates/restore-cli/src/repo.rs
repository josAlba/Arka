//! A repository folder: the root of a destination of Arka (SDD §12.1), with its zip
//! versions and, in `.arka/dedup/`, its deduplicated repository (format §1).

use std::fs;
use std::io::{BufReader, Read};
use std::path::{Path, PathBuf};

use arka_dedup::repo::{REPO_FILE, RepoConfig, version_of_tree};
use sha2::Digest as _;

use crate::error::{CliError, Result, dedup, io};

/// `.arka/keys/identity.age`: the identity sealed with the password (SDD §16.1).
pub const IDENTITY_FILE: &str = ".arka/keys/identity.age";
/// `.arka/keys/identity.recovery.age`: the identity sealed with the recovery key.
pub const RECOVERY_IDENTITY_FILE: &str = ".arka/keys/identity.recovery.age";
/// `.arka/keys/recipients.txt`: the public keys (`age -R`), the current one first.
pub const RECIPIENTS_FILE: &str = ".arka/keys/recipients.txt";

/// The two formats of a version.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VersionKind {
    /// Incremental (deduplicated): a tree in the task folder, data in `.arka/dedup/`.
    Dedup,
    /// A plain zip (SDD §12.2).
    Zip,
}

/// A version found in the repository folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Version {
    /// `<server>/<task>/<name>`.
    pub id: String,
    pub server: String,
    pub task: String,
    /// `2026-11-26_031500`.
    pub name: String,
    pub kind: VersionKind,
    /// The file is an `age` file (`.tree.zst.age`, `.zip.age`).
    pub encrypted: bool,
    /// The stored file (the tree or the zip).
    pub file: PathBuf,
    /// Its size.
    pub size: u64,
}

/// An opened repository folder.
#[derive(Debug)]
pub struct Repository {
    pub root: PathBuf,
    /// `repo.json` of the deduplicated repository (`None`: there is none, only zips).
    pub config: Option<RepoConfig>,
}

impl Repository {
    /// Opens the folder `path`: the root of the destination (also accepted: its `.arka` or
    /// `.arka/dedup` folder).
    pub fn open(path: &Path) -> Result<Self> {
        let mut root = path.to_path_buf();
        if root.ends_with(".arka/dedup") || root.ends_with(".arka\\dedup") {
            root.pop();
            root.pop();
        } else if root.ends_with(".arka") {
            root.pop();
        }
        if !root.is_dir() {
            return Err(CliError::other(format!(
                "{} no existe o no es una carpeta",
                path.display()
            )));
        }
        let repo_json = root.join(REPO_FILE);
        let config = if repo_json.is_file() {
            let bytes = fs::read(&repo_json).map_err(|e| io(repo_json.display(), &e))?;
            let config = RepoConfig::from_json(&bytes).map_err(|e| dedup("repo.json", e))?;
            if config.format_version > arka_dedup::FORMAT_VERSION {
                return Err(CliError::other(format!(
                    "el repositorio usa el formato {} y esta versión de arka-restore solo \
                     conoce hasta el {}: descarga una versión más nueva",
                    config.format_version,
                    arka_dedup::FORMAT_VERSION
                )));
            }
            Some(config)
        } else {
            None
        };
        let repo = Self { root, config };
        if repo.config.is_none()
            && !repo.root.join(".arka-repository.json").is_file()
            && !repo.root.join(".arka").is_dir()
            && repo.versions()?.is_empty()
        {
            return Err(CliError::other(format!(
                "{} no parece una carpeta de copias de Arka (no tiene .arka/ ni versiones)",
                repo.root.display()
            )));
        }
        Ok(repo)
    }

    /// A path inside the repository (`a/b` relative to the root).
    #[must_use]
    pub fn path(&self, relative: &str) -> PathBuf {
        let mut p = self.root.clone();
        for part in relative.split('/') {
            p.push(part);
        }
        p
    }

    /// The deduplicated repository encrypts (`repo.json`).
    #[must_use]
    pub fn dedup_encrypted(&self) -> bool {
        self.config.as_ref().is_some_and(|c| c.encrypted)
    }

    /// The destination has encryption keys (`.arka/keys/identity.age`).
    #[must_use]
    pub fn has_keys(&self) -> bool {
        self.path(IDENTITY_FILE).is_file() || self.path(RECOVERY_IDENTITY_FILE).is_file()
    }

    /// The `repo_id` of `repo.json`.
    pub fn repo_id(&self) -> Result<Option<[u8; 16]>> {
        self.config
            .as_ref()
            .map(|c| c.repo_id_bytes().map_err(|e| dedup("repo.json", e)))
            .transpose()
    }

    /// Every version: `<server>/<task>/<version>.{tree.zst,zip}[.age]`, sorted by server,
    /// task and name.
    pub fn versions(&self) -> Result<Vec<Version>> {
        let mut out = Vec::new();
        for server in sorted_dirs(&self.root)? {
            for task in sorted_dirs(&server)? {
                let entries = fs::read_dir(&task).map_err(|e| io(task.display(), &e))?;
                for entry in entries.flatten() {
                    let path = entry.path();
                    let Some(file) = path.file_name().and_then(|n| n.to_str()) else {
                        continue;
                    };
                    if file.starts_with('.') || !path.is_file() {
                        continue;
                    }
                    let (name, kind, encrypted) = if let Some(v) = version_of_tree(file) {
                        (v, VersionKind::Dedup, file.ends_with(".age"))
                    } else if let Some(v) = file.strip_suffix(".zip.age") {
                        (v, VersionKind::Zip, true)
                    } else if let Some(v) = file.strip_suffix(".zip") {
                        (v, VersionKind::Zip, false)
                    } else {
                        continue;
                    };
                    let server_name = name_of(&server);
                    let task_name = name_of(&task);
                    out.push(Version {
                        id: format!("{server_name}/{task_name}/{name}"),
                        server: server_name,
                        task: task_name,
                        name: name.to_owned(),
                        kind,
                        encrypted,
                        size: entry.metadata().map(|m| m.len()).unwrap_or(0),
                        file: path.clone(),
                    });
                }
            }
        }
        out.sort_by(|a, b| a.id.cmp(&b.id));
        Ok(out)
    }

    /// The version the user named: `server/task/name` (with or without the file suffix) or
    /// just `name` if it is unique.
    pub fn find(&self, query: &str) -> Result<Version> {
        let query = query.trim().trim_matches('/').replace('\\', "/");
        let query = ["/", ".tree.zst.age", ".tree.zst", ".zip.age", ".zip"]
            .iter()
            .fold(query, |q, suffix| {
                q.strip_suffix(suffix).map(str::to_owned).unwrap_or(q)
            });
        let versions = self.versions()?;
        let exact: Vec<&Version> = versions.iter().filter(|v| v.id == query).collect();
        let matches: Vec<&Version> = if exact.is_empty() {
            versions
                .iter()
                .filter(|v| v.name == query || v.id.ends_with(&format!("/{query}")))
                .collect()
        } else {
            exact
        };
        match matches.as_slice() {
            [one] => Ok((*one).clone()),
            [] => Err(CliError::other(format!(
                "no hay ninguna versión «{query}» (arka-restore list muestra las que hay)"
            ))),
            many => Err(CliError::usage(format!(
                "hay varias versiones «{query}»: indica también el servidor y la tarea ({})",
                many.iter()
                    .map(|v| v.id.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            ))),
        }
    }
}

fn name_of(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// The visible sub-folders of `dir`, sorted.
fn sorted_dirs(dir: &Path) -> Result<Vec<PathBuf>> {
    let mut out: Vec<PathBuf> = fs::read_dir(dir)
        .map_err(|e| io(dir.display(), &e))?
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_dir() && !name_of(p).starts_with('.'))
        .collect();
    out.sort();
    Ok(out)
}

/// SHA-256 of a file, in lowercase hex.
pub fn sha256_file(path: &Path) -> Result<String> {
    let file = fs::File::open(path).map_err(|e| io(path.display(), &e))?;
    let mut reader = BufReader::with_capacity(256 * 1024, file);
    let mut hasher = sha2::Sha256::new();
    let mut buf = vec![0u8; 256 * 1024];
    loop {
        match reader.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => hasher.update(buf.get(..n).unwrap_or_default()),
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(e) => return Err(io(path.display(), &e)),
        }
    }
    Ok(arka_dedup::hex::encode(&hasher.finalize()))
}

/// Checks a stored file against its `.sha256` next to it: `Ok(false)` if there is none.
pub fn check_sidecar(file: &Path) -> Result<bool> {
    let mut sidecar = file.as_os_str().to_owned();
    sidecar.push(".sha256");
    let sidecar = PathBuf::from(sidecar);
    let Ok(text) = fs::read_to_string(&sidecar) else {
        return Ok(false);
    };
    let expected = text
        .split_whitespace()
        .next()
        .unwrap_or_default()
        .to_lowercase();
    let actual = sha256_file(file)?;
    if expected != actual {
        return Err(CliError::damaged(format!(
            "{} está dañado: su SHA-256 no coincide con el de {}",
            file.display(),
            sidecar.display()
        )));
    }
    Ok(true)
}
