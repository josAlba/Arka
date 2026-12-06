//! SSH tunnel used to reach a database (SDD §6.2).
//!
//! A tunnel has three parts:
//! - **where SSH goes** ([`TunnelHost`]): the server itself (the common case: the database only
//!   listens on the server's localhost) or another machine (a bastion);
//! - **how SSH logs in** ([`TunnelLogin`]): its own user and key or password, or the login of the
//!   SFTP access of the server (like Docker's `SftpCredentials`);
//! - **where the database is, seen from that SSH host** (`db_host`): by default `127.0.0.1` when
//!   SSH goes to the server itself, and the server's host through a bastion (the behaviour of the
//!   tunnels created before these choices existed).
//!
//! `Server::effective_access` resolves a tunnel into its concrete form
//! ([`SshTunnel::endpoint`]): a bastion with its own login and an explicit database host.
//! Adapters only see that form.

use super::{Access, Host, HostKeyFingerprint, Port, SshAuth, Username};
use crate::shared::DomainError;

/// Where the SSH connection of a tunnel goes.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum TunnelHost {
    /// The server itself (its `host`).
    SameServer,
    /// Another machine, a bastion.
    Bastion(Host),
}

/// An SSH login of its own.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct SshLogin {
    pub port: Port,
    pub user: Username,
    pub auth: SshAuth,
    /// The trusted host key (TOFU); `None` until the user confirms it.
    pub host_key: Option<HostKeyFingerprint>,
}

/// How the SSH connection of a tunnel logs in.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum TunnelLogin {
    Own(SshLogin),
    /// The user, credentials and trusted host key of the SFTP access of the server. Only valid
    /// with [`TunnelHost::SameServer`]: the SFTP access logs into the server.
    SftpCredentials,
}

/// An SSH jump used to reach a database port that is not exposed. Boxed: it is part of every
/// `Access` and most accesses have none.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct SshTunnel(Box<Parts>);

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct Parts {
    host: TunnelHost,
    login: TunnelLogin,
    /// The database host as seen from the SSH host (`None`: the default of `host`).
    db_host: Option<Host>,
}

/// The concrete form adapters connect with: an SSH host and its login, and the database host.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TunnelEndpoint<'a> {
    pub host: &'a Host,
    pub port: Port,
    pub user: &'a Username,
    pub auth: &'a SshAuth,
    pub host_key: Option<&'a HostKeyFingerprint>,
    /// `None`: the server's host (a tunnel built without resolving it).
    pub db_host: Option<&'a Host>,
}

impl SshTunnel {
    /// A bastion with its own login, the database at the server's host as seen from it (the
    /// tunnels Arka created before "same server" existed).
    #[must_use]
    pub fn new(
        host: Host,
        port: Port,
        user: Username,
        auth: SshAuth,
        host_key: Option<HostKeyFingerprint>,
    ) -> Self {
        Self(Box::new(Parts {
            host: TunnelHost::Bastion(host),
            login: TunnelLogin::Own(SshLogin {
                port,
                user,
                auth,
                host_key,
            }),
            db_host: None,
        }))
    }

    /// Any combination but a bastion with the SFTP credentials (they log into the server).
    ///
    /// # Errors
    /// `InvalidValue` for a bastion with the SFTP credentials.
    pub fn build(
        host: TunnelHost,
        login: TunnelLogin,
        db_host: Option<Host>,
    ) -> Result<Self, DomainError> {
        if matches!(host, TunnelHost::Bastion(_)) && login == TunnelLogin::SftpCredentials {
            return Err(DomainError::invalid(
                "tunnel",
                "the SFTP credentials can only tunnel through the server itself",
            ));
        }
        Ok(Self(Box::new(Parts {
            host,
            login,
            db_host,
        })))
    }

    #[must_use]
    pub fn via(&self) -> &TunnelHost {
        &self.0.host
    }

    #[must_use]
    pub fn login(&self) -> &TunnelLogin {
        &self.0.login
    }

    /// The database host as stored (`None`: the default).
    #[must_use]
    pub fn db_host(&self) -> Option<&Host> {
        self.0.db_host.as_ref()
    }

    #[must_use]
    pub fn uses_sftp_credentials(&self) -> bool {
        matches!(self.0.login, TunnelLogin::SftpCredentials)
    }

    /// The host key trusted for its own login (`None` with the SFTP credentials: the SFTP
    /// access holds it).
    #[must_use]
    pub fn own_host_key(&self) -> Option<&HostKeyFingerprint> {
        match &self.0.login {
            TunnelLogin::Own(login) => login.host_key.as_ref(),
            TunnelLogin::SftpCredentials => None,
        }
    }

    /// The same tunnel trusting `key` for its own login (unchanged with the SFTP credentials).
    #[must_use]
    pub fn with_host_key(&self, key: Option<HostKeyFingerprint>) -> Self {
        let mut next = self.clone();
        if let TunnelLogin::Own(login) = &mut next.0.login {
            login.host_key = key;
        }
        next
    }

    /// The concrete form: `Some` only for a bastion with its own login (what
    /// [`SshTunnel::resolve`] returns).
    #[must_use]
    pub fn endpoint(&self) -> Option<TunnelEndpoint<'_>> {
        match (&self.0.host, &self.0.login) {
            (TunnelHost::Bastion(host), TunnelLogin::Own(login)) => Some(TunnelEndpoint {
                host,
                port: login.port,
                user: &login.user,
                auth: &login.auth,
                host_key: login.host_key.as_ref(),
                db_host: self.0.db_host.as_ref(),
            }),
            _ => None,
        }
    }

    /// The database host it reaches, as seen from the SSH host.
    #[must_use]
    pub fn effective_db_host(&self, server_host: &Host) -> Host {
        match (&self.0.db_host, &self.0.host) {
            (Some(h), _) => h.clone(),
            (None, TunnelHost::SameServer) => Host::loopback(),
            (None, TunnelHost::Bastion(_)) => server_host.clone(),
        }
    }

    /// The concrete tunnel for a server with host `server_host` and SFTP access `sftp`: the SSH
    /// host made explicit, the SFTP login copied (with its trusted host key) and the database
    /// host filled in. `None` with the SFTP credentials and no SFTP access.
    #[must_use]
    pub fn resolve(&self, server_host: &Host, sftp: Option<&Access>) -> Option<Self> {
        let host = match &self.0.host {
            TunnelHost::SameServer => server_host.clone(),
            TunnelHost::Bastion(h) => h.clone(),
        };
        let login = match &self.0.login {
            TunnelLogin::Own(login) => login.clone(),
            TunnelLogin::SftpCredentials => match sftp? {
                Access::Sftp {
                    port,
                    user,
                    auth,
                    host_key,
                    // A login that goes through a bastion is not lent (see `Server`).
                    jump: None,
                    ..
                } => SshLogin {
                    port: *port,
                    user: user.clone(),
                    auth: auth.clone(),
                    host_key: host_key.clone(),
                },
                _ => return None,
            },
        };
        Some(Self(Box::new(Parts {
            host: TunnelHost::Bastion(host),
            login: TunnelLogin::Own(login),
            db_host: Some(self.effective_db_host(server_host)),
        })))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::inventory::KeyFilePath;

    fn login() -> SshLogin {
        SshLogin {
            port: Port::new(22).unwrap(),
            user: Username::new("deploy").unwrap(),
            auth: SshAuth::PrivateKey {
                path: KeyFilePath::new("~/.ssh/id_ed25519").unwrap(),
                passphrase: None,
            },
            host_key: None,
        }
    }

    fn sftp() -> Access {
        Access::Sftp {
            port: Port::new(2222).unwrap(),
            user: Username::new("web").unwrap(),
            auth: SshAuth::PrivateKey {
                path: KeyFilePath::new("~/.ssh/web").unwrap(),
                passphrase: None,
            },
            host_key: Some(
                HostKeyFingerprint::new("SHA256:uNiVztksCsDhcc0u9e8BujQXVUpKZIDTMczCvj3tD2s")
                    .unwrap(),
            ),
            jump: None,
        }
    }

    #[test]
    fn same_server_reaches_the_database_on_its_loopback() {
        let server = Host::parse("web01.example.com").unwrap();
        let t = SshTunnel::build(TunnelHost::SameServer, TunnelLogin::Own(login()), None).unwrap();
        assert!(t.endpoint().is_none(), "not resolved yet");
        let r = t.resolve(&server, None).unwrap();
        let e = r.endpoint().unwrap();
        assert_eq!(e.host, &server);
        assert_eq!(e.db_host, Some(&Host::loopback()));
        assert_eq!(e.user.as_str(), "deploy");
    }

    #[test]
    fn an_old_bastion_keeps_reaching_the_server_host() {
        let server = Host::parse("db.internal").unwrap();
        let l = login();
        let t = SshTunnel::new(
            Host::parse("bastion.example.com").unwrap(),
            l.port,
            l.user,
            l.auth,
            None,
        );
        let r = t.resolve(&server, None).unwrap();
        let e = r.endpoint().unwrap();
        assert_eq!(e.host.to_string(), "bastion.example.com");
        assert_eq!(e.db_host, Some(&server));
        // An explicit database host wins.
        let custom = SshTunnel::build(
            TunnelHost::SameServer,
            TunnelLogin::Own(login()),
            Some(Host::parse("10.0.0.5").unwrap()),
        )
        .unwrap();
        assert_eq!(custom.effective_db_host(&server).to_string(), "10.0.0.5");
    }

    #[test]
    fn the_sftp_credentials_copy_the_sftp_login_and_its_key() {
        let server = Host::parse("web01").unwrap();
        let t =
            SshTunnel::build(TunnelHost::SameServer, TunnelLogin::SftpCredentials, None).unwrap();
        assert!(t.uses_sftp_credentials());
        assert!(t.resolve(&server, None).is_none(), "needs the SFTP access");
        let r = t.resolve(&server, Some(&sftp())).unwrap();
        let e = r.endpoint().unwrap();
        assert_eq!(e.port.get(), 2222);
        assert_eq!(e.user.as_str(), "web");
        assert!(e.host_key.is_some(), "the key trusted for SFTP");
        // Trusting a key never touches a tunnel that borrows the SFTP login.
        assert_eq!(t.with_host_key(None), t);
    }

    #[test]
    fn a_bastion_cannot_borrow_the_sftp_login() {
        let err = SshTunnel::build(
            TunnelHost::Bastion(Host::parse("jump").unwrap()),
            TunnelLogin::SftpCredentials,
            None,
        );
        assert!(err.is_err());
    }
}
