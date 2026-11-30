//! Tipos compartidos por todos los motores: cancelación, progreso y errores.

use std::io;

pub use tokio_util::sync::CancellationToken;

/// Instantánea de progreso de una operación de larga duración.
///
/// Los totales son opcionales porque no siempre se conocen de antemano
/// (por ejemplo, un `add_reader` sin tamaño o un volcado sin estimación).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Progress {
    pub bytes_done: u64,
    pub bytes_total: Option<u64>,
    pub items_done: u64,
    pub items_total: Option<u64>,
    pub current_item: Option<String>,
}

/// Receptor de progreso. Debe ser barato: se llama a menudo y desde hilos
/// distintos (incluidos los de `spawn_blocking`).
pub trait ProgressSink: Send + Sync {
    fn report(&self, p: Progress);
}

/// Sumidero que descarta todo el progreso.
#[derive(Debug, Clone, Copy, Default)]
pub struct NoProgress;

impl ProgressSink for NoProgress {
    fn report(&self, _p: Progress) {}
}

impl<F> ProgressSink for F
where
    F: Fn(Progress) + Send + Sync,
{
    fn report(&self, p: Progress) {
        self(p)
    }
}

/// Error de los motores, clasificado en transitorio o permanente (SDD §10.3).
#[derive(Debug, Clone, thiserror::Error)]
pub enum EngineError {
    /// La operación se canceló mediante el `CancellationToken`.
    #[error("operation cancelled")]
    Cancelled,

    // ---- Transitorios -------------------------------------------------
    /// Fallo de red: conexión rechazada, reiniciada o cerrada.
    #[error("network error: {0}")]
    Network(String),
    /// Se agotó un tiempo de espera.
    #[error("timeout: {0}")]
    Timeout(String),
    /// Bloqueo de la base de datos (lock wait timeout, deadlock, demasiadas conexiones).
    #[error("database lock: {0}")]
    Lock(String),

    // ---- Permanentes --------------------------------------------------
    /// Credenciales rechazadas.
    #[error("authentication failed: {0}")]
    Auth(String),
    /// Permisos insuficientes.
    #[error("permission denied: {0}")]
    PermissionDenied(String),
    /// Recurso inexistente (base de datos, tabla, ruta).
    #[error("not found: {0}")]
    NotFound(String),
    /// Disco lleno.
    #[error("disk full: {0}")]
    DiskFull(String),
    /// La huella de la host key SSH no coincide con la esperada (TOFU).
    #[error("host key mismatch: expected {expected}, got {actual}")]
    HostKeyMismatch { expected: String, actual: String },
    /// The SSH host key was never confirmed: the connection stopped right after the key
    /// exchange, **before** authenticating (TOFU like OpenSSH, SDD §16). The fingerprint is
    /// returned for the user to confirm; nothing secret was sent.
    #[error("unconfirmed host key {fingerprint}")]
    HostKeyUnconfirmed { fingerprint: String },
    /// The TLS certificate is neither valid for a public CA nor the pinned one, and no pin
    /// exists yet: it must be confirmed by the user (TOFU of FTPS, SDD §16).
    #[error("untrusted certificate {fingerprint}")]
    UntrustedCertificate { fingerprint: String },
    /// Error de TLS (handshake, certificado no válido).
    #[error("tls error: {0}")]
    Tls(String),
    /// Respuesta inesperada del servidor o del protocolo.
    #[error("protocol error: {0}")]
    Protocol(String),
    /// Fichero zip dañado (CRC, cabeceras o datos comprimidos).
    #[error("corrupt archive: {0}")]
    CorruptArchive(String),
    /// Parámetros no válidos.
    #[error("invalid input: {0}")]
    InvalidInput(String),
    /// The name is taken (a folder that exists, a rename over another file) or the file
    /// changed since it was read: nothing was written.
    #[error("already exists or changed: {0}")]
    AlreadyExists(String),
    /// Otro error de E/S local no clasificado.
    #[error("i/o error: {0}")]
    Io(String),
    /// Error interno (tarea bloqueante caída, canal roto...).
    #[error("internal error: {0}")]
    Internal(String),
}

pub type Result<T, E = EngineError> = std::result::Result<T, E>;

impl EngineError {
    /// Red, timeout o lock: merece la pena reintentar con backoff.
    pub fn is_transient(&self) -> bool {
        matches!(self, Self::Network(_) | Self::Timeout(_) | Self::Lock(_))
    }

    /// Auth, permisos, inexistente, disco lleno, etc.: no se reintenta.
    pub fn is_permanent(&self) -> bool {
        !self.is_transient() && !self.is_cancelled()
    }

    pub fn is_cancelled(&self) -> bool {
        matches!(self, Self::Cancelled)
    }

    /// Clasifica un `io::Error` con un contexto legible (ruta u operación).
    pub fn from_io(err: &io::Error, context: &str) -> Self {
        use io::ErrorKind as K;
        let msg = if context.is_empty() {
            err.to_string()
        } else {
            format!("{context}: {err}")
        };
        // Lecturas de un fichero SFTP: `russh-sftp` envuelve sus errores en `ErrorKind::Other`;
        // se clasifican como los demás errores SFTP (conexión perdida → transitorio, fichero
        // borrado → NotFound) en vez de acabar como `Io` (interno, sin reintento).
        if let Some(sftp) = err
            .get_ref()
            .and_then(|e| e.downcast_ref::<russh_sftp::client::error::Error>())
        {
            return crate::sftp::map_sftp_error(sftp, context);
        }
        // ENOSPC (28) y EDQUOT (69 en macOS, 122 en Linux).
        #[cfg(unix)]
        if matches!(err.raw_os_error(), Some(28) | Some(69) | Some(122)) {
            return Self::DiskFull(msg);
        }
        #[cfg(windows)]
        match err.raw_os_error() {
            // ERROR_HANDLE_DISK_FULL, ERROR_DISK_FULL, ERROR_DISK_QUOTA_EXCEEDED.
            Some(39) | Some(112) | Some(1295) => return Self::DiskFull(msg),
            // ERROR_SHARING_VIOLATION y ERROR_LOCK_VIOLATION: otro proceso tiene el fichero
            // abierto en exclusiva. Para la copia es como no tener permiso de lectura.
            Some(32) | Some(33) => return Self::PermissionDenied(msg),
            _ => {}
        }
        match err.kind() {
            K::NotFound => Self::NotFound(msg),
            K::PermissionDenied => Self::PermissionDenied(msg),
            K::TimedOut => Self::Timeout(msg),
            K::StorageFull | K::QuotaExceeded => Self::DiskFull(msg),
            K::ConnectionRefused
            | K::ConnectionReset
            | K::ConnectionAborted
            | K::NotConnected
            | K::BrokenPipe
            | K::UnexpectedEof
            | K::HostUnreachable
            | K::NetworkUnreachable
            | K::NetworkDown
            | K::AddrNotAvailable => Self::Network(msg),
            K::InvalidInput => Self::InvalidInput(msg),
            K::AlreadyExists => Self::AlreadyExists(msg),
            _ => Self::Io(msg),
        }
    }
}

impl From<io::Error> for EngineError {
    fn from(err: io::Error) -> Self {
        Self::from_io(&err, "")
    }
}

impl From<tokio::task::JoinError> for EngineError {
    fn from(err: tokio::task::JoinError) -> Self {
        if err.is_cancelled() {
            Self::Cancelled
        } else {
            Self::Internal(format!("blocking task failed: {err}"))
        }
    }
}

/// Devuelve `Err(Cancelled)` si el token está cancelado.
pub(crate) fn check_cancelled(cancel: &CancellationToken) -> Result<()> {
    if cancel.is_cancelled() {
        Err(EngineError::Cancelled)
    } else {
        Ok(())
    }
}

/// Codifica bytes en hexadecimal en minúsculas.
pub(crate) fn to_hex(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        out.push(HEX[usize::from(b >> 4)] as char);
        out.push(HEX[usize::from(b & 0x0f)] as char);
    }
    out
}

#[cfg(test)]
mod tests {
    #[test]
    fn sftp_read_errors_keep_their_meaning() {
        use russh_sftp::client::error::Error as SftpError;
        use russh_sftp::protocol::{Status, StatusCode};

        let lost = io::Error::from(SftpError::IO("connection closed".into()));
        assert!(EngineError::from_io(&lost, "f").is_transient());
        let gone = io::Error::from(SftpError::Status(Status {
            id: 1,
            status_code: StatusCode::NoSuchFile,
            error_message: "no such file".into(),
            language_tag: "en".into(),
        }));
        assert!(matches!(
            EngineError::from_io(&gone, "f"),
            EngineError::NotFound(_)
        ));
    }

    use super::*;

    #[test]
    fn classifies_io_errors() {
        let e = EngineError::from(io::Error::from(io::ErrorKind::ConnectionReset));
        assert!(e.is_transient());
        let e = EngineError::from(io::Error::from(io::ErrorKind::NotFound));
        assert!(e.is_permanent());
        assert!(matches!(e, EngineError::NotFound(_)));
        // ENOSPC on Unix, ERROR_DISK_FULL on Windows.
        let disk_full = if cfg!(windows) { 112 } else { 28 };
        let e = EngineError::from(io::Error::from_raw_os_error(disk_full));
        assert!(matches!(e, EngineError::DiskFull(_)));
        assert!(e.is_permanent());
        #[cfg(windows)]
        {
            // A file another process keeps open in exclusive mode.
            let e = EngineError::from(io::Error::from_raw_os_error(32));
            assert!(matches!(e, EngineError::PermissionDenied(_)));
        }
        assert!(!EngineError::Cancelled.is_transient());
        assert!(!EngineError::Cancelled.is_permanent());
        assert!(EngineError::Lock("x".into()).is_transient());
    }

    #[test]
    fn hex_encoding() {
        assert_eq!(to_hex(&[0x00, 0xff, 0x10, 0xab]), "00ff10ab");
        assert_eq!(to_hex(&[]), "");
    }

    #[test]
    fn closures_are_progress_sinks() {
        let seen = std::sync::Mutex::new(0u64);
        let sink = |p: Progress| {
            if let Ok(mut s) = seen.lock() {
                *s = p.bytes_done;
            }
        };
        sink.report(Progress {
            bytes_done: 42,
            ..Progress::default()
        });
        assert_eq!(*seen.lock().unwrap(), 42);
    }
}
