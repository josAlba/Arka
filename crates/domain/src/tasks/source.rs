//! The resource a plan backs up.

use std::fmt;

use super::{DbName, FileSelectionOptions, Glob, RemotePath, TableSelection};
use crate::containers::ContainerName;
use crate::inventory::{AccessKind, SecretRef, Username};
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

/// Engine of a database that lives in a Docker container (RF-33).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ContainerDbEngine {
    /// MySQL or MariaDB (`mysqldump` / `mariadb-dump`).
    MySql,
    /// PostgreSQL (`pg_dump`).
    Postgres,
}

impl ContainerDbEngine {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::MySql => "mysql",
            Self::Postgres => "postgres",
        }
    }

    pub fn parse(raw: &str) -> Result<Self, DomainError> {
        match raw {
            "mysql" | "mariadb" => Ok(Self::MySql),
            "postgres" | "postgresql" => Ok(Self::Postgres),
            other => Err(DomainError::ContainerNotDatabase(other.to_owned())),
        }
    }

    /// The engine an image suggests (`mysql:8.4`, `bitnami/mariadb`, `postgres:16-alpine`).
    #[must_use]
    pub fn of_image(image: &str) -> Option<Self> {
        let name = image
            .rsplit('/')
            .next()
            .unwrap_or(image)
            .split([':', '@'])
            .next()
            .unwrap_or_default()
            .to_ascii_lowercase();
        if name.contains("mysql") || name.contains("mariadb") || name.contains("percona") {
            Some(Self::MySql)
        } else if name.contains("postgres")
            || name.contains("postgis")
            || name.contains("timescale")
        {
            Some(Self::Postgres)
        } else {
            None
        }
    }
}

/// A database inside a Docker container of the server, dumped and restored with
/// `docker exec` over SSH. Its login comes from the user (the password is in the keychain):
/// Arka never reads the environment of the container.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct DbContainer {
    name: ContainerName,
    engine: ContainerDbEngine,
    user: Username,
    secret: SecretRef,
}

impl DbContainer {
    #[must_use]
    pub const fn new(
        name: ContainerName,
        engine: ContainerDbEngine,
        user: Username,
        secret: SecretRef,
    ) -> Self {
        Self {
            name,
            engine,
            user,
            secret,
        }
    }

    #[must_use]
    pub const fn name(&self) -> &ContainerName {
        &self.name
    }

    #[must_use]
    pub const fn engine(&self) -> ContainerDbEngine {
        self.engine
    }

    #[must_use]
    pub const fn user(&self) -> &Username {
        &self.user
    }

    #[must_use]
    pub const fn secret(&self) -> &SecretRef {
        &self.secret
    }
}

/// What is copied from a server: one database or one file tree. One source per plan.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Source {
    Database {
        access: AccessKind,
        database: DbName,
        selection: TableSelection,
        /// A database inside a container (`access` is then [`AccessKind::Docker`]).
        container: Option<DbContainer>,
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
        /// Which ignore files of the source are respected (`.arkaignore`, `.gitignore`).
        selection: FileSelectionOptions,
    },
}

impl Source {
    /// The ignore files a files source respects (`none` for a database).
    #[must_use]
    pub const fn file_selection(&self) -> FileSelectionOptions {
        match self {
            Self::Files { selection, .. } => *selection,
            Self::Database { .. } => FileSelectionOptions::none(),
        }
    }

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

    /// The container of a database source (RF-33).
    #[must_use]
    pub const fn container(&self) -> Option<&DbContainer> {
        match self {
            Self::Database { container, .. } => container.as_ref(),
            Self::Files { .. } => None,
        }
    }

    /// A database needs a database access (or the Docker access with its container); files
    /// need SFTP, FTP or Local.
    pub fn check_access_compatibility(&self) -> Result<(), DomainError> {
        let access = self.access();
        if self.volume().is_some() && access != AccessKind::Local {
            return Err(DomainError::IncompatibleAccess {
                source_kind: "removable volume",
                access: access.as_str(),
            });
        }
        let ok = match self {
            Self::Database {
                container: Some(_), ..
            } => access == AccessKind::Docker,
            Self::Database { .. } => access.supports_databases(),
            Self::Files { .. } => access.supports_files(),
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
            container: None,
        };
        let files = |access| Source::Files {
            access,
            root: RemotePath::new("/var/www").unwrap(),
            include: vec![],
            exclude: vec![],
            follow_symlinks: false,
            preserve_metadata: true,
            volume: None,
            selection: FileSelectionOptions::default(),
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

    #[test]
    fn a_database_in_a_container_goes_through_the_docker_access() {
        let container = DbContainer::new(
            ContainerName::new("shop-db").unwrap(),
            ContainerDbEngine::MySql,
            Username::new("root").unwrap(),
            SecretRef::new("arka/x/container-db/shop-db").unwrap(),
        );
        let db = |access, container| Source::Database {
            access,
            database: DbName::new("shop").unwrap(),
            selection: TableSelection::all(),
            container,
        };
        assert!(
            db(AccessKind::Docker, Some(container.clone()))
                .check_access_compatibility()
                .is_ok()
        );
        assert!(
            db(AccessKind::MySql, Some(container.clone()))
                .check_access_compatibility()
                .is_err()
        );
        assert!(
            db(AccessKind::Docker, None)
                .check_access_compatibility()
                .is_err()
        );
        assert_eq!(
            db(AccessKind::Docker, Some(container))
                .container()
                .unwrap()
                .name()
                .as_str(),
            "shop-db"
        );
        assert_eq!(
            ContainerDbEngine::of_image("mysql:8.4"),
            Some(ContainerDbEngine::MySql)
        );
        assert_eq!(
            ContainerDbEngine::of_image("docker.io/bitnami/mariadb:11"),
            Some(ContainerDbEngine::MySql)
        );
        assert_eq!(
            ContainerDbEngine::of_image("postgres:16-alpine"),
            Some(ContainerDbEngine::Postgres)
        );
        assert_eq!(ContainerDbEngine::of_image("nginx:1.27"), None);
        assert!(ContainerDbEngine::parse("redis").is_err());
    }
}
