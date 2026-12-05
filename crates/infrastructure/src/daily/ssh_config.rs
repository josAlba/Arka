//! `~/.ssh/config` (SDD §14.4, RF-55): a parser of the subset Arka imports and the
//! [`SshConfigSource`] that reads it with its `Include`s.
//!
//! - `Host` blocks with concrete names become servers; patterns with wildcards (`*`, `?`) or
//!   negations (`!`) are skipped, but their options still apply as defaults to the names
//!   they match (as in OpenSSH, the first value obtained wins, in file order).
//! - `HostName` (with `%h`), `User`, `Port`, `IdentityFile` (the first one) and `ProxyJump`
//!   (the first hop; `none` clears it). Keywords are case-insensitive, `key value` or
//!   `key=value`, values may be quoted.
//! - `Match` blocks are skipped (their conditions are not evaluated).
//! - `Include` (also inside a block, with `~` and globs in the file name; relative paths
//!   are under `~/.ssh`), at most [`MAX_INCLUDE_DEPTH`] levels deep.

use std::path::{Path, PathBuf};

use arka_application::daily::ports::{
    SkippedHost, SshConfigScan, SshConfigSource, SshHostEntry, SshJumpEntry,
};
use arka_application::ports::RepoError;
use async_trait::async_trait;

/// How deep `Include`s may nest (OpenSSH allows 16).
pub const MAX_INCLUDE_DEPTH: u32 = 8;

/// Resolves an `Include` pattern (already with `~` and `~/.ssh` applied) to its files and
/// contents, sorted by path.
pub type IncludeResolver<'a> = dyn FnMut(&str) -> Result<Vec<(String, String)>, String> + 'a;

#[derive(Debug, Clone)]
struct Opt {
    key: String,
    value: String,
}

#[derive(Debug, Clone)]
struct Block {
    /// `None`: the options before the first `Host` (they apply to every host).
    patterns: Option<Vec<String>>,
    /// A `Match` block: never applies.
    matched: bool,
    options: Vec<Opt>,
    file: String,
    line: u32,
}

/// Splits `key value` / `key=value` and unquotes the value.
fn split_line(line: &str) -> Option<(String, Vec<String>)> {
    let line = line.trim();
    if line.is_empty() || line.starts_with('#') {
        return None;
    }
    let key_end = line
        .find(|c: char| c.is_whitespace() || c == '=')
        .unwrap_or(line.len());
    let key = line[..key_end].to_ascii_lowercase();
    let mut rest = line[key_end..].trim_start();
    if let Some(stripped) = rest.strip_prefix('=') {
        rest = stripped.trim_start();
    }
    Some((key, words(rest)))
}

/// Whitespace-separated words, with `"…"` quoting.
fn words(raw: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut current = String::new();
    let mut quoted = false;
    let mut any = false;
    for c in raw.chars() {
        match c {
            '"' => {
                quoted = !quoted;
                any = true;
            }
            c if c.is_whitespace() && !quoted => {
                if any {
                    out.push(std::mem::take(&mut current));
                    any = false;
                }
            }
            c => {
                current.push(c);
                any = true;
            }
        }
    }
    if any {
        out.push(current);
    }
    out
}

/// `*` and `?` glob.
fn glob(pattern: &str, text: &str) -> bool {
    let (p, t): (Vec<char>, Vec<char>) = (pattern.chars().collect(), text.chars().collect());
    let (mut pi, mut ti, mut star, mut mark) = (0, 0, None, 0);
    while ti < t.len() {
        if pi < p.len() && (p[pi] == '?' || p[pi].eq_ignore_ascii_case(&t[ti])) {
            pi += 1;
            ti += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star = Some(pi);
            mark = ti;
            pi += 1;
        } else if let Some(s) = star {
            pi = s + 1;
            mark += 1;
            ti = mark;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == '*' {
        pi += 1;
    }
    pi == p.len()
}

/// Whether a `Host` line matches `alias` (a negated pattern that matches wins).
fn matches(patterns: &[String], alias: &str) -> bool {
    let mut hit = false;
    for p in patterns {
        if let Some(negated) = p.strip_prefix('!') {
            if glob(negated, alias) {
                return false;
            }
        } else if glob(p, alias) {
            hit = true;
        }
    }
    hit
}

fn is_concrete(pattern: &str) -> bool {
    !pattern.contains(['*', '?', '!'])
}

struct Parser<'a, 'r> {
    blocks: Vec<Block>,
    skipped: Vec<SkippedHost>,
    resolve: &'a mut IncludeResolver<'r>,
}

impl Parser<'_, '_> {
    fn parse(&mut self, file: &str, content: &str, depth: u32) {
        for (index, raw) in content.lines().enumerate() {
            let line = u32::try_from(index + 1).unwrap_or(u32::MAX);
            let Some((key, values)) = split_line(raw) else {
                continue;
            };
            match key.as_str() {
                "host" => self.blocks.push(Block {
                    patterns: Some(values),
                    matched: false,
                    options: Vec::new(),
                    file: file.to_owned(),
                    line,
                }),
                "match" => {
                    self.skipped.push(SkippedHost {
                        pattern: format!("Match {}", values.join(" ")),
                        reason: "match".to_owned(),
                    });
                    self.blocks.push(Block {
                        patterns: Some(Vec::new()),
                        matched: true,
                        options: Vec::new(),
                        file: file.to_owned(),
                        line,
                    });
                }
                "include" => {
                    for pattern in values {
                        if depth >= MAX_INCLUDE_DEPTH {
                            self.skipped.push(SkippedHost {
                                pattern: format!("Include {pattern}"),
                                reason: "include_depth".to_owned(),
                            });
                            continue;
                        }
                        match (self.resolve)(&pattern) {
                            Ok(files) => {
                                for (path, text) in files {
                                    self.parse(&path, &text, depth + 1);
                                }
                            }
                            Err(_) => self.skipped.push(SkippedHost {
                                pattern: format!("Include {pattern}"),
                                reason: "include_unreadable".to_owned(),
                            }),
                        }
                    }
                }
                _ => {
                    let Some(value) = values.into_iter().next() else {
                        continue;
                    };
                    if self.blocks.is_empty() {
                        self.blocks.push(Block {
                            patterns: None,
                            matched: false,
                            options: Vec::new(),
                            file: file.to_owned(),
                            line,
                        });
                    }
                    if let Some(block) = self.blocks.last_mut() {
                        block.options.push(Opt { key, value });
                    }
                }
            }
        }
    }
}

/// The first value of `key` for `alias`, in file order.
fn first<'b>(blocks: &'b [Block], alias: &str, key: &str) -> Option<&'b str> {
    blocks
        .iter()
        .filter(|b| !b.matched)
        .filter(|b| b.patterns.as_ref().is_none_or(|p| matches(p, alias)))
        .flat_map(|b| b.options.iter())
        .find(|o| o.key == key)
        .map(|o| o.value.as_str())
}

/// `[user@]host[:port]` of a `ProxyJump` hop (IPv6 addresses may be bracketed).
fn jump_target(raw: &str) -> Option<(Option<&str>, &str, Option<u16>)> {
    let (user, rest) = match raw.split_once('@') {
        Some((user, rest)) => (Some(user).filter(|u| !u.is_empty()), rest),
        None => (None, raw),
    };
    if let Some(rest) = rest.strip_prefix('[') {
        let (host, after) = rest.split_once(']')?;
        let port = after.strip_prefix(':').and_then(|p| p.parse().ok());
        return Some((user, host, port));
    }
    match rest.rsplit_once(':') {
        Some((host, port)) if !host.is_empty() && port.parse::<u16>().is_ok() => {
            Some((user, host, port.parse().ok()))
        }
        _ => Some((user, rest, None)),
    }
}

/// Resolves the first `ProxyJump` hop against the config, as OpenSSH does: the alias may have
/// its own `Host` block (`HostName`, `User`, `Port`, `IdentityFile`), and explicit
/// `user@`/`:port` in the option win.
fn resolve_jump(blocks: &[Block], raw: &str) -> Option<SshJumpEntry> {
    let (explicit_user, alias, explicit_port) = jump_target(raw)?;
    if alias.is_empty() {
        return None;
    }
    let host_name = first(blocks, alias, "hostname")
        .map(|h| h.replace("%h", alias))
        .unwrap_or_else(|| alias.to_owned());
    Some(SshJumpEntry {
        host: host_name,
        port: explicit_port
            .or_else(|| first(blocks, alias, "port").and_then(|p| p.parse().ok()))
            .unwrap_or(22),
        user: explicit_user
            .map(str::to_owned)
            .or_else(|| first(blocks, alias, "user").map(str::to_owned)),
        identity_file: first(blocks, alias, "identityfile")
            .filter(|f| !f.eq_ignore_ascii_case("none"))
            .map(|f| f.replace("%h", alias)),
    })
}

/// Parses `content` (the file at `path`) with its includes.
#[must_use]
pub fn parse_ssh_config(
    path: &str,
    content: &str,
    resolve: &mut IncludeResolver<'_>,
) -> SshConfigScan {
    let mut parser = Parser {
        blocks: Vec::new(),
        skipped: Vec::new(),
        resolve,
    };
    parser.parse(path, content, 0);
    let Parser {
        blocks,
        mut skipped,
        ..
    } = parser;
    let mut hosts: Vec<SshHostEntry> = Vec::new();
    for block in blocks.iter().filter(|b| !b.matched) {
        let Some(patterns) = &block.patterns else {
            continue;
        };
        for pattern in patterns {
            if !is_concrete(pattern) {
                skipped.push(SkippedHost {
                    pattern: pattern.clone(),
                    reason: if pattern.starts_with('!') {
                        "negated".to_owned()
                    } else {
                        "wildcard".to_owned()
                    },
                });
                continue;
            }
            if hosts.iter().any(|h| h.alias == *pattern) {
                continue;
            }
            let alias = pattern.clone();
            let host_name = first(&blocks, &alias, "hostname").map(|h| h.replace("%h", &alias));
            let proxy_jump = first(&blocks, &alias, "proxyjump")
                .filter(|p| !p.eq_ignore_ascii_case("none"))
                .and_then(|p| p.split(',').next())
                .map(str::to_owned);
            let jump = proxy_jump
                .as_deref()
                .and_then(|raw| resolve_jump(&blocks, raw));
            hosts.push(SshHostEntry {
                host_name,
                user: first(&blocks, &alias, "user").map(str::to_owned),
                port: first(&blocks, &alias, "port").and_then(|p| p.parse().ok()),
                identity_file: first(&blocks, &alias, "identityfile")
                    .filter(|f| !f.eq_ignore_ascii_case("none"))
                    .map(|f| f.replace("%h", &alias)),
                proxy_jump,
                jump,
                file: block.file.clone(),
                line: block.line,
                alias,
            });
        }
    }
    SshConfigScan {
        path: path.to_owned(),
        found: true,
        hosts,
        skipped,
    }
}

/// Reads `~/.ssh/config` (or another file) from disk.
#[derive(Debug, Clone)]
pub struct FileSshConfig {
    path: PathBuf,
    home: PathBuf,
}

impl FileSshConfig {
    /// `~/.ssh/config` of this user.
    #[must_use]
    pub fn standard() -> Self {
        let home = crate::repository::home_dir();
        Self {
            path: home.join(".ssh").join("config"),
            home,
        }
    }

    #[must_use]
    pub fn at(path: impl Into<PathBuf>, home: impl Into<PathBuf>) -> Self {
        Self {
            path: path.into(),
            home: home.into(),
        }
    }

    /// `~/.ssh/config`: below the home, always with `/` (OpenSSH's own notation, also on
    /// Windows, where a native join would give `~/.ssh\config`).
    fn display(&self) -> String {
        self.path.strip_prefix(&self.home).map_or_else(
            |_| self.path.display().to_string(),
            |rest| {
                let parts: Vec<_> = rest
                    .components()
                    .map(|c| c.as_os_str().to_string_lossy())
                    .collect();
                format!("~/{}", parts.join("/"))
            },
        )
    }
}

/// `~/x` → home/x; relative → home/.ssh/x.
fn expand(pattern: &str, home: &Path) -> PathBuf {
    if let Some(rest) = pattern.strip_prefix("~/") {
        home.join(rest)
    } else if Path::new(pattern).is_absolute() {
        PathBuf::from(pattern)
    } else {
        home.join(".ssh").join(pattern)
    }
}

/// The files of an `Include` pattern (globs in the file name only), sorted.
fn include_files(pattern: &str, home: &Path) -> Result<Vec<(String, String)>, String> {
    let path = expand(pattern, home);
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let mut files = Vec::new();
    if name.contains(['*', '?']) {
        let dir = path.parent().ok_or("no folder")?;
        let entries = match std::fs::read_dir(dir) {
            Ok(entries) => entries,
            // A glob that matches nothing is fine (OpenSSH ignores it).
            Err(_) => return Ok(Vec::new()),
        };
        let mut found: Vec<PathBuf> = entries
            .filter_map(Result::ok)
            .map(|e| e.path())
            .filter(|p| p.is_file())
            .filter(|p| {
                p.file_name()
                    .is_some_and(|n| glob(&name, &n.to_string_lossy()))
            })
            .collect();
        found.sort();
        for p in found {
            let text = std::fs::read_to_string(&p).map_err(|e| e.to_string())?;
            files.push((p.display().to_string(), text));
        }
    } else {
        let text = std::fs::read_to_string(&path).map_err(|e| e.to_string())?;
        files.push((path.display().to_string(), text));
    }
    Ok(files)
}

#[async_trait]
impl SshConfigSource for FileSshConfig {
    async fn scan(&self) -> Result<SshConfigScan, RepoError> {
        let me = self.clone();
        tokio::task::spawn_blocking(move || {
            let display = me.display();
            let Ok(content) = std::fs::read_to_string(&me.path) else {
                return SshConfigScan {
                    path: display,
                    found: false,
                    ..SshConfigScan::default()
                };
            };
            let home = me.home.clone();
            parse_ssh_config(&display, &content, &mut |p| include_files(p, &home))
        })
        .await
        .map_err(|e| RepoError::Backend(e.to_string()))
    }

    fn agent_available(&self) -> bool {
        arka_engines::ssh_auth::agent_available()
    }

    fn default_user(&self) -> Option<String> {
        std::env::var("USER")
            .or_else(|_| std::env::var("USERNAME"))
            .ok()
            .filter(|u| !u.is_empty())
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    fn no_includes(_: &str) -> Result<Vec<(String, String)>, String> {
        Err("none".into())
    }

    fn host<'a>(scan: &'a SshConfigScan, alias: &str) -> &'a SshHostEntry {
        scan.hosts.iter().find(|h| h.alias == alias).unwrap()
    }

    #[test]
    fn concrete_hosts_with_their_options_and_defaults() {
        let config = r#"
# global defaults
User ana

Host web web-alt
    HostName web.example.com
    Port 2222
    IdentityFile ~/.ssh/id_web
    IdentityFile ~/.ssh/id_second

Host db
  HostName=%h.internal
  ProxyJump bastion,other
  User=deploy

Host *.example.com !secret.example.com
    Port 2200

Host *
    IdentityFile ~/.ssh/id_default
"#;
        let scan = parse_ssh_config("~/.ssh/config", config, &mut no_includes);
        assert_eq!(
            scan.hosts
                .iter()
                .map(|h| h.alias.as_str())
                .collect::<Vec<_>>(),
            ["web", "web-alt", "db"]
        );
        let web = host(&scan, "web");
        assert_eq!(web.host_name.as_deref(), Some("web.example.com"));
        assert_eq!(web.port, Some(2222));
        assert_eq!(web.user.as_deref(), Some("ana"), "the global default");
        assert_eq!(
            web.identity_file.as_deref(),
            Some("~/.ssh/id_web"),
            "the first one"
        );
        assert_eq!(web.line, 5);
        let db = host(&scan, "db");
        assert_eq!(db.host_name.as_deref(), Some("db.internal"));
        assert_eq!(
            db.user.as_deref(),
            Some("ana"),
            "first value wins, as in OpenSSH"
        );
        assert_eq!(db.proxy_jump.as_deref(), Some("bastion"));
        assert_eq!(
            db.identity_file.as_deref(),
            Some("~/.ssh/id_default"),
            "from Host *"
        );
        assert_eq!(db.port, None);
        let reasons: Vec<_> = scan
            .skipped
            .iter()
            .map(|s| (s.pattern.as_str(), s.reason.as_str()))
            .collect();
        assert_eq!(
            reasons,
            [
                ("*.example.com", "wildcard"),
                ("!secret.example.com", "negated"),
                ("*", "wildcard")
            ]
        );
    }

    #[test]
    fn proxyjump_resolves_the_bastion_options() {
        let config = r#"
Host bastion
    HostName bastion.example.com
    Port 2222
    User jump
    IdentityFile ~/.ssh/id_jump

Host db
    HostName db.internal
    User deploy
    ProxyJump bastion

Host other
    ProxyJump ana@10.0.0.9:2200
"#;
        let scan = parse_ssh_config("~/.ssh/config", config, &mut no_includes);
        let db = host(&scan, "db");
        assert_eq!(db.proxy_jump.as_deref(), Some("bastion"));
        let jump = db.jump.as_ref().expect("resolved");
        assert_eq!(jump.host, "bastion.example.com");
        assert_eq!(jump.port, 2222);
        assert_eq!(jump.user.as_deref(), Some("jump"));
        assert_eq!(jump.identity_file.as_deref(), Some("~/.ssh/id_jump"));

        // Explicit user and port in ProxyJump win; no Host block: the name is the host.
        let other = host(&scan, "other").jump.as_ref().expect("resolved");
        assert_eq!(other.host, "10.0.0.9");
        assert_eq!(other.port, 2200);
        assert_eq!(other.user.as_deref(), Some("ana"));
        assert_eq!(other.identity_file, None);
    }

    #[test]
    fn odd_formatting_quotes_and_match_blocks() {
        let config = "\tHOST   \"my host\"  plain\r\n\
                      \t  hostname    10.0.0.7   # trailing comment is a word\r\n\
                      PORT=  22\r\n\
                      \r\n\
                      Match host plain exec \"true\"\r\n\
                      \tUser ignored\r\n\
                      Host other\n\
                      ProxyJump none\n\
                      User\n";
        let scan = parse_ssh_config("cfg", config, &mut no_includes);
        let spaced = host(&scan, "my host");
        assert_eq!(spaced.host_name.as_deref(), Some("10.0.0.7"));
        assert_eq!(spaced.port, Some(22));
        assert_eq!(host(&scan, "plain").user, None, "Match blocks never apply");
        assert_eq!(host(&scan, "other").proxy_jump, None, "ProxyJump none");
        assert!(scan.skipped.iter().any(|s| s.reason == "match"));
    }

    #[test]
    fn includes_inside_blocks_and_depth_limit() {
        let main = "Include conf.d/*.conf\nHost local\n  Include ~/.ssh/local-opts\n";
        let mut calls = Vec::new();
        let mut resolve = |p: &str| -> Result<Vec<(String, String)>, String> {
            calls.push(p.to_owned());
            match p {
                "conf.d/*.conf" => Ok(vec![
                    ("a.conf".into(), "Host a\n  HostName a.example.com\n".into()),
                    ("b.conf".into(), "Host b\n  User bob\nInclude loop\n".into()),
                ]),
                "~/.ssh/local-opts" => Ok(vec![("opts".into(), "User me\nPort 2022\n".into())]),
                "loop" => Ok(vec![("loop".into(), "Include loop\n".into())]),
                _ => Err("missing".into()),
            }
        };
        let scan = parse_ssh_config("~/.ssh/config", main, &mut resolve);
        assert_eq!(host(&scan, "a").host_name.as_deref(), Some("a.example.com"));
        assert_eq!(host(&scan, "a").file, "a.conf");
        assert_eq!(host(&scan, "b").user.as_deref(), Some("bob"));
        let local = host(&scan, "local");
        assert_eq!(
            (local.user.as_deref(), local.port),
            (Some("me"), Some(2022))
        );
        assert!(scan.skipped.iter().any(|s| s.reason == "include_depth"));
        assert!(calls.iter().filter(|c| *c == "loop").count() as u32 <= MAX_INCLUDE_DEPTH);
    }

    #[tokio::test]
    async fn the_file_source_reads_includes_from_disk() {
        let home = tempfile::tempdir().unwrap();
        let ssh = home.path().join(".ssh");
        std::fs::create_dir_all(ssh.join("conf.d")).unwrap();
        std::fs::write(
            ssh.join("config"),
            "Include conf.d/*\nHost main\n User root\n",
        )
        .unwrap();
        std::fs::write(ssh.join("conf.d/10-web"), "Host web\n HostName 10.1.1.1\n").unwrap();
        std::fs::write(ssh.join("conf.d/20-db"), "Host db\n Port 2200\n").unwrap();
        let source = FileSshConfig::at(ssh.join("config"), home.path());
        let scan = source.scan().await.unwrap();
        assert!(scan.found);
        assert_eq!(scan.path, "~/.ssh/config");
        assert_eq!(
            scan.hosts
                .iter()
                .map(|h| h.alias.as_str())
                .collect::<Vec<_>>(),
            ["web", "db", "main"]
        );
        let missing = FileSshConfig::at(home.path().join("nope"), home.path());
        assert!(!missing.scan().await.unwrap().found);
        assert!(glob("*.conf", "a.conf") && !glob("*.conf", "a.txt") && glob("w?b", "WEB"));
    }
}
