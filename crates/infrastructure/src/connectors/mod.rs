//! Connectors (SDD §11): adapters of the application ports over `arka-engines`.
//!
//! | Access | Ports |
//! |---|---|
//! | MySQL / MariaDB | `DatabaseDumper`, `AccessTester`, `HealthProbe` (direct or SSH tunnel) |
//! | PostgreSQL | `DatabaseDumper`, `AccessTester`, `HealthProbe` (direct or SSH tunnel) |
//! | SFTP | `FileSource`, `AccessTester`, `HealthProbe` |
//! | FTP / FTPS | `FileSource`, `AccessTester`, `HealthProbe` |
//! | Local (this Mac) | `FileSource`, `AccessTester`, `HealthProbe` |
//! | SQLite file (Local / SFTP) | `DatabaseDumper`, `DatabaseRestorer` ([`SqliteConnector`]) |
//! | MongoDB | `DatabaseDumper`, `DatabaseRestorer`, `AccessTester`, `HealthProbe` (direct or SSH tunnel) |
//! | Redis | `DatabaseDumper`, `DatabaseRestorer` (guided), `AccessTester`, `HealthProbe` |
//! | Docker volumes | `DockerVolumes` (+ the SFTP / local `FileSource`), `FileWriter` |
//!
//! The file explorer (SDD §11.6): `RemoteFs` for SFTP, FTP/FTPS and Local ([`default_remote_fs`]).
//!
//! Restores (SDD §11.5): `DatabaseRestorer` for MySQL and PostgreSQL, `FileWriter` for SFTP,
//! FTP and Local, and the [`ZipArchiveReader`] of the versions.

use std::sync::Arc;

use arka_application::ports::{BandwidthGovernor, ConnectorRegistry, DatabaseDumper, FileSource};

pub mod compat;
mod docker_exec;
mod errors;
mod files;
mod ftp;
mod health;
mod local;
mod mongo;
mod mysql;
mod postgres;
mod redis;
mod remote_fs;
mod restore_archive;
mod restore_db;
mod restore_files;
mod sftp;
mod sqlite;
mod tunnel;

pub use docker_exec::DockerExecConnector;
pub use errors::{map_engine_error, map_io_error, to_transfer};
pub use ftp::{FtpConnector, FtpHealthTester};
pub use health::{AccessHealthProbe, CompositeHealthProbe, PROBE_TIMEOUT};
pub use local::LocalConnector;
/// A local path (also the folder of a local terminal).
pub(crate) use local::native_path;
pub use mongo::MongoConnector;
pub use mysql::MySqlConnector;
/// The database sessions (through their tunnel), for the data folder of the space watch.
pub(crate) use mysql::session as mysql_session;
pub use postgres::PostgresConnector;
pub(crate) use postgres::session as postgres_session;
pub use redis::{REDIS_SOURCE, RedisConnector};
pub use remote_fs::hex_digest;
pub use restore_archive::ZipArchiveReader;
pub use restore_files::DockerVolumeWriter;
pub use sftp::SftpConnector;
/// The SSH login of an SFTP access (also the login of a terminal, `crate::terminal`).
pub(crate) use sftp::{HostKeyPolicy, conn_info};
pub use sqlite::SqliteConnector;

/// Every connector, ready for the pipeline and the handlers.
#[must_use]
pub fn default_registry() -> ConnectorRegistry {
    limited_registry(None)
}

/// Every connector, with the bandwidth limits of the servers when `governor` is given (SDD
/// §10.17): file reads and, when the server asks for it, the database dumps.
#[must_use]
pub fn limited_registry(governor: Option<Arc<dyn BandwidthGovernor>>) -> ConnectorRegistry {
    let dumper = |d: Arc<dyn DatabaseDumper>| -> Arc<dyn DatabaseDumper> {
        match &governor {
            Some(g) => Arc::new(crate::bandwidth::ThrottledDumper::new(d, g.clone())),
            None => d,
        }
    };
    let source = |f: Arc<dyn FileSource>| -> Arc<dyn FileSource> {
        match &governor {
            Some(g) => Arc::new(crate::bandwidth::ThrottledFileSource::new(f, g.clone())),
            None => f,
        }
    };
    let mysql = Arc::new(MySqlConnector::new());
    let sftp = Arc::new(SftpConnector::new());
    let local = Arc::new(LocalConnector::new());
    let postgres = Arc::new(PostgresConnector::new());
    let ftp = Arc::new(FtpConnector::new());
    ConnectorRegistry::new()
        .with_dumper(dumper(mysql.clone()))
        .with_tester(mysql)
        .with_dumper(dumper(postgres.clone()))
        .with_tester(postgres)
        .with_file_source(source(sftp.clone()))
        .with_tester(sftp)
        .with_file_source(source(ftp.clone()))
        .with_tester(ftp)
        .with_file_source(source(local.clone()))
        .with_tester(local)
        // Docker (ADR-010): the access test (the monitor uses the probe directly) and the
        // databases inside containers (RF-33, `docker exec`).
        .with_tester(Arc::new(crate::containers::DockerProbe::new()))
        .with_dumper(dumper(Arc::new(DockerExecConnector::new())))
        // SQLite database files of this computer or of an SFTP server (ADR-007).
        .with_dumper(dumper(Arc::new(SqliteConnector::new())))
        // MongoDB, Redis and Docker volumes (RF-56, RF-57, RF-58).
        .with_dumper(dumper(Arc::new(MongoConnector::new())))
        .with_tester(Arc::new(MongoConnector::new()))
        .with_dumper(dumper(Arc::new(RedisConnector::new())))
        .with_tester(Arc::new(RedisConnector::new()))
        .with_docker_volumes(Arc::new(crate::containers::DockerVolumeConnector::new()))
}

/// The file explorer (SDD §11.6 `RemoteFs`): SFTP, FTP/FTPS and this computer. Its own
/// connector instances, so its sessions never share a slot with the backups.
#[must_use]
pub fn default_remote_fs() -> arka_application::files::ports::RemoteFsRegistry {
    limited_remote_fs(None)
}

/// The file explorer with the bandwidth limits of the servers when `governor` is given.
#[must_use]
pub fn limited_remote_fs(
    governor: Option<Arc<dyn BandwidthGovernor>>,
) -> arka_application::files::ports::RemoteFsRegistry {
    use arka_application::files::ports::RemoteFs;
    let fs = |f: Arc<dyn RemoteFs>| -> Arc<dyn RemoteFs> {
        match &governor {
            Some(g) => Arc::new(crate::bandwidth::ThrottledRemoteFs::new(f, g.clone())),
            None => f,
        }
    };
    arka_application::files::ports::RemoteFsRegistry::new()
        .with(fs(Arc::new(SftpConnector::new())))
        .with(fs(Arc::new(FtpConnector::new())))
        .with(fs(Arc::new(LocalConnector::new())))
}

/// The restorers and file writers (SDD §11.5): MySQL / MariaDB, PostgreSQL, SFTP, FTP and
/// this computer.
#[must_use]
pub fn default_restore_registry() -> arka_application::ports::RestoreRegistry {
    limited_restore_registry(None)
}

/// The restorers and file writers with the bandwidth limits of the servers when `governor`
/// is given.
#[must_use]
pub fn limited_restore_registry(
    governor: Option<Arc<dyn BandwidthGovernor>>,
) -> arka_application::ports::RestoreRegistry {
    use arka_application::ports::{DatabaseRestorer, FileWriter};
    let restorer = |r: Arc<dyn DatabaseRestorer>| -> Arc<dyn DatabaseRestorer> {
        match &governor {
            Some(g) => Arc::new(crate::bandwidth::ThrottledRestorer::new(r, g.clone())),
            None => r,
        }
    };
    let writer = |w: Arc<dyn FileWriter>| -> Arc<dyn FileWriter> {
        match &governor {
            Some(g) => Arc::new(crate::bandwidth::ThrottledFileWriter::new(w, g.clone())),
            None => w,
        }
    };
    arka_application::ports::RestoreRegistry::new()
        .with_restorer(restorer(Arc::new(MySqlConnector::new())))
        .with_restorer(restorer(Arc::new(PostgresConnector::new())))
        .with_restorer(restorer(Arc::new(DockerExecConnector::new())))
        .with_restorer(restorer(Arc::new(SqliteConnector::new())))
        .with_writer(writer(Arc::new(SftpConnector::new())))
        .with_writer(writer(Arc::new(FtpConnector::new())))
        .with_writer(writer(Arc::new(LocalConnector::new())))
        .with_restorer(restorer(Arc::new(MongoConnector::new())))
        .with_restorer(restorer(Arc::new(RedisConnector::new())))
        .with_writer(writer(Arc::new(DockerVolumeWriter::new())))
}

#[cfg(test)]
mod tests {
    use arka_domain::inventory::AccessKind;

    use super::*;

    #[test]
    fn registry_resolves_every_access() {
        let registry = default_registry();
        assert!(registry.dumper(AccessKind::MySql).is_ok());
        assert!(registry.tester(AccessKind::MySql).is_ok());
        assert!(registry.file_source(AccessKind::Sftp).is_ok());
        assert!(registry.tester(AccessKind::Sftp).is_ok());
        assert!(registry.file_source(AccessKind::Local).is_ok());
        assert!(registry.tester(AccessKind::Local).is_ok());
        assert!(registry.dumper(AccessKind::Postgres).is_ok());
        assert!(registry.tester(AccessKind::Postgres).is_ok());
        assert!(registry.file_source(AccessKind::Ftp).is_ok());
        assert!(registry.tester(AccessKind::Ftp).is_ok());
        assert!(registry.file_source(AccessKind::MySql).is_err());
        let restore = default_restore_registry();
        assert!(restore.restorer(AccessKind::MySql).is_ok());
        assert!(restore.writer(AccessKind::Sftp).is_ok());
        assert!(restore.writer(AccessKind::Local).is_ok());
        assert!(restore.restorer(AccessKind::Postgres).is_ok());
        assert!(restore.writer(AccessKind::Ftp).is_ok());
        assert!(restore.writer(AccessKind::MySql).is_err());
        // SQLite files: through the local and SFTP accesses.
        assert_eq!(
            registry
                .dumper(AccessKind::Local)
                .unwrap()
                .dump_file_name(&arka_domain::tasks::DbName::new("app.db").unwrap()),
            "app.db.sqlite"
        );
        assert!(registry.dumper(AccessKind::Sftp).is_ok());
        assert!(registry.dumper(AccessKind::Ftp).is_err());
        assert!(restore.restorer(AccessKind::Local).is_ok());
        assert!(restore.restorer(AccessKind::Sftp).is_ok());
        assert!(registry.dumper(AccessKind::Mongo).is_ok());
        assert!(registry.tester(AccessKind::Redis).is_ok());
        assert!(registry.docker_volumes().is_ok());
        assert!(restore.restorer(AccessKind::Mongo).is_ok());
        assert!(restore.restorer(AccessKind::Redis).is_ok());
        assert!(restore.writer(AccessKind::Docker).is_ok());
    }
}
