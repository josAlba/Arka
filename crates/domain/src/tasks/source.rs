//! The resource a plan backs up.

use std::fmt;

use super::{DbName, Glob, RemotePath, TableSelection};
use crate::inventory::AccessKind;
use crate::shared::DomainError;

/// What is copied from a server: one database or one file tree. One source per plan.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Source {
    Database {
        access: AccessKind,
        database: DbName,
        selection: TableSelection,
    },
    Files {
        access: AccessKind,
        root: RemotePath,
        include: Vec<Glob>,
        exclude: Vec<Glob>,
        follow_symlinks: bool,
        preserve_metadata: bool,
    },
}

impl Source {
    #[must_use]
    pub const fn kind(&self) -> SourceKind {
        match self {
            Self::Database { .. } => SourceKind::Database,
            Self::Files { .. } => SourceKind::Files,
        }
    }

    #[must_use]
    pub const fn access(&self) -> AccessKind {
        match self {
            Self::Database { access, .. } | Self::Files { access, .. } => *access,
        }
    }

    /// A database needs a database access; files need SFTP, FTP or Local.
    pub fn check_access_compatibility(&self) -> Result<(), DomainError> {
        let access = self.access();
        let ok = match self.kind() {
            SourceKind::Database => access.supports_databases(),
            SourceKind::Files => access.supports_files(),
        };
        if ok {
            Ok(())
        } else {
            Err(DomainError::IncompatibleAccess {
                source_kind: self.kind().as_str(),
                access: access.as_str(),
            })
        }
    }

    /// The thing that is backed up, independent of filters: `(kind, access, db|root)`.
    /// It determines the repository folder, so it cannot change once the plan exists.
    #[must_use]
    pub fn resource_identity(&self) -> (SourceKind, AccessKind, &str) {
        match self {
            Self::Database {
                access, database, ..
            } => (SourceKind::Database, *access, database.as_str()),
            Self::Files { access, root, .. } => (SourceKind::Files, *access, root.as_str()),
        }
    }

    /// Human title of the resource: the database name or the root path.
    #[must_use]
    pub fn title(&self) -> &str {
        self.resource_identity().2
    }
}

/// Database or files.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SourceKind {
    Database,
    Files,
}

impl SourceKind {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Database => "database",
            Self::Files => "files",
        }
    }

    /// Prefix of the repository folder: `db` or `files`.
    #[must_use]
    pub const fn folder_prefix(self) -> &'static str {
        match self {
            Self::Database => "db",
            Self::Files => "files",
        }
    }
}

impl fmt::Display for SourceKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn access_compatibility() {
        let db = |access| Source::Database {
            access,
            database: DbName::new("shop").unwrap(),
            selection: TableSelection::all(),
        };
        let files = |access| Source::Files {
            access,
            root: RemotePath::new("/var/www").unwrap(),
            include: vec![],
            exclude: vec![],
            follow_symlinks: false,
            preserve_metadata: true,
        };
        assert!(db(AccessKind::MySql).check_access_compatibility().is_ok());
        assert!(
            db(AccessKind::Postgres)
                .check_access_compatibility()
                .is_ok()
        );
        assert!(db(AccessKind::Sftp).check_access_compatibility().is_err());
        assert!(files(AccessKind::Sftp).check_access_compatibility().is_ok());
        assert!(files(AccessKind::Ftp).check_access_compatibility().is_ok());
        assert!(
            files(AccessKind::Local)
                .check_access_compatibility()
                .is_ok()
        );
        assert!(matches!(
            files(AccessKind::MySql).check_access_compatibility(),
            Err(DomainError::IncompatibleAccess {
                source_kind: "files",
                access: "mysql"
            })
        ));
        assert_eq!(files(AccessKind::Sftp).title(), "/var/www");
    }
}
