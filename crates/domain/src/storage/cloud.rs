//! Value objects of the cloud destinations (SDD §6.11, RF-36, wave 3-cloud): S3-compatible
//! object storage (Amazon S3, Cloudflare R2, Backblaze B2, Wasabi, MinIO) and WebDAV.
//! Validation only: the protocols live in the engines.

use std::fmt;

use crate::shared::DomainError;

/// Who serves an S3-compatible destination. It only changes the endpoint presets of the
/// wizard, the name shown next to the cloud icon and a few defaults (path-style for MinIO):
/// the protocol is always S3.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum S3Provider {
    Aws,
    CloudflareR2,
    BackblazeB2,
    Wasabi,
    Minio,
    Other,
}

impl S3Provider {
    pub const ALL: [Self; 6] = [
        Self::Aws,
        Self::CloudflareR2,
        Self::BackblazeB2,
        Self::Wasabi,
        Self::Minio,
        Self::Other,
    ];

    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Aws => "aws",
            Self::CloudflareR2 => "cloudflareR2",
            Self::BackblazeB2 => "backblazeB2",
            Self::Wasabi => "wasabi",
            Self::Minio => "minio",
            Self::Other => "other",
        }
    }

    pub fn parse(raw: &str) -> Result<Self, DomainError> {
        Self::ALL
            .into_iter()
            .find(|p| p.as_str() == raw)
            .ok_or_else(|| DomainError::invalid("s3_provider", format!("unknown '{raw}'")))
    }

    /// Amazon S3 derives its endpoint from the region; every other provider needs one.
    #[must_use]
    pub const fn needs_endpoint(self) -> bool {
        !matches!(self, Self::Aws)
    }
}

impl fmt::Display for S3Provider {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// An `https://` URL without credentials, query or fragment (an S3 endpoint, a WebDAV
/// collection). TLS is required (SDD §16): plain `http://` is only accepted for a loopback
/// host (`localhost`, `127.0.0.1`, `[::1]`), where nothing crosses the network (a MinIO on
/// this computer).
///
/// Normalised: lower-case scheme and host, no default port, no trailing `/`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct HttpsUrl {
    tls: bool,
    host: String,
    port: Option<u16>,
    /// `""` or `/a/b` (segments as typed; percent-encoding is the engine's job).
    path: String,
}

impl HttpsUrl {
    pub fn new(raw: impl AsRef<str>) -> Result<Self, DomainError> {
        let invalid = |reason: &str| DomainError::invalid("url", reason.to_owned());
        let raw = raw.as_ref().trim();
        if raw.len() > 1024 || raw.chars().any(|c| c.is_control() || c.is_whitespace()) {
            return Err(invalid("invalid characters or too long"));
        }
        let lower = raw.to_ascii_lowercase();
        let (tls, rest) = if lower.starts_with("https://") {
            (true, raw.get(8..).unwrap_or_default())
        } else if lower.starts_with("http://") {
            (false, raw.get(7..).unwrap_or_default())
        } else {
            return Err(invalid("must start with https://"));
        };
        if rest.contains(['?', '#']) {
            return Err(invalid("no query or fragment"));
        }
        let (authority, path) = rest.find('/').map_or((rest, ""), |i| rest.split_at(i));
        if authority.contains('@') {
            return Err(invalid("credentials do not go in the URL"));
        }
        let (host, port) = split_authority(authority).ok_or_else(|| invalid("invalid host"))?;
        let host = host.to_ascii_lowercase();
        if !valid_host(&host) {
            return Err(invalid("invalid host"));
        }
        if !tls && !is_loopback(&host) {
            return Err(invalid("TLS is required: use https://"));
        }
        let mut segments = Vec::new();
        for segment in path.split('/') {
            match segment {
                "" | "." => {}
                ".." => return Err(invalid("'..' segments are not allowed")),
                s => segments.push(s),
            }
        }
        let path = if segments.is_empty() {
            String::new()
        } else {
            format!("/{}", segments.join("/"))
        };
        let default = if tls { 443 } else { 80 };
        Ok(Self {
            tls,
            host,
            port: port.filter(|p| *p != default),
            path,
        })
    }

    /// `false` only for a loopback `http://` URL.
    #[must_use]
    pub const fn is_tls(&self) -> bool {
        self.tls
    }

    #[must_use]
    pub fn host(&self) -> &str {
        &self.host
    }

    /// The port to connect to (443 or 80 when not given).
    #[must_use]
    pub fn port(&self) -> u16 {
        self.port.unwrap_or(if self.tls { 443 } else { 80 })
    }

    /// `""` or `/a/b`.
    #[must_use]
    pub fn path(&self) -> &str {
        &self.path
    }
}

impl fmt::Display for HttpsUrl {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let scheme = if self.tls { "https" } else { "http" };
        write!(f, "{scheme}://{}", self.host)?;
        if let Some(port) = self.port {
            write!(f, ":{port}")?;
        }
        f.write_str(&self.path)
    }
}

fn split_authority(authority: &str) -> Option<(&str, Option<u16>)> {
    if let Some(rest) = authority.strip_prefix('[') {
        let end = rest.find(']')?;
        let host = authority.get(..end + 2)?;
        let after = rest.get(end + 1..)?;
        return match after.strip_prefix(':') {
            None if after.is_empty() => Some((host, None)),
            Some(port) => Some((host, Some(parse_port(port)?))),
            None => None,
        };
    }
    match authority.rsplit_once(':') {
        Some((host, port)) => Some((host, Some(parse_port(port)?))),
        None => Some((authority, None)),
    }
}

fn parse_port(raw: &str) -> Option<u16> {
    raw.parse::<u16>().ok().filter(|p| *p > 0)
}

fn valid_host(host: &str) -> bool {
    if let Some(inner) = host.strip_prefix('[').and_then(|h| h.strip_suffix(']')) {
        return !inner.is_empty() && inner.chars().all(|c| c.is_ascii_hexdigit() || c == ':');
    }
    !host.is_empty()
        && host.len() <= 253
        && host.split('.').all(|label| {
            !label.is_empty()
                && label.len() <= 63
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        })
}

/// `localhost`, `127.x.y.z` or `[::1]`.
#[must_use]
pub fn is_loopback(host: &str) -> bool {
    host == "localhost"
        || host == "[::1]"
        || host
            .strip_prefix("127.")
            .is_some_and(|rest| rest.split('.').count() == 3)
}

/// Name of an S3 bucket: 3..=63 characters, letters, digits, `.`, `-` and `_` (older AWS
/// buckets), starting and ending with a letter or a digit, without `..` and not an IPv4
/// address.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct BucketName(String);

impl BucketName {
    pub fn new(raw: impl AsRef<str>) -> Result<Self, DomainError> {
        let value = raw.as_ref().trim();
        let invalid = |reason: &str| DomainError::invalid("bucket", reason.to_owned());
        if !(3..=63).contains(&value.len()) {
            return Err(invalid("must be 3..=63 characters"));
        }
        if !value
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
        {
            return Err(invalid("only letters, digits, '.', '-' and '_'"));
        }
        let edges_ok = value
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphanumeric())
            && value
                .chars()
                .last()
                .is_some_and(|c| c.is_ascii_alphanumeric());
        if !edges_ok || value.contains("..") {
            return Err(invalid("must start and end with a letter or a digit"));
        }
        let ipv4 =
            value.split('.').count() == 4 && value.split('.').all(|p| p.parse::<u8>().is_ok());
        if ipv4 {
            return Err(invalid("must not be an IP address"));
        }
        Ok(Self(value.to_owned()))
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Virtual-hosted URLs (`bucket.endpoint`) only work with DNS-safe lower-case names
    /// without dots (a dot breaks the wildcard TLS certificate).
    #[must_use]
    pub fn dns_safe(&self) -> bool {
        self.0
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
    }
}

impl fmt::Display for BucketName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// Region of an S3 endpoint (`eu-west-1`, `auto` for Cloudflare R2, `eu-central-003` for
/// Backblaze B2): 1..=32 lower-case letters, digits and `-`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct S3Region(String);

impl S3Region {
    pub fn new(raw: impl AsRef<str>) -> Result<Self, DomainError> {
        let value = raw.as_ref().trim().to_ascii_lowercase();
        if value.is_empty()
            || value.len() > 32
            || !value.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
        {
            return Err(DomainError::invalid(
                "region",
                "1..=32 letters, digits and '-'",
            ));
        }
        Ok(Self(value))
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for S3Region {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// The access key id of S3 credentials (`AKIA…`). An identifier like a user name, kept in
/// the location; the **secret** key goes to the keychain (`SecretRef`).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct AccessKeyId(String);

impl AccessKeyId {
    pub fn new(raw: impl AsRef<str>) -> Result<Self, DomainError> {
        let value = raw.as_ref().trim();
        if value.is_empty()
            || value.len() > 128
            || value.chars().any(|c| c.is_control() || c.is_whitespace())
        {
            return Err(DomainError::invalid(
                "access_key",
                "1..=128 characters without spaces",
            ));
        }
        Ok(Self(value.to_owned()))
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for AccessKeyId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn urls_require_tls_except_on_loopback() {
        let u = HttpsUrl::new("HTTPS://Cloud.Example.com:443/remote.php/dav/files/jose/").unwrap();
        assert!(u.is_tls());
        assert_eq!(u.host(), "cloud.example.com");
        assert_eq!(u.port(), 443);
        assert_eq!(u.path(), "/remote.php/dav/files/jose");
        assert_eq!(
            u.to_string(),
            "https://cloud.example.com/remote.php/dav/files/jose"
        );
        let r2 = HttpsUrl::new("https://abc123.r2.cloudflarestorage.com").unwrap();
        assert_eq!(r2.path(), "");
        assert_eq!(r2.to_string(), "https://abc123.r2.cloudflarestorage.com");
        let minio = HttpsUrl::new("http://127.0.0.1:9000").unwrap();
        assert!(!minio.is_tls());
        assert_eq!(minio.port(), 9000);
        assert!(HttpsUrl::new("http://localhost:8080/dav").is_ok());
        assert!(HttpsUrl::new("http://[::1]:9000").is_ok());
        assert_eq!(HttpsUrl::new("https://[::1]:9000").unwrap().port(), 9000);
        for bad in [
            "http://nas.local/dav",
            "ftp://x",
            "https://user:pass@host",
            "https://host/a?x=1",
            "https://host/a/../b",
            "https:///path",
            "https://host:0",
            "https://host:99999",
            "https://-bad-.com",
            "https://host /x",
        ] {
            assert!(HttpsUrl::new(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn buckets_regions_and_keys() {
        assert!(BucketName::new("arka-backups").unwrap().dns_safe());
        assert!(!BucketName::new("my.bucket").unwrap().dns_safe());
        assert!(!BucketName::new("Legacy_Bucket").unwrap().dns_safe());
        for bad in [
            "ab",
            "-abc",
            "abc-",
            "a..b",
            "192.168.1.1",
            "a b c",
            &"a".repeat(64),
        ] {
            assert!(BucketName::new(bad).is_err(), "{bad}");
        }
        assert_eq!(S3Region::new("EU-West-1").unwrap().as_str(), "eu-west-1");
        assert!(S3Region::new("auto").is_ok());
        assert!(S3Region::new("").is_err());
        assert!(S3Region::new("eu west").is_err());
        assert!(AccessKeyId::new("AKIAIOSFODNN7EXAMPLE").is_ok());
        assert!(AccessKeyId::new("with space").is_err());
        for p in S3Provider::ALL {
            assert_eq!(S3Provider::parse(p.as_str()).unwrap(), p);
        }
        assert!(!S3Provider::Aws.needs_endpoint());
        assert!(S3Provider::Minio.needs_endpoint());
        assert!(is_loopback("127.0.0.1") && !is_loopback("127.0.0") && !is_loopback("10.0.0.1"));
    }
}
