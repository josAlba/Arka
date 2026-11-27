//! TLS mode of a database connection.

/// How a database connection negotiates TLS.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum TlsMode {
    Disabled,
    /// Use TLS when the server offers it.
    #[default]
    Preferred,
    /// TLS is mandatory but the certificate is not verified.
    Required,
    /// TLS is mandatory and the certificate and host name are verified.
    VerifyIdentity,
}

impl TlsMode {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Disabled => "disabled",
            Self::Preferred => "preferred",
            Self::Required => "required",
            Self::VerifyIdentity => "verify_identity",
        }
    }
}
