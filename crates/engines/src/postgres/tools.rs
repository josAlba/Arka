//! The PostgreSQL client tools (`pg_dump`, `psql`) of this computer: where they are and which
//! version they have.
//!
//! A desktop app does not inherit the `PATH` of the user's shell, so besides `PATH` the usual
//! places are searched: Homebrew (`libpq` and `postgresql@N`, Apple silicon and Intel),
//! Postgres.app, the Linux packages and the Windows installer. `ARKA_PG_BIN_DIR` goes first.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use crate::common::{EngineError, Result};

/// A client tool and its version.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PgTool {
    pub path: PathBuf,
    pub major: u32,
    pub minor: u32,
    /// `pg_dump (PostgreSQL) 18.6`.
    pub version_text: String,
}

const VERSION_TIMEOUT: Duration = Duration::from_secs(5);
const CACHE_TTL: Duration = Duration::from_secs(60);

/// `pg_dump (PostgreSQL) 16.4 (Homebrew)` → (16, 4). `9.6.24` → (9, 6).
#[must_use]
pub fn parse_version(text: &str) -> Option<(u32, u32)> {
    let after = text.split(')').nth(1).unwrap_or(text);
    let token = after
        .split_whitespace()
        .find(|t| t.starts_with(|c: char| c.is_ascii_digit()))?;
    let mut parts = token.split(['.', 'b', 'r', 'd']);
    let major = parts.next()?.parse().ok()?;
    let minor = parts
        .next()
        .and_then(|m| {
            m.chars()
                .take_while(char::is_ascii_digit)
                .collect::<String>()
                .parse()
                .ok()
        })
        .unwrap_or(0);
    Some((major, minor))
}

fn exe(name: &str) -> String {
    if cfg!(windows) {
        format!("{name}.exe")
    } else {
        name.to_owned()
    }
}

async fn subdirs(parent: &Path, suffix: &[&str]) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let Ok(mut rd) = tokio::fs::read_dir(parent).await else {
        return out;
    };
    while let Ok(Some(entry)) = rd.next_entry().await {
        let mut dir = entry.path();
        for s in suffix {
            dir = dir.join(s);
        }
        out.push(dir);
    }
    out.sort();
    out.reverse();
    out
}

/// Folders searched, in order (duplicates are harmless).
async fn candidate_dirs() -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = Vec::new();
    if let Some(custom) = std::env::var_os("ARKA_PG_BIN_DIR") {
        dirs.push(PathBuf::from(custom));
    }
    if let Some(path) = std::env::var_os("PATH") {
        dirs.extend(std::env::split_paths(&path));
    }
    for prefix in ["/opt/homebrew", "/usr/local"] {
        let opt = Path::new(prefix).join("opt");
        dirs.push(opt.join("libpq/bin"));
        for v in (12..=20).rev() {
            dirs.push(opt.join(format!("postgresql@{v}/bin")));
        }
        dirs.push(opt.join("postgresql/bin"));
        dirs.push(Path::new(prefix).join("bin"));
    }
    let app = Path::new("/Applications/Postgres.app/Contents/Versions");
    dirs.push(app.join("latest/bin"));
    dirs.extend(subdirs(app, &["bin"]).await);
    dirs.extend(subdirs(Path::new("/usr/lib/postgresql"), &["bin"]).await);
    dirs.push(PathBuf::from("/usr/bin"));
    if cfg!(windows) {
        dirs.extend(subdirs(Path::new(r"C:\Program Files\PostgreSQL"), &["bin"]).await);
    }
    dirs
}

async fn version_of(path: &Path) -> Option<PgTool> {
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
    let text = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    let (major, minor) = parse_version(&text)?;
    Some(PgTool {
        path: path.to_path_buf(),
        major,
        minor,
        version_text: text,
    })
}

type Cache = Vec<(String, Instant, Vec<PgTool>)>;
static CACHE: Mutex<Cache> = Mutex::new(Vec::new());

/// Every copy of `name` found, newest version first.
pub async fn find_all(name: &str) -> Vec<PgTool> {
    if let Ok(cache) = CACHE.lock()
        && let Some((_, at, tools)) = cache.iter().find(|(n, _, _)| n == name)
        && at.elapsed() < CACHE_TTL
    {
        return tools.clone();
    }
    let mut tools: Vec<PgTool> = Vec::new();
    for dir in candidate_dirs().await {
        let path = dir.join(exe(name));
        if tools.iter().any(|t| t.path == path) {
            continue;
        }
        if tokio::fs::metadata(&path).await.is_ok_and(|m| m.is_file())
            && let Some(tool) = version_of(&path).await
            && !tools
                .iter()
                .any(|t| t.version_text == tool.version_text && t.major == tool.major)
        {
            tools.push(tool);
        }
    }
    tools.sort_by_key(|t| std::cmp::Reverse((t.major, t.minor)));
    if let Ok(mut cache) = CACHE.lock() {
        cache.retain(|(n, _, _)| n != name);
        cache.push((name.to_owned(), Instant::now(), tools.clone()));
    }
    tools
}

/// How to install the client tools, for the errors.
const INSTALL_HINT: &str = if cfg!(target_os = "macos") {
    "Homebrew: `brew install libpq`, or Postgres.app"
} else if cfg!(windows) {
    "the PostgreSQL installer for Windows brings them"
} else {
    "for example, `sudo apt install postgresql-client`"
};

/// Where they are looked for besides PATH.
const LOOKED_IN: &str = if cfg!(target_os = "macos") {
    "Homebrew, Postgres.app"
} else if cfg!(windows) {
    r"C:\Program Files\PostgreSQL"
} else {
    "/usr/lib/postgresql"
};

/// The newest `name`. `server_major`: `pg_dump` must be at least as new as the server.
pub async fn find(name: &str, server_major: Option<u32>) -> Result<PgTool> {
    let tools = find_all(name).await;
    let Some(best) = tools.first() else {
        return Err(EngineError::NotFound(format!(
            "{name} is not installed on this computer. Install the PostgreSQL client tools \
             ({INSTALL_HINT}) and try again; Arka looks in PATH, {LOOKED_IN} and \
             ARKA_PG_BIN_DIR"
        )));
    };
    if let Some(server) = server_major
        && best.major < server
    {
        return Err(EngineError::InvalidInput(format!(
            "{} ({}) is older than the PostgreSQL {server} server: install the client tools of \
             version {server} or newer ({INSTALL_HINT})",
            name, best.version_text
        )));
    }
    Ok(best.clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_are_parsed() {
        assert_eq!(parse_version("pg_dump (PostgreSQL) 18.6"), Some((18, 6)));
        assert_eq!(
            parse_version("pg_dump (PostgreSQL) 16.4 (Homebrew)"),
            Some((16, 4))
        );
        assert_eq!(parse_version("psql (PostgreSQL) 17beta2"), Some((17, 0)));
        assert_eq!(parse_version("psql (PostgreSQL) 9.6.24"), Some((9, 6)));
        assert_eq!(parse_version("nonsense"), None);
    }

    #[tokio::test]
    async fn a_missing_tool_has_an_actionable_error() {
        let err = find("arka-no-such-pg-tool", None).await.unwrap_err();
        assert!(matches!(err, EngineError::NotFound(ref m) if m.contains(INSTALL_HINT)));
        // Homebrew is only for macOS.
        assert_eq!(INSTALL_HINT.contains("brew"), cfg!(target_os = "macos"));
    }
}
