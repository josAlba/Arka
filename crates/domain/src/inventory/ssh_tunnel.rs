//! SSH tunnel used to reach a database.

use super::{Host, HostKeyFingerprint, Port, SshAuth, Username};

/// An SSH jump used to reach a database port that is not exposed.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct SshTunnel {
    host: Host,
    port: Port,
    user: Username,
    auth: SshAuth,
    host_key: Option<HostKeyFingerprint>,
}

impl SshTunnel {
    #[must_use]
    pub const fn new(
        host: Host,
        port: Port,
        user: Username,
        auth: SshAuth,
        host_key: Option<HostKeyFingerprint>,
    ) -> Self {
        Self {
            host,
            port,
            user,
            auth,
            host_key,
        }
    }

    #[must_use]
    pub const fn host(&self) -> &Host {
        &self.host
    }

    #[must_use]
    pub const fn port(&self) -> Port {
        self.port
    }

    #[must_use]
    pub const fn user(&self) -> &Username {
        &self.user
    }

    #[must_use]
    pub const fn auth(&self) -> &SshAuth {
        &self.auth
    }

    #[must_use]
    pub const fn host_key(&self) -> Option<&HostKeyFingerprint> {
        self.host_key.as_ref()
    }
}
