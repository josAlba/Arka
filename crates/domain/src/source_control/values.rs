//! Value objects of the SourceControl context: branch names, commit ids, the mode of a
//! repository and the pull strategy.

use std::fmt;

use crate::inventory::AccessKind;
use crate::shared::DomainError;

/// A branch (or another ref) name, validated with the rules of `git check-ref-format` that
/// matter for safety: it can never be read as an option (`-…`) nor escape a path (`..`).
///
/// Rejected: empty or longer than 255 bytes; a leading `-`; `..`; `@{`; the name `@`; control
/// characters, spaces and `~ ^ : ? * [ \`; a leading or trailing `/` or `//`; a component that
/// starts with `.` or ends with `.lock`; a trailing `.`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct BranchName(String);

impl BranchName {
    pub const MAX_LEN: usize = 255;

    pub fn new(raw: impl AsRef<str>) -> Result<Self, DomainError> {
        let name = raw.as_ref().trim();
        let bad = |reason: &str| Err(DomainError::invalid("branch", reason.to_owned()));
        if name.is_empty() || name.len() > Self::MAX_LEN {
            return bad("must have 1 to 255 characters");
        }
        if name.starts_with('-') {
            return bad("must not start with '-'");
        }
        if name == "@" || name.contains("@{") || name.contains("..") {
            return bad("must not contain '..', '@{' or be '@'");
        }
        if name
            .chars()
            .any(|c| c.is_control() || c.is_whitespace() || "~^:?*[\\".contains(c))
        {
            return bad("contains a forbidden character");
        }
        if name.starts_with('/') || name.ends_with('/') || name.contains("//") {
            return bad("misplaced '/'");
        }
        if name.ends_with('.') {
            return bad("must not end with '.'");
        }
        if name
            .split('/')
            .any(|c| c.starts_with('.') || c.ends_with(".lock"))
        {
            return bad("a component starts with '.' or ends with '.lock'");
        }
        Ok(Self(name.to_owned()))
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for BranchName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// A commit id: 7 to 64 hexadecimal characters (abbreviated or full SHA-1 / SHA-256),
/// stored in lower case.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct CommitId(String);

impl CommitId {
    pub fn new(raw: impl AsRef<str>) -> Result<Self, DomainError> {
        let sha = raw.as_ref().trim().to_ascii_lowercase();
        if !(7..=64).contains(&sha.len()) || !sha.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(DomainError::invalid(
                "commit",
                "must be 7 to 64 hexadecimal characters",
            ));
        }
        Ok(Self(sha))
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// The first 7 characters (what the UI shows).
    #[must_use]
    pub fn short(&self) -> &str {
        self.0.get(..7).unwrap_or(&self.0)
    }
}

impl fmt::Display for CommitId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// Where `reset --hard` goes: a commit, or a ref (`origin/main`, a tag).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum CommitRef {
    Commit(CommitId),
    Ref(BranchName),
}

impl CommitRef {
    /// A hexadecimal string of 7+ characters is a commit; anything else must be a valid ref.
    pub fn parse(raw: impl AsRef<str>) -> Result<Self, DomainError> {
        let raw = raw.as_ref().trim();
        match CommitId::new(raw) {
            Ok(id) => Ok(Self::Commit(id)),
            Err(_) => BranchName::new(raw).map(Self::Ref),
        }
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        match self {
            Self::Commit(c) => c.as_str(),
            Self::Ref(r) => r.as_str(),
        }
    }
}

impl fmt::Display for CommitRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// How Arka reaches a repository (SDD §6.14).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum GitMode {
    /// `git` runs on the server (SSH exec) or on this computer: live state and operations.
    Commands,
    /// Only the files of `.git` are read (FTP, or SSH without exec): no operations.
    ReadOnly,
}

impl GitMode {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Commands => "commands",
            Self::ReadOnly => "read_only",
        }
    }

    /// The mode an access allows: FTP only reads files; SFTP and this computer run `git`
    /// when the capability probe found it (`git --version` through exec).
    #[must_use]
    pub const fn for_access(access: AccessKind, can_run_git: bool) -> Option<Self> {
        match access {
            AccessKind::Ftp => Some(Self::ReadOnly),
            AccessKind::Sftp | AccessKind::Local => Some(if can_run_git {
                Self::Commands
            } else {
                Self::ReadOnly
            }),
            AccessKind::MySql
            | AccessKind::Postgres
            | AccessKind::Docker
            | AccessKind::Mongo
            | AccessKind::Redis => None,
        }
    }
}

/// How `pull` integrates the remote commits. `--ff-only` unless chosen explicitly.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum PullStrategy {
    #[default]
    FastForwardOnly,
    Merge,
    Rebase,
}

impl PullStrategy {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::FastForwardOnly => "ff_only",
            Self::Merge => "merge",
            Self::Rebase => "rebase",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn branch_names_follow_check_ref_format() {
        for ok in [
            "main",
            "feature/login",
            "release-1.2",
            "origin/main",
            "v2.0_rc",
        ] {
            assert!(BranchName::new(ok).is_ok(), "{ok}");
        }
        for bad in [
            "", "-f", "--force", "a..b", "a b", "a~1", "a^", "a:b", "a?", "a*", "a[x", "a\\b",
            "/main", "main/", "a//b", "main.", ".hidden", "a/.b", "x.lock", "@", "a@{1}", "a\nb",
        ] {
            assert!(BranchName::new(bad).is_err(), "{bad:?}");
        }
        assert!(BranchName::new("x".repeat(256)).is_err());
    }

    #[test]
    fn commit_ids_are_hex_and_lower_case() {
        let id = CommitId::new("ABCDEF1234").unwrap();
        assert_eq!(id.as_str(), "abcdef1234");
        assert_eq!(id.short(), "abcdef1");
        assert!(CommitId::new("abc").is_err());
        assert!(CommitId::new("xyz1234").is_err());
        assert!(CommitId::new("a".repeat(65)).is_err());
    }

    #[test]
    fn commit_refs_tell_commits_from_refs() {
        assert!(matches!(
            CommitRef::parse("0123abc").unwrap(),
            CommitRef::Commit(_)
        ));
        assert!(matches!(
            CommitRef::parse("origin/main").unwrap(),
            CommitRef::Ref(_)
        ));
        assert!(CommitRef::parse("--hard").is_err());
    }

    #[test]
    fn modes_follow_the_access() {
        assert_eq!(
            GitMode::for_access(AccessKind::Ftp, true),
            Some(GitMode::ReadOnly)
        );
        assert_eq!(
            GitMode::for_access(AccessKind::Sftp, true),
            Some(GitMode::Commands)
        );
        assert_eq!(
            GitMode::for_access(AccessKind::Sftp, false),
            Some(GitMode::ReadOnly)
        );
        assert_eq!(GitMode::for_access(AccessKind::MySql, true), None);
        assert_eq!(PullStrategy::default(), PullStrategy::FastForwardOnly);
    }
}

#[cfg(test)]
mod properties {
    use proptest::prelude::*;

    use super::*;

    proptest! {
        /// Whatever is accepted can never be taken for an option nor climb a path.
        #[test]
        fn accepted_names_are_safe(raw in "\\PC{0,40}") {
            if let Ok(name) = BranchName::new(&raw) {
                let s = name.as_str();
                prop_assert!(!s.starts_with('-'));
                prop_assert!(!s.contains(".."));
                prop_assert!(!s.chars().any(|c| c.is_whitespace() || c.is_control()));
                prop_assert!(!s.split('/').any(|c| c.is_empty() || c.starts_with('.')));
            }
        }

        #[test]
        fn commit_ids_roundtrip(hex in "[0-9a-fA-F]{7,64}") {
            let id = CommitId::new(&hex).unwrap();
            prop_assert_eq!(id.as_str(), hex.to_ascii_lowercase());
        }
    }
}
