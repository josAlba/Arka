//! A WebDAV client (RFC 4918) with basic authentication: what the destinations need —
//! `PROPFIND` (listings, sizes, the RFC 4331 quota), `MKCOL`, `PUT` streamed from a file,
//! `GET` streamed, `MOVE` without overwriting and `DELETE`.
//!
//! Paths are relative to the collection of the URL (`/remote.php/dav/files/jose`), `/`
//! separated and decoded; they are percent-encoded segment by segment on the wire.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use secrecy::{ExposeSecret as _, SecretString};
use tokio_util::sync::CancellationToken;

use super::encode::{base64, percent_decode, percent_encode};
use super::http::{
    Body, BodyReader, HEAD_TIMEOUT, HttpClient, Origin, Request, Response, bytes_body, empty_body,
    file_body,
};
use super::{retry, status_error, xml};
use crate::common::{EngineError, Result};

/// Deadline of the answer to an upload (the body goes first).
const UPLOAD_TIMEOUT: Duration = Duration::from_secs(3600);
/// Biggest `PROPFIND` answer read.
const MAX_ANSWER: usize = 32 * 1024 * 1024;

const PROPFIND: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<d:propfind xmlns:d="DAV:"><d:prop><d:resourcetype/><d:getcontentlength/><d:quota-available-bytes/><d:quota-used-bytes/></d:prop></d:propfind>"#;

/// Where the collection is and who logs in.
pub struct WebDavConfig {
    pub origin: Origin,
    /// Path of the collection (`/remote.php/dav/files/jose`, `""`), decoded.
    pub base_path: String,
    pub user: String,
    pub password: SecretString,
}

impl std::fmt::Debug for WebDavConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WebDavConfig")
            .field("origin", &self.origin)
            .field("base_path", &self.base_path)
            .finish_non_exhaustive()
    }
}

/// An entry of a `PROPFIND`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DavEntry {
    /// Relative to the collection, decoded, without a trailing `/` (`""`: the collection).
    pub path: String,
    pub is_dir: bool,
    pub size: u64,
}

/// The quota of a collection (RFC 4331), when the server reports it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DavQuota {
    pub used: Option<u64>,
    pub available: Option<u64>,
}

/// See the module docs. Cheap to clone.
#[derive(Clone, Debug)]
pub struct WebDavClient {
    http: HttpClient,
    config: Arc<WebDavConfig>,
}

/// `/base` + `a/b c` → `/base/a/b%20c` (each segment encoded).
#[must_use]
pub fn wire_path(base: &str, relative: &str) -> String {
    let mut out = String::new();
    for segment in base
        .split('/')
        .chain(relative.split('/'))
        .filter(|s| !s.is_empty())
    {
        out.push('/');
        out.push_str(&percent_encode(segment, false));
    }
    if out.is_empty() { "/".to_owned() } else { out }
}

/// The relative path of an `href` (a path or an absolute URL) under `base`.
#[must_use]
pub fn relative_href(base: &str, href: &str) -> Option<String> {
    let path = match href.find("://") {
        Some(i) => {
            let rest = href.get(i + 3..)?;
            rest.find('/').and_then(|j| rest.get(j..)).unwrap_or("/")
        }
        None => href,
    };
    let decoded = percent_decode(path);
    // A server (or something in the middle) must not be able to name a file outside the
    // collection: `%2e%2e` decodes to `..` and would be used by delete/move/stat.
    let clean: Vec<&str> = decoded.split('/').filter(|s| !s.is_empty()).collect();
    if clean
        .iter()
        .any(|s| *s == "." || *s == ".." || s.contains('\0'))
    {
        return None;
    }
    let base: Vec<&str> = base.split('/').filter(|s| !s.is_empty()).collect();
    if clean.len() < base.len() || clean.get(..base.len())? != base.as_slice() {
        return None;
    }
    Some(clean.get(base.len()..)?.join("/"))
}

/// Parses a `207 Multi-Status` answer into its entries and the quota of the first one.
pub fn parse_multistatus(base: &str, body: &[u8]) -> Result<(Vec<DavEntry>, DavQuota)> {
    let root = xml::parse(body)?;
    if root.name != "multistatus" {
        return Err(EngineError::Protocol("webdav: not a multistatus".into()));
    }
    let mut entries = Vec::new();
    let mut quota = DavQuota::default();
    for (i, response) in root.all("response").enumerate() {
        let Some(path) = response
            .text_of("href")
            .and_then(|h| relative_href(base, h))
        else {
            continue;
        };
        let mut is_dir = false;
        let mut size = 0;
        for propstat in response.all("propstat") {
            let ok = propstat
                .text_of("status")
                .is_none_or(|s| s.split_whitespace().nth(1) == Some("200"));
            let Some(prop) = propstat.child("prop").filter(|_| ok) else {
                continue;
            };
            if prop
                .child("resourcetype")
                .and_then(|r| r.child("collection"))
                .is_some()
            {
                is_dir = true;
            }
            if let Some(len) = prop
                .text_of("getcontentlength")
                .and_then(|v| v.parse().ok())
            {
                size = len;
            }
            if i == 0 {
                quota.used = prop
                    .text_of("quota-used-bytes")
                    .and_then(|v| v.parse::<i64>().ok())
                    .and_then(|v| u64::try_from(v).ok());
                // Negative values mean "unknown" or "unlimited" (Nextcloud: -3).
                quota.available = prop
                    .text_of("quota-available-bytes")
                    .and_then(|v| v.parse::<i64>().ok())
                    .and_then(|v| u64::try_from(v).ok());
            }
        }
        entries.push(DavEntry { path, is_dir, size });
    }
    Ok((entries, quota))
}

impl WebDavClient {
    #[must_use]
    pub fn new(http: HttpClient, config: WebDavConfig) -> Self {
        Self {
            http,
            config: Arc::new(config),
        }
    }

    fn authorization(&self) -> String {
        let pair = format!(
            "{}:{}",
            self.config.user,
            self.config.password.expose_secret()
        );
        format!("Basic {}", base64(pair.as_bytes()))
    }

    async fn send(
        &self,
        method: &'static str,
        relative: &str,
        headers: Vec<(String, String)>,
        body: Body,
        timeout: Duration,
        cancel: &CancellationToken,
    ) -> Result<Response> {
        let mut headers = headers;
        headers.push(("authorization".into(), self.authorization()));
        self.http
            .send(
                &self.config.origin,
                Request {
                    method,
                    path: wire_path(&self.config.base_path, relative),
                    headers,
                    body,
                    timeout,
                },
                cancel,
            )
            .await
    }

    /// Sends a request whose body is in memory, with retries: a success or a status in
    /// `accept` is returned; any other is an error (retried when transient).
    #[allow(clippy::too_many_arguments)]
    async fn call(
        &self,
        what: &str,
        method: &'static str,
        relative: &str,
        headers: &[(String, String)],
        body: &Bytes,
        accept: &[u16],
        cancel: &CancellationToken,
    ) -> Result<Response> {
        retry(cancel, || async {
            let body = if body.is_empty() {
                empty_body()
            } else {
                bytes_body(body.clone())
            };
            let response = self
                .send(
                    method,
                    relative,
                    headers.to_vec(),
                    body,
                    HEAD_TIMEOUT,
                    cancel,
                )
                .await?;
            if (200..300).contains(&response.status) || accept.contains(&response.status) {
                Ok(response)
            } else {
                Err(error_from(response, what).await)
            }
        })
        .await
    }

    /// `PROPFIND` with `Depth: 0` or `1` (`None`: it does not exist).
    pub async fn propfind(
        &self,
        relative: &str,
        depth: u8,
        cancel: &CancellationToken,
    ) -> Result<Option<(Vec<DavEntry>, DavQuota)>> {
        let headers = [
            ("depth".to_owned(), depth.min(1).to_string()),
            (
                "content-type".to_owned(),
                "application/xml; charset=utf-8".to_owned(),
            ),
        ];
        let response = self
            .call(
                "propfind",
                "PROPFIND",
                relative,
                &headers,
                &Bytes::from_static(PROPFIND.as_bytes()),
                &[404],
                cancel,
            )
            .await?;
        if response.status == 404 {
            response.discard().await;
            return Ok(None);
        }
        let body = response.bytes(MAX_ANSWER).await?;
        parse_multistatus(&self.config.base_path, &body).map(Some)
    }

    /// The entry at `relative` (`None`: it does not exist).
    pub async fn stat(
        &self,
        relative: &str,
        cancel: &CancellationToken,
    ) -> Result<Option<DavEntry>> {
        let relative = relative.trim_matches('/');
        Ok(self
            .propfind(relative, 0, cancel)
            .await?
            .and_then(|(entries, _)| entries.into_iter().find(|e| e.path == relative)))
    }

    /// The entries of a folder (not the folder itself; `None`: it does not exist).
    pub async fn list(
        &self,
        relative: &str,
        cancel: &CancellationToken,
    ) -> Result<Option<Vec<DavEntry>>> {
        let relative = relative.trim_matches('/');
        Ok(self
            .propfind(relative, 1, cancel)
            .await?
            .map(|(entries, _)| entries.into_iter().filter(|e| e.path != relative).collect()))
    }

    /// `MKCOL` of `relative` and every missing parent (existing ones are fine).
    pub async fn create_dirs(&self, relative: &str, cancel: &CancellationToken) -> Result<()> {
        let mut current = String::new();
        for segment in relative.split('/').filter(|s| !s.is_empty()) {
            if !current.is_empty() {
                current.push('/');
            }
            current.push_str(segment);
            if let Some(entry) = self.stat(&current, cancel).await? {
                if entry.is_dir {
                    continue;
                }
                return Err(EngineError::AlreadyExists(format!(
                    "webdav: {current} is not a folder"
                )));
            }
            // 405: it exists already (a race with another writer).
            self.call(
                "mkcol",
                "MKCOL",
                &current,
                &[],
                &Bytes::new(),
                &[405],
                cancel,
            )
            .await?
            .discard()
            .await;
        }
        Ok(())
    }

    /// `PUT` of a small file.
    pub async fn put_bytes(
        &self,
        relative: &str,
        bytes: Bytes,
        cancel: &CancellationToken,
    ) -> Result<()> {
        let headers = [(
            "content-type".to_owned(),
            "application/octet-stream".to_owned(),
        )];
        self.call("put", "PUT", relative, &headers, &bytes, &[], cancel)
            .await?
            .discard()
            .await;
        Ok(())
    }

    /// `PUT` of the file at `path` (`size` bytes) streamed; restarted from the beginning on
    /// a transient failure. `progress` gets the bytes sent so far; `pace`, when given, lets each
    /// chunk go (a bandwidth limit).
    pub async fn put_file(
        &self,
        relative: &str,
        path: &Path,
        size: u64,
        progress: Arc<dyn Fn(u64) + Send + Sync>,
        pace: Option<crate::pace::Pace>,
        cancel: &CancellationToken,
    ) -> Result<()> {
        retry(cancel, || async {
            let file = tokio::fs::File::open(path)
                .await
                .map_err(|e| EngineError::from_io(&e, &path.to_string_lossy()))?;
            let headers = vec![
                ("content-length".to_owned(), size.to_string()),
                (
                    "content-type".to_owned(),
                    "application/octet-stream".to_owned(),
                ),
            ];
            let response = self
                .send(
                    "PUT",
                    relative,
                    headers,
                    file_body(file, progress.clone(), pace.clone()),
                    UPLOAD_TIMEOUT,
                    cancel,
                )
                .await?;
            if (200..300).contains(&response.status) {
                response.discard().await;
                Ok(())
            } else {
                Err(error_from(response, "put").await)
            }
        })
        .await
    }

    /// `GET` streamed (`NotFound` if it does not exist).
    pub async fn get(&self, relative: &str, cancel: &CancellationToken) -> Result<BodyReader> {
        Ok(self
            .call("get", "GET", relative, &[], &Bytes::new(), &[], cancel)
            .await?
            .into_reader())
    }

    /// `GET` of `[offset, offset + len)` streamed (`len > 0`; `NotFound` if it does not
    /// exist). The flag says whether the server honoured the range (`206`); on `false` the
    /// stream is the whole file and the caller skips to `offset`.
    pub async fn get_range(
        &self,
        relative: &str,
        offset: u64,
        len: u64,
        cancel: &CancellationToken,
    ) -> Result<(BodyReader, bool)> {
        let last = offset.saturating_add(len.max(1)).saturating_sub(1);
        let response = self
            .call(
                "get",
                "GET",
                relative,
                &[("range".to_owned(), format!("bytes={offset}-{last}"))],
                &Bytes::new(),
                &[],
                cancel,
            )
            .await?;
        let partial = response.status == 206;
        Ok((response.into_reader(), partial))
    }

    /// A small file in memory (`None`: it does not exist).
    pub async fn get_bytes(
        &self,
        relative: &str,
        limit: usize,
        cancel: &CancellationToken,
    ) -> Result<Option<Bytes>> {
        let response = self
            .call("get", "GET", relative, &[], &Bytes::new(), &[404], cancel)
            .await?;
        if response.status == 404 {
            response.discard().await;
            return Ok(None);
        }
        Ok(Some(response.bytes(limit).await?))
    }

    /// `MOVE` `from` to `to`; without `overwrite` an existing `to` is
    /// [`EngineError::AlreadyExists`] (`412`).
    pub async fn move_to(
        &self,
        from: &str,
        to: &str,
        overwrite: bool,
        cancel: &CancellationToken,
    ) -> Result<()> {
        let origin = &self.config.origin;
        let scheme = if origin.tls { "https" } else { "http" };
        let destination = format!(
            "{scheme}://{}{}",
            origin.host_header(),
            wire_path(&self.config.base_path, to)
        );
        let headers = [
            ("destination".to_owned(), destination),
            (
                "overwrite".to_owned(),
                if overwrite { "T" } else { "F" }.to_owned(),
            ),
        ];
        self.call("move", "MOVE", from, &headers, &Bytes::new(), &[], cancel)
            .await?
            .discard()
            .await;
        Ok(())
    }

    /// `DELETE` (`NotFound` if it does not exist).
    pub async fn delete(&self, relative: &str, cancel: &CancellationToken) -> Result<()> {
        self.call(
            "delete",
            "DELETE",
            relative,
            &[],
            &Bytes::new(),
            &[],
            cancel,
        )
        .await?
        .discard()
        .await;
        Ok(())
    }
}

async fn error_from(response: Response, what: &str) -> EngineError {
    let status = response.status;
    let body = response.bytes(16 * 1024).await.unwrap_or_default();
    let message: String = String::from_utf8_lossy(&body)
        .chars()
        .filter(|c| !c.is_control())
        .take(200)
        .collect();
    status_error(&format!("webdav {what}"), status, None, &message)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_on_the_wire_and_back() {
        assert_eq!(
            wire_path("/remote.php/dav/files/jose", "Arka/a b.zip"),
            "/remote.php/dav/files/jose/Arka/a%20b.zip"
        );
        assert_eq!(wire_path("", ""), "/");
        assert_eq!(wire_path("", "x/"), "/x");
        assert_eq!(
            relative_href("/dav/files/jose", "/dav/files/jose/Arka/a%20b.zip"),
            Some("Arka/a b.zip".into())
        );
        assert_eq!(
            relative_href("/dav", "https://cloud.example.com/dav/Arka/"),
            Some("Arka".into())
        );
        assert_eq!(relative_href("/dav", "/dav/"), Some(String::new()));
        assert_eq!(relative_href("/dav", "/other/x"), None);
        // A hostile href cannot climb out of the collection (delete/move would use it).
        assert_eq!(relative_href("/dav/arka", "/dav/arka/../otra-app/x"), None);
        assert_eq!(
            relative_href("/dav/arka", "/dav/arka/%2e%2e/otra-app/x"),
            None
        );
        assert_eq!(relative_href("/dav/arka", "/dav/arka/./x"), None);
    }

    #[test]
    fn parses_listings_and_the_quota() {
        let body = br#"<?xml version="1.0"?>
<d:multistatus xmlns:d="DAV:">
 <d:response><d:href>/dav/Arka/</d:href><d:propstat><d:prop>
   <d:resourcetype><d:collection/></d:resourcetype>
   <d:quota-used-bytes>1000</d:quota-used-bytes><d:quota-available-bytes>9000</d:quota-available-bytes>
 </d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat>
 <d:propstat><d:prop><d:getcontentlength/></d:prop><d:status>HTTP/1.1 404 Not Found</d:status></d:propstat></d:response>
 <d:response><d:href>/dav/Arka/a.zip</d:href><d:propstat><d:prop>
   <d:resourcetype/><d:getcontentlength>42</d:getcontentlength>
 </d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>
</d:multistatus>"#;
        let (entries, quota) = parse_multistatus("/dav", body).unwrap();
        assert_eq!(
            entries,
            vec![
                DavEntry {
                    path: "Arka".into(),
                    is_dir: true,
                    size: 0
                },
                DavEntry {
                    path: "Arka/a.zip".into(),
                    is_dir: false,
                    size: 42
                },
            ]
        );
        assert_eq!(
            quota,
            DavQuota {
                used: Some(1000),
                available: Some(9000)
            }
        );
        let unlimited = br#"<d:multistatus xmlns:d="DAV:"><d:response><d:href>/dav/</d:href><d:propstat><d:prop><d:quota-available-bytes>-3</d:quota-available-bytes></d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response></d:multistatus>"#;
        let (_, quota) = parse_multistatus("/dav", unlimited).unwrap();
        assert_eq!(quota.available, None);
        assert!(parse_multistatus("/dav", b"<html/>").is_err());
    }
}
