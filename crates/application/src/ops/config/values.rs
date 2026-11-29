//! The words of the XML for the enums of the domain (camelCase, stable across versions) and
//! small parsers of attribute values.

use arka_domain::DomainError;
use arka_domain::inventory::{AccessKind, FtpSecurity, MonitoringMode, TlsMode};
use arka_domain::tasks::{CompressionMethod, HookFailurePolicy, MisfirePolicy, SourceKind};

pub(crate) fn invalid(field: &'static str, reason: impl Into<String>) -> DomainError {
    DomainError::InvalidValue {
        field,
        reason: reason.into(),
    }
}

/// A required attribute.
pub(crate) fn required<'a>(
    field: &'static str,
    raw: Option<&'a String>,
) -> Result<&'a str, DomainError> {
    raw.map(String::as_str)
        .filter(|v| !v.trim().is_empty())
        .ok_or_else(|| invalid(field, "is required"))
}

pub(crate) fn number<T: std::str::FromStr>(
    field: &'static str,
    raw: Option<&String>,
) -> Result<Option<T>, DomainError> {
    raw.map(|v| {
        v.trim()
            .parse::<T>()
            .map_err(|_| invalid(field, format!("'{v}' is not a valid number")))
    })
    .transpose()
}

pub(crate) fn boolean(
    field: &'static str,
    raw: Option<&String>,
) -> Result<Option<bool>, DomainError> {
    raw.map(|v| match v.trim() {
        "true" | "1" => Ok(true),
        "false" | "0" => Ok(false),
        other => Err(invalid(field, format!("'{other}' is not true or false"))),
    })
    .transpose()
}

#[must_use]
pub(crate) const fn yes_no(value: bool) -> &'static str {
    if value { "true" } else { "false" }
}

pub(crate) const fn access_kind(kind: AccessKind) -> &'static str {
    kind.as_str()
}

pub(crate) fn parse_access_kind(raw: &str) -> Result<AccessKind, DomainError> {
    AccessKind::ALL
        .into_iter()
        .find(|k| k.as_str() == raw.trim())
        .ok_or_else(|| invalid("access", format!("unknown access '{raw}'")))
}

pub(crate) const fn tls(mode: TlsMode) -> &'static str {
    match mode {
        TlsMode::Disabled => "disabled",
        TlsMode::Preferred => "preferred",
        TlsMode::Required => "required",
        TlsMode::VerifyIdentity => "verifyIdentity",
    }
}

pub(crate) fn parse_tls(raw: Option<&String>) -> Result<TlsMode, DomainError> {
    Ok(match raw.map(|r| r.trim()) {
        None | Some("preferred") => TlsMode::Preferred,
        Some("disabled") => TlsMode::Disabled,
        Some("required") => TlsMode::Required,
        Some("verifyIdentity") => TlsMode::VerifyIdentity,
        Some(other) => return Err(invalid("tls", format!("unknown TLS mode '{other}'"))),
    })
}

pub(crate) const fn ftp_security(security: FtpSecurity) -> &'static str {
    match security {
        FtpSecurity::Plain => "plain",
        FtpSecurity::ExplicitTls => "explicitTls",
        FtpSecurity::ImplicitTls => "implicitTls",
    }
}

pub(crate) fn parse_ftp_security(raw: Option<&String>) -> Result<FtpSecurity, DomainError> {
    Ok(match raw.map(|r| r.trim()) {
        None | Some("explicitTls") => FtpSecurity::ExplicitTls,
        Some("plain") => FtpSecurity::Plain,
        Some("implicitTls") => FtpSecurity::ImplicitTls,
        Some(other) => {
            return Err(invalid(
                "security",
                format!("unknown FTP security '{other}'"),
            ));
        }
    })
}

pub(crate) fn parse_monitoring(raw: Option<&String>) -> Result<MonitoringMode, DomainError> {
    raw.map_or(Ok(MonitoringMode::default()), |r| {
        MonitoringMode::parse(r.trim())
    })
}

pub(crate) const fn misfire(policy: MisfirePolicy) -> &'static str {
    match policy {
        MisfirePolicy::RunOnce => "runOnce",
        MisfirePolicy::Skip => "skip",
    }
}

pub(crate) fn parse_misfire(raw: Option<&String>) -> Result<MisfirePolicy, DomainError> {
    Ok(match raw.map(|r| r.trim()) {
        None | Some("runOnce") => MisfirePolicy::RunOnce,
        Some("skip") => MisfirePolicy::Skip,
        Some(other) => return Err(invalid("misfire", format!("unknown policy '{other}'"))),
    })
}

pub(crate) const fn compression(method: CompressionMethod) -> &'static str {
    match method {
        CompressionMethod::Deflate => "deflate",
        CompressionMethod::Zstd => "zstd",
    }
}

pub(crate) fn parse_compression(
    raw: Option<&String>,
) -> Result<Option<CompressionMethod>, DomainError> {
    raw.map(|r| match r.trim() {
        "deflate" => Ok(CompressionMethod::Deflate),
        "zstd" => Ok(CompressionMethod::Zstd),
        other => Err(invalid("compression", format!("unknown method '{other}'"))),
    })
    .transpose()
}

pub(crate) const fn source_kind(kind: SourceKind) -> &'static str {
    match kind {
        SourceKind::Database => "database",
        SourceKind::Files => "files",
    }
}

pub(crate) const fn hook_failure(policy: HookFailurePolicy) -> &'static str {
    match policy {
        HookFailurePolicy::AbortRun => "abortRun",
        HookFailurePolicy::WarnAndContinue => "warnAndContinue",
    }
}

pub(crate) fn parse_hook_failure(raw: Option<&String>) -> Result<HookFailurePolicy, DomainError> {
    Ok(match raw.map(|r| r.trim()) {
        None => HookFailurePolicy::default(),
        Some("abortRun") => HookFailurePolicy::AbortRun,
        Some("warnAndContinue") => HookFailurePolicy::WarnAndContinue,
        Some(other) => {
            return Err(invalid("on-failure", format!("unknown policy '{other}'")));
        }
    })
}

/// The Spanish reason of an invalid item, for the preview.
pub(crate) fn reason(error: &DomainError) -> String {
    match error {
        DomainError::InvalidValue { field, reason } => {
            format!("Valor no válido en «{field}»: {reason}")
        }
        other => other.to_string(),
    }
}
