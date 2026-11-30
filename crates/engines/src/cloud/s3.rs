//! An S3 client (Signature Version 4) with what the destinations need: objects in memory or
//! streamed from a file (multipart above one part), streamed downloads, listings, deletes and
//! the multipart uploads left behind by a crash.
//!
//! Atomicity: an object is only visible once its `PutObject` or `CompleteMultipartUpload`
//! succeeds; a failed or cancelled multipart upload is aborted. Integrity: every request body
//! is signed with its SHA-256 (`x-amz-content-sha256`), which the service checks; a single
//! `PutObject` also sends `x-amz-checksum-sha256` so the service keeps the SHA-256 of the whole
//! object (read back by [`S3Client::head`] when the provider supports it; a provider that
//! rejects the header gets uploads without it from then on).

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;

use bytes::Bytes;
use futures_util::{StreamExt as _, TryStreamExt as _};
use tokio_util::sync::CancellationToken;

use super::encode::{EMPTY_SHA256, UtcStamp, base64, from_base64, parse_iso8601, percent_encode};
use super::http::{BodyReader, HEAD_TIMEOUT, HttpClient, Origin, Request, Response, bytes_body};
use super::sigv4::{Credentials, canonical_query, sign};
use super::{retry, status_error, xml};
use crate::common::{EngineError, Result, to_hex};

/// Smallest part of a multipart upload (S3 requires 5 MiB but for the last one).
pub const MIN_PART: u64 = 8 * 1024 * 1024;
/// Parts uploaded at the same time (memory: `PARALLEL_PARTS × part size`).
pub const PARALLEL_PARTS: usize = 3;
/// S3 allows 10 000 parts.
const MAX_PARTS: u64 = 9_000;
/// Deadline of the answer to an upload (the body goes first).
const UPLOAD_TIMEOUT: Duration = Duration::from_secs(600);
/// Biggest answer read into memory (listings, errors).
const MAX_ANSWER: usize = 16 * 1024 * 1024;
/// Pages of a listing read at most.
const MAX_PAGES: usize = 500;

/// Where the bucket is and who signs.
#[derive(Debug)]
pub struct S3Config {
    /// Scheme, host and port of the service (`s3.eu-west-1.amazonaws.com:443`).
    pub endpoint: Origin,
    /// Path of the endpoint URL (`""` almost always).
    pub base_path: String,
    pub bucket: String,
    /// `https://endpoint/bucket/key` instead of `https://bucket.endpoint/key`.
    pub path_style: bool,
    pub credentials: Credentials,
}

/// What `HEAD` says of an object.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ObjectInfo {
    pub size: u64,
    pub etag: Option<String>,
    /// SHA-256 of the whole object (hex), when the service keeps one for it.
    pub sha256: Option<String>,
}

/// An object of a listing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListedObject {
    pub key: String,
    pub size: u64,
    /// `LastModified` as the service wrote it (ISO 8601), when present.
    pub last_modified: Option<String>,
}

/// A listing: the objects and, with a delimiter, the "folders".
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Listing {
    pub objects: Vec<ListedObject>,
    pub prefixes: Vec<String>,
}

/// A multipart upload that was started and neither completed nor aborted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingUpload {
    pub key: String,
    pub upload_id: String,
    /// Seconds since the Unix epoch.
    pub initiated: Option<u64>,
}

/// See the module docs. Cheap to clone.
#[derive(Clone, Debug)]
pub struct S3Client {
    http: HttpClient,
    config: Arc<S3Config>,
    /// The provider refused `x-amz-checksum-sha256`: not sent any more.
    no_checksums: Arc<AtomicBool>,
}

/// The size of each part of a file of `size` bytes.
#[must_use]
pub fn part_size(size: u64) -> u64 {
    let needed = size.div_ceil(MAX_PARTS);
    let mib = 1024 * 1024;
    needed.div_ceil(mib).saturating_mul(mib).max(MIN_PART)
}

/// `<Error><Code>…</Code><Message>…</Message></Error>` of an answer.
fn error_of(body: &[u8]) -> (Option<String>, String) {
    match xml::parse(body) {
        Ok(root) if root.name == "Error" => (
            root.text_of("Code").map(str::to_owned),
            root.text_of("Message").unwrap_or_default().to_owned(),
        ),
        _ => (
            None,
            String::from_utf8_lossy(body).chars().take(200).collect(),
        ),
    }
}

/// The error of an answer that is not a success (its body read for the code).
async fn error_from(response: Response, what: &str) -> EngineError {
    let status = response.status;
    let body = response.bytes(64 * 1024).await.unwrap_or_default();
    let (code, message) = error_of(&body);
    status_error(&format!("s3 {what}"), status, code.as_deref(), &message)
}

/// Reads `len` bytes at `offset` of `path` and their SHA-256 (in a blocking thread).
async fn read_part(path: &Path, offset: u64, len: u64) -> Result<(Bytes, String)> {
    let path = path.to_path_buf();
    tokio::task::spawn_blocking(move || {
        use std::io::{Read as _, Seek as _, SeekFrom};
        let mut file = std::fs::File::open(&path)
            .map_err(|e| EngineError::from_io(&e, &path.to_string_lossy()))?;
        file.seek(SeekFrom::Start(offset))
            .map_err(|e| EngineError::from_io(&e, &path.to_string_lossy()))?;
        let mut buf = vec![0u8; usize::try_from(len).unwrap_or(usize::MAX)];
        file.read_exact(&mut buf)
            .map_err(|e| EngineError::from_io(&e, &path.to_string_lossy()))?;
        let sha = super::encode::sha256_hex(&buf);
        Ok((Bytes::from(buf), sha))
    })
    .await?
}

/// Hex of a base64 checksum header.
fn hex_of_base64(text: &str) -> Option<String> {
    let bytes = from_base64(text)?;
    (bytes.len() == 32).then(|| to_hex(&bytes))
}

/// Base64 of a hex SHA-256.
fn base64_of_hex(hex: &str) -> Option<String> {
    let bytes: Option<Vec<u8>> = (0..hex.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(hex.get(i..i + 2)?, 16).ok())
        .collect();
    bytes.filter(|b| b.len() == 32).map(|b| base64(&b))
}

/// The body of an S3 request: in memory with its SHA-256.
#[derive(Clone)]
struct Payload {
    bytes: Bytes,
    sha256: String,
    /// Lets each chunk of the body go (a bandwidth limit).
    pace: Option<crate::pace::Pace>,
}

impl Payload {
    fn empty() -> Self {
        Self {
            bytes: Bytes::new(),
            sha256: EMPTY_SHA256.to_owned(),
            pace: None,
        }
    }

    fn of(bytes: Bytes) -> Self {
        let sha256 = super::encode::sha256_hex(&bytes);
        Self {
            bytes,
            sha256,
            pace: None,
        }
    }
}

impl S3Client {
    #[must_use]
    pub fn new(http: HttpClient, config: S3Config) -> Self {
        Self {
            http,
            config: Arc::new(config),
            no_checksums: Arc::new(AtomicBool::new(false)),
        }
    }

    #[must_use]
    pub fn bucket(&self) -> &str {
        &self.config.bucket
    }

    /// The origin and the encoded path of `key` (`None`: the bucket itself).
    fn locate(&self, key: Option<&str>) -> (Origin, String) {
        let c = &self.config;
        let base = c.base_path.trim_end_matches('/');
        let key = key.map(|k| percent_encode(k, true));
        if c.path_style {
            let bucket = percent_encode(&c.bucket, false);
            let path = match key {
                Some(k) => format!("{base}/{bucket}/{k}"),
                None => format!("{base}/{bucket}"),
            };
            (c.endpoint.clone(), path)
        } else {
            let origin = Origin {
                host: format!("{}.{}", c.bucket, c.endpoint.host),
                ..c.endpoint.clone()
            };
            let path = match key {
                Some(k) => format!("{base}/{k}"),
                None => format!("{base}/"),
            };
            (origin, path)
        }
    }

    #[allow(clippy::too_many_arguments)]
    async fn send(
        &self,
        method: &'static str,
        key: Option<&str>,
        query: &[(String, String)],
        extra: &[(String, String)],
        payload: Payload,
        timeout: Duration,
        cancel: &CancellationToken,
    ) -> Result<Response> {
        let (origin, path) = self.locate(key);
        let mut headers = vec![
            ("host".to_owned(), origin.host_header()),
            ("x-amz-content-sha256".to_owned(), payload.sha256.clone()),
        ];
        headers.extend(extra.iter().cloned());
        // A paced body is a stream: its length has to be said.
        if payload.pace.is_some() {
            headers.push(("content-length".to_owned(), payload.bytes.len().to_string()));
        }
        let (authorization, mut signed) = sign(
            &self.config.credentials,
            method,
            &path,
            query,
            &headers,
            &payload.sha256,
            UtcStamp::now(),
        );
        signed.retain(|(k, _)| k != "host");
        signed.push(("authorization".to_owned(), authorization));
        let query = canonical_query(query);
        let path = if query.is_empty() {
            path
        } else {
            format!("{path}?{query}")
        };
        self.http
            .send(
                &origin,
                Request {
                    method,
                    path,
                    headers: signed,
                    body: match payload.pace {
                        Some(pace) => super::http::paced_bytes_body(payload.bytes, pace),
                        None => bytes_body(payload.bytes),
                    },
                    timeout,
                },
                cancel,
            )
            .await
    }

    /// Sends with retries: a success or a status in `accept` is returned; any other status
    /// is an error (retried when it is transient: `5xx`, `429`…).
    #[allow(clippy::too_many_arguments)]
    async fn call(
        &self,
        what: &str,
        method: &'static str,
        key: Option<&str>,
        query: &[(String, String)],
        extra: &[(String, String)],
        payload: &Payload,
        timeout: Duration,
        accept: &[u16],
        cancel: &CancellationToken,
    ) -> Result<Response> {
        retry(cancel, || async {
            let response = self
                .send(method, key, query, extra, payload.clone(), timeout, cancel)
                .await?;
            if (200..300).contains(&response.status) || accept.contains(&response.status) {
                Ok(response)
            } else {
                Err(error_from(response, what).await)
            }
        })
        .await
    }

    /// Creates the bucket (`PUT` of the bucket; an existing one of ours is fine). The
    /// wizard does not create buckets; the integration tests do.
    pub async fn create_bucket(&self, cancel: &CancellationToken) -> Result<()> {
        let response = self
            .call(
                "create bucket",
                "PUT",
                None,
                &[],
                &[],
                &Payload::empty(),
                HEAD_TIMEOUT,
                &[409],
                cancel,
            )
            .await?;
        response.discard().await;
        Ok(())
    }

    /// `HEAD` of the bucket: reachable, credentials valid and the bucket readable.
    pub async fn head_bucket(&self, cancel: &CancellationToken) -> Result<()> {
        // A HEAD has no body: the status says it all.
        let response = self
            .call(
                "bucket",
                "HEAD",
                None,
                &[],
                &[],
                &Payload::empty(),
                HEAD_TIMEOUT,
                &[401, 403, 404],
                cancel,
            )
            .await?;
        let status = response.status;
        response.discard().await;
        match status {
            404 => Err(EngineError::NotFound(format!(
                "s3: the bucket {} does not exist",
                self.config.bucket
            ))),
            401 | 403 => Err(status_error(
                "s3 bucket",
                status,
                None,
                "the credentials or the permissions do not allow it",
            )),
            _ => Ok(()),
        }
    }

    /// `HEAD` of an object (`None`: it does not exist).
    pub async fn head(&self, key: &str, cancel: &CancellationToken) -> Result<Option<ObjectInfo>> {
        let extra = [("x-amz-checksum-mode".to_owned(), "ENABLED".to_owned())];
        let response = self
            .call(
                "head",
                "HEAD",
                Some(key),
                &[],
                &extra,
                &Payload::empty(),
                HEAD_TIMEOUT,
                &[404],
                cancel,
            )
            .await?;
        let status = response.status;
        let info = ObjectInfo {
            size: response
                .header("content-length")
                .and_then(|v| v.parse().ok())
                .unwrap_or(0),
            etag: response
                .header("etag")
                .map(|e| e.trim_matches('"').to_owned()),
            // A multipart upload gives a composite checksum (`…-3`): not the object's.
            sha256: response
                .header("x-amz-checksum-sha256")
                .filter(|v| !v.contains('-'))
                .and_then(hex_of_base64),
        };
        response.discard().await;
        Ok((status != 404).then_some(info))
    }

    /// Puts a small object (one request).
    pub async fn put_bytes(
        &self,
        key: &str,
        bytes: Bytes,
        cancel: &CancellationToken,
    ) -> Result<()> {
        let payload_sha = super::encode::sha256_hex(&bytes);
        self.put_part_of(key, bytes, payload_sha, None, cancel)
            .await
    }

    async fn put_part_of(
        &self,
        key: &str,
        bytes: Bytes,
        sha256: String,
        pace: Option<crate::pace::Pace>,
        cancel: &CancellationToken,
    ) -> Result<()> {
        let payload = Payload {
            bytes,
            sha256,
            pace,
        };
        let headers = |with_checksum: bool| {
            let mut extra = vec![(
                "content-type".to_owned(),
                "application/octet-stream".to_owned(),
            )];
            if with_checksum && let Some(b64) = base64_of_hex(&payload.sha256) {
                extra.push(("x-amz-checksum-sha256".to_owned(), b64));
            }
            extra
        };
        if self.no_checksums.load(Ordering::Relaxed) {
            self.call(
                "put",
                "PUT",
                Some(key),
                &[],
                &headers(false),
                &payload,
                UPLOAD_TIMEOUT,
                &[],
                cancel,
            )
            .await?
            .discard()
            .await;
            return Ok(());
        }
        let response = self
            .call(
                "put",
                "PUT",
                Some(key),
                &[],
                &headers(true),
                &payload,
                UPLOAD_TIMEOUT,
                &[400, 501],
                cancel,
            )
            .await?;
        if (200..300).contains(&response.status) {
            response.discard().await;
            return Ok(());
        }
        let status = response.status;
        let body = response.bytes(64 * 1024).await.unwrap_or_default();
        let (code, message) = error_of(&body);
        if status == 501
            || matches!(
                code.as_deref(),
                Some("InvalidArgument" | "NotImplemented" | "InvalidRequest" | "InvalidHeader")
            )
        {
            tracing::info!(code = ?code, "s3: the provider refuses SHA-256 checksums; uploading without them");
            self.no_checksums.store(true, Ordering::Relaxed);
            self.call(
                "put",
                "PUT",
                Some(key),
                &[],
                &headers(false),
                &payload,
                UPLOAD_TIMEOUT,
                &[],
                cancel,
            )
            .await?
            .discard()
            .await;
            return Ok(());
        }
        Err(status_error("s3 put", status, code.as_deref(), &message))
    }

    /// Uploads the file at `path` (`size` bytes) as `key`: one `PutObject` up to one part,
    /// a multipart upload above (aborted on any failure or cancellation). `progress` gets the
    /// bytes uploaded so far; `pace`, when given, lets each chunk go (a bandwidth limit).
    pub async fn upload_file(
        &self,
        key: &str,
        path: &Path,
        size: u64,
        progress: &(dyn Fn(u64) + Send + Sync),
        pace: Option<crate::pace::Pace>,
        cancel: &CancellationToken,
    ) -> Result<()> {
        let part = part_size(size);
        if size <= part {
            let (bytes, sha) = read_part(path, 0, size).await?;
            if cancel.is_cancelled() {
                return Err(EngineError::Cancelled);
            }
            self.put_part_of(key, bytes, sha, pace, cancel).await?;
            progress(size);
            return Ok(());
        }
        let upload_id = self.create_upload(key, cancel).await?;
        let result = self
            .upload_parts(key, &upload_id, path, size, part, progress, pace, cancel)
            .await;
        match result {
            Ok(parts) => match self.complete_upload(key, &upload_id, &parts, cancel).await {
                Ok(()) => Ok(()),
                Err(e) => {
                    self.abort_quietly(key, &upload_id).await;
                    Err(e)
                }
            },
            Err(e) => {
                self.abort_quietly(key, &upload_id).await;
                Err(e)
            }
        }
    }

    /// Starts a multipart upload of `key` (its id). Public for the tests that plant an
    /// unfinished upload; [`Self::upload_file`] runs the whole protocol.
    pub async fn create_upload(&self, key: &str, cancel: &CancellationToken) -> Result<String> {
        let query = [("uploads".to_owned(), String::new())];
        let extra = [(
            "content-type".to_owned(),
            "application/octet-stream".to_owned(),
        )];
        let body = self
            .call(
                "create upload",
                "POST",
                Some(key),
                &query,
                &extra,
                &Payload::empty(),
                HEAD_TIMEOUT,
                &[],
                cancel,
            )
            .await?
            .bytes(MAX_ANSWER)
            .await?;
        let root = xml::parse(&body)?;
        root.text_of("UploadId")
            .filter(|id| !id.is_empty())
            .map(str::to_owned)
            .ok_or_else(|| EngineError::Protocol("s3: no UploadId".into()))
    }

    #[allow(clippy::too_many_arguments)]
    async fn upload_parts(
        &self,
        key: &str,
        upload_id: &str,
        path: &Path,
        size: u64,
        part: u64,
        progress: &(dyn Fn(u64) + Send + Sync),
        pace: Option<crate::pace::Pace>,
        cancel: &CancellationToken,
    ) -> Result<Vec<(u32, String)>> {
        let count = size.div_ceil(part);
        let done = AtomicU64::new(0);
        let numbers: Vec<u64> = (0..count).collect();
        let mut parts: Vec<(u32, String)> = futures_util::stream::iter(numbers)
            .map(|index| {
                let done = &done;
                let pace = pace.clone();
                async move {
                    if cancel.is_cancelled() {
                        return Err(EngineError::Cancelled);
                    }
                    let offset = index * part;
                    let len = part.min(size - offset);
                    let (bytes, sha) = read_part(path, offset, len).await?;
                    let number = u32::try_from(index + 1)
                        .map_err(|_| EngineError::InvalidInput("too many parts".into()))?;
                    let query = [
                        ("partNumber".to_owned(), number.to_string()),
                        ("uploadId".to_owned(), upload_id.to_owned()),
                    ];
                    let payload = Payload {
                        bytes,
                        sha256: sha,
                        pace,
                    };
                    let response = self
                        .call(
                            "upload part",
                            "PUT",
                            Some(key),
                            &query,
                            &[],
                            &payload,
                            UPLOAD_TIMEOUT,
                            &[],
                            cancel,
                        )
                        .await?;
                    let etag = response
                        .header("etag")
                        .map(str::to_owned)
                        .ok_or_else(|| EngineError::Protocol("s3: part without ETag".into()))?;
                    response.discard().await;
                    let total = done.fetch_add(len, Ordering::Relaxed) + len;
                    progress(total);
                    Ok::<_, EngineError>((number, etag))
                }
            })
            .buffer_unordered(PARALLEL_PARTS)
            .try_collect()
            .await?;
        parts.sort_by_key(|(n, _)| *n);
        Ok(parts)
    }

    async fn complete_upload(
        &self,
        key: &str,
        upload_id: &str,
        parts: &[(u32, String)],
        cancel: &CancellationToken,
    ) -> Result<()> {
        let mut body = String::from("<CompleteMultipartUpload>");
        for (number, etag) in parts {
            body.push_str(&format!(
                "<Part><PartNumber>{number}</PartNumber><ETag>{}</ETag></Part>",
                xml::escape(etag)
            ));
        }
        body.push_str("</CompleteMultipartUpload>");
        let body = Bytes::from(body);
        let query = [("uploadId".to_owned(), upload_id.to_owned())];
        let extra = [("content-type".to_owned(), "application/xml".to_owned())];
        let answer = self
            .call(
                "complete upload",
                "POST",
                Some(key),
                &query,
                &extra,
                &Payload::of(body),
                UPLOAD_TIMEOUT,
                &[],
                cancel,
            )
            .await?
            .bytes(MAX_ANSWER)
            .await?;
        // A 200 may still carry an error (the service failed while completing).
        if let Ok(root) = xml::parse(&answer)
            && root.name == "Error"
        {
            let code = root.text_of("Code").map(str::to_owned);
            return Err(status_error(
                "s3 complete upload",
                500,
                code.as_deref(),
                root.text_of("Message").unwrap_or_default(),
            ));
        }
        Ok(())
    }

    /// Aborts a multipart upload (its parts are freed).
    pub async fn abort_upload(
        &self,
        key: &str,
        upload_id: &str,
        cancel: &CancellationToken,
    ) -> Result<()> {
        let query = [("uploadId".to_owned(), upload_id.to_owned())];
        self.call(
            "abort upload",
            "DELETE",
            Some(key),
            &query,
            &[],
            &Payload::empty(),
            HEAD_TIMEOUT,
            &[404],
            cancel,
        )
        .await?
        .discard()
        .await;
        Ok(())
    }

    async fn abort_quietly(&self, key: &str, upload_id: &str) {
        // A token of its own: the delivery may have been cancelled.
        if let Err(e) = self
            .abort_upload(key, upload_id, &CancellationToken::new())
            .await
        {
            tracing::warn!(error = %e, "s3: multipart upload not aborted (removed with the orphans)");
        }
    }

    /// Downloads an object as a stream (`NotFound` if it does not exist).
    pub async fn get(&self, key: &str, cancel: &CancellationToken) -> Result<BodyReader> {
        Ok(self
            .call(
                "get",
                "GET",
                Some(key),
                &[],
                &[],
                &Payload::empty(),
                HEAD_TIMEOUT,
                &[],
                cancel,
            )
            .await?
            .into_reader())
    }

    /// Downloads `[offset, offset + len)` of an object as a stream (`len > 0`; `NotFound` if
    /// it does not exist). The flag says whether the service honoured the range (`206`); on
    /// `false` the stream is the whole object and the caller skips to `offset`.
    pub async fn get_range(
        &self,
        key: &str,
        offset: u64,
        len: u64,
        cancel: &CancellationToken,
    ) -> Result<(BodyReader, bool)> {
        let last = offset.saturating_add(len.max(1)).saturating_sub(1);
        let response = self
            .call(
                "get",
                "GET",
                Some(key),
                &[],
                &[("range".to_owned(), format!("bytes={offset}-{last}"))],
                &Payload::empty(),
                HEAD_TIMEOUT,
                &[],
                cancel,
            )
            .await?;
        let partial = response.status == 206;
        Ok((response.into_reader(), partial))
    }

    /// A small object in memory (`None`: it does not exist).
    pub async fn get_bytes(
        &self,
        key: &str,
        limit: usize,
        cancel: &CancellationToken,
    ) -> Result<Option<Bytes>> {
        let response = self
            .call(
                "get",
                "GET",
                Some(key),
                &[],
                &[],
                &Payload::empty(),
                HEAD_TIMEOUT,
                &[404],
                cancel,
            )
            .await?;
        if response.status == 404 {
            response.discard().await;
            return Ok(None);
        }
        Ok(Some(response.bytes(limit).await?))
    }

    /// Deletes an object (absent is fine: S3 answers the same).
    pub async fn delete(&self, key: &str, cancel: &CancellationToken) -> Result<()> {
        self.call(
            "delete",
            "DELETE",
            Some(key),
            &[],
            &[],
            &Payload::empty(),
            HEAD_TIMEOUT,
            &[404],
            cancel,
        )
        .await?
        .discard()
        .await;
        Ok(())
    }

    /// Every object under `prefix` (with `delimiter`, only one level and its "folders").
    pub async fn list(
        &self,
        prefix: &str,
        delimiter: Option<&str>,
        cancel: &CancellationToken,
    ) -> Result<Listing> {
        let mut out = Listing::default();
        let mut token: Option<String> = None;
        for _ in 0..MAX_PAGES {
            let mut query = vec![
                ("list-type".to_owned(), "2".to_owned()),
                ("prefix".to_owned(), prefix.to_owned()),
            ];
            if let Some(d) = delimiter {
                query.push(("delimiter".to_owned(), d.to_owned()));
            }
            if let Some(t) = &token {
                query.push(("continuation-token".to_owned(), t.clone()));
            }
            let body = self
                .call(
                    "list",
                    "GET",
                    None,
                    &query,
                    &[],
                    &Payload::empty(),
                    HEAD_TIMEOUT,
                    &[],
                    cancel,
                )
                .await?
                .bytes(MAX_ANSWER)
                .await?;
            let root = xml::parse(&body)?;
            for c in root.all("Contents") {
                if let Some(key) = c.text_of("Key") {
                    out.objects.push(ListedObject {
                        key: key.to_owned(),
                        size: c.text_of("Size").and_then(|s| s.parse().ok()).unwrap_or(0),
                        last_modified: c.text_of("LastModified").map(str::to_owned),
                    });
                }
            }
            for p in root.all("CommonPrefixes") {
                if let Some(prefix) = p.text_of("Prefix") {
                    out.prefixes.push(prefix.to_owned());
                }
            }
            let truncated = root.text_of("IsTruncated") == Some("true");
            token = root
                .text_of("NextContinuationToken")
                .filter(|t| !t.is_empty())
                .map(str::to_owned);
            if !truncated || token.is_none() {
                return Ok(out);
            }
        }
        Err(EngineError::Protocol("s3: listing too long".into()))
    }

    /// The multipart uploads started under `prefix` and not finished.
    pub async fn list_uploads(
        &self,
        prefix: &str,
        cancel: &CancellationToken,
    ) -> Result<Vec<PendingUpload>> {
        let mut out = Vec::new();
        let mut markers: Option<(String, String)> = None;
        for _ in 0..MAX_PAGES {
            let mut query = vec![
                ("uploads".to_owned(), String::new()),
                ("prefix".to_owned(), prefix.to_owned()),
            ];
            if let Some((key, id)) = &markers {
                query.push(("key-marker".to_owned(), key.clone()));
                query.push(("upload-id-marker".to_owned(), id.clone()));
            }
            let body = self
                .call(
                    "list uploads",
                    "GET",
                    None,
                    &query,
                    &[],
                    &Payload::empty(),
                    HEAD_TIMEOUT,
                    &[],
                    cancel,
                )
                .await?
                .bytes(MAX_ANSWER)
                .await?;
            let root = xml::parse(&body)?;
            for u in root.all("Upload") {
                if let (Some(key), Some(id)) = (u.text_of("Key"), u.text_of("UploadId")) {
                    out.push(PendingUpload {
                        key: key.to_owned(),
                        upload_id: id.to_owned(),
                        initiated: u.text_of("Initiated").and_then(parse_iso8601),
                    });
                }
            }
            let truncated = root.text_of("IsTruncated") == Some("true");
            let next = (
                root.text_of("NextKeyMarker").unwrap_or_default().to_owned(),
                root.text_of("NextUploadIdMarker")
                    .unwrap_or_default()
                    .to_owned(),
            );
            if !truncated || next.0.is_empty() {
                return Ok(out);
            }
            markers = Some(next);
        }
        Err(EngineError::Protocol("s3: too many uploads".into()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use secrecy::SecretString;

    fn client(path_style: bool) -> S3Client {
        S3Client::new(
            HttpClient::new(),
            S3Config {
                endpoint: Origin {
                    tls: true,
                    host: "s3.eu-west-1.amazonaws.com".into(),
                    port: 443,
                },
                base_path: String::new(),
                bucket: "arka-backups".into(),
                path_style,
                credentials: Credentials {
                    access_key: "AK".into(),
                    secret_key: SecretString::from("SK"),
                    region: "eu-west-1".into(),
                },
            },
        )
    }

    #[test]
    fn addresses_buckets_and_keys() {
        let (origin, path) = client(false).locate(Some("web 01/a.zip"));
        assert_eq!(origin.host, "arka-backups.s3.eu-west-1.amazonaws.com");
        assert_eq!(path, "/web%2001/a.zip");
        let (origin, path) = client(true).locate(Some("web/a.zip"));
        assert_eq!(origin.host, "s3.eu-west-1.amazonaws.com");
        assert_eq!(path, "/arka-backups/web/a.zip");
        assert_eq!(client(true).locate(None).1, "/arka-backups");
        assert_eq!(client(false).locate(None).1, "/");
    }

    #[test]
    fn parts_grow_with_the_file() {
        assert_eq!(part_size(1), MIN_PART);
        assert_eq!(part_size(80 * 1024 * 1024), MIN_PART);
        let huge = 200 * 1024 * 1024 * 1024u64;
        let p = part_size(huge);
        assert!(huge.div_ceil(p) <= MAX_PARTS);
        assert_eq!(p % (1024 * 1024), 0);
    }

    #[test]
    fn checksums_and_errors() {
        let hex = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";
        let b64 = base64_of_hex(hex).unwrap();
        assert_eq!(b64, "47DEQpj8HBSa+/TImW+5JCeuQeRkm5NMpJWZG3hSuFU=");
        assert_eq!(hex_of_base64(&b64).unwrap(), hex);
        assert_eq!(hex_of_base64("abc"), None);
        let (code, message) =
            error_of(b"<Error><Code>NoSuchBucket</Code><Message>gone</Message></Error>");
        assert_eq!(code.as_deref(), Some("NoSuchBucket"));
        assert_eq!(message, "gone");
        assert_eq!(error_of(b"plain").0, None);
    }
}
