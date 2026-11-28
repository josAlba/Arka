//! Conexión a MySQL/MariaDB: opciones, TLS y clasificación de errores.

use std::sync::Once;
use std::time::Duration;

use mysql_async::prelude::Queryable;
use mysql_async::{Conn, Opts, OptsBuilder, SslOpts};
use secrecy::{ExposeSecret, SecretString};

use crate::common::{EngineError, Result};

/// Tiempo máximo para establecer la conexión (TCP + TLS + autenticación).
pub(crate) const CONNECT_TIMEOUT: Duration = Duration::from_secs(20);

/// Modo TLS de la conexión a la BD (SDD §16).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum TlsMode {
    /// Sin TLS.
    Disabled,
    /// TLS si el servidor lo ofrece (sin validar el certificado); si no, en claro.
    #[default]
    Preferred,
    /// TLS obligatorio, sin validar el certificado.
    Required,
    /// TLS obligatorio validando la cadena del certificado (raíces de webpki),
    /// pero no el nombre del host.
    VerifyCa,
    /// TLS obligatorio validando cadena y nombre del host.
    VerifyFull,
}

/// Datos de conexión. La contraseña vive en un `SecretString` y nunca se
/// imprime (su `Debug` está redactado).
#[derive(Debug, Clone)]
pub struct MySqlConnInfo {
    pub host: String,
    pub port: u16,
    pub user: String,
    pub password: SecretString,
    /// BD por defecto de la sesión (solo se usa en `probe`/`list_databases`).
    pub database: Option<String>,
    pub tls: TlsMode,
}

impl MySqlConnInfo {
    pub fn new(
        host: impl Into<String>,
        port: u16,
        user: impl Into<String>,
        password: SecretString,
    ) -> Self {
        Self {
            host: host.into(),
            port,
            user: user.into(),
            password,
            database: None,
            tls: TlsMode::default(),
        }
    }
}

fn ensure_crypto_provider() {
    static INIT: Once = Once::new();
    INIT.call_once(|| {
        // Si la aplicación ya instaló otro proveedor, se respeta.
        let _ = rustls::crypto::ring::default_provider().install_default();
    });
}

fn ssl_opts(mode: TlsMode) -> Option<SslOpts> {
    match mode {
        TlsMode::Disabled => None,
        TlsMode::Preferred | TlsMode::Required => Some(
            SslOpts::default()
                .with_danger_accept_invalid_certs(true)
                .with_danger_skip_domain_validation(true),
        ),
        TlsMode::VerifyCa => Some(SslOpts::default().with_danger_skip_domain_validation(true)),
        TlsMode::VerifyFull => Some(SslOpts::default()),
    }
}

pub(crate) fn build_opts(info: &MySqlConnInfo, db: Option<&str>, ssl: Option<SslOpts>) -> Opts {
    OptsBuilder::default()
        .ip_or_hostname(info.host.clone())
        .tcp_port(info.port)
        .user(Some(info.user.clone()))
        .pass(Some(info.password.expose_secret().to_owned()))
        .db_name(db.map(str::to_owned))
        .prefer_socket(false)
        .stmt_cache_size(0)
        .tcp_keepalive(Some(Duration::from_secs(30)))
        .ssl_opts(ssl)
        .into()
}

async fn connect_with(opts: Opts) -> Result<Conn> {
    match tokio::time::timeout(CONNECT_TIMEOUT, Conn::new(opts)).await {
        Ok(res) => res.map_err(map_err),
        Err(_) => Err(EngineError::Timeout(format!(
            "connection not established after {}s",
            CONNECT_TIMEOUT.as_secs()
        ))),
    }
}

/// Abre una conexión respetando el modo TLS. Devuelve también las opciones
/// efectivas (para poder abrir una conexión auxiliar, p. ej. para `KILL`).
pub(crate) async fn connect(info: &MySqlConnInfo, db: Option<&str>) -> Result<(Conn, Opts)> {
    ensure_crypto_provider();
    let opts = build_opts(info, db, ssl_opts(info.tls));
    tracing::debug!(host = %info.host, port = info.port, user = %info.user, tls = ?info.tls, "connecting to mysql");
    match connect_with(opts.clone()).await {
        Ok(conn) => Ok((conn, opts)),
        Err(EngineError::Tls(msg)) if info.tls == TlsMode::Preferred => {
            tracing::warn!(host = %info.host, "server does not offer TLS, falling back to plaintext: {msg}");
            let plain = build_opts(info, db, None);
            let conn = connect_with(plain.clone()).await?;
            Ok((conn, plain))
        }
        Err(e) => Err(e),
    }
}

/// Mata (best-effort) la conexión `id` desde una conexión auxiliar. Se usa al
/// cancelar o abortar un volcado, para no tener que drenar el resto del
/// `SELECT` en curso.
pub(crate) async fn kill_connection(opts: &Opts, id: u32) {
    let fut = async {
        let mut aux = Conn::new(opts.clone()).await?;
        aux.query_drop(format!("KILL {id}")).await?;
        aux.disconnect().await
    };
    match tokio::time::timeout(Duration::from_secs(5), fut).await {
        Ok(Ok(())) => tracing::debug!(connection_id = id, "mysql connection killed"),
        Ok(Err(e)) => tracing::debug!(connection_id = id, "could not kill mysql connection: {e}"),
        Err(_) => tracing::debug!(connection_id = id, "timeout killing mysql connection"),
    }
}

/// Clasifica un error de `mysql_async` (SDD §10.3).
pub(crate) fn map_err(err: mysql_async::Error) -> EngineError {
    use mysql_async::{DriverError, Error, IoError};
    match err {
        Error::Server(se) => {
            let msg = format!("{} ({})", se.message, se.code);
            match se.code {
                1045 | 1698 | 1251 => EngineError::Auth(msg),
                1044 | 1142 | 1143 | 1227 | 1370 | 1449 => EngineError::PermissionDenied(msg),
                1049 | 1146 | 1305 | 1356 => EngineError::NotFound(msg),
                1205 | 1213 | 1412 | 1040 | 1203 | 1226 | 1615 => EngineError::Lock(msg),
                // 1153 (ER_NET_PACKET_TOO_LARGE) is `max_allowed_packet`: retrying never helps.
                1153 => EngineError::Protocol(msg),
                1053 | 1077 | 1152 | 1158..=1161 | 1927 | 2006 | 2013 => EngineError::Network(msg),
                3024 | 1969 => EngineError::Timeout(msg),
                _ => EngineError::Protocol(msg),
            }
        }
        Error::Io(IoError::Io(e)) => EngineError::from_io(&e, "mysql"),
        Error::Io(IoError::Tls(e)) => EngineError::Tls(e.to_string()),
        Error::Driver(DriverError::NoClientSslFlagFromServer) => {
            EngineError::Tls("server does not support TLS".to_owned())
        }
        Error::Driver(DriverError::ConnectionClosed) => {
            EngineError::Network("connection closed".to_owned())
        }
        Error::Driver(DriverError::PacketTooLarge) => {
            EngineError::Protocol("packet too large (max_allowed_packet)".to_owned())
        }
        Error::Driver(e) => EngineError::Protocol(e.to_string()),
        Error::Url(e) => EngineError::InvalidInput(e.to_string()),
        Error::Other(e) => EngineError::Protocol(e.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn debug_does_not_leak_password() {
        let info = MySqlConnInfo::new("db", 3306, "app", SecretString::from("hunter2"));
        let dbg = format!("{info:?}");
        assert!(!dbg.contains("hunter2"), "{dbg}");
    }

    #[test]
    fn server_errors_are_classified() {
        let mk = |code| {
            map_err(mysql_async::Error::Server(mysql_async::ServerError {
                code,
                message: "x".into(),
                state: "HY000".into(),
            }))
        };
        assert!(matches!(mk(1045), EngineError::Auth(_)));
        assert!(matches!(mk(1049), EngineError::NotFound(_)));
        assert!(matches!(mk(1044), EngineError::PermissionDenied(_)));
        assert!(mk(1213).is_transient());
        assert!(mk(1205).is_transient());
        assert!(mk(2013).is_transient());
        assert!(mk(1064).is_permanent());
        assert!(
            mk(1153).is_permanent(),
            "max_allowed_packet is not transient"
        );
    }
}
