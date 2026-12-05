//! Fuente de ficheros SFTP (`russh` + `russh-sftp`).
//!
//! Seguridad (SDD §16): al conectar se calcula la huella SHA-256 de la host
//! key. Si se conoce la huella esperada y no coincide, se corta la conexión
//! **antes** de autenticarse y se devuelve [`EngineError::HostKeyMismatch`].
//! Si no se conoce (primer uso), también se corta tras el intercambio de claves,
//! sin autenticarse, y se devuelve [`EngineError::HostKeyUnconfirmed`] con la
//! huella para que el usuario la confirme (TOFU, como OpenSSH): nunca se envía
//! una contraseña a un servidor cuya clave nadie ha confirmado.

use std::collections::{HashSet, VecDeque};
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use russh::client::{self, Handle};
use russh::keys::{HashAlg, PublicKeyOrCertificate};
use russh_sftp::client::SftpSession;
use russh_sftp::client::fs::{File as SftpFile, Metadata};
use russh_sftp::protocol::StatusCode;
use secrecy::SecretString;
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::net::TcpStream;

use crate::common::{EngineError, Result};
use crate::files::{
    EntryKind, FileReader, IgnoreFileContent, IgnoreHook, ListHooks, ListOptions, Listing,
    PathFilter, RemoteEntry, ScanMeter, ignore_files_in,
};
use crate::ssh_tunnel::{self, SshTunnel, SshTunnelInfo};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(20);
const READ_WAIT: Duration = Duration::from_secs(60);
/// Profundidad máxima al seguir enlaces (protección extra frente a ciclos).
const MAX_DEPTH: usize = 256;
/// Folders read at the same time while listing, on the same session: over the internet each
/// `read_dir` is a round trip, so a tree of thousands of folders is listed in parallel.
pub const LIST_CONCURRENCY: usize = 16;

#[derive(Debug, Clone)]
pub enum SftpAuth {
    Password(SecretString),
    PrivateKey {
        path: PathBuf,
        passphrase: Option<SecretString>,
    },
}

/// Datos de conexión SFTP. `Debug` no muestra secretos.
#[derive(Debug, Clone)]
pub struct SftpConnInfo {
    pub host: String,
    pub port: u16,
    pub user: String,
    pub auth: SftpAuth,
    /// Huella esperada (`SHA256:…`). `None` = primer uso (TOFU).
    pub expected_host_key: Option<String>,
    /// The bastion it jumps through (`ProxyJump`): the connection to `host:port` goes through
    /// it. Its own TOFU key is checked first.
    pub jump: Option<SshTunnelInfo>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SftpProbe {
    /// Conexión + autenticación + apertura del subsistema SFTP.
    pub latency: Duration,
    /// Línea de identificación del servidor (`SSH-2.0-OpenSSH_9.6`).
    pub banner: String,
    /// Huella SHA-256 de la host key (`SHA256:…`).
    pub host_key_fingerprint: String,
}

/// Normaliza una huella para compararla: sin prefijo `SHA256:` ni relleno `=`.
fn normalize_fingerprint(fp: &str) -> &str {
    let fp = fp.trim();
    let fp = fp.strip_prefix("SHA256:").unwrap_or(fp);
    fp.trim_end_matches('=')
}

pub(crate) fn fingerprints_match(expected: &str, actual: &str) -> bool {
    normalize_fingerprint(expected) == normalize_fingerprint(actual)
}

fn fingerprint_of(key: &PublicKeyOrCertificate) -> String {
    match key {
        PublicKeyOrCertificate::PublicKey { key, .. } => {
            key.fingerprint(HashAlg::Sha256).to_string()
        }
        PublicKeyOrCertificate::Certificate(cert) => {
            cert.public_key().fingerprint(HashAlg::Sha256).to_string()
        }
    }
}

struct ClientHandler {
    expected: Option<String>,
    seen: Arc<Mutex<Option<String>>>,
}

impl client::Handler for ClientHandler {
    type Error = russh::Error;

    async fn check_server_key(
        &mut self,
        server_public_key: &PublicKeyOrCertificate,
    ) -> std::result::Result<bool, Self::Error> {
        let fp = fingerprint_of(server_public_key);
        let accepted = self
            .expected
            .as_deref()
            .is_none_or(|expected| fingerprints_match(expected, &fp));
        if let Ok(mut seen) = self.seen.lock() {
            *seen = Some(fp);
        }
        Ok(accepted)
    }
}

/// Envuelve el socket para capturar la línea de identificación del servidor.
struct BannerCapture<S> {
    inner: S,
    captured: Arc<Mutex<Vec<u8>>>,
    done: bool,
}

impl<S: AsyncRead + Unpin> AsyncRead for BannerCapture<S> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        let before = buf.filled().len();
        let res = Pin::new(&mut self.inner).poll_read(cx, buf);
        if !self.done
            && let Poll::Ready(Ok(())) = &res
        {
            let new = buf.filled().get(before..).unwrap_or_default().to_vec();
            let done = match self.captured.lock() {
                Ok(mut cap) => {
                    cap.extend_from_slice(&new);
                    banner_line(&cap).is_some() || cap.len() >= 4096 || new.is_empty()
                }
                Err(_) => true,
            };
            self.done = done;
        }
        res
    }
}

impl<S: AsyncWrite + Unpin> AsyncWrite for BannerCapture<S> {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        Pin::new(&mut self.inner).poll_write(cx, buf)
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.inner).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.inner).poll_shutdown(cx)
    }
}

/// Primera línea completa que empiece por `SSH-` (RFC 4253 §4.2).
fn banner_line(data: &[u8]) -> Option<String> {
    let text = String::from_utf8_lossy(data);
    let mut lines = text.split('\n');
    let last = lines.next_back();
    let complete = lines.chain(if text.ends_with('\n') { last } else { None });
    complete
        .map(|l| l.trim_end_matches('\r'))
        .find(|l| l.starts_with("SSH-"))
        .map(str::to_owned)
}

fn map_ssh_err(err: russh::Error) -> EngineError {
    use russh::Error as E;
    match err {
        E::IO(e) => EngineError::from_io(&e, "ssh"),
        E::ConnectionTimeout | E::KeepaliveTimeout | E::InactivityTimeout | E::Elapsed(_) => {
            EngineError::Timeout(err.to_string())
        }
        E::Disconnect | E::HUP | E::SendError | E::RecvError => {
            EngineError::Network(err.to_string())
        }
        E::NotAuthenticated | E::NoAuthMethod | E::UnsupportedAuthMethod => {
            EngineError::Auth(err.to_string())
        }
        E::CouldNotReadKey | E::Keys(_) | E::SshKey(_) => {
            EngineError::Auth(format!("cannot use private key: {err}"))
        }
        other => EngineError::Protocol(other.to_string()),
    }
}

fn map_sftp_err(err: russh_sftp::client::error::Error, path: &str) -> EngineError {
    map_sftp_error(&err, path)
}

/// Classifies an SFTP error (also when it arrives wrapped in an `io::Error`).
pub(crate) fn map_sftp_error(err: &russh_sftp::client::error::Error, path: &str) -> EngineError {
    use russh_sftp::client::error::Error as E;
    match err {
        E::Status(s) => {
            let msg = format!("{path}: {}", s.error_message);
            match s.status_code {
                StatusCode::NoSuchFile => EngineError::NotFound(msg),
                StatusCode::PermissionDenied => EngineError::PermissionDenied(msg),
                StatusCode::NoConnection | StatusCode::ConnectionLost => EngineError::Network(msg),
                _ => EngineError::Protocol(format!("{msg} ({})", s.status_code)),
            }
        }
        E::IO(m) => EngineError::Network(format!("{path}: {m}")),
        E::Timeout => EngineError::Timeout(format!("{path}: sftp request timed out")),
        other => EngineError::Protocol(format!("{path}: {other}")),
    }
}

/// Conexión que debe seguir viva mientras haya lectores abiertos.
struct Connection {
    handle: Handle<ClientHandler>,
    sftp: SftpSession,
    prefetch: tokio::sync::Mutex<prefetch::SmallReads>,
    /// A read failed or stopped making useful progress: reuse would stall again.
    broken: AtomicBool,
    /// The tunnel the connection goes through; dropping it cuts the session.
    _tunnel: Option<SshTunnel>,
}

mod prefetch;
pub use prefetch::SMALL_FILE_LIMIT;

/// Cliente SFTP conectado y autenticado.
#[derive(Clone)]
pub struct SftpClient {
    conn: Arc<Connection>,
    fingerprint: String,
    banner: String,
}

impl std::fmt::Debug for SftpClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SftpClient")
            .field("fingerprint", &self.fingerprint)
            .field("banner", &self.banner)
            .finish()
    }
}

/// Conecta, autentica y abre una sesión SFTP. Ver [`SftpClient::connect`].
pub async fn connect(info: &SftpConnInfo) -> Result<SftpClient> {
    SftpClient::connect(info).await
}

/// Conecta, mide la latencia y desconecta.
pub async fn probe(info: &SftpConnInfo) -> Result<SftpProbe> {
    let start = Instant::now();
    let client = SftpClient::connect(info).await?;
    let latency = start.elapsed();
    let probe = SftpProbe {
        latency,
        banner: client.banner.clone(),
        host_key_fingerprint: client.fingerprint.clone(),
    };
    client.close().await;
    Ok(probe)
}

impl SftpClient {
    /// Identity of a cached connection, including its channels and outstanding readers.
    pub fn same_session(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.conn, &other.conn)
    }

    /// An operation or reader still holds this cached connection.
    pub fn in_use(&self) -> bool {
        Arc::strong_count(&self.conn) > 1
    }

    /// A read failed or stalled: the cached session must not be reused.
    pub fn is_broken(&self) -> bool {
        self.conn.broken.load(Ordering::Relaxed)
    }

    pub async fn connect(info: &SftpConnInfo) -> Result<Self> {
        match tokio::time::timeout(CONNECT_TIMEOUT, Self::connect_inner(info)).await {
            Ok(res) => res,
            Err(_) => Err(EngineError::Timeout(format!(
                "ssh connection to {}:{} not established after {}s",
                info.host,
                info.port,
                CONNECT_TIMEOUT.as_secs()
            ))),
        }
    }

    async fn connect_inner(info: &SftpConnInfo) -> Result<Self> {
        tracing::debug!(host = %info.host, port = info.port, user = %info.user, "connecting via sftp");
        // Through a bastion, the TCP connection goes to the local end of the tunnel; the SSH
        // handshake (and the target's TOFU key) is still end to end with the server.
        let (host, port, tunnel) = match &info.jump {
            None => (info.host.clone(), info.port, None),
            Some(jump) => {
                let tunnel = ssh_tunnel::open(jump, &info.host, info.port).await?;
                ("127.0.0.1".to_owned(), tunnel.local_port(), Some(tunnel))
            }
        };
        let socket = TcpStream::connect((host.as_str(), port))
            .await
            .map_err(|e| EngineError::from_io(&e, &format!("{}:{}", info.host, info.port)))?;
        let _ = socket.set_nodelay(true);
        let captured = Arc::new(Mutex::new(Vec::new()));
        let stream = BannerCapture {
            inner: socket,
            captured: Arc::clone(&captured),
            done: false,
        };
        let seen = Arc::new(Mutex::new(None));
        let handler = ClientHandler {
            expected: info.expected_host_key.clone(),
            seen: Arc::clone(&seen),
        };
        let config = Arc::new(client::Config {
            keepalive_interval: Some(Duration::from_secs(30)),
            keepalive_max: 3,
            ..client::Config::default()
        });

        let connected = client::connect_stream(config, stream, handler).await;
        let fingerprint = seen.lock().ok().and_then(|s| s.clone());
        let mut handle = match connected {
            Ok(h) => h,
            Err(russh::Error::UnknownKey) => {
                let actual = fingerprint.unwrap_or_default();
                let expected = info.expected_host_key.clone().unwrap_or_default();
                tracing::warn!(host = %info.host, %expected, %actual, "ssh host key mismatch");
                return Err(EngineError::HostKeyMismatch { expected, actual });
            }
            Err(e) => return Err(map_ssh_err(e)),
        };
        let fingerprint = fingerprint
            .ok_or_else(|| EngineError::Protocol("server host key not received".to_owned()))?;
        if info.expected_host_key.is_none() {
            // First use: stop before authenticating (no password reaches an unknown key).
            let _ = handle
                .disconnect(russh::Disconnect::ByApplication, "", "en")
                .await;
            tracing::debug!(host = %info.host, %fingerprint, "ssh host key not confirmed yet");
            return Err(EngineError::HostKeyUnconfirmed { fingerprint });
        }
        let banner = captured
            .lock()
            .ok()
            .and_then(|c| banner_line(&c))
            .unwrap_or_default();

        let authenticated =
            crate::ssh_auth::authenticate(&mut handle, &info.user, &info.auth).await?;
        if !authenticated {
            return Err(EngineError::Auth(format!(
                "ssh authentication rejected for user {}",
                info.user
            )));
        }

        let channel = handle.channel_open_session().await.map_err(map_ssh_err)?;
        channel
            .request_subsystem(true, "sftp")
            .await
            .map_err(map_ssh_err)?;
        let sftp = SftpSession::new(channel.into_stream())
            .await
            .map_err(|e| map_sftp_err(e, "sftp init"))?;
        sftp.set_timeout(60);
        tracing::debug!(host = %info.host, %fingerprint, "sftp session ready");
        Ok(Self {
            conn: Arc::new(Connection {
                handle,
                sftp,
                prefetch: Default::default(),
                broken: AtomicBool::new(false),
                _tunnel: tunnel,
            }),
            fingerprint,
            banner,
        })
    }

    /// The SFTP session (writes of a restore, `sftp_write`).
    pub(crate) fn session(&self) -> &SftpSession {
        &self.conn.sftp
    }

    /// The file system of `path` through the `statvfs@openssh.com` extension (SDD §10.9):
    /// `(total, free for the user)` in bytes. `None` when the server does not offer it.
    /// `~` is the login folder.
    pub async fn statvfs(&self, path: &str) -> Result<Option<(u64, u64)>> {
        let target = if path == "~" { "." } else { path };
        let Some(info) = self
            .conn
            .sftp
            .fs_info(target)
            .await
            .map_err(|e| map_sftp_err(e, path))?
        else {
            return Ok(None);
        };
        // Blocks are counted in units of `fragment_size` (`f_frsize`); some servers report 0.
        let unit = if info.fragment_size > 0 {
            info.fragment_size
        } else {
            info.block_size
        };
        Ok(Some((
            info.blocks.saturating_mul(unit),
            info.blocks_avail.saturating_mul(unit),
        )))
    }

    /// Huella SHA-256 de la host key (`SHA256:…`), para guardarla (TOFU).
    pub fn host_key_fingerprint(&self) -> &str {
        &self.fingerprint
    }

    /// Línea de identificación del servidor.
    pub fn banner(&self) -> &str {
        &self.banner
    }

    /// Cierra la sesión (best-effort). Los lectores abiertos con `open`
    /// mantienen viva la conexión hasta que se sueltan.
    pub async fn close(self) {
        let _ = self.conn.sftp.close().await;
        let _ = self
            .conn
            .handle
            .disconnect(russh::Disconnect::ByApplication, "", "en")
            .await;
    }

    /// Lista `root` recursivamente con los filtros (ver [`PathFilter`]).
    pub async fn list(
        &self,
        root: &str,
        include: &[String],
        exclude: &[String],
    ) -> Result<Vec<RemoteEntry>> {
        Ok(self
            .list_detailed(root, include, exclude, ListOptions::default())
            .await?
            .entries)
    }

    /// Como [`list`](Self::list), con opciones y avisos.
    pub async fn list_detailed(
        &self,
        root: &str,
        include: &[String],
        exclude: &[String],
        opts: ListOptions,
    ) -> Result<Listing> {
        self.list_ignoring(root, include, exclude, opts, None).await
    }

    /// The first bytes of a small remote file (an ignore file).
    async fn read_small(&self, path: &str, max: u64) -> IgnoreFileContent {
        use tokio::io::AsyncReadExt;
        let file = match self.conn.sftp.open(path).await {
            Ok(file) => file,
            Err(e) => return IgnoreFileContent::Unreadable(map_sftp_err(e, path).to_string()),
        };
        let mut bytes = Vec::new();
        match file.take(max + 1).read_to_end(&mut bytes).await {
            Ok(n) if n as u64 > max => IgnoreFileContent::TooLarge(n as u64),
            Ok(_) => IgnoreFileContent::Bytes(bytes),
            Err(e) => IgnoreFileContent::Unreadable(e.to_string()),
        }
    }

    /// Like [`list_detailed`](Self::list_detailed), applying the ignore files of the tree
    /// (SDD §6.3.2): those of each folder are read before its entries.
    pub async fn list_ignoring(
        &self,
        root: &str,
        include: &[String],
        exclude: &[String],
        opts: ListOptions,
        ignore: Option<Arc<dyn IgnoreHook>>,
    ) -> Result<Listing> {
        self.list_walking(root, include, exclude, opts, ListHooks::ignoring(ignore))
            .await
    }

    /// Like [`list_ignoring`](Self::list_ignoring), reporting what it finds to
    /// `hooks.progress` while it walks. Up to [`LIST_CONCURRENCY`] folders are read at
    /// the same time; the ignore files of a folder are still read before its entries and
    /// a folder is only read after its parent. The entries are sorted by `rel_path`.
    pub async fn list_walking(
        &self,
        root: &str,
        include: &[String],
        exclude: &[String],
        opts: ListOptions,
        hooks: ListHooks,
    ) -> Result<Listing> {
        self.list_walking_with(root, include, exclude, opts, hooks, LIST_CONCURRENCY)
            .await
    }

    /// Like [`list_walking`](Self::list_walking), with up to `concurrency` folders in
    /// flight (1 = one after another, as before the parallel listing).
    pub async fn list_walking_with(
        &self,
        root: &str,
        include: &[String],
        exclude: &[String],
        opts: ListOptions,
        hooks: ListHooks,
        concurrency: usize,
    ) -> Result<Listing> {
        use futures_util::StreamExt;
        use futures_util::stream::FuturesUnordered;

        let ignore = hooks.ignore.as_deref();
        let mut meter = ScanMeter::new(hooks.progress.as_deref());
        let filter = PathFilter::new(include, exclude)?;
        let sftp = &self.conn.sftp;
        let root_md = sftp
            .metadata(root)
            .await
            .map_err(|e| map_sftp_err(e, root))?;
        let mut listing = Listing::default();

        if !root_md.is_dir() {
            let name = root.rsplit('/').find(|s| !s.is_empty()).unwrap_or(root);
            listing.entries.push(entry_from(
                root.to_owned(),
                name.to_owned(),
                &root_md,
                EntryKind::File,
                None,
            ));
            return Ok(listing);
        }

        let mut visited: HashSet<String> = HashSet::new();
        if opts.follow_symlinks
            && let Ok(canon) = sftp.canonicalize(root).await
        {
            visited.insert(canon);
        }
        // (ruta remota, ruta relativa, profundidad)
        let mut queue: VecDeque<(String, String, usize)> = VecDeque::new();
        queue.push_back((root.to_owned(), String::new(), 0));
        let mut in_flight = FuturesUnordered::new();
        let mut limit = concurrency.max(1);

        loop {
            while in_flight.len() < limit
                && let Some((dir, rel_dir, depth)) = queue.pop_front()
            {
                in_flight.push(async move {
                    let read = sftp.read_dir(dir.as_str()).await;
                    (dir, rel_dir, depth, limit, read)
                });
            }
            let Some((dir, rel_dir, depth, submitted_limit, read)) = in_flight.next().await else {
                break;
            };
            let read = match read {
                Ok(r) => r,
                // The server may reject any directory request when several are in flight,
                // not only `Failure`: retry it alone before treating it as a real error, or
                // the subtree would be skipped silently.
                Err(e) if submitted_limit > 1 => {
                    if limit > 1 {
                        tracing::warn!(
                            ?e,
                            "SFTP directory request refused; retrying with one directory at a time"
                        );
                    }
                    limit = 1;
                    queue.push_front((dir, rel_dir, depth));
                    continue;
                }
                Err(e) if depth > 0 => {
                    meter.enter(&dir);
                    listing.warnings.push(map_sftp_err(e, &dir).to_string());
                    continue;
                }
                Err(e) => return Err(map_sftp_err(e, &dir)),
            };
            meter.enter(&dir);
            let read: Vec<_> = read.collect();
            if let Some(hook) = ignore {
                let found = |name: &str| {
                    read.iter()
                        .find(|i| i.file_name() == name && !i.metadata().is_dir())
                        .map(|i| i.metadata().len())
                };
                for name in ignore_files_in(hook, |n| found(n).is_some()) {
                    let size = found(name).unwrap_or(0);
                    let content = if size > hook.max_bytes() {
                        IgnoreFileContent::TooLarge(size)
                    } else {
                        self.read_small(&join(&dir, name), hook.max_bytes()).await
                    };
                    hook.load(&rel_dir, name, content);
                }
            }
            for item in read {
                let name = item.file_name();
                let path = join(&dir, &name);
                let rel = if rel_dir.is_empty() {
                    name.clone()
                } else {
                    format!("{rel_dir}/{name}")
                };
                let mut md = item.metadata();
                let mut kind = kind_of(&md);
                let mut link_target = None;

                if kind == Some(EntryKind::Symlink) {
                    if opts.follow_symlinks {
                        match sftp.metadata(path.as_str()).await {
                            Ok(target_md) => {
                                md = target_md;
                                kind = kind_of(&md);
                            }
                            Err(e) => {
                                listing.warnings.push(format!(
                                    "{rel}: broken symlink ({})",
                                    map_sftp_err(e, &path)
                                ));
                                continue;
                            }
                        }
                    } else {
                        match sftp.read_link(path.as_str()).await {
                            Ok(t) => link_target = Some(t),
                            Err(e) => {
                                listing.warnings.push(map_sftp_err(e, &path).to_string());
                                continue;
                            }
                        }
                    }
                }

                let Some(kind) = kind else {
                    tracing::debug!(path = %rel, "skipping special remote file");
                    continue;
                };
                if kind == EntryKind::Dir && filter.is_excluded(&rel) {
                    continue;
                }
                if kind == EntryKind::Dir && ignore.is_some_and(|h| h.ignored(&rel, true, 0)) {
                    continue;
                }
                if kind == EntryKind::Dir {
                    let descend = if opts.follow_symlinks {
                        let canon = sftp
                            .canonicalize(path.as_str())
                            .await
                            .unwrap_or_else(|_| path.clone());
                        if visited.insert(canon) {
                            true
                        } else {
                            listing
                                .warnings
                                .push(format!("{rel}: symlink loop, skipped"));
                            false
                        }
                    } else {
                        true
                    };
                    if !descend {
                        continue;
                    }
                    if depth + 1 < MAX_DEPTH {
                        queue.push_back((path.clone(), rel.clone(), depth + 1));
                    } else {
                        listing.warnings.push(format!("{rel}: too deep, skipped"));
                    }
                }
                if filter.matches(&rel)
                    && !(kind != EntryKind::Dir
                        && ignore.is_some_and(|h| h.ignored(&rel, false, md.len())))
                {
                    let entry = entry_from(path, rel, &md, kind, link_target);
                    meter.entry(entry.kind, entry.size);
                    listing.entries.push(entry);
                }
            }
        }
        meter.finish();
        listing.sort();
        // Folders finish in any order: keep the warnings stable too.
        listing.warnings.sort();
        Ok(listing)
    }

    /// Abre un fichero remoto para lectura. El lector mantiene viva la conexión.
    pub async fn open(&self, path: &str) -> Result<SftpReader> {
        let file = tokio::time::timeout(READ_WAIT, self.conn.sftp.open(path))
            .await
            .map_err(|_| {
                self.conn.broken.store(true, Ordering::Relaxed);
                EngineError::Timeout(format!("SFTP OPEN {path}"))
            })?
            .map_err(|e| map_sftp_err(e, path))?;
        Ok(SftpReader {
            file,
            watch: StallWatch::new(),
            conn: Arc::clone(&self.conn),
        })
    }
}

fn join(dir: &str, name: &str) -> String {
    if dir.ends_with('/') {
        format!("{dir}{name}")
    } else {
        format!("{dir}/{name}")
    }
}

fn kind_of(md: &Metadata) -> Option<EntryKind> {
    if md.is_symlink() {
        Some(EntryKind::Symlink)
    } else if md.is_dir() {
        Some(EntryKind::Dir)
    } else if md.is_regular() {
        Some(EntryKind::File)
    } else {
        None
    }
}

fn entry_from(
    path: String,
    rel_path: String,
    md: &Metadata,
    kind: EntryKind,
    link_target: Option<String>,
) -> RemoteEntry {
    let size = match kind {
        EntryKind::File => md.len(),
        EntryKind::Dir => 0,
        EntryKind::Symlink => link_target.as_ref().map_or(0, |t| t.len() as u64),
    };
    RemoteEntry {
        path,
        rel_path,
        size,
        mtime: md.mtime.map(i64::from),
        mode: md.permissions.map(|p| p & 0o7777),
        kind,
        link_target,
        // SFTP v3: access time, uid/gid and (when the server sends them) the names; no
        // change nor creation time.
        stat: crate::files::FileStat {
            atime: md.atime.map(i64::from),
            uid: md.uid,
            gid: md.gid,
            owner: md.user.clone().filter(|u| !u.is_empty()),
            group: md.group.clone().filter(|g| !g.is_empty()),
            ..crate::files::FileStat::default()
        },
    }
}

/// Bytes that count as useful progress within [`READ_WAIT`]. A server that answers with a
/// trickle of bytes is as stalled as one that never answers.
const USEFUL_PROGRESS: usize = 1024;

/// Watches a reader for useful progress. The clock starts only while the consumer is waiting
/// for network data: backpressure from the ZIP writer or the disk never counts.
struct StallWatch {
    deadline: Option<Pin<Box<tokio::time::Sleep>>>,
    bytes: usize,
}

impl StallWatch {
    fn new() -> Self {
        Self {
            deadline: None,
            bytes: 0,
        }
    }

    /// Registers the bytes of a completed read (`0` is EOF).
    fn read(&mut self, bytes: usize) {
        if bytes == 0 {
            self.deadline = None;
            self.bytes = 0;
            return;
        }
        self.bytes = self.bytes.saturating_add(bytes);
        if self.bytes >= USEFUL_PROGRESS {
            self.bytes = 0;
            self.deadline = None;
        }
    }

    /// Returns `true` when [`READ_WAIT`] elapsed without [`USEFUL_PROGRESS`] bytes.
    fn poll_stalled(&mut self, cx: &mut Context<'_>) -> bool {
        let timer = self
            .deadline
            .get_or_insert_with(|| Box::pin(tokio::time::sleep(READ_WAIT)));
        timer.as_mut().poll(cx).is_ready()
    }
}

/// Lector de un fichero remoto (`AsyncRead`). Mantiene viva la conexión SSH.
pub struct SftpReader {
    file: SftpFile,
    watch: StallWatch,
    conn: Arc<Connection>,
}

impl std::fmt::Debug for SftpReader {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SftpReader").finish_non_exhaustive()
    }
}

impl AsyncRead for SftpReader {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        let before = buf.filled().len();
        if let Poll::Ready(result) = Pin::new(&mut self.file).poll_read(cx, buf) {
            let read = buf.filled().len().saturating_sub(before);
            self.watch.read(if result.is_ok() { read } else { 0 });
            if let Err(e) = &result
                && !matches!(
                    e.kind(),
                    std::io::ErrorKind::NotFound | std::io::ErrorKind::PermissionDenied
                )
            {
                self.conn.broken.store(true, Ordering::Relaxed);
            }
            return Poll::Ready(result);
        }
        // Start only when the consumer is waiting for network data. Between
        // successful reads the ZIP writer or disk may apply backpressure indefinitely.
        if self.watch.poll_stalled(cx) {
            self.conn.broken.store(true, Ordering::Relaxed);
            Poll::Ready(Err(std::io::Error::new(
                std::io::ErrorKind::TimedOut,
                "SFTP READ: less than 1 KiB of progress in 60s",
            )))
        } else {
            Poll::Pending
        }
    }
}

#[async_trait]
impl FileReader for SftpClient {
    async fn open_file(&self, path: &str) -> Result<Box<dyn AsyncRead + Unpin + Send>> {
        Ok(Box::new(self.open(path).await?))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fingerprint_normalization() {
        assert!(fingerprints_match(
            "SHA256:abcDEF123+/",
            "SHA256:abcDEF123+/"
        ));
        assert!(fingerprints_match("abcDEF123+/=", "SHA256:abcDEF123+/"));
        assert!(!fingerprints_match("SHA256:abc", "SHA256:abd"));
    }

    #[test]
    fn banner_parsing() {
        assert_eq!(
            banner_line(b"SSH-2.0-OpenSSH_9.6\r\n").as_deref(),
            Some("SSH-2.0-OpenSSH_9.6")
        );
        assert_eq!(
            banner_line(b"hello\r\nSSH-2.0-x\r\nrest").as_deref(),
            Some("SSH-2.0-x")
        );
        assert_eq!(banner_line(b"SSH-2.0-incompl"), None);
    }

    #[test]
    fn debug_hides_secrets() {
        let info = SftpConnInfo {
            host: "h".into(),
            port: 22,
            user: "u".into(),
            auth: SftpAuth::Password(SecretString::from("hunter2")),
            expected_host_key: None,
            jump: None,
        };
        assert!(!format!("{info:?}").contains("hunter2"));
    }

    #[tokio::test]
    async fn connection_refused_is_transient() {
        let info = SftpConnInfo {
            host: "127.0.0.1".into(),
            port: 1,
            user: "u".into(),
            auth: SftpAuth::Password(SecretString::from("p")),
            expected_host_key: None,
            jump: None,
        };
        let err = probe(&info).await.unwrap_err();
        assert!(err.is_transient(), "{err:?}");
    }

    #[tokio::test(start_paused = true)]
    async fn a_trickle_without_useful_progress_stalls() {
        let mut cx = Context::from_waker(std::task::Waker::noop());
        let mut watch = StallWatch::new();
        assert!(!watch.poll_stalled(&mut cx));
        // One byte every ten seconds: the server answers, but the copy does not advance.
        for _ in 0..5 {
            tokio::time::advance(Duration::from_secs(10)).await;
            watch.read(1);
            assert!(!watch.poll_stalled(&mut cx));
        }
        tokio::time::advance(Duration::from_secs(11)).await;
        watch.read(1);
        assert!(watch.poll_stalled(&mut cx));
    }

    #[tokio::test(start_paused = true)]
    async fn a_kibibyte_of_progress_restarts_the_window() {
        let mut cx = Context::from_waker(std::task::Waker::noop());
        let mut watch = StallWatch::new();
        assert!(!watch.poll_stalled(&mut cx));
        tokio::time::advance(Duration::from_secs(50)).await;
        watch.read(USEFUL_PROGRESS);
        assert!(!watch.poll_stalled(&mut cx));
        tokio::time::advance(Duration::from_secs(50)).await;
        watch.read(USEFUL_PROGRESS - 1);
        assert!(!watch.poll_stalled(&mut cx));
        tokio::time::advance(Duration::from_secs(11)).await;
        assert!(watch.poll_stalled(&mut cx));
    }

    #[tokio::test(start_paused = true)]
    async fn eof_clears_the_stall_window() {
        let mut cx = Context::from_waker(std::task::Waker::noop());
        let mut watch = StallWatch::new();
        assert!(!watch.poll_stalled(&mut cx));
        watch.read(0);
        tokio::time::advance(Duration::from_secs(120)).await;
        assert!(!watch.poll_stalled(&mut cx));
    }
}
