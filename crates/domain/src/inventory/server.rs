//! `Server` aggregate (SDD §6.2).

use arka_time::Timestamp;

use super::{
    Access, AccessKind, DockerTransport, Host, MonitoringMode, RedisCopy, ServerBandwidth,
    ServerHealth, ServerName, SshTunnel, Tag, TunnelHost,
};
use crate::containers::ContainerEvent;
use crate::shared::{Appearance, DomainError, DomainEvent, ServerGroupId, ServerId};

/// A remote (or local) machine and the accesses Arka uses to reach it.
///
/// Invariants: at least one access and at most one per protocol; secrets are only
/// [`super::SecretRef`]s; a server with plans cannot be removed. Name uniqueness across the
/// inventory is checked by the application (it needs the repository).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Server {
    id: ServerId,
    name: ServerName,
    host: Host,
    accesses: Vec<Access>,
    tags: Vec<Tag>,
    /// Server group (SDD §6.10); `None` = "Sin grupo".
    group: Option<ServerGroupId>,
    /// Colour and icon (SDD §6.10.1); empty = inherited / default.
    appearance: Appearance,
    /// The bandwidth limit of the server (SDD §10.17); `None` = no limit.
    bandwidth: Option<ServerBandwidth>,
    health: ServerHealth,
    version: u64,
    events: Vec<DomainEvent>,
}

/// Raw state of a [`Server`], used only by repositories to rehydrate it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerParts {
    pub id: ServerId,
    pub name: ServerName,
    pub host: Host,
    pub accesses: Vec<Access>,
    pub tags: Vec<Tag>,
    pub group: Option<ServerGroupId>,
    pub appearance: Appearance,
    pub bandwidth: Option<ServerBandwidth>,
    pub health: ServerHealth,
    pub version: u64,
}

impl Server {
    /// Registers a new server. Emits `ServerRegistered`.
    pub fn register(
        id: ServerId,
        name: ServerName,
        host: Host,
        accesses: Vec<Access>,
        tags: Vec<Tag>,
        now: Timestamp,
    ) -> Result<Self, DomainError> {
        check_accesses(&accesses)?;
        let mut server = Self {
            id,
            name,
            host,
            accesses,
            tags: dedup_tags(tags),
            group: None,
            appearance: Appearance::default(),
            bandwidth: None,
            health: ServerHealth::Unknown,
            version: 0,
            events: Vec::new(),
        };
        server.events.push(DomainEvent::ServerRegistered {
            server_id: id,
            name: server.name.clone(),
            host: server.host.clone(),
            accesses: server.access_kinds(),
            occurred_at: now,
        });
        Ok(server)
    }

    /// Rehydrates a server from storage. **Only for repositories**: emits no events and does
    /// not re-validate invariants.
    #[must_use]
    pub fn restore(parts: ServerParts) -> Self {
        let ServerParts {
            id,
            name,
            host,
            accesses,
            tags,
            group,
            appearance,
            bandwidth,
            health,
            version,
        } = parts;
        Self {
            id,
            name,
            host,
            accesses,
            tags,
            group,
            appearance,
            bandwidth,
            health,
            version,
            events: Vec::new(),
        }
    }

    /// Changes name, host and tags. Emits `ServerUpdated` only if something changed.
    pub fn update_details(&mut self, name: ServerName, host: Host, tags: Vec<Tag>, now: Timestamp) {
        let tags = dedup_tags(tags);
        if self.name == name && self.host == host && self.tags == tags {
            return;
        }
        if self.host != host {
            // The trusted SSH host key identified the old host: trust it again (TOFU).
            for access in &mut self.accesses {
                if let Access::Sftp { host_key, .. }
                | Access::Docker {
                    transport: DockerTransport::Ssh { host_key, .. },
                    ..
                } = access
                {
                    *host_key = None;
                }
                // So did the key of a tunnel that logs into the server itself.
                if let Access::MySql {
                    tunnel: Some(tunnel),
                    ..
                }
                | Access::Postgres {
                    tunnel: Some(tunnel),
                    ..
                }
                | Access::Mongo {
                    tunnel: Some(tunnel),
                    ..
                } = access
                    && *tunnel.via() == TunnelHost::SameServer
                {
                    *tunnel = tunnel.with_host_key(None);
                }
                // And the pinned TLS certificates (FTPS and the databases).
                if let Access::Ftp { certificate, .. }
                | Access::MySql { certificate, .. }
                | Access::Postgres { certificate, .. }
                | Access::Mongo { certificate, .. } = access
                {
                    *certificate = None;
                }
            }
        }
        self.name = name;
        self.host = host;
        self.tags = tags;
        self.push_updated(now);
    }

    /// Adds an access for a protocol the server does not have yet. Emits `AccessAdded`.
    pub fn add_access(&mut self, access: Access, now: Timestamp) -> Result<(), DomainError> {
        let kind = access.kind();
        if self.has_access(kind) {
            return Err(DomainError::DuplicateAccess(kind.as_str()));
        }
        let mut next = self.accesses.clone();
        next.push(access.clone());
        check_docker_dependency(&next)?;
        self.accesses.push(access);
        self.events.push(DomainEvent::AccessAdded {
            server_id: self.id,
            access: kind,
            occurred_at: now,
        });
        Ok(())
    }

    /// Replaces the configuration of an existing access of the same protocol (port, user,
    /// credentials…). Emits `ServerUpdated` if it changed.
    pub fn update_access(&mut self, access: Access, now: Timestamp) -> Result<(), DomainError> {
        let kind = access.kind();
        let current = self
            .access(kind)
            .ok_or(DomainError::AccessNotFound(kind.as_str()))?;
        if *current == access {
            return Ok(());
        }
        let borrowers = self.login_borrowers(kind);
        let Some(slot) = self.accesses.iter_mut().find(|a| a.kind() == kind) else {
            return Err(DomainError::AccessNotFound(kind.as_str()));
        };
        let previous = std::mem::replace(slot, access);
        // The accesses that log in with its user and password follow it: the same keychain
        // item (it cannot stop having one) and its new user.
        let lent = self
            .access(kind)
            .and_then(Access::password_login)
            .map(|(u, s)| (u.clone(), s.clone()));
        let shared = match (&lent, previous.password_login()) {
            (Some((_, new)), Some((_, old))) => new == old,
            _ => false,
        };
        let check = if !borrowers.is_empty() && !shared {
            Err(DomainError::AccessRequiredBy {
                access: kind.as_str(),
                by: borrowers[0].as_str(),
            })
        } else {
            check_docker_dependency(&self.accesses)
        };
        if let Err(e) = check {
            if let Some(slot) = self.accesses.iter_mut().find(|a| a.kind() == kind) {
                *slot = previous;
            }
            return Err(e);
        }
        if let Some(lender) = self.access(kind).cloned() {
            for borrower in borrowers {
                if let Some(slot) = self.accesses.iter_mut().find(|a| a.kind() == borrower) {
                    *slot = slot.sharing_login_of(&lender)?;
                }
            }
        }
        self.push_updated(now);
        Ok(())
    }

    /// The access of `kind` logs in with the user and password of `lender` (SDD §6.2, SFTP
    /// with a password or FTP): it keeps a reference to the same keychain item. Emits
    /// `ServerUpdated` if it changed.
    pub fn borrow_login(
        &mut self,
        kind: AccessKind,
        lender: AccessKind,
        now: Timestamp,
    ) -> Result<(), DomainError> {
        let source = self
            .access(lender)
            .ok_or(DomainError::AccessNotFound(lender.as_str()))?;
        let access = self
            .access(kind)
            .ok_or(DomainError::AccessNotFound(kind.as_str()))?
            .sharing_login_of(source)?;
        self.update_access(access, now)
    }

    /// The access whose user and password the access of `kind` uses, if it borrows them:
    /// the first lender (SFTP, then FTP) with the same keychain reference.
    #[must_use]
    pub fn login_source(&self, kind: AccessKind) -> Option<AccessKind> {
        if !kind.can_borrow_login() {
            return None;
        }
        let (_, secret) = self.access(kind)?.password_login()?;
        AccessKind::LENDERS.into_iter().find(|lender| {
            *lender != kind
                && self
                    .access(*lender)
                    .and_then(Access::password_login)
                    .is_some_and(|(_, s)| s == secret)
        })
    }

    /// The accesses that log in with the user and password of the access of `kind`.
    #[must_use]
    pub fn login_borrowers(&self, kind: AccessKind) -> Vec<AccessKind> {
        self.accesses
            .iter()
            .map(Access::kind)
            .filter(|k| *k != kind && self.login_source(*k) == Some(kind))
            .collect()
    }

    /// Removes an access. `plans_using_it` is the number of backup plans of this server whose
    /// source uses that access (the aggregate does not know other aggregates). Emits
    /// `AccessRemoved`.
    pub fn remove_access(
        &mut self,
        kind: AccessKind,
        plans_using_it: usize,
        now: Timestamp,
    ) -> Result<(), DomainError> {
        if !self.has_access(kind) {
            return Err(DomainError::AccessNotFound(kind.as_str()));
        }
        if plans_using_it > 0 {
            return Err(DomainError::AccessInUse {
                access: kind.as_str(),
                plans: plans_using_it,
            });
        }
        if self.accesses.len() == 1 {
            return Err(DomainError::NoAccesses);
        }
        if let Some(by) = self.login_borrowers(kind).first() {
            return Err(DomainError::AccessRequiredBy {
                access: kind.as_str(),
                by: by.as_str(),
            });
        }
        if kind == AccessKind::Sftp
            && let Some(by) = self.sftp_credentials_user()
        {
            return Err(DomainError::AccessRequiredBy {
                access: AccessKind::Sftp.as_str(),
                by: by.as_str(),
            });
        }
        self.accesses.retain(|a| a.kind() != kind);
        self.events.push(DomainEvent::AccessRemoved {
            server_id: self.id,
            access: kind,
            occurred_at: now,
        });
        Ok(())
    }

    /// Changes whether Arka watches the containers of the server (SDD §6.2, §10.5). Needs a
    /// Docker access. Emits `ContainerMonitoringChanged { from, to }` only if it changed.
    pub fn set_container_monitoring(
        &mut self,
        mode: MonitoringMode,
        now: Timestamp,
    ) -> Result<(), DomainError> {
        let Some(Access::Docker { monitoring, .. }) = self
            .accesses
            .iter_mut()
            .find(|a| a.kind() == AccessKind::Docker)
        else {
            return Err(DomainError::AccessNotFound(AccessKind::Docker.as_str()));
        };
        if *monitoring == mode {
            return Ok(());
        }
        let from = std::mem::replace(monitoring, mode);
        self.events.push(DomainEvent::Containers(
            ContainerEvent::ContainerMonitoringChanged {
                server_id: self.id,
                from,
                to: mode,
                occurred_at: now,
            },
        ));
        Ok(())
    }

    /// The monitoring mode of its Docker access (`None`: no Docker access).
    #[must_use]
    pub fn container_monitoring(&self) -> Option<MonitoringMode> {
        self.accesses.iter().find_map(|a| match a {
            Access::Docker { monitoring, .. } => Some(*monitoring),
            _ => None,
        })
    }

    /// How to reach its Docker engine, with `SftpCredentials` replaced by the login of the
    /// SFTP access (port, user, auth and trusted host key). `None` without a Docker access.
    #[must_use]
    pub fn docker_endpoint(&self) -> Option<DockerTransport> {
        let transport = self.accesses.iter().find_map(|a| match a {
            Access::Docker { transport, .. } => Some(transport),
            _ => None,
        })?;
        match transport {
            DockerTransport::SftpCredentials { socket } => match self.access(AccessKind::Sftp)? {
                Access::Sftp {
                    port,
                    user,
                    auth,
                    host_key,
                    // Through a bastion only the SFTP engine connects (it is not lent).
                    jump: None,
                } => Some(DockerTransport::Ssh {
                    port: *port,
                    user: user.clone(),
                    auth: auth.clone(),
                    host_key: host_key.clone(),
                    socket: socket.clone(),
                }),
                _ => None,
            },
            other => Some(other.clone()),
        }
    }

    /// The access of `kind` ready to connect: for Docker with the SFTP credentials, an
    /// `Access::Docker` over its own SSH login built from the SFTP access.
    #[must_use]
    ///
    /// For a database through an SSH tunnel, the tunnel resolved (SDD §6.2): "same server" as
    /// the server's host, the SFTP credentials as the SFTP login and the database host made
    /// explicit.
    pub fn effective_access(&self, kind: AccessKind) -> Option<Access> {
        let sftp = self.access(AccessKind::Sftp);
        match self.access(kind)? {
            Access::Docker { monitoring, .. } => Some(Access::Docker {
                transport: self.docker_endpoint()?,
                monitoring: *monitoring,
            }),
            Access::MySql {
                port,
                user,
                secret,
                tls,
                tunnel,
                certificate,
            } => Some(Access::MySql {
                port: *port,
                user: user.clone(),
                secret: secret.clone(),
                tls: *tls,
                tunnel: resolve_tunnel(tunnel.as_ref(), &self.host, sftp)?,
                certificate: certificate.clone(),
            }),
            Access::Postgres {
                port,
                user,
                secret,
                tls,
                tunnel,
                certificate,
            } => Some(Access::Postgres {
                port: *port,
                user: user.clone(),
                secret: secret.clone(),
                tls: *tls,
                tunnel: resolve_tunnel(tunnel.as_ref(), &self.host, sftp)?,
                certificate: certificate.clone(),
            }),
            Access::Mongo {
                port,
                user,
                secret,
                tls,
                tunnel,
                auth_source,
                certificate,
            } => Some(Access::Mongo {
                port: *port,
                user: user.clone(),
                secret: secret.clone(),
                tls: *tls,
                tunnel: resolve_tunnel(tunnel.as_ref(), &self.host, sftp)?,
                auth_source: auth_source.clone(),
                certificate: certificate.clone(),
            }),
            Access::Redis {
                port,
                user,
                secret,
                copy: RedisCopy::SftpCredentials,
            } => match self.access(AccessKind::Sftp)? {
                Access::Sftp {
                    port: ssh_port,
                    user: ssh_user,
                    auth,
                    host_key,
                    // Through a bastion only the SFTP engine connects (it is not lent).
                    jump: None,
                } => Some(Access::Redis {
                    port: *port,
                    user: user.clone(),
                    secret: secret.clone(),
                    copy: RedisCopy::Ssh {
                        port: *ssh_port,
                        user: ssh_user.clone(),
                        auth: auth.clone(),
                        host_key: host_key.clone(),
                    },
                }),
                _ => None,
            },
            other => Some(other.clone()),
        }
    }

    /// The access that borrows the SFTP login (Docker, a database tunnel or the Redis copy), if any.
    fn sftp_credentials_user(&self) -> Option<AccessKind> {
        self.accesses.iter().find_map(|a| match a {
            Access::Docker {
                transport: DockerTransport::SftpCredentials { .. },
                ..
            } => Some(AccessKind::Docker),
            Access::MySql {
                tunnel: Some(t), ..
            }
            | Access::Postgres {
                tunnel: Some(t), ..
            }
            | Access::Mongo {
                tunnel: Some(t), ..
            } if t.uses_sftp_credentials() => Some(a.kind()),
            Access::Redis {
                copy: RedisCopy::SftpCredentials,
                ..
            } => Some(AccessKind::Redis),
            _ => None,
        })
    }

    /// Moves the server to a group (`None` = "Sin grupo"). The group must exist (checked by
    /// the application). Emits `ServerMovedToGroup { from, to }` only if it changed.
    pub fn move_to_group(&mut self, group: Option<ServerGroupId>, now: Timestamp) {
        if self.group == group {
            return;
        }
        let from = std::mem::replace(&mut self.group, group);
        self.events.push(DomainEvent::ServerMovedToGroup {
            server_id: self.id,
            from,
            to: group,
            occurred_at: now,
        });
    }

    /// Changes colour and icon (`None` = inherit / default). Emits `ServerAppearanceChanged`
    /// only if it changed. The image an icon points to must exist (checked by the
    /// application).
    pub fn set_appearance(&mut self, appearance: Appearance, now: Timestamp) {
        if self.appearance == appearance {
            return;
        }
        let previous = std::mem::replace(&mut self.appearance, appearance);
        self.events.push(DomainEvent::ServerAppearanceChanged {
            server_id: self.id,
            previous,
            appearance,
            occurred_at: now,
        });
    }

    /// Records the result of a health probe. Emits `ServerHealthChanged` only on change.
    pub fn change_health(&mut self, health: ServerHealth, now: Timestamp) {
        if self.health == health {
            return;
        }
        let previous = self.health;
        self.health = health;
        self.events.push(DomainEvent::ServerHealthChanged {
            server_id: self.id,
            previous,
            current: health,
            occurred_at: now,
        });
    }

    /// Sets (or removes, with `None`) the bandwidth limit of the server (SDD §10.17). A
    /// limit without any rate is the same as none. Emits `ServerBandwidthChanged` when it
    /// changes; returns whether it changed.
    pub fn set_bandwidth(&mut self, bandwidth: Option<ServerBandwidth>, now: Timestamp) -> bool {
        let bandwidth = bandwidth.filter(|b| !b.policy().is_unlimited());
        if self.bandwidth == bandwidth {
            return false;
        }
        let from = std::mem::replace(&mut self.bandwidth, bandwidth.clone());
        self.events.push(DomainEvent::ServerBandwidthChanged {
            server_id: self.id,
            from,
            to: bandwidth,
            occurred_at: now,
        });
        true
    }

    /// The bandwidth limit of the server (`None` = no limit).
    #[must_use]
    pub const fn bandwidth(&self) -> Option<&ServerBandwidth> {
        self.bandwidth.as_ref()
    }

    /// Marks the server as removed. `plan_count` is the number of plans that still reference
    /// it: a server with plans cannot be removed. Emits `ServerRemoved`.
    pub fn remove(&mut self, plan_count: usize, now: Timestamp) -> Result<(), DomainError> {
        if plan_count > 0 {
            return Err(DomainError::ServerHasPlans(plan_count));
        }
        self.events.push(DomainEvent::ServerRemoved {
            server_id: self.id,
            occurred_at: now,
        });
        Ok(())
    }

    /// Takes the pending domain events.
    pub fn pull_events(&mut self) -> Vec<DomainEvent> {
        std::mem::take(&mut self.events)
    }

    fn push_updated(&mut self, now: Timestamp) {
        self.events.push(DomainEvent::ServerUpdated {
            server_id: self.id,
            name: self.name.clone(),
            host: self.host.clone(),
            occurred_at: now,
        });
    }

    // --- Getters -------------------------------------------------------------------------

    #[must_use]
    pub const fn id(&self) -> ServerId {
        self.id
    }

    #[must_use]
    pub const fn name(&self) -> &ServerName {
        &self.name
    }

    #[must_use]
    pub const fn host(&self) -> &Host {
        &self.host
    }

    #[must_use]
    pub fn accesses(&self) -> &[Access] {
        &self.accesses
    }

    #[must_use]
    pub fn access(&self, kind: AccessKind) -> Option<&Access> {
        self.accesses.iter().find(|a| a.kind() == kind)
    }

    #[must_use]
    pub fn has_access(&self, kind: AccessKind) -> bool {
        self.access(kind).is_some()
    }

    #[must_use]
    pub fn access_kinds(&self) -> Vec<AccessKind> {
        self.accesses.iter().map(Access::kind).collect()
    }

    #[must_use]
    pub fn tags(&self) -> &[Tag] {
        &self.tags
    }

    /// Group of the server (`None` = "Sin grupo").
    #[must_use]
    pub const fn group(&self) -> Option<ServerGroupId> {
        self.group
    }

    /// Colour and icon (empty = inherited / default).
    #[must_use]
    pub const fn appearance(&self) -> Appearance {
        self.appearance
    }

    #[must_use]
    pub const fn health(&self) -> ServerHealth {
        self.health
    }

    /// Optimistic-concurrency version, managed by the repository.
    #[must_use]
    pub const fn version(&self) -> u64 {
        self.version
    }
}

fn check_accesses(accesses: &[Access]) -> Result<(), DomainError> {
    if accesses.is_empty() {
        return Err(DomainError::NoAccesses);
    }
    for (i, access) in accesses.iter().enumerate() {
        let kind = access.kind();
        if accesses[..i].iter().any(|a| a.kind() == kind) {
            return Err(DomainError::DuplicateAccess(kind.as_str()));
        }
    }
    check_docker_dependency(accesses)
}

/// A Docker access with the SFTP credentials needs the SFTP access.
/// `None` without a tunnel, `Some(None)` when it cannot be resolved (no SFTP access to borrow),
/// `Some(Some(t))` resolved.
#[allow(clippy::option_option)]
fn resolve_tunnel(
    tunnel: Option<&SshTunnel>,
    host: &Host,
    sftp: Option<&Access>,
) -> Option<Option<SshTunnel>> {
    match tunnel {
        None => Some(None),
        Some(t) => t.resolve(host, sftp).map(Some),
    }
}

/// Docker or a database tunnel with the SFTP credentials need the SFTP access.
fn check_docker_dependency(accesses: &[Access]) -> Result<(), DomainError> {
    let needs_sftp = accesses.iter().any(|a| match a {
        Access::Docker {
            transport: DockerTransport::SftpCredentials { .. },
            ..
        } => true,
        Access::MySql {
            tunnel: Some(t), ..
        }
        | Access::Postgres {
            tunnel: Some(t), ..
        }
        | Access::Mongo {
            tunnel: Some(t), ..
        } => t.uses_sftp_credentials(),
        _ => false,
    });
    let redis_needs_sftp = accesses.iter().any(|a| {
        matches!(
            a,
            Access::Redis {
                copy: RedisCopy::SftpCredentials,
                ..
            }
        )
    });
    if needs_sftp || redis_needs_sftp {
        match accesses.iter().find(|a| a.kind() == AccessKind::Sftp) {
            None => return Err(DomainError::AccessNotFound(AccessKind::Sftp.as_str())),
            // Docker, Redis and database tunnels connect straight to the server: they cannot
            // borrow a login that only works through a bastion (they would reach another
            // machine, or none).
            Some(Access::Sftp { jump: Some(_), .. }) => {
                return Err(DomainError::invalid(
                    "jump",
                    "the SFTP credentials go through a bastion and cannot be lent to Docker, \
                     Redis or a database tunnel",
                ));
            }
            Some(_) => {}
        }
    }
    Ok(())
}

fn dedup_tags(tags: Vec<Tag>) -> Vec<Tag> {
    let mut out: Vec<Tag> = Vec::with_capacity(tags.len());
    for tag in tags {
        if !out.contains(&tag) {
            out.push(tag);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use pretty_assertions::assert_eq;

    use super::*;
    use crate::inventory::{Port, SecretRef, SshAuth, TlsMode, Username};

    fn now() -> Timestamp {
        arka_time::utc_at(2026, 11, 26, 3, 15, 0).unwrap()
    }

    fn mysql() -> Access {
        Access::MySql {
            port: Port::MYSQL,
            user: Username::new("backup").unwrap(),
            secret: SecretRef::new("arka/web-01/mysql").unwrap(),
            tls: TlsMode::Preferred,
            tunnel: None,
            certificate: None,
        }
    }

    fn sftp() -> Access {
        Access::Sftp {
            port: Port::SSH,
            user: Username::new("deploy").unwrap(),
            auth: SshAuth::Password(SecretRef::new("arka/web-01/sftp").unwrap()),
            host_key: None,
            jump: None,
        }
    }

    fn server(accesses: Vec<Access>) -> Result<Server, DomainError> {
        Server::register(
            ServerId::new(),
            ServerName::new("web-01").unwrap(),
            Host::parse("10.0.0.12").unwrap(),
            accesses,
            vec![Tag::new("prod").unwrap(), Tag::new("prod").unwrap()],
            now(),
        )
    }

    fn mysql_through(tunnel: SshTunnel) -> Access {
        Access::MySql {
            port: Port::MYSQL,
            user: Username::new("backup").unwrap(),
            secret: SecretRef::new("arka/web-01/mysql").unwrap(),
            tls: TlsMode::Preferred,
            tunnel: Some(tunnel),
            certificate: None,
        }
    }

    #[test]
    fn an_access_logs_in_with_the_user_and_password_of_sftp() {
        let mut s = server(vec![sftp(), mysql()]).unwrap();
        assert_eq!(s.login_source(AccessKind::MySql), None);
        s.borrow_login(AccessKind::MySql, AccessKind::Sftp, now())
            .unwrap();
        assert_eq!(s.login_source(AccessKind::MySql), Some(AccessKind::Sftp));
        assert_eq!(s.login_borrowers(AccessKind::Sftp), vec![AccessKind::MySql]);
        let (user, secret) = s
            .access(AccessKind::MySql)
            .unwrap()
            .password_login()
            .unwrap();
        assert_eq!(user.as_str(), "deploy");
        assert_eq!(secret.as_str(), "arka/web-01/sftp");

        // A new SFTP user is the new user of MySQL too; the keychain item is the same one.
        let renamed = Access::Sftp {
            port: Port::SSH,
            user: Username::new("ana").unwrap(),
            auth: SshAuth::Password(SecretRef::new("arka/web-01/sftp").unwrap()),
            host_key: None,
            jump: None,
        };
        s.update_access(renamed, now()).unwrap();
        let (user, _) = s
            .access(AccessKind::MySql)
            .unwrap()
            .password_login()
            .unwrap();
        assert_eq!(user.as_str(), "ana");

        // SFTP cannot stop having a password, nor be removed, while MySQL uses it.
        let key = Access::Sftp {
            port: Port::SSH,
            user: Username::new("ana").unwrap(),
            auth: SshAuth::PrivateKey {
                path: crate::inventory::KeyFilePath::new("~/.ssh/id_ed25519").unwrap(),
                passphrase: None,
            },
            host_key: None,
            jump: None,
        };
        assert!(matches!(
            s.update_access(key, now()),
            Err(DomainError::AccessRequiredBy {
                access: "sftp",
                by: "mysql"
            })
        ));
        assert!(matches!(
            s.remove_access(AccessKind::Sftp, 0, now()),
            Err(DomainError::AccessRequiredBy {
                access: "sftp",
                by: "mysql"
            })
        ));
        // Its own password again: free.
        s.update_access(mysql(), now()).unwrap();
        assert_eq!(s.login_source(AccessKind::MySql), None);
        s.remove_access(AccessKind::Sftp, 0, now()).unwrap();
    }

    #[test]
    fn only_a_login_with_a_password_can_be_shared() {
        let mut s = server(vec![mysql(), Access::local()]).unwrap();
        assert!(matches!(
            s.borrow_login(AccessKind::MySql, AccessKind::Local, now()),
            Err(DomainError::LoginNotShareable { .. })
        ));
        let mut s2 = server(vec![sftp(), mysql()]).unwrap();
        assert!(matches!(
            s2.borrow_login(AccessKind::Sftp, AccessKind::MySql, now()),
            Err(DomainError::LoginNotShareable { .. })
        ));
        assert!(s.login_borrowers(AccessKind::MySql).is_empty());
    }

    fn sftp_tunnel() -> SshTunnel {
        SshTunnel::build(
            TunnelHost::SameServer,
            crate::inventory::TunnelLogin::SftpCredentials,
            None,
        )
        .unwrap()
    }

    #[test]
    fn a_tunnel_with_the_sftp_credentials_needs_and_keeps_the_sftp_access() {
        assert_eq!(
            server(vec![mysql_through(sftp_tunnel())]).unwrap_err(),
            DomainError::AccessNotFound("sftp")
        );
        let mut s = server(vec![mysql_through(sftp_tunnel()), sftp()]).unwrap();
        assert_eq!(
            s.remove_access(AccessKind::Sftp, 0, now()).unwrap_err(),
            DomainError::AccessRequiredBy {
                access: "sftp",
                by: "mysql"
            }
        );
        // Resolved: the server's host, the SFTP login and the database on its loopback.
        let Some(Access::MySql {
            tunnel: Some(t), ..
        }) = s.effective_access(AccessKind::MySql)
        else {
            panic!("a resolved MySQL access");
        };
        let e = t.endpoint().unwrap();
        assert_eq!(e.host.to_string(), "10.0.0.12");
        assert_eq!(e.user.as_str(), "deploy");
        assert_eq!(e.db_host, Some(&Host::loopback()));
    }

    #[test]
    fn a_new_host_forgets_the_key_of_a_same_server_tunnel_only() {
        let key = super::super::HostKeyFingerprint::new(
            "SHA256:uNiVztksCsDhcc0u9e8BujQXVUpKZIDTMczCvj3tD2s",
        )
        .unwrap();
        let login = crate::inventory::SshLogin {
            port: Port::SSH,
            user: Username::new("jump").unwrap(),
            auth: SshAuth::Password(SecretRef::new("arka/web-01/tunnel").unwrap()),
            host_key: Some(key.clone()),
        };
        let same = SshTunnel::build(
            TunnelHost::SameServer,
            crate::inventory::TunnelLogin::Own(login.clone()),
            None,
        )
        .unwrap();
        let bastion = SshTunnel::new(
            Host::parse("bastion").unwrap(),
            login.port,
            login.user,
            login.auth,
            Some(key),
        );
        let pg = Access::Postgres {
            port: Port::POSTGRES,
            user: Username::new("backup").unwrap(),
            secret: SecretRef::new("arka/web-01/pg").unwrap(),
            tls: TlsMode::Preferred,
            tunnel: Some(bastion),
            certificate: None,
        };
        let mut s = server(vec![mysql_through(same), pg]).unwrap();
        s.update_details(
            s.name().clone(),
            Host::parse("10.0.0.99").unwrap(),
            vec![],
            now(),
        );
        let key_of = |kind| {
            s.access(kind)
                .and_then(Access::tunnel)
                .and_then(SshTunnel::own_host_key)
                .is_some()
        };
        assert!(!key_of(AccessKind::MySql), "the server itself changed");
        assert!(key_of(AccessKind::Postgres), "the bastion did not");
    }

    #[test]
    fn register_emits_event_and_dedups_tags() {
        let mut s = server(vec![mysql(), sftp()]).unwrap();
        assert_eq!(s.tags().len(), 1);
        assert_eq!(s.health(), ServerHealth::Unknown);
        let events = s.pull_events();
        assert_eq!(events.len(), 1);
        assert!(matches!(
            &events[0],
            DomainEvent::ServerRegistered { accesses, .. }
                if accesses == &vec![AccessKind::MySql, AccessKind::Sftp]
        ));
        assert!(s.pull_events().is_empty());
    }

    fn redis(copy: RedisCopy) -> Access {
        Access::Redis {
            port: Port::REDIS,
            user: None,
            secret: Some(SecretRef::new("arka/web-01/redis").unwrap()),
            copy,
        }
    }

    fn sftp_through_bastion() -> Access {
        let Access::Sftp {
            port,
            user,
            auth,
            host_key,
            ..
        } = sftp()
        else {
            unreachable!()
        };
        Access::Sftp {
            port,
            user,
            auth,
            host_key,
            jump: Some(crate::inventory::SftpJump::new(
                Host::parse("bastion").unwrap(),
                Port::SSH,
                Username::new("jump").unwrap(),
                SshAuth::Password(SecretRef::new("arka/web-01/sftp/jump-password").unwrap()),
                None,
            )),
        }
    }

    #[test]
    fn a_login_through_a_bastion_is_not_lent() {
        let docker = Access::Docker {
            transport: DockerTransport::SftpCredentials {
                socket: crate::inventory::SocketPath::standard(),
            },
            monitoring: MonitoringMode::OnDemand,
        };
        for borrower in [
            docker,
            redis(RedisCopy::SftpCredentials),
            mysql_through(sftp_tunnel()),
        ] {
            assert!(matches!(
                server(vec![borrower.clone(), sftp_through_bastion()]),
                Err(DomainError::InvalidValue { .. })
            ));
            // An existing one (stored before) never resolves to a direct connection.
            let mut s = server(vec![borrower.clone(), sftp()]).unwrap();
            s.update_access(sftp_through_bastion(), now()).unwrap_err();
            s.accesses = vec![borrower.clone(), sftp_through_bastion()];
            assert_eq!(s.effective_access(borrower.kind()), None, "{borrower:?}");
        }
    }

    #[test]
    fn a_mongo_tunnel_with_the_sftp_credentials_needs_the_sftp_access() {
        let mongo = Access::Mongo {
            port: Port::new(27017).unwrap(),
            user: Username::new("backup").unwrap(),
            secret: SecretRef::new("arka/web-01/mongo").unwrap(),
            tls: TlsMode::Disabled,
            tunnel: Some(sftp_tunnel()),
            auth_source: crate::tasks::DbName::new("admin").unwrap(),
            certificate: None,
        };
        assert_eq!(
            server(vec![mongo.clone()]).unwrap_err(),
            DomainError::AccessNotFound("sftp")
        );
        assert!(server(vec![mongo, sftp()]).is_ok());
    }

    #[test]
    fn redis_over_ssh_borrows_the_sftp_login() {
        assert_eq!(
            server(vec![redis(RedisCopy::SftpCredentials)]).unwrap_err(),
            DomainError::AccessNotFound("sftp")
        );
        let mut s = server(vec![redis(RedisCopy::SftpCredentials), sftp()]).unwrap();
        let Some(Access::Redis {
            copy: RedisCopy::Ssh { user, port, .. },
            ..
        }) = s.effective_access(AccessKind::Redis)
        else {
            panic!("the SFTP login is resolved");
        };
        assert_eq!((user.as_str(), port), ("deploy", Port::SSH));
        assert!(matches!(
            s.remove_access(AccessKind::Sftp, 0, now()),
            Err(DomainError::AccessRequiredBy { by: "redis", .. })
        ));
        // Over the network it needs nothing else.
        let s = server(vec![redis(RedisCopy::Network)]).unwrap();
        assert_eq!(
            s.effective_access(AccessKind::Redis),
            Some(redis(RedisCopy::Network))
        );
        assert_eq!(
            redis(RedisCopy::Network).transit(),
            Some(crate::inventory::TransitChannel::PlainDatabase)
        );
        assert!(
            redis(RedisCopy::SftpCredentials)
                .transit()
                .unwrap()
                .is_encrypted()
        );
    }

    #[test]
    fn needs_at_least_one_access() {
        assert_eq!(server(vec![]).unwrap_err(), DomainError::NoAccesses);
    }

    #[test]
    fn one_access_per_protocol() {
        assert_eq!(
            server(vec![mysql(), mysql()]).unwrap_err(),
            DomainError::DuplicateAccess("mysql")
        );
        let mut s = server(vec![mysql()]).unwrap();
        assert_eq!(
            s.add_access(mysql(), now()).unwrap_err(),
            DomainError::DuplicateAccess("mysql")
        );
        s.add_access(sftp(), now()).unwrap();
        assert!(s.has_access(AccessKind::Sftp));
    }

    #[test]
    fn cannot_remove_last_or_used_access() {
        let mut s = server(vec![mysql(), sftp()]).unwrap();
        s.pull_events();
        assert!(matches!(
            s.remove_access(AccessKind::Sftp, 2, now()),
            Err(DomainError::AccessInUse { plans: 2, .. })
        ));
        assert_eq!(
            s.remove_access(AccessKind::Ftp, 0, now()).unwrap_err(),
            DomainError::AccessNotFound("ftp")
        );
        s.remove_access(AccessKind::Sftp, 0, now()).unwrap();
        assert_eq!(
            s.remove_access(AccessKind::MySql, 0, now()).unwrap_err(),
            DomainError::NoAccesses
        );
        assert_eq!(s.pull_events().len(), 1);
    }

    #[test]
    fn update_access_replaces_same_protocol() {
        let mut s = server(vec![mysql()]).unwrap();
        s.pull_events();
        s.update_access(mysql(), now()).unwrap();
        assert!(s.pull_events().is_empty(), "no change, no event");
        let changed = Access::MySql {
            port: Port::new(3307).unwrap(),
            user: Username::new("backup").unwrap(),
            secret: SecretRef::new("arka/web-01/mysql").unwrap(),
            tls: TlsMode::Required,
            tunnel: None,
            certificate: None,
        };
        s.update_access(changed.clone(), now()).unwrap();
        assert_eq!(s.access(AccessKind::MySql), Some(&changed));
        assert_eq!(s.pull_events().len(), 1);
        assert!(s.update_access(sftp(), now()).is_err());
    }

    #[test]
    fn health_changes_emit_only_on_change() {
        let mut s = server(vec![mysql()]).unwrap();
        s.pull_events();
        s.change_health(ServerHealth::Online, now());
        s.change_health(ServerHealth::Online, now());
        let events = s.pull_events();
        assert_eq!(events.len(), 1);
        assert!(matches!(
            events[0],
            DomainEvent::ServerHealthChanged {
                previous: ServerHealth::Unknown,
                current: ServerHealth::Online,
                ..
            }
        ));
    }

    #[test]
    fn server_with_plans_cannot_be_removed() {
        let mut s = server(vec![mysql()]).unwrap();
        s.pull_events();
        assert_eq!(
            s.remove(3, now()).unwrap_err(),
            DomainError::ServerHasPlans(3)
        );
        s.remove(0, now()).unwrap();
        assert_eq!(s.pull_events()[0].name(), "ServerRemoved");
    }

    #[test]
    fn update_details_emits_when_changed() {
        let mut s = server(vec![mysql()]).unwrap();
        s.pull_events();
        let (name, host) = (s.name().clone(), s.host().clone());
        let tags = s.tags().to_vec();
        s.update_details(name, host.clone(), tags.clone(), now());
        assert!(s.pull_events().is_empty());
        s.update_details(ServerName::new("web-02").unwrap(), host, tags, now());
        assert_eq!(s.name().as_str(), "web-02");
        assert_eq!(s.pull_events().len(), 1);
    }

    #[test]
    fn move_to_group_emits_from_and_to() {
        let mut s = server(vec![mysql()]).unwrap();
        s.pull_events();
        assert_eq!(s.group(), None);
        let prod = ServerGroupId::new();
        s.move_to_group(Some(prod), now());
        s.move_to_group(Some(prod), now());
        assert_eq!(s.group(), Some(prod));
        let events = s.pull_events();
        assert_eq!(events.len(), 1, "no change, no event");
        assert!(matches!(
            events[0],
            DomainEvent::ServerMovedToGroup { from: None, to: Some(to), .. } if to == prod
        ));
        s.move_to_group(None, now());
        assert!(matches!(
            s.pull_events()[0],
            DomainEvent::ServerMovedToGroup { from: Some(from), to: None, .. } if from == prod
        ));
    }

    #[test]
    fn restore_emits_nothing() {
        let mut s = Server::restore(ServerParts {
            id: ServerId::new(),
            name: ServerName::new("db").unwrap(),
            host: Host::localhost(),
            accesses: vec![Access::local()],
            tags: vec![],
            group: None,
            appearance: Appearance::default(),
            health: ServerHealth::Offline,
            version: 7,
            bandwidth: None,
        });
        assert!(s.pull_events().is_empty());
        assert_eq!(s.version(), 7);
    }

    #[test]
    fn set_appearance_emits_previous_and_new() {
        use crate::shared::{IconKey, IconRef, IdentityColor, PaletteColor};

        let mut s = server(vec![mysql()]).unwrap();
        s.pull_events();
        assert_eq!(s.appearance(), Appearance::default());
        let blue = Appearance::new(
            Some(IdentityColor::Palette(PaletteColor::Identity7)),
            Some(IconRef::Library(IconKey::new("store").unwrap())),
        );
        s.set_appearance(blue, now());
        s.set_appearance(blue, now());
        let events = s.pull_events();
        assert_eq!(events.len(), 1);
        assert!(matches!(
            &events[0],
            DomainEvent::ServerAppearanceChanged { previous, appearance, .. }
                if *previous == Appearance::default() && *appearance == blue
        ));
        assert_eq!(s.appearance(), blue);
        // Back to inheriting.
        s.set_appearance(Appearance::default(), now());
        assert_eq!(s.pull_events().len(), 1);
    }

    #[test]
    fn bandwidth_changes_are_audited() {
        use crate::shared::{BandwidthPolicy, RateLimit};
        let mut s = server(vec![mysql()]).unwrap();
        s.pull_events();
        let policy =
            BandwidthPolicy::new(None, Some(RateLimit::new(1_000_000).unwrap()), vec![]).unwrap();
        let limit = ServerBandwidth::new(policy, false);
        assert!(s.set_bandwidth(Some(limit.clone()), now()));
        assert!(!s.set_bandwidth(Some(limit.clone()), now()));
        assert_eq!(s.bandwidth(), Some(&limit));
        assert!(!s.bandwidth().unwrap().applies_to_databases());
        assert!(s.set_bandwidth(Some(ServerBandwidth::default()), now()));
        assert_eq!(s.bandwidth(), None);
        let events = s.pull_events();
        assert_eq!(events.len(), 2);
        assert!(matches!(
            &events[0],
            DomainEvent::ServerBandwidthChanged {
                from: None,
                to: Some(_),
                ..
            }
        ));
    }
}
