//! Inventory context: servers, the ways to access them (SDD §6.2), server groups (§6.10),
//! their appearance and uploaded images (§6.10.1) and the identity colour (§6.13).

mod access;
mod bandwidth;
mod docker;
mod ftp_security;
mod host;
mod host_key;
mod identity_resolver;
mod image;
mod local_folder;
mod port;
mod secret_ref;
mod server;
mod server_group;
mod server_health;
mod server_name;
mod sftp_jump;
mod ssh_auth;
mod ssh_tunnel;
mod tls_mode;

pub use access::{Access, AccessKind, RedisCopy, TransitChannel, TransitSecurity, Username};
pub use bandwidth::ServerBandwidth;
pub use docker::{DockerTransport, MonitoringMode, SocketPath};
pub use ftp_security::FtpSecurity;
pub use host::Host;
pub use host_key::HostKeyFingerprint;
pub use identity_resolver::{IdentityResolver, IdentitySource, ResolvedIdentity};
pub use image::{ImageFormat, MAX_SOURCE_SIDE, MAX_UPLOAD_BYTES, NORMALIZED_SIZE};
pub use local_folder::LocalFolder;
pub use port::Port;
pub use secret_ref::SecretRef;
pub use server::{Server, ServerParts};
pub use server_group::{
    ServerGroup, ServerGroupName, ServerGroupParts, compact_positions, reorder_groups,
};
pub use server_health::ServerHealth;
pub use server_name::{ServerName, Tag};
pub use sftp_jump::{SftpJump, SftpJumpEndpoint};
pub use ssh_auth::{KeyFilePath, SshAuth};
pub use ssh_tunnel::{SshLogin, SshTunnel, TunnelEndpoint, TunnelHost, TunnelLogin};
pub use tls_mode::TlsMode;
