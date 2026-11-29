//! Where an item of a restore writes (SDD §6.12).

use crate::inventory::AccessKind;
use crate::shared::{DomainError, ServerId};
use crate::tasks::{DbName, Glob, RemotePath, Source, SourceKind, TableFilter};

/// How a database is restored.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum DbRestoreMode {
    /// `CREATE DATABASE` + the dump. The database must not exist.
    CreateNew,
    /// The dump over the existing database (it brings `DROP … IF EXISTS` for every object).
    /// The user typed the name of the database to confirm it.
    ReplaceExisting { confirmed_name: DbName },
}

impl DbRestoreMode {
    #[must_use]
    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::CreateNew => "create_new",
            Self::ReplaceExisting { .. } => "replace_existing",
        }
    }

    #[must_use]
    pub const fn replaces(&self) -> bool {
        matches!(self, Self::ReplaceExisting { .. })
    }
}

/// What happens to a file that already exists at the destination.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ConflictPolicy {
    /// The existing file stays; the one of the version is not written.
    Skip,
    /// The file of the version replaces the existing one.
    Overwrite,
    /// Both stay: the restored one gets a new name (`informe (restaurado 2026-11-26).pdf`).
    KeepBoth,
}

impl ConflictPolicy {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Skip => "skip",
            Self::Overwrite => "overwrite",
            Self::KeepBoth => "keep_both",
        }
    }
}

/// Destination of a restore item.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum RestoreTarget {
    /// A database of a server (the same or another one with the same engine).
    Database {
        server: ServerId,
        access: AccessKind,
        database: DbName,
        mode: DbRestoreMode,
        tables: TableFilter,
        /// A SQLite database file (`access` is `Local` or `Sftp` and `database` is its file
        /// name): `CreateNew` writes a new file, `ReplaceExisting` replaces it atomically.
        file: Option<RemotePath>,
    },
    /// A folder of this computer. `subset`: entries of the version to restore (relative to
    /// its root; empty = everything).
    LocalFolder {
        path: RemotePath,
        conflict: ConflictPolicy,
        subset: Vec<Glob>,
    },
    /// Back to a server (its original path or another one).
    ServerFiles {
        server: ServerId,
        access: AccessKind,
        root: RemotePath,
        conflict: ConflictPolicy,
        subset: Vec<Glob>,
    },
}

impl RestoreTarget {
    /// `database`, `local_folder` or `server_files`.
    #[must_use]
    pub const fn kind_str(&self) -> &'static str {
        match self {
            Self::Database { .. } => "database",
            Self::LocalFolder { .. } => "local_folder",
            Self::ServerFiles { .. } => "server_files",
        }
    }

    /// The server written to (`None` for a folder of this computer).
    #[must_use]
    pub const fn server(&self) -> Option<ServerId> {
        match self {
            Self::Database { server, .. } | Self::ServerFiles { server, .. } => Some(*server),
            Self::LocalFolder { .. } => None,
        }
    }

    /// The access used to write (`Local` for a folder of this computer).
    #[must_use]
    pub const fn access(&self) -> AccessKind {
        match self {
            Self::Database { access, .. } | Self::ServerFiles { access, .. } => *access,
            Self::LocalFolder { .. } => AccessKind::Local,
        }
    }

    /// A database version goes to `Database`; a files version to a folder.
    #[must_use]
    pub const fn accepts(&self, kind: SourceKind) -> bool {
        matches!(
            (kind, self),
            (SourceKind::Database, Self::Database { .. })
                | (
                    SourceKind::Files,
                    Self::LocalFolder { .. } | Self::ServerFiles { .. }
                )
        )
    }

    /// Replaces a database or overwrites files of a server: what a safety backup protects.
    #[must_use]
    pub const fn is_destructive(&self) -> bool {
        match self {
            Self::Database { mode, .. } => mode.replaces(),
            Self::ServerFiles { conflict, .. } => matches!(conflict, ConflictPolicy::Overwrite),
            Self::LocalFolder { .. } => false,
        }
    }

    /// The conflict policy of a files target.
    #[must_use]
    pub const fn conflict(&self) -> Option<ConflictPolicy> {
        match self {
            Self::LocalFolder { conflict, .. } | Self::ServerFiles { conflict, .. } => {
                Some(*conflict)
            }
            Self::Database { .. } => None,
        }
    }

    /// The entries to restore of a files target (empty = everything).
    #[must_use]
    pub fn subset(&self) -> &[Glob] {
        match self {
            Self::LocalFolder { subset, .. } | Self::ServerFiles { subset, .. } => subset,
            Self::Database { .. } => &[],
        }
    }

    /// Checks the target on its own: a database access for a database, a files access for
    /// files, and a `ReplaceExisting` confirmed by typing the very name of the database.
    pub fn validate(&self) -> Result<(), DomainError> {
        match self {
            Self::Database {
                access,
                database,
                mode,
                tables,
                file,
                ..
            } => {
                if let Some(file) = file {
                    if !matches!(access, AccessKind::Local | AccessKind::Sftp) {
                        return Err(DomainError::IncompatibleAccess {
                            source_kind: "sqlite",
                            access: access.as_str(),
                        });
                    }
                    if file.is_root() || file.as_str().rsplit('/').next() != Some(database.as_str())
                    {
                        return Err(DomainError::invalid(
                            "restore_file",
                            "a SQLite target is named after its file",
                        ));
                    }
                } else if !access.supports_databases() {
                    return Err(DomainError::IncompatibleAccess {
                        source_kind: "database",
                        access: access.as_str(),
                    });
                }
                if let DbRestoreMode::ReplaceExisting { confirmed_name } = mode
                    && confirmed_name != database
                {
                    return Err(DomainError::RestoreNotConfirmed(database.to_string()));
                }
                if matches!(tables, TableFilter::Only(list) if list.is_empty()) {
                    return Err(DomainError::invalid(
                        "restore_tables",
                        "select at least one table",
                    ));
                }
                Ok(())
            }
            // A Docker volume (RF-58) is written through the SSH login of the Docker access.
            Self::ServerFiles { access, .. }
                if !access.supports_files() && *access != AccessKind::Docker =>
            {
                Err(DomainError::IncompatibleAccess {
                    source_kind: "files",
                    access: access.as_str(),
                })
            }
            Self::ServerFiles { .. } | Self::LocalFolder { .. } => Ok(()),
        }
    }

    /// Whether two targets write to the same place: the same database of a server, or
    /// folders of the same machine where one contains the other. A folder of this computer
    /// and a `Local` access of a server are the same machine.
    #[must_use]
    pub fn overlaps(&self, other: &Self) -> bool {
        match (self, other) {
            (
                Self::Database {
                    server: a,
                    database: da,
                    file: None,
                    ..
                },
                Self::Database {
                    server: b,
                    database: db,
                    file: None,
                    ..
                },
            ) => a == b && da == db,
            (Self::Database { file: None, .. }, _) | (_, Self::Database { file: None, .. }) => {
                false
            }
            _ => match (self.folder(), other.folder()) {
                (Some((ma, pa)), Some((mb, pb))) => ma == mb && nested(pa, pb),
                _ => false,
            },
        }
    }

    /// Whether the target writes into the resource that `source` backs up on `server`: the
    /// same database, or a folder inside (or around) its root. That plan's backup is the
    /// safety backup of the item, and its line shows "Restaurando".
    #[must_use]
    pub fn writes_into(&self, server: ServerId, source: &Source) -> bool {
        match (self, source) {
            (
                Self::Database {
                    server: s,
                    access,
                    database,
                    ..
                },
                Source::Database {
                    access: a,
                    database: d,
                    file: sf,
                    ..
                },
            ) => {
                let file = match self {
                    Self::Database { file, .. } => file.as_ref(),
                    _ => None,
                };
                *s == server
                    && access == a
                    && database == d
                    && file == sf.as_ref().map(crate::tasks::SqliteFile::path)
            }
            (
                Self::ServerFiles {
                    server: s,
                    access,
                    root,
                    ..
                },
                Source::Files {
                    access: a, root: r, ..
                },
            ) => *s == server && access == a && nested(root, r),
            _ => false,
        }
    }

    /// (machine, root) of a files target or a SQLite file: `None` machine = this computer.
    fn folder(&self) -> Option<(Option<ServerId>, &RemotePath)> {
        match self {
            Self::Database {
                server,
                access,
                file: Some(file),
                ..
            } => Some(((*access != AccessKind::Local).then_some(*server), file)),
            Self::LocalFolder { path, .. } => Some((None, path)),
            Self::ServerFiles {
                server,
                access,
                root,
                ..
            } => Some(((*access != AccessKind::Local).then_some(*server), root)),
            Self::Database { file: None, .. } => None,
        }
    }
}

/// One path contains the other (segment-wise: `/var/www` contains `/var/www/a`, not
/// `/var/www2`).
fn nested(a: &RemotePath, b: &RemotePath) -> bool {
    let contains = |outer: &str, inner: &str| {
        outer == "/"
            || inner == outer
            || inner
                .strip_prefix(outer)
                .is_some_and(|rest| rest.starts_with('/'))
    };
    contains(a.as_str(), b.as_str()) || contains(b.as_str(), a.as_str())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tasks::TableName;

    fn db(server: ServerId, name: &str, mode: DbRestoreMode) -> RestoreTarget {
        RestoreTarget::Database {
            server,
            access: AccessKind::MySql,
            database: DbName::new(name).unwrap(),
            mode,
            tables: TableFilter::All,
            file: None,
        }
    }

    fn files(server: ServerId, access: AccessKind, root: &str) -> RestoreTarget {
        RestoreTarget::ServerFiles {
            server,
            access,
            root: RemotePath::new(root).unwrap(),
            conflict: ConflictPolicy::Skip,
            subset: vec![],
        }
    }

    fn local(path: &str) -> RestoreTarget {
        RestoreTarget::LocalFolder {
            path: RemotePath::new(path).unwrap(),
            conflict: ConflictPolicy::KeepBoth,
            subset: vec![],
        }
    }

    #[test]
    fn replace_existing_needs_the_typed_name() {
        let s = ServerId::new();
        let confirmed = |name: &str| DbRestoreMode::ReplaceExisting {
            confirmed_name: DbName::new(name).unwrap(),
        };
        assert!(db(s, "shop", confirmed("shop")).validate().is_ok());
        assert_eq!(
            db(s, "shop", confirmed("Shop")).validate(),
            Err(DomainError::RestoreNotConfirmed("shop".into()))
        );
        assert!(db(s, "shop", DbRestoreMode::CreateNew).validate().is_ok());
        let only_none = RestoreTarget::Database {
            server: s,
            access: AccessKind::MySql,
            database: DbName::new("shop").unwrap(),
            mode: DbRestoreMode::CreateNew,
            tables: TableFilter::Only(vec![]),
            file: None,
        };
        assert!(only_none.validate().is_err());
        let only = RestoreTarget::Database {
            server: s,
            access: AccessKind::MySql,
            database: DbName::new("shop").unwrap(),
            mode: DbRestoreMode::CreateNew,
            tables: TableFilter::Only(vec![TableName::new("orders").unwrap()]),
            file: None,
        };
        assert!(only.validate().is_ok());
    }

    #[test]
    fn accesses_must_fit_the_target() {
        let s = ServerId::new();
        let mut t = db(s, "shop", DbRestoreMode::CreateNew);
        if let RestoreTarget::Database { access, .. } = &mut t {
            *access = AccessKind::Sftp;
        }
        assert!(t.validate().is_err());
        assert!(files(s, AccessKind::MySql, "/var").validate().is_err());
        assert!(files(s, AccessKind::Sftp, "/var").validate().is_ok());
    }

    #[test]
    fn kinds_and_destructiveness() {
        let s = ServerId::new();
        assert!(db(s, "a", DbRestoreMode::CreateNew).accepts(SourceKind::Database));
        assert!(!db(s, "a", DbRestoreMode::CreateNew).accepts(SourceKind::Files));
        assert!(local("/tmp/x").accepts(SourceKind::Files));
        assert!(!local("/tmp/x").accepts(SourceKind::Database));
        assert!(!db(s, "a", DbRestoreMode::CreateNew).is_destructive());
        assert!(
            db(
                s,
                "a",
                DbRestoreMode::ReplaceExisting {
                    confirmed_name: DbName::new("a").unwrap()
                }
            )
            .is_destructive()
        );
        let mut overwrite = files(s, AccessKind::Sftp, "/var/www");
        assert!(!overwrite.is_destructive());
        if let RestoreTarget::ServerFiles { conflict, .. } = &mut overwrite {
            *conflict = ConflictPolicy::Overwrite;
        }
        assert!(overwrite.is_destructive());
        assert_eq!(local("/x").server(), None);
        assert_eq!(local("/x").access(), AccessKind::Local);
    }

    #[test]
    fn targets_know_the_resource_they_write_into() {
        use crate::tasks::TableSelection;
        let (a, b) = (ServerId::new(), ServerId::new());
        let shop = Source::Database {
            access: AccessKind::MySql,
            database: DbName::new("shop").unwrap(),
            selection: TableSelection::all(),
            container: None,
            file: None,
        };
        let www = Source::Files {
            access: AccessKind::Sftp,
            root: RemotePath::new("/var/www").unwrap(),
            include: vec![],
            exclude: vec![],
            follow_symlinks: false,
            preserve_metadata: true,
            volume: None,
            selection: crate::tasks::FileSelectionOptions::default(),
            docker_volume: None,
        };
        assert!(db(a, "shop", DbRestoreMode::CreateNew).writes_into(a, &shop));
        assert!(!db(a, "shop", DbRestoreMode::CreateNew).writes_into(b, &shop));
        assert!(!db(a, "shop2", DbRestoreMode::CreateNew).writes_into(a, &shop));
        assert!(!db(a, "shop", DbRestoreMode::CreateNew).writes_into(a, &www));
        assert!(files(a, AccessKind::Sftp, "/var/www/html").writes_into(a, &www));
        assert!(files(a, AccessKind::Sftp, "/var").writes_into(a, &www));
        assert!(!files(a, AccessKind::Sftp, "/srv").writes_into(a, &www));
        assert!(!local("/var/www").writes_into(a, &www));
    }

    #[test]
    fn overlapping_targets() {
        let (a, b) = (ServerId::new(), ServerId::new());
        assert!(db(a, "shop", DbRestoreMode::CreateNew).overlaps(&db(
            a,
            "shop",
            DbRestoreMode::CreateNew
        )));
        assert!(!db(a, "shop", DbRestoreMode::CreateNew).overlaps(&db(
            b,
            "shop",
            DbRestoreMode::CreateNew
        )));
        assert!(!db(a, "shop", DbRestoreMode::CreateNew).overlaps(&db(
            a,
            "crm",
            DbRestoreMode::CreateNew
        )));
        let www = files(a, AccessKind::Sftp, "/var/www");
        assert!(www.overlaps(&files(a, AccessKind::Sftp, "/var/www/html")));
        assert!(www.overlaps(&files(a, AccessKind::Sftp, "/var")));
        assert!(!www.overlaps(&files(a, AccessKind::Sftp, "/var/www2")));
        assert!(!www.overlaps(&files(b, AccessKind::Sftp, "/var/www")));
        assert!(!www.overlaps(&db(a, "www", DbRestoreMode::CreateNew)));
        assert!(local("/").overlaps(&local("/Users/ana")));
        // A local access of a server is this same computer.
        assert!(local("/Users/ana").overlaps(&files(a, AccessKind::Local, "/Users/ana/x")));
        assert!(!local("/Users/ana").overlaps(&files(a, AccessKind::Sftp, "/Users/ana")));
    }

    #[test]
    fn a_sqlite_target_is_a_file_of_a_local_or_sftp_access() {
        let s = ServerId::new();
        let sqlite = |access, path: &str, name: &str, mode| RestoreTarget::Database {
            server: s,
            access,
            database: DbName::new(name).unwrap(),
            mode,
            tables: TableFilter::All,
            file: Some(RemotePath::new(path).unwrap()),
        };
        let replace = |name: &str| DbRestoreMode::ReplaceExisting {
            confirmed_name: DbName::new(name).unwrap(),
        };
        let ok = sqlite(
            AccessKind::Sftp,
            "/srv/app/data.db",
            "data.db",
            replace("data.db"),
        );
        assert!(ok.validate().is_ok());
        assert!(ok.is_destructive());
        assert!(ok.accepts(SourceKind::Database));
        assert!(
            sqlite(
                AccessKind::Local,
                "/tmp/new.db",
                "new.db",
                DbRestoreMode::CreateNew
            )
            .validate()
            .is_ok()
        );
        assert!(
            sqlite(
                AccessKind::MySql,
                "/srv/app/data.db",
                "data.db",
                DbRestoreMode::CreateNew
            )
            .validate()
            .is_err()
        );
        assert!(
            sqlite(
                AccessKind::Sftp,
                "/srv/app/data.db",
                "other.db",
                DbRestoreMode::CreateNew
            )
            .validate()
            .is_err()
        );
        assert_eq!(
            sqlite(
                AccessKind::Sftp,
                "/srv/app/data.db",
                "data.db",
                replace("data")
            )
            .validate(),
            Err(DomainError::RestoreNotConfirmed("data.db".into()))
        );
        // The same file twice, or a file inside a folder that is also restored, overlap.
        let same = sqlite(
            AccessKind::Sftp,
            "/srv/app/data.db",
            "data.db",
            DbRestoreMode::CreateNew,
        );
        assert!(ok.overlaps(&same));
        assert!(ok.overlaps(&files(s, AccessKind::Sftp, "/srv/app")));
        assert!(!ok.overlaps(&files(s, AccessKind::Sftp, "/srv/web")));
        assert!(!ok.overlaps(&db(s, "data.db", DbRestoreMode::CreateNew)));
        let local_file = sqlite(
            AccessKind::Local,
            "/Users/ana/x.db",
            "x.db",
            DbRestoreMode::CreateNew,
        );
        assert!(local_file.overlaps(&local("/Users/ana")));
        // It writes into the SQLite source with the same file only.
        let source = |path: &str| Source::Database {
            access: AccessKind::Sftp,
            database: DbName::new("data.db").unwrap(),
            selection: crate::tasks::TableSelection::all(),
            container: None,
            file: Some(
                crate::tasks::SqliteFile::new(RemotePath::new(path).unwrap(), None).unwrap(),
            ),
        };
        assert!(ok.writes_into(s, &source("/srv/app/data.db")));
        assert!(!ok.writes_into(s, &source("/srv/old/data.db")));
        assert!(!ok.writes_into(ServerId::new(), &source("/srv/app/data.db")));
    }
}
