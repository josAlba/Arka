//! Classification of everything that can stop an attempt (SDD §10.3).

use arka_domain::DomainError;
use arka_domain::execution::{ErrorCode, RunError, RunErrorKind};
use arka_domain::shared::ByteSize;

use crate::error::AppError;
use crate::format::{self, SECRET_STORE};
use crate::ports::{
    ArchiveError, ConnectorError, ConnectorErrorKind, RepoError, SecretError, StoreError,
};

/// Why an attempt stopped.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Failure {
    /// The cancellation token was observed.
    Cancelled,
    /// A classified error (transient → retry, permanent → fail).
    Run(RunError),
    /// A bug or a persistence failure: the run cannot continue normally.
    Internal(AppError),
}

/// Builds a code known to be valid.
pub(crate) fn code(raw: &str) -> ErrorCode {
    ErrorCode::new(raw).unwrap_or_else(|_| RunError::cancelled().code().clone())
}

fn permanent(c: &str, message: impl Into<String>) -> Failure {
    Failure::Run(RunError::permanent(code(c), message))
}

/// "Sin espacio en el repositorio: faltan ~3,1 GB → Revisar retención".
pub(crate) fn insufficient_space(missing: ByteSize) -> Failure {
    permanent(
        "InsufficientSpace",
        format!(
            "Sin espacio en el repositorio: faltan ~{} → Revisar retención",
            format::bytes(missing)
        ),
    )
}

impl From<ConnectorError> for Failure {
    fn from(e: ConnectorError) -> Self {
        use ConnectorErrorKind as K;
        let message = match e.kind {
            K::Cancelled => return Self::Cancelled,
            K::Network => format!("Error de red: {}", e.message),
            K::Timeout => format!("Tiempo de espera agotado: {}", e.message),
            K::Lock => format!("La base de datos está bloqueada: {}", e.message),
            K::Auth => format!(
                "Credenciales rechazadas → Revisar el acceso ({})",
                e.message
            ),
            K::PermissionDenied => format!("Permiso denegado: {}", e.message),
            K::NotFound => format!("No existe: {}", e.message),
            K::HostKeyMismatch => {
                "La huella SSH del servidor ha cambiado → Comprobar el servidor".to_owned()
            }
            K::HostKeyUnknown => {
                "Huella SSH sin confirmar → Probar el acceso y confirmar la huella".to_owned()
            }
            K::DiskFull => format!("Disco lleno: {}", e.message),
            K::Unsupported => format!("Acceso no soportado: {}", e.message),
            K::Conflict => format!("El destino ha cambiado: {}", e.message),
            K::Tls | K::Protocol | K::InvalidInput | K::Internal => e.message.clone(),
        };
        let kind = if e.is_transient() {
            RunErrorKind::Transient
        } else {
            RunErrorKind::Permanent
        };
        Self::Run(RunError::new(kind, code(e.kind.code()), message))
    }
}

impl From<StoreError> for Failure {
    fn from(e: StoreError) -> Self {
        match e {
            StoreError::Unavailable(m) => permanent(
                "RepositoryUnavailable",
                format!("Disco no conectado: el repositorio no está disponible ({m})"),
            ),
            StoreError::DiskFull(m) => permanent(
                "DiskFull",
                format!("Sin espacio en el repositorio ({m}) → Revisar retención"),
            ),
            StoreError::NotFound(m) => permanent("StorageNotFound", format!("No existe: {m}")),
            StoreError::Io(m) => permanent("StorageIo", format!("Error de disco: {m}")),
            StoreError::TooLarge(m) => permanent("FileTooLarge", m),
            StoreError::Denied(m) => permanent(
                "AccessDenied",
                format!("El destino rechazó el acceso → Revisar el destino ({m})"),
            ),
            StoreError::Locked(_) => permanent(
                "DestinationLocked",
                "La copia está cifrada y su destino está bloqueado → Desbloquéalo con su \
                 contraseña"
                    .to_owned(),
            ),
        }
    }
}

impl From<ArchiveError> for Failure {
    fn from(e: ArchiveError) -> Self {
        match e {
            ArchiveError::Cancelled => Self::Cancelled,
            ArchiveError::Source(source) => source.into(),
            ArchiveError::Corrupt(m) => permanent(
                "VerificationFailed",
                format!("La verificación del zip falló: {m}"),
            ),
            ArchiveError::DiskFull(m) => permanent(
                "DiskFull",
                format!("Sin espacio en el repositorio ({m}) → Revisar retención"),
            ),
            ArchiveError::Io(m) => permanent("ArchiveIo", format!("Error al escribir el zip: {m}")),
            ArchiveError::Locked(id) => StoreError::Locked(id).into(),
        }
    }
}

impl From<crate::ports::IndexError> for Failure {
    fn from(e: crate::ports::IndexError) -> Self {
        permanent(
            "IndexFailed",
            format!("No se pudo escribir el índice de la versión: {e}"),
        )
    }
}

impl From<SecretError> for Failure {
    fn from(e: SecretError) -> Self {
        match e {
            SecretError::NotFound(r) => permanent(
                "SecretMissing",
                format!("Falta la contraseña en el {SECRET_STORE} ({r}) → Editar el servidor"),
            ),
            SecretError::Unavailable(m) => permanent(
                "KeychainUnavailable",
                format!("No se puede abrir el {SECRET_STORE}: {m}"),
            ),
        }
    }
}

impl From<std::io::Error> for Failure {
    fn from(e: std::io::Error) -> Self {
        if e.kind() == std::io::ErrorKind::StorageFull {
            permanent(
                "DiskFull",
                format!("Sin espacio para el staging ({e}) → Revisar ajustes"),
            )
        } else {
            permanent("StagingIo", format!("Error en el staging: {e}"))
        }
    }
}

impl From<AppError> for Failure {
    fn from(e: AppError) -> Self {
        Self::Internal(e)
    }
}

impl From<DomainError> for Failure {
    fn from(e: DomainError) -> Self {
        Self::Internal(e.into())
    }
}

impl From<RepoError> for Failure {
    fn from(e: RepoError) -> Self {
        Self::Internal(e.into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run_error(f: Failure) -> RunError {
        match f {
            Failure::Run(e) => e,
            other => panic!("expected a run error, got {other:?}"),
        }
    }

    #[test]
    fn connector_errors_are_classified() {
        let e = run_error(ConnectorError::new(ConnectorErrorKind::Timeout, "10 s").into());
        assert!(e.is_transient());
        assert_eq!(e.code().as_str(), "Timeout");
        let e = run_error(ConnectorError::new(ConnectorErrorKind::Auth, "denied").into());
        assert_eq!(e.kind(), RunErrorKind::Permanent);
        assert_eq!(e.code().as_str(), "AuthFailed");
        assert_eq!(
            Failure::from(ConnectorError::cancelled()),
            Failure::Cancelled
        );
    }

    #[test]
    fn storage_errors_are_permanent_and_actionable() {
        let e = run_error(StoreError::Unavailable("/Volumes/SSD".into()).into());
        assert_eq!(e.code().as_str(), "RepositoryUnavailable");
        assert!(e.message().starts_with("Disco no conectado"));
        let e = run_error(insufficient_space(ByteSize::new(3_100_000_000)));
        assert_eq!(
            e.message(),
            "Sin espacio en el repositorio: faltan ~3,1 GB → Revisar retención"
        );
        let e = run_error(ArchiveError::Corrupt("crc".into()).into());
        assert_eq!(e.code().as_str(), "VerificationFailed");
        assert_eq!(Failure::from(ArchiveError::Cancelled), Failure::Cancelled);
    }
}
