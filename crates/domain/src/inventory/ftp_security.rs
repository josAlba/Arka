//! Security of an FTP connection.

/// Plain FTP or FTPS (explicit or implicit TLS).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum FtpSecurity {
    Plain,
    /// `AUTH TLS` on the control port (FTPS explicit).
    #[default]
    ExplicitTls,
    /// TLS from the first byte (FTPS implicit, usually port 990).
    ImplicitTls,
}

impl FtpSecurity {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Plain => "plain",
            Self::ExplicitTls => "explicit_tls",
            Self::ImplicitTls => "implicit_tls",
        }
    }
}
