//! The URL of the webhook: validated, and shown without its secrets.

use arka_domain::DomainError;
use secrecy::{ExposeSecret, SecretString};

/// Keychain entry of the webhook URL (it often carries a token).
pub const WEBHOOK_SECRET: &str = "arka/settings/webhook-url";

const MAX_LEN: usize = 2048;

/// An `http(s)://host[:port]/path?query` URL. The value stays secret; only
/// [`WebhookUrl::display`] (scheme and host) is shown or stored in the settings.
pub struct WebhookUrl {
    url: SecretString,
    display: String,
}

impl std::fmt::Debug for WebhookUrl {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WebhookUrl")
            .field("display", &self.display)
            .finish_non_exhaustive()
    }
}

/// A host no webhook has a reason to reach: link-local (the metadata service of a cloud
/// machine), multicast, broadcast or "any". This computer and the local network are fine: the
/// user types the URL, and ntfy, Home Assistant or n8n usually live there.
fn forbidden_host(host: &str) -> bool {
    let Ok(ip) = host.trim_end_matches('.').parse::<std::net::IpAddr>() else {
        return false;
    };
    match ip {
        std::net::IpAddr::V4(v4) => {
            v4.is_link_local() || v4.is_multicast() || v4.is_broadcast() || v4.octets()[0] == 0
        }
        std::net::IpAddr::V6(v6) => {
            if let Some(v4) = v6.to_ipv4_mapped() {
                return forbidden_host(&v4.to_string());
            }
            v6.is_unspecified() || v6.is_multicast() || (v6.segments()[0] & 0xffc0) == 0xfe80
        }
    }
}

fn invalid(reason: &str) -> DomainError {
    DomainError::InvalidValue {
        field: "webhook_url",
        reason: reason.to_owned(),
    }
}

impl WebhookUrl {
    pub fn parse(raw: &SecretString) -> Result<Self, DomainError> {
        let raw = raw.expose_secret().trim();
        if raw.len() > MAX_LEN {
            return Err(invalid("must be at most 2048 characters"));
        }
        if raw.chars().any(|c| c.is_whitespace() || c.is_control()) {
            return Err(invalid("must not contain spaces"));
        }
        let (scheme, rest) = raw
            .split_once("://")
            .ok_or_else(|| invalid("must start with http:// or https://"))?;
        let scheme = scheme.to_ascii_lowercase();
        if scheme != "http" && scheme != "https" {
            return Err(invalid("must start with http:// or https://"));
        }
        let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
        // Credentials in the URL (`user:pass@host`) are a secret too: never displayed.
        let host_port = authority.rsplit('@').next().unwrap_or_default();
        let host = if let Some(v6) = host_port.strip_prefix('[') {
            v6.split(']').next().unwrap_or_default()
        } else {
            host_port.split(':').next().unwrap_or_default()
        };
        if host.is_empty() {
            return Err(invalid("must have a host"));
        }
        if forbidden_host(host) {
            return Err(invalid(
                "must not point to a link-local or multicast address",
            ));
        }
        if let Some((_, port)) = host_port.rsplit_once(':')
            && !host_port.ends_with(']')
            && port.parse::<u16>().map_or(true, |p| p == 0)
        {
            return Err(invalid("has an invalid port"));
        }
        let has_more = rest.len() > authority.len();
        let display = format!(
            "{scheme}://{}{}",
            host_port.to_ascii_lowercase(),
            if has_more { "/…" } else { "" }
        );
        Ok(Self {
            url: SecretString::from(raw.to_owned()),
            display,
        })
    }

    #[must_use]
    pub const fn secret(&self) -> &SecretString {
        &self.url
    }

    /// `https://hooks.example.com/…`
    #[must_use]
    pub fn display(&self) -> &str {
        &self.display
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(raw: &str) -> Result<WebhookUrl, DomainError> {
        WebhookUrl::parse(&SecretString::from(raw.to_owned()))
    }

    #[test]
    fn valid_urls_hide_their_secrets() {
        let url = parse(" https://hooks.slack.com/services/T0/B1/XyZ?token=abc ").unwrap();
        assert_eq!(url.display(), "https://hooks.slack.com/…");
        assert_eq!(
            url.secret().expose_secret(),
            "https://hooks.slack.com/services/T0/B1/XyZ?token=abc"
        );
        assert_eq!(
            parse("https://user:pass@ntfy.sh/arka").unwrap().display(),
            "https://ntfy.sh/…"
        );
        assert!(!format!("{:?}", parse("https://h.io/secret").unwrap()).contains("secret"));
    }

    #[test]
    fn this_computer_and_the_local_network_are_allowed() {
        for ok in [
            "http://192.168.1.10:8123/api/webhook/arka",
            "http://localhost:5678/hook",
            "http://[fd00::1]/x",
        ] {
            assert!(parse(ok).is_ok(), "{ok}");
        }
    }

    #[test]
    fn invalid_urls_are_rejected() {
        for bad in [
            "",
            "hooks.example.com",
            "ftp://example.com",
            "https://",
            "https://exa mple.com",
            "https://example.com:99999/x",
            "https://example.com:0",
            "http://169.254.169.254/latest",
            "http://[::ffff:169.254.169.254]/latest",
            "http://0.0.0.0/x",
            "http://224.0.0.1/x",
            "http://[fe80::1]/x",
        ] {
            assert!(parse(bad).is_err(), "{bad}");
        }
        assert!(parse(&format!("https://e.com/{}", "a".repeat(3000))).is_err());
    }
}
