//! The space watch (SDD §10.9): its SQLite storage (`space_watch`, `rm_space`), the
//! [`SpaceProbe`](arka_application::space::ports::SpaceProbe)s of every family (`df` through
//! exec, the `statvfs@openssh.com` extension of SFTP, FTP `AVBL`, `statvfs` of this
//! computer), the data folder of the databases and the periodic [`SpaceMonitor`].

pub(crate) mod activity;
pub(crate) mod model;
mod monitor;
mod probes;
mod projector;
mod repos;

pub use monitor::{SpaceMonitor, SpaceMonitorConfig};
pub use probes::{
    DbDataDirProbe, DfSpaceProbe, FtpAvblProbe, LocalSpaceProbe, SftpStatvfsProbe, default_probes,
    parse_df,
};
pub use projector::SpaceProjector;
pub use repos::SqliteSpaceRepository;
