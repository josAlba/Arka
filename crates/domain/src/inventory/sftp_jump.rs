//! The bastion an SFTP access jumps through (`ProxyJump`, SDD §6.2, §16).
//!
//! An SFTP jump is always a bastion with its own SSH login: it can never be the server itself
//! (that is the direct access) nor borrow the SFTP credentials (they log into the target). It
//! reuses [`SshTunnel`] as its configuration, so the SSH stack and its TOFU handling are the
//! same as a database tunnel's; only the shape is restricted here.

use super::{
    Host, HostKeyFingerprint, Port, SshAuth, SshLogin, SshTunnel, TunnelHost, TunnelLogin, Username,
};
use crate::shared::DomainError;

/// A bastion owned by an SFTP access: where to jump and how to log in there.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct SftpJump(Box<SshTunnel>);

/// The concrete form adapters connect with (always a bastion with its own login).
#[derive(Debug, Clone, Copy)]
pub struct SftpJumpEndpoint<'a> {
    pub host: &'a Host,
    pub port: Port,
    pub user: &'a Username,
    pub auth: &'a SshAuth,
    pub host_key: Option<&'a HostKeyFingerprint>,
}

impl SftpJump {
    /// A bastion with its own login.
    #[must_use]
    pub fn new(
        host: Host,
        port: Port,
        user: Username,
        auth: SshAuth,
        host_key: Option<HostKeyFingerprint>,
    ) -> Self {
        Self(Box::new(SshTunnel::new(host, port, user, auth, host_key)))
    }

    /// A jump read from storage or XML. It must be a bastion with its own login and no
    /// database host: anything else is not an SFTP jump.
    ///
    /// # Errors
    /// `InvalidValue` for a tunnel that is not a bastion with its own login.
    pub fn from_tunnel(tunnel: SshTunnel) -> Result<Self, DomainError> {
        let valid = matches!(tunnel.via(), TunnelHost::Bastion(_))
            && matches!(tunnel.login(), TunnelLogin::Own(_))
            && tunnel.db_host().is_none();
        if !valid {
            return Err(DomainError::invalid(
                "jump",
                "an SFTP jump must be a bastion with its own login",
            ));
        }
        Ok(Self(Box::new(tunnel)))
    }

    /// The underlying tunnel (for storage and XML, which reuse its shape).
    #[must_use]
    pub fn tunnel(&self) -> &SshTunnel {
        &self.0
    }

    /// The concrete form (`None` only for an invalid shape that `new` and `from_tunnel` never
    /// build).
    #[must_use]
    pub fn endpoint(&self) -> Option<SftpJumpEndpoint<'_>> {
        match (self.0.via(), self.0.login()) {
            (
                TunnelHost::Bastion(host),
                TunnelLogin::Own(SshLogin {
                    port,
                    user,
                    auth,
                    host_key,
                }),
            ) => Some(SftpJumpEndpoint {
                host,
                port: *port,
                user,
                auth,
                host_key: host_key.as_ref(),
            }),
            _ => None,
        }
    }

    /// The bastion's trusted host key (TOFU).
    #[must_use]
    pub fn host_key(&self) -> Option<&HostKeyFingerprint> {
        self.endpoint().and_then(|e| e.host_key)
    }

    /// The same jump trusting `key` for the bastion.
    #[must_use]
    pub fn with_host_key(&self, key: Option<HostKeyFingerprint>) -> Self {
        Self(Box::new(self.0.with_host_key(key)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::inventory::KeyFilePath;

    fn login() -> (Port, Username, SshAuth) {
        (
            Port::new(2222).unwrap(),
            Username::new("jump").unwrap(),
            SshAuth::PrivateKey {
                path: KeyFilePath::new("~/.ssh/id_ed25519").unwrap(),
                passphrase: None,
            },
        )
    }

    #[test]
    fn a_jump_is_a_bastion_with_its_own_login() {
        let (port, user, auth) = login();
        let jump = SftpJump::new(
            Host::parse("bastion.example.com").unwrap(),
            port,
            user,
            auth,
            None,
        );
        let e = jump.endpoint().unwrap();
        assert_eq!(e.host.to_string(), "bastion.example.com");
        assert_eq!(e.port, port);
        assert_eq!(e.user.as_str(), "jump");
        assert!(e.host_key.is_none());
    }

    #[test]
    fn a_jump_cannot_be_the_server_itself_nor_borrow_the_sftp_login() {
        let (port, user, auth) = login();
        let same_server = SshTunnel::build(
            TunnelHost::SameServer,
            TunnelLogin::Own(SshLogin {
                port,
                user: user.clone(),
                auth: auth.clone(),
                host_key: None,
            }),
            None,
        )
        .unwrap();
        assert!(SftpJump::from_tunnel(same_server).is_err());

        let borrowed = SshTunnel::build(
            TunnelHost::Bastion(Host::parse("bastion").unwrap()),
            TunnelLogin::SftpCredentials,
            None,
        );
        // The tunnel itself already refuses it; a jump never has that shape.
        assert!(borrowed.is_err());

        let with_db_host = SshTunnel::build(
            TunnelHost::Bastion(Host::parse("bastion").unwrap()),
            TunnelLogin::Own(SshLogin {
                port,
                user,
                auth,
                host_key: None,
            }),
            Some(Host::parse("db.internal").unwrap()),
        )
        .unwrap();
        assert!(SftpJump::from_tunnel(with_db_host).is_err());
    }

    #[test]
    fn trusting_a_key_only_touches_the_bastion() {
        let (port, user, auth) = login();
        let jump = SftpJump::new(Host::parse("bastion").unwrap(), port, user, auth, None);
        let key =
            HostKeyFingerprint::new("SHA256:uNiVztksCsDhcc0u9e8BujQXVUpKZIDTMczCvj3tD2s").unwrap();
        let trusted = jump.with_host_key(Some(key.clone()));
        assert_eq!(trusted.host_key(), Some(&key));
        assert_eq!(jump.host_key(), None, "the original is unchanged");
    }
}
