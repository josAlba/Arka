//! The preview of `~/.ssh/config` against the servers Arka already has (SDD §14.4, RF-55).

use arka_domain::inventory::{Host, Server};

use super::dto::{SshHostPreviewDto, SshHostStatusDto, SshJumpPreviewDto, SshSkippedDto};
use super::ports::{SshConfigScan, SshHostEntry};

/// The key used when a `Host` names none: missing keys fall back to the SSH agent.
pub const DEFAULT_KEY: &str = "~/.ssh/id_ed25519";

/// A free server name from `wanted` (`web-01`, `web-01 (2)`…).
#[must_use]
pub fn free_name(wanted: &str, taken: &[String]) -> String {
    let base: String = wanted
        .chars()
        .filter(|c| !c.is_control())
        .take(56)
        .collect();
    let base = if base.trim().is_empty() {
        "servidor".to_owned()
    } else {
        base.trim().to_owned()
    };
    let taken_lower: Vec<String> = taken.iter().map(|t| t.to_lowercase()).collect();
    if !taken_lower.contains(&base.to_lowercase()) {
        return base;
    }
    (2..)
        .map(|n| format!("{base} ({n})"))
        .find(|candidate| !taken_lower.contains(&candidate.to_lowercase()))
        .unwrap_or(base)
}

/// The key path as Arka stores it: absolute or `~/…`; a relative one is under `~/.ssh/`.
#[must_use]
pub fn key_path(identity: Option<&str>) -> String {
    match identity.map(str::trim).filter(|p| !p.is_empty()) {
        None => DEFAULT_KEY.to_owned(),
        Some(p) if p.starts_with('/') || p.starts_with("~/") || p.contains(":\\") => p.to_owned(),
        Some(p) => format!("~/.ssh/{p}"),
    }
}

/// One host of the preview.
#[must_use]
pub fn preview_host(
    entry: &SshHostEntry,
    servers: &[Server],
    default_user: Option<&str>,
    taken: &[String],
) -> SshHostPreviewDto {
    let host = entry
        .host_name
        .clone()
        .unwrap_or_else(|| entry.alias.clone());
    let mut warnings = Vec::new();
    let parsed = Host::parse(&host);
    if parsed.is_err() {
        warnings.push("invalid".to_owned());
    }
    let user = entry.user.clone().or_else(|| {
        warnings.push("defaultUser".to_owned());
        default_user.map(str::to_owned)
    });
    if entry.identity_file.is_none() {
        warnings.push("keyMissing".to_owned());
    }
    if entry.proxy_jump.is_some() && entry.jump.is_none() {
        warnings.push("proxyJumpUnresolved".to_owned());
    }
    let by_name = servers
        .iter()
        .find(|s| s.name().as_str().eq_ignore_ascii_case(&entry.alias));
    let by_host = parsed
        .as_ref()
        .ok()
        .and_then(|h| servers.iter().find(|s| s.host() == h));
    let (status, existing) = match (by_name, by_host) {
        (Some(s), _) => (SshHostStatusDto::ExistsByName, Some(s.id().to_string())),
        (None, Some(s)) => (SshHostStatusDto::ExistsByHost, Some(s.id().to_string())),
        (None, None) => (SshHostStatusDto::New, None),
    };
    let importable = parsed.is_ok() && user.as_ref().is_some_and(|u| !u.is_empty());
    let jump = entry.jump.as_ref().map(|j| SshJumpPreviewDto {
        host: j.host.clone(),
        port: j.port,
        // The bastion logs in as itself, or as this computer's user (like OpenSSH).
        user: j.user.clone().or_else(|| default_user.map(str::to_owned)),
        identity_file: Some(key_path(j.identity_file.as_deref())),
    });
    SshHostPreviewDto {
        alias: entry.alias.clone(),
        host,
        user,
        port: entry.port.unwrap_or(22),
        identity_file: Some(key_path(entry.identity_file.as_deref())),
        proxy_jump: entry.proxy_jump.clone(),
        jump,
        status,
        existing_server_id: existing,
        suggested_name: free_name(&entry.alias, taken),
        warnings,
        importable,
        file: entry.file.clone(),
        line: entry.line,
    }
}

/// Every host of the scan.
#[must_use]
pub fn preview(
    scan: &SshConfigScan,
    servers: &[Server],
    default_user: Option<&str>,
) -> (Vec<SshHostPreviewDto>, Vec<SshSkippedDto>) {
    let taken: Vec<String> = servers
        .iter()
        .map(|s| s.name().as_str().to_owned())
        .collect();
    let hosts = scan
        .hosts
        .iter()
        .map(|e| preview_host(e, servers, default_user, &taken))
        .collect();
    let skipped = scan
        .skipped
        .iter()
        .map(|s| SshSkippedDto {
            pattern: s.pattern.clone(),
            reason: s.reason.clone(),
        })
        .collect();
    (hosts, skipped)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::daily::ports::SshJumpEntry;

    fn entry(alias: &str, host: Option<&str>) -> SshHostEntry {
        SshHostEntry {
            alias: alias.into(),
            host_name: host.map(str::to_owned),
            user: None,
            port: None,
            identity_file: None,
            proxy_jump: Some("bastion".into()),
            jump: None,
            file: "~/.ssh/config".into(),
            line: 3,
        }
    }

    #[test]
    fn names_keys_and_status() {
        assert_eq!(
            free_name("web", &["WEB".into(), "web (2)".into()]),
            "web (3)"
        );
        assert_eq!(free_name("db", &[]), "db");
        assert_eq!(key_path(None), DEFAULT_KEY);
        assert_eq!(key_path(Some("id_work")), "~/.ssh/id_work");
        assert_eq!(key_path(Some("/keys/a")), "/keys/a");
        let p = preview_host(&entry("web", Some("10.0.0.5")), &[], Some("ana"), &[]);
        assert_eq!(p.status, SshHostStatusDto::New);
        assert_eq!(p.user.as_deref(), Some("ana"));
        assert_eq!(p.port, 22);
        assert!(p.warnings.contains(&"proxyJumpUnresolved".to_owned()));
        assert!(p.warnings.contains(&"defaultUser".to_owned()));
        assert!(p.importable);
        // A resolved jump travels with the host and its own (default) credentials.
        let resolved = preview_host(
            &SshHostEntry {
                proxy_jump: Some("bastion".into()),
                jump: Some(SshJumpEntry {
                    host: "bastion.example.com".into(),
                    port: 2222,
                    user: Some("jump".into()),
                    identity_file: Some("id_jump".into()),
                }),
                ..entry("web", Some("10.0.0.5"))
            },
            &[],
            Some("ana"),
            &[],
        );
        assert!(
            !resolved
                .warnings
                .contains(&"proxyJumpUnresolved".to_owned())
        );
        assert_eq!(
            resolved.jump.as_ref().map(|j| j.host.as_str()),
            Some("bastion.example.com")
        );
        assert_eq!(
            resolved.jump.as_ref().and_then(|j| j.user.as_deref()),
            Some("jump")
        );
        assert_eq!(
            resolved
                .jump
                .as_ref()
                .and_then(|j| j.identity_file.as_deref()),
            Some("~/.ssh/id_jump")
        );
        let bad = preview_host(&entry("x", Some("not a host!")), &[], Some("ana"), &[]);
        assert!(!bad.importable);
        let nouser = preview_host(&entry("y", Some("y.example.com")), &[], None, &[]);
        assert!(!nouser.importable);
    }
}
