//! FTP / FTPS file source and writer (`suppaftp`, tokio + rustls).
//!
//! - Plain FTP, explicit FTPS (`AUTH TLS` on the control port) and implicit FTPS (TLS from
//!   the first byte). Data connections are protected (`PROT P`) whenever TLS is used.
//! - Certificates (SDD §16): a certificate valid for a public CA and the host name is
//!   accepted. Any other (self-signed, private CA) is pinned by its SHA-256 fingerprint on
//!   first use, like an SSH host key: an unknown one is
//!   [`EngineError::UntrustedCertificate`] (the handshake is refused, so `USER`/`PASS` are
//!   never sent to it), a different one [`EngineError::HostKeyMismatch`].
//! - Binary transfers, passive mode with the NAT workaround (the data connection goes to the
//!   address of the control connection, not to the one in the `PASV` reply).
//! - Listing with `MLSD` when the server announces `MLST`, otherwise `LIST -a` (Unix and DOS
//!   formats). See [`listing`].
//! - One connection runs one transfer at a time: a reader returned by [`FtpClient::open`] owns
//!   its connection and hands it back (through a callback) once the file was read to the end.

mod fs;
mod listing;
mod tls;
mod write;

use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use secrecy::{ExposeSecret, SecretString};
use suppaftp::tokio::AsyncRustlsStream;
use suppaftp::tokio::{AsyncRustlsConnector, AsyncRustlsFtpStream, TransferStream};
use suppaftp::types::{FileType, Response};
use suppaftp::{FtpError, Status};
use tokio::io::{AsyncRead, ReadBuf};
use tokio::net::TcpStream;

use crate::common::{EngineError, Result};
use crate::files::{FileReader, ListOptions, Listing, RemoteEntry};

pub use listing::{parse_list_line, parse_mlsd_line};
pub use tls::fingerprint_der;
pub use write::FtpTemp;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(20);

/// Security of the connection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FtpTls {
    /// Plain FTP: credentials and data travel in clear (allowed, with a warning in the UI).
    None,
    /// `AUTH TLS` after connecting (FTPS explicit).
    Explicit,
    /// TLS from the first byte (FTPS implicit, usually port 990).
    Implicit,
}

/// Connection data. `Debug` does not show the password.
#[derive(Debug, Clone)]
pub struct FtpConnInfo {
    pub host: String,
    pub port: u16,
    pub user: String,
    pub password: SecretString,
    pub tls: FtpTls,
    /// Pinned certificate (`SHA256:…`) when it is not valid for a public CA. Without it, only
    /// a certificate valid for a public CA is accepted; any other is reported with its
    /// fingerprint (TOFU) before logging in.
    pub expected_cert: Option<String>,
}

pub use crate::tls_pin::CertInfo;

/// Result of [`probe`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FtpProbe {
    /// Connection + TLS + login.
    pub latency: Duration,
    /// Welcome message of the server (`220 …`).
    pub banner: String,
    pub cert: Option<CertInfo>,
}

pub(crate) type Stream = AsyncRustlsFtpStream;

/// Classifies an FTP error (`context` = path or operation).
pub(crate) fn map_ftp_err(err: FtpError, context: &str) -> EngineError {
    match err {
        FtpError::ConnectionError(e) => EngineError::from_io(&e, context),
        FtpError::SecureError(m) => EngineError::Tls(format!("{context}: {m}")),
        FtpError::UnexpectedResponse(r) => map_response(&r, context),
        FtpError::BadResponse => EngineError::Protocol(format!("{context}: malformed reply")),
        FtpError::InvalidAddress(e) => EngineError::Protocol(format!("{context}: {e}")),
        FtpError::DataConnectionAlreadyOpen => {
            EngineError::Internal(format!("{context}: data connection already open"))
        }
    }
}

fn map_response(r: &Response, context: &str) -> EngineError {
    let text = String::from_utf8_lossy(&r.body).trim().to_owned();
    let code = r.status.code();
    let msg = format!("{context}: {text}");
    let lower = text.to_lowercase();
    match code {
        530 | 430 | 332 => EngineError::Auth(msg),
        421 | 425 | 426 => EngineError::Network(msg),
        450..=452 => EngineError::Lock(msg),
        550 | 553 if lower.contains("permission") || lower.contains("denied") => {
            EngineError::PermissionDenied(msg)
        }
        550 => EngineError::NotFound(msg),
        552 => EngineError::DiskFull(msg),
        553 => EngineError::InvalidInput(msg),
        534 | 522 => EngineError::Tls(msg),
        _ => EngineError::Protocol(format!("{msg} ({code})")),
    }
}

/// A connected and logged-in FTP control connection.
pub struct FtpClient {
    stream: Stream,
    banner: String,
    cert: Option<CertInfo>,
    mlst: bool,
    mfmt: bool,
    /// `AVBL` (free space) announced in `FEAT` (draft-peterson-streamlined-ftp-command).
    avbl: bool,
}

impl std::fmt::Debug for FtpClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FtpClient")
            .field("banner", &self.banner)
            .field("cert", &self.cert)
            .field("mlst", &self.mlst)
            .finish_non_exhaustive()
    }
}

/// Connects, negotiates TLS, logs in and switches to binary transfers.
pub async fn connect(info: &FtpConnInfo) -> Result<FtpClient> {
    match tokio::time::timeout(CONNECT_TIMEOUT, connect_inner(info)).await {
        Ok(res) => res,
        Err(_) => Err(EngineError::Timeout(format!(
            "ftp connection to {}:{} not established after {}s",
            info.host,
            info.port,
            CONNECT_TIMEOUT.as_secs()
        ))),
    }
}

/// Connects, measures the latency and disconnects.
pub async fn probe(info: &FtpConnInfo) -> Result<FtpProbe> {
    let started = Instant::now();
    let client = connect(info).await?;
    let probe = FtpProbe {
        latency: started.elapsed(),
        banner: client.banner.clone(),
        cert: client.cert.clone(),
    };
    client.quit().await;
    Ok(probe)
}

async fn connect_inner(info: &FtpConnInfo) -> Result<FtpClient> {
    let addr = format!("{}:{}", info.host, info.port);
    tracing::debug!(host = %info.host, port = info.port, user = %info.user, tls = ?info.tls, "connecting via ftp");
    let seen = Arc::new(Mutex::new(None));
    let connector = || -> Result<AsyncRustlsConnector> {
        tls::connector(info.expected_cert.clone(), Arc::clone(&seen))
    };
    let tls_failure = |err: FtpError| -> EngineError {
        // A refused certificate is reported with its fingerprint (TOFU) or as a mismatch.
        let presented = seen.lock().ok().and_then(|s| s.clone());
        match (presented, &err) {
            (Some(cert), FtpError::SecureError(_)) if !cert.ca_valid => {
                match info.expected_cert.as_deref() {
                    Some(expected)
                        if !crate::sftp::fingerprints_match(expected, &cert.fingerprint) =>
                    {
                        EngineError::HostKeyMismatch {
                            expected: expected.to_owned(),
                            actual: cert.fingerprint,
                        }
                    }
                    _ => EngineError::UntrustedCertificate {
                        fingerprint: cert.fingerprint,
                    },
                }
            }
            _ => map_ftp_err(err, &addr),
        }
    };
    let mut stream: Stream = match info.tls {
        FtpTls::Implicit => {
            let mut stream =
                Stream::connect_secure_implicit(addr.as_str(), connector()?, &info.host)
                    .await
                    .map_err(tls_failure)?;
            // Implicit TLS protects the control connection; the data ones need `PROT P`.
            for command in ["PBSZ 0", "PROT P"] {
                stream
                    .custom_command(command, &[Status::CommandOk])
                    .await
                    .map_err(|e| map_ftp_err(e, command))?;
            }
            stream
        }
        FtpTls::None | FtpTls::Explicit => {
            let socket = TcpStream::connect(addr.as_str())
                .await
                .map_err(|e| EngineError::from_io(&e, &addr))?;
            let _ = socket.set_nodelay(true);
            let plain = Stream::connect_with_stream(socket)
                .await
                .map_err(|e| map_ftp_err(e, &addr))?;
            if info.tls == FtpTls::Explicit {
                plain
                    .into_secure(connector()?, &info.host)
                    .await
                    .map_err(tls_failure)?
            } else {
                plain
            }
        }
    };
    let banner = stream.get_welcome_msg().unwrap_or_default().to_owned();
    stream.set_passive_nat_workaround(true);
    stream
        .login(info.user.as_str(), info.password.expose_secret())
        .await
        .map_err(|e| match map_ftp_err(e, "ftp login") {
            EngineError::NotFound(m) | EngineError::Protocol(m) => EngineError::Auth(m),
            other => other,
        })?;
    stream
        .transfer_type(FileType::Binary)
        .await
        .map_err(|e| map_ftp_err(e, "TYPE I"))?;
    let features = stream.feat().await.unwrap_or_default();
    let has = |name: &str| features.keys().any(|k| k.eq_ignore_ascii_case(name));
    let mlst = has("MLST");
    let mfmt = has("MFMT");
    let avbl = has("AVBL");
    if has("UTF8") {
        let _ = stream.opts("UTF8", Some("ON")).await;
    }
    let cert = if info.tls == FtpTls::None {
        None
    } else {
        seen.lock().ok().and_then(|s| s.clone())
    };
    tracing::debug!(host = %info.host, mlst, mfmt, "ftp session ready");
    Ok(FtpClient {
        stream,
        banner,
        cert,
        mlst,
        mfmt,
        avbl,
    })
}

impl FtpClient {
    /// Welcome message of the server.
    #[must_use]
    pub fn banner(&self) -> &str {
        &self.banner
    }

    /// The certificate presented over TLS (`None` for plain FTP).
    #[must_use]
    pub const fn certificate(&self) -> Option<&CertInfo> {
        self.cert.as_ref()
    }

    /// Whether the server announced `AVBL` in `FEAT`.
    #[must_use]
    pub const fn supports_avbl(&self) -> bool {
        self.avbl
    }

    /// Free bytes for the user where `path` lives (`AVBL`, SDD §10.9); `~` is the login
    /// folder. `None` when the server does not announce it.
    pub async fn avbl(&mut self, path: &str) -> Result<Option<u64>> {
        if !self.avbl {
            return Ok(None);
        }
        let command = if path == "~" || path.is_empty() {
            "AVBL".to_owned()
        } else {
            if path.contains(['\r', '\n']) {
                return Err(EngineError::InvalidInput(format!("ftp path {path:?}")));
            }
            format!("AVBL {path}")
        };
        let response = self
            .stream
            .custom_command(command, &[Status::File])
            .await
            .map_err(|e| map_ftp_err(e, "AVBL"))?;
        Ok(parse_avbl(&String::from_utf8_lossy(&response.body)))
    }

    /// `NOOP`: whether the connection is still usable (pooled connections).
    pub async fn is_alive(&mut self) -> bool {
        self.stream.noop().await.is_ok()
    }

    /// Logs out (best-effort).
    pub async fn quit(mut self) {
        let _ = self.stream.quit().await;
    }

    /// Recursive listing of `root` with the filters (see [`listing`]).
    pub async fn list_detailed(
        &mut self,
        root: &str,
        include: &[String],
        exclude: &[String],
        opts: ListOptions,
    ) -> Result<Listing> {
        listing::list(self, root, include, exclude, opts, None, None).await
    }

    /// Like [`Self::list_detailed`], applying the ignore files of the tree (SDD §6.3.2).
    pub async fn list_ignoring(
        &mut self,
        root: &str,
        include: &[String],
        exclude: &[String],
        opts: ListOptions,
        ignore: Option<std::sync::Arc<dyn crate::files::IgnoreHook>>,
    ) -> Result<Listing> {
        self.list_walking(
            root,
            include,
            exclude,
            opts,
            crate::files::ListHooks::ignoring(ignore),
        )
        .await
    }

    /// Like [`Self::list_ignoring`], reporting what it finds to `hooks.progress` while it
    /// walks. One connection makes one transfer at a time: the folders are read one by one.
    pub async fn list_walking(
        &mut self,
        root: &str,
        include: &[String],
        exclude: &[String],
        opts: ListOptions,
        hooks: crate::files::ListHooks,
    ) -> Result<Listing> {
        listing::list(
            self,
            root,
            include,
            exclude,
            opts,
            hooks.ignore.as_deref(),
            hooks.progress.as_deref(),
        )
        .await
    }

    /// Like [`Self::list_detailed`], entries only.
    pub async fn list(
        &mut self,
        root: &str,
        include: &[String],
        exclude: &[String],
    ) -> Result<Vec<RemoteEntry>> {
        Ok(self
            .list_detailed(root, include, exclude, ListOptions::default())
            .await?
            .entries)
    }

    /// Opens `path` for reading. The reader owns the connection: `release` receives it back
    /// once the file was read to the end and the transfer completed (a reader dropped early
    /// closes the connection).
    pub async fn open(
        self,
        path: &str,
        release: Option<Box<dyn FnOnce(Self) + Send>>,
    ) -> Result<FtpReader> {
        self.open_at(path, 0, release).await
    }

    /// Like [`Self::open`], from byte `offset` (`REST`).
    pub async fn open_at(
        mut self,
        path: &str,
        offset: u64,
        release: Option<Box<dyn FnOnce(Self) + Send>>,
    ) -> Result<FtpReader> {
        if offset > 0 {
            let at = usize::try_from(offset)
                .map_err(|_| EngineError::InvalidInput(format!("offset {offset} too large")))?;
            if let Err(e) = self.stream.resume_transfer(at).await {
                let err = map_ftp_err(e, path);
                if let Some(release) = release {
                    release(self);
                }
                return Err(err);
            }
        }
        match self.stream.retr_as_stream(path).await {
            Ok(transfer) => Ok(FtpReader {
                transfer: Some(transfer),
                client: Some(self),
                release,
                eof: false,
            }),
            Err(e) => {
                let err = map_ftp_err(e, path);
                // `REST` is session state: a failed `RETR` would leave the next reader of
                // this pooled connection at the old offset (a silently truncated file).
                let reset = if offset > 0 {
                    self.stream.resume_transfer(0).await.is_ok()
                } else {
                    true
                };
                // The connection is still fine after a refused RETR (missing file…), but
                // only once its restart offset is back to zero.
                if let Some(release) = release
                    && reset
                    && !matches!(err, EngineError::Network(_) | EngineError::Timeout(_))
                {
                    release(self);
                }
                Err(err)
            }
        }
    }

    pub(crate) fn stream(&mut self) -> &mut Stream {
        &mut self.stream
    }

    pub(crate) const fn supports_mlst(&self) -> bool {
        self.mlst
    }

    pub(crate) const fn supports_mfmt(&self) -> bool {
        self.mfmt
    }
}

/// Streaming reader of a remote file (`AsyncRead`).
pub struct FtpReader {
    transfer: Option<TransferStream<AsyncRustlsStream>>,
    client: Option<FtpClient>,
    release: Option<Box<dyn FnOnce(FtpClient) + Send>>,
    eof: bool,
}

impl std::fmt::Debug for FtpReader {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FtpReader")
            .field("eof", &self.eof)
            .finish_non_exhaustive()
    }
}

impl AsyncRead for FtpReader {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        let Some(transfer) = self.transfer.as_mut() else {
            return Poll::Ready(Ok(()));
        };
        let before = buf.filled().len();
        let res = Pin::new(transfer).poll_read(cx, buf);
        if let Poll::Ready(Ok(())) = &res
            && buf.filled().len() == before
            && buf.remaining() > 0
        {
            self.eof = true;
        }
        res
    }
}

impl Drop for FtpReader {
    fn drop(&mut self) {
        let (Some(transfer), Some(client)) = (self.transfer.take(), self.client.take()) else {
            return;
        };
        match (self.eof, self.release.take()) {
            (true, Some(release)) => {
                // Read the completion reply, then the connection can serve the next file.
                if let Ok(rt) = tokio::runtime::Handle::try_current() {
                    rt.spawn(async move {
                        if transfer.finish().await.is_ok() {
                            release(client);
                        }
                    });
                }
            }
            _ => {
                // Aborted read: the connection is closed with the reader.
                drop(transfer);
                drop(client);
            }
        }
    }
}

/// A [`FileReader`] over one connection, for `copy_files_to_zip` (files one after another).
pub struct FtpFileReader {
    pool: Arc<Mutex<Option<FtpClient>>>,
    info: FtpConnInfo,
}

impl FtpFileReader {
    #[must_use]
    pub fn new(client: FtpClient, info: FtpConnInfo) -> Self {
        Self {
            pool: Arc::new(Mutex::new(Some(client))),
            info,
        }
    }

    /// The connection, once no reader holds it.
    pub fn into_client(self) -> Option<FtpClient> {
        self.pool.lock().ok().and_then(|mut p| p.take())
    }
}

#[async_trait]
impl FileReader for FtpFileReader {
    async fn open_file(&self, path: &str) -> Result<Box<dyn AsyncRead + Unpin + Send>> {
        let mut idle = None;
        // The previous reader hands its connection back right after its last byte.
        for _ in 0..200 {
            idle = self.pool.lock().ok().and_then(|mut p| p.take());
            if idle.is_some() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let client = match idle {
            Some(c) => c,
            None => connect(&self.info).await?,
        };
        let pool = Arc::clone(&self.pool);
        let release: Box<dyn FnOnce(FtpClient) + Send> = Box::new(move |c| {
            if let Ok(mut p) = pool.lock() {
                *p = Some(c);
            }
        });
        Ok(Box::new(client.open(path, Some(release)).await?))
    }
}

/// `/a/b` + `c` → `/a/b/c`.
pub(crate) fn join(dir: &str, name: &str) -> String {
    if dir.ends_with('/') {
        format!("{dir}{name}")
    } else {
        format!("{dir}/{name}")
    }
}

// --- Dates (UTC, without a date library) ----------------------------------------------------

/// Days since 1970-01-01 of a civil date (proleptic Gregorian).
pub(crate) const fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// Civil date of a day count since 1970-01-01.
pub(crate) const fn civil_from_days(z: i64) -> (i64, i64, i64) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (if m <= 2 { y + 1 } else { y }, m, d)
}

/// `YYYYMMDDHHMMSS[.sss]` (UTC, `MDTM`/`MLSD`) → seconds since the epoch.
pub(crate) fn parse_ftp_time(raw: &str) -> Option<i64> {
    let digits = raw.split('.').next()?;
    if digits.len() != 14 || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let n = |r: std::ops::Range<usize>| digits.get(r)?.parse::<i64>().ok();
    let days = days_from_civil(n(0..4)?, n(4..6)?, n(6..8)?);
    Some(days * 86_400 + n(8..10)? * 3600 + n(10..12)? * 60 + n(12..14)?)
}

/// Seconds since the epoch → `YYYYMMDDHHMMSS` (UTC, `MFMT`).
pub(crate) fn format_ftp_time(secs: i64) -> String {
    let (y, m, d) = civil_from_days(secs.div_euclid(86_400));
    let rem = secs.rem_euclid(86_400);
    format!(
        "{y:04}{m:02}{d:02}{:02}{:02}{:02}",
        rem / 3600,
        rem % 3600 / 60,
        rem % 60
    )
}

/// Modification time of a file (`MDTM`), seconds since the epoch.
pub(crate) async fn mdtm(client: &mut FtpClient, path: &str) -> Option<i64> {
    let t = client.stream().mdtm(path).await.ok()?;
    let days = days_from_civil(
        i64::from(t.year()),
        i64::from(t.month()),
        i64::from(t.day()),
    );
    Some(
        days * 86_400
            + i64::from(t.hour()) * 3600
            + i64::from(t.minute()) * 60
            + i64::from(t.second()),
    )
}

/// The bytes of an `AVBL` reply (`213 1234567`).
pub(crate) fn parse_avbl(body: &str) -> Option<u64> {
    let mut words = body.split_whitespace().peekable();
    // The reply code (`213`, or `213-` of a multi-line reply) is not the answer.
    if words.peek().is_some_and(|w| {
        w.len() >= 3 && w.as_bytes()[..3].iter().all(u8::is_ascii_digit) && w.len() <= 4
    }) {
        words.next();
    }
    words.find_map(|w| w.trim_end_matches('.').parse::<u64>().ok())
}

/// The status of a reply, for the commands sent with `custom_command`.
pub(crate) const OK_STATUSES: [Status; 4] = [
    Status::CommandOk,
    Status::RequestedFileActionOk,
    Status::File,
    Status::PathCreated,
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn avbl_replies_are_parsed() {
        assert_eq!(parse_avbl("213 1234567"), Some(1_234_567));
        assert_eq!(parse_avbl("213 1234567\r\n"), Some(1_234_567));
        assert_eq!(parse_avbl("213 bytes"), None);
    }

    #[test]
    fn ftp_times_round_trip() {
        assert_eq!(parse_ftp_time("19700101000000"), Some(0));
        assert_eq!(parse_ftp_time("20240229120000.123"), Some(1_709_208_000));
        assert_eq!(format_ftp_time(1_709_208_000), "20240229120000");
        assert_eq!(parse_ftp_time("2024"), None);
        for t in [0_i64, 951_782_400, 1_764_126_900, 4_102_444_799] {
            assert_eq!(parse_ftp_time(&format_ftp_time(t)), Some(t));
        }
    }

    #[test]
    fn replies_are_classified() {
        let r = |code: Status, body: &str| {
            map_response(
                &Response {
                    status: code,
                    body: body.as_bytes().to_vec(),
                },
                "x",
            )
        };
        assert!(matches!(
            r(Status::FileUnavailable, "550 No such file"),
            EngineError::NotFound(_)
        ));
        assert!(matches!(
            r(Status::FileUnavailable, "550 Permission denied."),
            EngineError::PermissionDenied(_)
        ));
        assert!(matches!(
            r(Status::NotLoggedIn, "530 Login incorrect."),
            EngineError::Auth(_)
        ));
        assert!(r(Status::NotAvailable, "421 Timeout.").is_transient());
    }

    #[test]
    fn debug_hides_the_password() {
        let info = FtpConnInfo {
            host: "h".into(),
            port: 21,
            user: "u".into(),
            password: SecretString::from("hunter2"),
            tls: FtpTls::Explicit,
            expected_cert: None,
        };
        assert!(!format!("{info:?}").contains("hunter2"));
    }

    #[tokio::test]
    async fn connection_refused_is_transient() {
        let info = FtpConnInfo {
            host: "127.0.0.1".into(),
            port: 1,
            user: "u".into(),
            password: SecretString::from("p"),
            tls: FtpTls::None,
            expected_cert: None,
        };
        assert!(probe(&info).await.unwrap_err().is_transient());
    }
}
