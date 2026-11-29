//! Folder of a plan inside the repository.

use std::fmt;

use super::Source;
use crate::shared::{DomainError, Slug};

/// `<server-slug>/<db|files>-<resource-slug>`, derived once when the plan is created and
/// never recomputed (renaming the plan or the server does not move its versions).
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct RepoSubdir(String);

impl RepoSubdir {
    /// Derives the folder from the server name and the source:
    /// `web-01` + database `shop` → `web-01/db-shop`; `/var/www` → `web-01/files-var-www`.
    /// The file-system root `/` becomes `files-root`. Each part is a [`Slug`], so a long
    /// path is truncated to [`Slug::MAX_LEN`] (prefix included).
    pub fn derive(server_name: &str, source: &Source) -> Result<Self, DomainError> {
        let server = Slug::from_text(server_name)?;
        let prefix = source.kind().folder_prefix();
        let resource = match Slug::from_text(source.title()) {
            Ok(slug) => slug,
            Err(_) if matches!(source, Source::Files { root, .. } if root.is_root()) => {
                Slug::parse("root")?
            }
            Err(e) => return Err(e),
        };
        let resource = Slug::from_text(&format!("{prefix}-{resource}"))?;
        Ok(Self(format!("{server}/{resource}")))
    }

    /// Like [`Self::derive`] but appends `-2`, `-3`… while the folder is already taken by
    /// another plan.
    pub fn derive_unique<'a>(
        server_name: &str,
        source: &Source,
        taken: impl IntoIterator<Item = &'a Self> + Clone,
    ) -> Result<Self, DomainError> {
        let base = Self::derive(server_name, source)?;
        let is_taken = |candidate: &Self| taken.clone().into_iter().any(|t| t == candidate);
        if !is_taken(&base) {
            return Ok(base);
        }
        let mut n = 2u32;
        loop {
            let suffix = format!("-{n}");
            // The resource part stays a slug: cut it to make room for the suffix.
            let mut stem = base.0.clone();
            let resource_len = stem.rsplit('/').next().map_or(0, str::len);
            let excess = (resource_len + suffix.len()).saturating_sub(Slug::MAX_LEN);
            stem.truncate(stem.len() - excess);
            while stem.ends_with('-') {
                stem.pop();
            }
            let candidate = Self(format!("{stem}{suffix}"));
            if !is_taken(&candidate) {
                return Ok(candidate);
            }
            n = n.saturating_add(1);
        }
    }

    /// Validates a stored value (`<slug>/<slug>`). Only for repositories.
    pub fn parse(raw: &str) -> Result<Self, DomainError> {
        let mut parts = raw.split('/');
        match (parts.next(), parts.next(), parts.next()) {
            (Some(server), Some(resource), None) => {
                Slug::parse(server)?;
                Slug::parse(resource)?;
                Ok(Self(raw.to_owned()))
            }
            _ => Err(DomainError::invalid(
                "repo_subdir",
                format!("'{raw}' is not '<server>/<resource>'"),
            )),
        }
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for RepoSubdir {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::inventory::AccessKind;
    use crate::tasks::{DbName, RemotePath, TableSelection};

    fn db(name: &str) -> Source {
        Source::Database {
            access: AccessKind::MySql,
            database: DbName::new(name).unwrap(),
            selection: TableSelection::all(),
            container: None,
            file: None,
        }
    }

    fn files(root: &str) -> Source {
        Source::Files {
            access: AccessKind::Sftp,
            root: RemotePath::new(root).unwrap(),
            include: vec![],
            exclude: vec![],
            follow_symlinks: false,
            preserve_metadata: false,
            volume: None,
            selection: crate::tasks::FileSelectionOptions::default(),
            docker_volume: None,
        }
    }

    #[test]
    fn derives_deterministic_folders() {
        assert_eq!(
            RepoSubdir::derive("web-01", &db("shop")).unwrap().as_str(),
            "web-01/db-shop"
        );
        assert_eq!(
            RepoSubdir::derive("Web 01", &files("/var/www"))
                .unwrap()
                .as_str(),
            "web-01/files-var-www"
        );
        assert_eq!(
            RepoSubdir::derive("crm-db", &files("/")).unwrap().as_str(),
            "crm-db/files-root"
        );
        assert_eq!(
            RepoSubdir::derive("web-01", &db("shop")),
            RepoSubdir::derive("web-01", &db("shop"))
        );
    }

    #[test]
    fn unique_variant_appends_suffix() {
        let taken = [
            RepoSubdir::parse("web-01/db-shop").unwrap(),
            RepoSubdir::parse("web-01/db-shop-2").unwrap(),
        ];
        let subdir = RepoSubdir::derive_unique("web-01", &db("shop"), taken.iter()).unwrap();
        assert_eq!(subdir.as_str(), "web-01/db-shop-3");
        let free = RepoSubdir::derive_unique("web-01", &db("crm"), taken.iter()).unwrap();
        assert_eq!(free.as_str(), "web-01/db-crm");
    }

    #[test]
    fn long_paths_give_valid_folders() {
        let long = format!("/var/folders/{}/site", "x".repeat(80));
        let subdir = RepoSubdir::derive("web-01", &files(&long)).unwrap();
        assert!(subdir.as_str().starts_with("web-01/files-var-folders-x"));
        assert_eq!(RepoSubdir::parse(subdir.as_str()).unwrap(), subdir);
        let taken = [subdir.clone()];
        let unique = RepoSubdir::derive_unique("web-01", &files(&long), taken.iter()).unwrap();
        assert!(unique.as_str().ends_with("-2"));
        assert_ne!(unique, subdir);
        assert_eq!(RepoSubdir::parse(unique.as_str()).unwrap(), unique);
    }

    #[test]
    fn parse_validates() {
        assert!(RepoSubdir::parse("a/b").is_ok());
        assert!(RepoSubdir::parse("a").is_err());
        assert!(RepoSubdir::parse("a/b/c").is_err());
        assert!(RepoSubdir::parse("A/b").is_err());
    }
}
