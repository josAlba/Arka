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
            parse("http://127.0.0.1:8080").unwrap().display(),
            "http://127.0.0.1:8080"
        );
        assert_eq!(
            parse("https://user:pass@ntfy.sh/arka").unwrap().display(),
            "https://ntfy.sh/…"
        );
        assert_eq!(
            parse("http://[::1]:9000/x").unwrap().display(),
            "http://[::1]:9000/…"
        );
        assert!(!format!("{:?}", parse("https://h.io/secret").unwrap()).contains("secret"));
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
        ] {
            assert!(parse(bad).is_err(), "{bad}");
        }
        assert!(parse(&format!("https://e.com/{}", "a".repeat(3000))).is_err());
    }
}
