//! The resource a plan backs up.

use std::fmt;

use super::{DbName, FileSelectionOptions, Glob, RemotePath, TableSelection};
use crate::containers::{ContainerName, DockerVolumeName};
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

/// A SQLite database file (ADR-007, SDD §11.2): reached through the `Local` access of this
/// computer (also on a removable volume) or the `Sftp` access of a server. It has no
/// credentials of its own: the file is read with the login of the access.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct SqliteFile {
    path: RemotePath,
    /// The removable volume of a `Local` file (`relative_root` is the path of the file
    /// relative to the root of the volume; each run resolves where it is mounted now).
    volume: Option<VolumeRef>,
}

/// File extensions a SQLite database usually has (only a hint for the wizard: any file is
/// accepted, its header is checked when it is read).
pub const SQLITE_EXTENSIONS: [&str; 4] = ["sqlite", "db", "sqlite3", "db3"];

impl SqliteFile {
    /// A file (not the root, and its name must be a valid database name: it is the title of
    /// the resource and the name the restore confirms).
    pub fn new(path: RemotePath, volume: Option<VolumeRef>) -> Result<Self, DomainError> {
        if path.is_root() {
            return Err(DomainError::invalid(
                "sqlite_file",
                "must be the path of a file",
            ));
        }
        let file = Self { path, volume };
        DbName::new(file.file_name())?;
        Ok(file)
    }

    #[must_use]
    pub const fn path(&self) -> &RemotePath {
        &self.path
    }

    #[must_use]
    pub const fn volume(&self) -> Option<&VolumeRef> {
        self.volume.as_ref()
    }

    /// The last segment of the path (`app.db`).
    #[must_use]
    pub fn file_name(&self) -> &str {
        self.path.as_str().rsplit('/').next().unwrap_or_default()
    }

    /// The database name of the source: the file name.
    pub fn db_name(&self) -> Result<DbName, DomainError> {
        DbName::new(self.file_name())
    }
}

/// A Docker volume of the server copied as a file tree (RF-58): its `Mountpoint` is read
/// over SSH with the files flow. With `pause_containers`, the running containers that use it
/// are paused during the copy (`docker pause` → copy → `docker unpause`, always), which is
/// audited in the activity.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct DockerVolumeSource {
    name: DockerVolumeName,
    pause_containers: bool,
}

impl DockerVolumeSource {
    #[must_use]
    pub const fn new(name: DockerVolumeName, pause_containers: bool) -> Self {
        Self {
            name,
            pause_containers,
        }
    }

    #[must_use]
    pub const fn name(&self) -> &DockerVolumeName {
        &self.name
    }

    #[must_use]
    pub const fn pause_containers(&self) -> bool {
        self.pause_containers
    }

    /// Where Docker keeps a local volume by default (each run asks Docker for the real
    /// `Mountpoint`).
    pub fn default_mountpoint(&self) -> Result<RemotePath, DomainError> {
        RemotePath::new(format!("/var/lib/docker/volumes/{}/_data", self.name))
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
        /// A SQLite database file (`access` is then `Local` or `Sftp`, and `database` is
        /// its file name).
        file: Option<SqliteFile>,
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
        /// A Docker volume (`access` is then [`AccessKind::Docker`] and `root` its default
        /// mount point; each run resolves the real one).
        docker_volume: Option<DockerVolumeSource>,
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

    /// The Docker volume of a files source (RF-58).
    #[must_use]
    pub const fn docker_volume(&self) -> Option<&DockerVolumeSource> {
        match self {
            Self::Files { docker_volume, .. } => docker_volume.as_ref(),
            Self::Database { .. } => None,
        }
    }

    /// The removable volume of the source, if any.
    #[must_use]
    pub fn volume(&self) -> Option<&VolumeRef> {
        match self {
            Self::Files { volume, .. } => volume.as_ref(),
            Self::Database { file, .. } => file.as_ref().and_then(SqliteFile::volume),
        }
    }

    /// The SQLite database file of a database source, if it is one.
    #[must_use]
    pub const fn sqlite_file(&self) -> Option<&SqliteFile> {
        match self {
            Self::Database { file, .. } => file.as_ref(),
            Self::Files { .. } => None,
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
        if access == AccessKind::Redis
            && let Self::Database { selection, .. } = self
            && !selection.is_everything()
        {
            return Err(DomainError::invalid(
                "selection",
                "a Redis copy is always the whole RDB",
            ));
        }
        let ok = match self {
            Self::Database {
                container: Some(_),
                file: Some(_),
                ..
            } => false,
            Self::Database {
                container: Some(_), ..
            } => access == AccessKind::Docker,
            Self::Database {
                file: Some(file),
                database,
                ..
            } => {
                if file.file_name() != database.as_str() {
                    return Err(DomainError::invalid(
                        "database",
                        "a SQLite source is named after its file",
                    ));
                }
                matches!(access, AccessKind::Local | AccessKind::Sftp)
            }
            Self::Database { .. } => access.supports_databases(),
            Self::Files {
                docker_volume: Some(_),
                ..
            } => access == AccessKind::Docker,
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
                access,
                file: Some(file),
                ..
            } => (SourceKind::Database, *access, file.path().as_str()),
            Self::Database {
                access, database, ..
            } => (SourceKind::Database, *access, database.as_str()),
            Self::Files {
                docker_volume: Some(volume),
                access,
                ..
            } => (SourceKind::Files, *access, volume.name().as_str()),
            Self::Files { access, root, .. } => (SourceKind::Files, *access, root.as_str()),
        }
    }

    /// Human title of the resource: the database name, the path of a SQLite file or the
    /// root path.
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
            file: None,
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
            docker_volume: None,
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
    fn mongo_redis_and_docker_volumes() {
        let db = |access, selection| Source::Database {
            access,
            database: DbName::new("shop").unwrap(),
            selection,
            container: None,
            file: None,
        };
        assert!(
            db(AccessKind::Mongo, TableSelection::all())
                .check_access_compatibility()
                .is_ok()
        );
        assert!(
            db(AccessKind::Redis, TableSelection::all())
                .check_access_compatibility()
                .is_ok()
        );
        let some = TableSelection::new(
            crate::tasks::TableFilter::Only(vec![crate::tasks::TableName::new("db0").unwrap()]),
            vec![],
        )
        .unwrap();
        assert!(
            db(AccessKind::Redis, some.clone())
                .check_access_compatibility()
                .is_err(),
            "an RDB is always whole"
        );
        assert!(
            db(AccessKind::Mongo, some)
                .check_access_compatibility()
                .is_ok()
        );
        let volume = DockerVolumeSource::new(DockerVolumeName::new("shop_data").unwrap(), true);
        let files = |access, docker_volume: Option<DockerVolumeSource>| Source::Files {
            access,
            root: docker_volume.as_ref().map_or_else(
                || RemotePath::new("/srv").unwrap(),
                |v| v.default_mountpoint().unwrap(),
            ),
            include: vec![],
            exclude: vec![],
            follow_symlinks: false,
            preserve_metadata: true,
            volume: None,
            selection: FileSelectionOptions::default(),
            docker_volume,
        };
        let v = files(AccessKind::Docker, Some(volume.clone()));
        assert!(v.check_access_compatibility().is_ok());
        assert_eq!(v.title(), "shop_data");
        assert_eq!(v.docker_volume().unwrap().name().as_str(), "shop_data");
        assert_eq!(
            volume.default_mountpoint().unwrap().as_str(),
            "/var/lib/docker/volumes/shop_data/_data"
        );
        assert!(
            files(AccessKind::Sftp, Some(volume))
                .check_access_compatibility()
                .is_err()
        );
        assert!(
            files(AccessKind::Docker, None)
                .check_access_compatibility()
                .is_err()
        );
        assert!(DockerVolumeName::new("../etc").is_err());
        assert!(DockerVolumeName::new("a b").is_err());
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
            file: None,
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

    #[test]
    fn a_sqlite_file_goes_through_local_or_sftp_and_is_named_after_its_file() {
        let file = |path: &str| SqliteFile::new(RemotePath::new(path).unwrap(), None).unwrap();
        let sqlite = |access, file: SqliteFile, name: &str| Source::Database {
            access,
            database: DbName::new(name).unwrap(),
            selection: TableSelection::all(),
            container: None,
            file: Some(file),
        };
        let app = file("/var/lib/app/data.db");
        assert_eq!(app.file_name(), "data.db");
        assert_eq!(app.db_name().unwrap().as_str(), "data.db");
        assert!(SqliteFile::new(RemotePath::new("/").unwrap(), None).is_err());
        for access in [AccessKind::Local, AccessKind::Sftp] {
            assert!(
                sqlite(access, app.clone(), "data.db")
                    .check_access_compatibility()
                    .is_ok()
            );
        }
        for access in [AccessKind::MySql, AccessKind::Ftp, AccessKind::Docker] {
            assert!(
                sqlite(access, app.clone(), "data.db")
                    .check_access_compatibility()
                    .is_err()
            );
        }
        // The name of the source is the name of the file.
        assert!(
            sqlite(AccessKind::Sftp, app.clone(), "other")
                .check_access_compatibility()
                .is_err()
        );
        let source = sqlite(AccessKind::Sftp, app.clone(), "data.db");
        assert_eq!(source.title(), "/var/lib/app/data.db");
        assert_eq!(source.kind(), SourceKind::Database);
        assert_eq!(source.sqlite_file(), Some(&app));
        assert!(source.volume().is_none());
        // A file on a removable volume needs the local access.
        let volume = VolumeRef::new(
            VolumeUuid::new("2F6A9C1E-0000-4000-8000-000000000001").unwrap(),
            RelativePath::new("photos/catalog.sqlite").unwrap(),
            "FOTOS",
        )
        .unwrap();
        let removable = SqliteFile::new(
            RemotePath::new("/Volumes/FOTOS/photos/catalog.sqlite").unwrap(),
            Some(volume.clone()),
        )
        .unwrap();
        let local = sqlite(AccessKind::Local, removable.clone(), "catalog.sqlite");
        assert_eq!(local.volume(), Some(&volume));
        assert!(local.check_access_compatibility().is_ok());
        assert!(
            sqlite(AccessKind::Sftp, removable, "catalog.sqlite")
                .check_access_compatibility()
                .is_err()
        );
    }
}
