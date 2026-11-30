//! Destinations of the versions (ADR-011, SDD §11.1, §11.4): the volumes of this computer
//! ([`SystemVolumeWatcher`]), the store of each family ([`MountedVolumeStore`],
//! [`RemoteDestinationStore`] for SFTP and FTP, [`CloudDestinationStore`] for S3 and
//! WebDAV), the [`DestinationRegistry`] that builds and
//! caches them, and the [`CatalogReadStore`] the readers of versions use. The objects of
//! the deduplicated repositories ([`VolumeObjects`], [`RemoteObjects`], [`CloudObjects`])
//! and their lock ([`ObjectLocks`]) are built and cached with each store (ADR-013 §3).

mod cloud_backends;
mod cloud_store;
mod finder;
mod in_flight;
mod objects;
mod probe;
mod registry;
mod remote_store;
mod routing;
mod volume_store;
mod volumes;

pub use cloud_store::{ABORT_GRACE, CloudDestinationStore, cloud_error};
pub use finder::FsRepositoryFinder;
pub(crate) use in_flight::WritesInFlight;
pub use objects::{CloudObjects, ObjectLocks, RemoteObjects, VolumeObjects};
pub use probe::FileSpeedProbe;
pub use registry::{
    DestinationLimiter, DestinationRegistry, IDLE_WAIT_LIMIT, TrackedObjects, TrackedStore,
    WriteGate,
};
pub use remote_store::{CONNECT_TIMEOUT, RemoteDestinationStore, store_error};
pub use routing::CatalogReadStore;
pub use volume_store::MountedVolumeStore;
#[cfg(target_os = "macos")]
pub use volumes::parse_diskutil_plist;
pub use volumes::{
    DiskutilInfo, MountEntry, POLL_EVERY, StaticVolumeWatcher, SystemVolumeWatcher, WindowsVolume,
    is_network_fs, locate_in, parse_bsd_mount, parse_get_volume, parse_proc_mounts, synthetic_uuid,
};
