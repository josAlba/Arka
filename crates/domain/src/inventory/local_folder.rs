//! The folder of this computer a `Local` access starts at.

use crate::tasks::{RemotePath, VolumeRef};

/// An optional starting folder of the `Local` access: where the task wizard and the file
/// explorer of the server open. When it lives on a removable volume (USB stick, external
/// disk), its [`VolumeRef`] is kept, like the files sources of tasks (SDD §6.3.1), so the
/// folder is found again whatever the volume is mounted as.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct LocalFolder {
    path: RemotePath,
    volume: Option<VolumeRef>,
}

impl LocalFolder {
    #[must_use]
    pub const fn new(path: RemotePath, volume: Option<VolumeRef>) -> Self {
        Self { path, volume }
    }

    /// The absolute path when it was chosen.
    #[must_use]
    pub const fn path(&self) -> &RemotePath {
        &self.path
    }

    /// The removable volume it lives on, if any.
    #[must_use]
    pub const fn volume(&self) -> Option<&VolumeRef> {
        self.volume.as_ref()
    }
}
