//! The resource a plan backs up.

use std::fmt;

use super::{DbName, Glob, RemotePath, TableSelection};
use crate::inventory::AccessKind;
use crate::shared::DomainError;
use crate::storage::{RelativePath, VolumeUuid};

/// A source folder on a removable volume (SDD §6.3.1): the UUID of the volume and the path
/// relative to its root. Each run resolves where it is mounted now. `label` is only shown.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct VolumeRef {
    uuid: VolumeUuid,
    relative_root: RelativePath,
    label: String,
}

impl VolumeRef {
    pub fn new(
        uuid: VolumeUuid,
        relative_root: RelativePath,
        label: impl AsRef<str>,
    ) -> Result<Self, DomainError> {
        let label = label.as_ref().trim();
        let label = if label.is_empty() {
            uuid.as_str().to_owned()
        } else {
            crate::shared::text::bounded_text("volume_label", label, 64)?
        };
        Ok(Self {
            uuid,
            relative_root,
            label,
        })
    }

    #[must_use]
    pub const fn uuid(&self) -> &VolumeUuid {
        &self.uuid
    }

    #[must_use]
    pub const fn relative_root(&self) -> &RelativePath {
        &self.relative_root
    }

    #[must_use]
    pub fn label(&self) -> &str {
        &self.label
    }
}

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
        /// The removable volume of a `Local` source (`root` is where it was mounted when the
        /// plan was created; each run resolves the current mount point).
        volume: Option<VolumeRef>,
    },
}

impl Source {
    /// The removable volume of the source, if any.
    #[must_use]
    pub const fn volume(&self) -> Option<&VolumeRef> {
        match self {
            Self::Files { volume, .. } => volume.as_ref(),
            Self::Database { .. } => None,
        }
    }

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
        if self.volume().is_some() && access != AccessKind::Local {
            return Err(DomainError::IncompatibleAccess {
                source_kind: "removable volume",
                access: access.as_str(),
            });
        }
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
            volume: None,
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
