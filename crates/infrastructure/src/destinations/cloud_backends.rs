//! The two object backends of [`super::CloudDestinationStore`]: an S3 prefix
//! and a WebDAV folder, over the clients of `arka_engines::cloud`. Paths are relative to the
//! repository root (the prefix or the folder), `/`-separated.

use std::collections::HashSet;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use arka_engines::EngineError;
use arka_engines::cloud::http::BodyReader;
use arka_engines::cloud::s3::S3Client;
use arka_engines::cloud::webdav::WebDavClient;
use async_trait::async_trait;
use bytes::Bytes;
use tokio_util::sync::CancellationToken;

type EResult<T> = Result<T, EngineError>;

/// An entry of a folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ObjectEntry {
    /// The last segment.
    pub name: String,
    /// Relative to the top of the bucket or collection (browse) or to the repository.
    pub path: String,
    pub is_dir: bool,
    pub size: u64,
}

/// What a cloud destination can do (see the module docs).
#[async_trait]
#[allow(clippy::too_many_arguments)]
pub(crate) trait ObjectBackend: Send + Sync {
    /// `s3://bucket/prefix`, `https://host/dav/root`.
    fn describe(&self) -> String;
    /// Reachable with these credentials; `(total, free)` when the service reports a quota.
    async fn reach(&self, cancel: &CancellationToken) -> EResult<Option<(u64, u64)>>;
    /// Writes `path` (a local file) as `rel`, never visible before it is complete. Without
    /// `replace`, an existing `rel` is an error (WebDAV; S3 is checked before).
    async fn put_file(
        &self,
        rel: &str,
        path: &Path,
        size: u64,
        replace: bool,
        progress: Arc<dyn Fn(u64) + Send + Sync>,
        pace: Option<arka_engines::pace::Pace>,
        cancel: &CancellationToken,
    ) -> EResult<()>;
    /// Writes (replaces atomically) a small file.
    async fn put_bytes(&self, rel: &str, bytes: Bytes) -> EResult<()>;
    /// Its size (`None`: absent).
    async fn size(&self, rel: &str) -> EResult<Option<u64>>;
    /// The SHA-256 the service keeps for the whole object (hex), when it does.
    async fn sha256(&self, rel: &str) -> EResult<Option<String>> {
        let _ = rel;
        Ok(None)
    }
    async fn read(&self, rel: &str, cancel: &CancellationToken) -> EResult<BodyReader>;
    /// `[offset, offset + len)` of `rel` (`len > 0`); the flag says whether the service
    /// honoured the range (otherwise the stream is the whole object).
    async fn read_range(
        &self,
        rel: &str,
        offset: u64,
        len: u64,
        cancel: &CancellationToken,
    ) -> EResult<(BodyReader, bool)>;
    /// Every file under the folder `rel`, recursively, hidden ones included (the temporaries
    /// of interrupted writes), with the date of its last write when listed.
    async fn files_under(&self, rel: &str) -> EResult<Vec<(ObjectEntry, Option<String>)>>;
    async fn read_small(&self, rel: &str, limit: usize) -> EResult<Option<Bytes>>;
    /// `false`: it did not exist.
    async fn delete(&self, rel: &str) -> EResult<bool>;
    /// The files directly in the folder `rel` (empty if it does not exist).
    async fn files_in(&self, rel: &str) -> EResult<Vec<ObjectEntry>>;
    /// Every file of the repository (its path relative to the root).
    async fn all_files(&self) -> EResult<Vec<ObjectEntry>>;
    /// A folder of the bucket or collection (`dir` from its top, not the repository root).
    async fn browse(&self, dir: &str) -> EResult<Vec<ObjectEntry>>;
    /// `.arka-repository.json` exists in the folder `dir` (from the top).
    async fn has_marker(&self, dir: &str) -> bool;
    /// Aborts the uploads started under the folder `rel` and left unfinished (older than
    /// `grace`, not in `busy`). Returns how many.
    async fn abort_uploads(
        &self,
        rel: &str,
        busy: &HashSet<String>,
        grace: Duration,
    ) -> EResult<u32> {
        let _ = (rel, busy, grace);
        Ok(0)
    }
}

fn join(base: &str, rel: &str) -> String {
    match (base.trim_matches('/'), rel.trim_matches('/')) {
        ("", r) => r.to_owned(),
        (b, "") => b.to_owned(),
        (b, r) => format!("{b}/{r}"),
    }
}

fn last_segment(path: &str) -> String {
    path.trim_end_matches('/')
        .rsplit('/')
        .next()
        .unwrap_or_default()
        .to_owned()
}

fn detached() -> CancellationToken {
    CancellationToken::new()
}

// --- S3 ---------------------------------------------------------------------------------------

/// A prefix of a bucket.
pub(crate) struct S3Backend {
    pub client: S3Client,
    /// Without leading or trailing `/` (`""`: the bucket root).
    pub prefix: String,
}

impl S3Backend {
    fn key(&self, rel: &str) -> String {
        join(&self.prefix, rel)
    }

    /// `prefix/rel/` (or `""` for the bucket root) to list a folder.
    fn folder(&self, rel: &str) -> String {
        let key = self.key(rel);
        if key.is_empty() {
            key
        } else {
            format!("{key}/")
        }
    }

    fn unprefixed(&self, key: &str) -> String {
        if self.prefix.is_empty() {
            key.to_owned()
        } else {
            key.strip_prefix(&format!("{}/", self.prefix))
                .unwrap_or(key)
                .to_owned()
        }
    }
}

#[async_trait]
#[allow(clippy::too_many_arguments)]
impl ObjectBackend for S3Backend {
    fn describe(&self) -> String {
        format!("s3://{}", join(self.client.bucket(), &self.prefix))
    }

    async fn reach(&self, cancel: &CancellationToken) -> EResult<Option<(u64, u64)>> {
        self.client.head_bucket(cancel).await.map(|()| None)
    }

    async fn put_file(
        &self,
        rel: &str,
        path: &Path,
        size: u64,
        _replace: bool,
        progress: Arc<dyn Fn(u64) + Send + Sync>,
        pace: Option<arka_engines::pace::Pace>,
        cancel: &CancellationToken,
    ) -> EResult<()> {
        self.client
            .upload_file(&self.key(rel), path, size, &*progress, pace, cancel)
            .await
    }

    async fn put_bytes(&self, rel: &str, bytes: Bytes) -> EResult<()> {
        self.client
            .put_bytes(&self.key(rel), bytes, &detached())
            .await
    }

    async fn size(&self, rel: &str) -> EResult<Option<u64>> {
        Ok(self
            .client
            .head(&self.key(rel), &detached())
            .await?
            .map(|i| i.size))
    }

    async fn sha256(&self, rel: &str) -> EResult<Option<String>> {
        Ok(self
            .client
            .head(&self.key(rel), &detached())
            .await?
            .and_then(|i| i.sha256))
    }

    async fn read(&self, rel: &str, cancel: &CancellationToken) -> EResult<BodyReader> {
        self.client.get(&self.key(rel), cancel).await
    }

    async fn read_range(
        &self,
        rel: &str,
        offset: u64,
        len: u64,
        cancel: &CancellationToken,
    ) -> EResult<(BodyReader, bool)> {
        self.client
            .get_range(&self.key(rel), offset, len, cancel)
            .await
    }

    async fn files_under(&self, rel: &str) -> EResult<Vec<(ObjectEntry, Option<String>)>> {
        let listing = self
            .client
            .list(&self.folder(rel), None, &detached())
            .await?;
        Ok(listing
            .objects
            .into_iter()
            .map(|o| {
                (
                    ObjectEntry {
                        name: last_segment(&o.key),
                        path: self.unprefixed(&o.key),
                        is_dir: false,
                        size: o.size,
                    },
                    o.last_modified,
                )
            })
            .collect())
    }

    async fn read_small(&self, rel: &str, limit: usize) -> EResult<Option<Bytes>> {
        self.client
            .get_bytes(&self.key(rel), limit, &detached())
            .await
    }

    async fn delete(&self, rel: &str) -> EResult<bool> {
        let key = self.key(rel);
        // S3 answers a delete of a missing key like any other: ask first.
        if self.client.head(&key, &detached()).await?.is_none() {
            return Ok(false);
        }
        self.client.delete(&key, &detached()).await?;
        Ok(true)
    }

    async fn files_in(&self, rel: &str) -> EResult<Vec<ObjectEntry>> {
        let listing = self
            .client
            .list(&self.folder(rel), Some("/"), &detached())
            .await?;
        Ok(listing
            .objects
            .into_iter()
            .map(|o| ObjectEntry {
                name: last_segment(&o.key),
                path: self.unprefixed(&o.key),
                is_dir: false,
                size: o.size,
            })
            .collect())
    }

    async fn all_files(&self) -> EResult<Vec<ObjectEntry>> {
        let listing = self
            .client
            .list(&self.folder(""), None, &detached())
            .await?;
        Ok(listing
            .objects
            .into_iter()
            .map(|o| ObjectEntry {
                name: last_segment(&o.key),
                path: self.unprefixed(&o.key),
                is_dir: false,
                size: o.size,
            })
            .collect())
    }

    async fn browse(&self, dir: &str) -> EResult<Vec<ObjectEntry>> {
        let dir = dir.trim_matches('/');
        let prefix = if dir.is_empty() {
            String::new()
        } else {
            format!("{dir}/")
        };
        let listing = self.client.list(&prefix, Some("/"), &detached()).await?;
        let dirs = listing.prefixes.into_iter().map(|p| ObjectEntry {
            name: last_segment(&p),
            path: p.trim_end_matches('/').to_owned(),
            is_dir: true,
            size: 0,
        });
        let files = listing.objects.into_iter().map(|o| ObjectEntry {
            name: last_segment(&o.key),
            path: o.key,
            is_dir: false,
            size: o.size,
        });
        Ok(dirs.chain(files).collect())
    }

    async fn has_marker(&self, dir: &str) -> bool {
        let key = join(dir, crate::repository::fs_ops::MARKER_FILE);
        matches!(self.client.head(&key, &detached()).await, Ok(Some(_)))
    }

    async fn abort_uploads(
        &self,
        rel: &str,
        busy: &HashSet<String>,
        grace: Duration,
    ) -> EResult<u32> {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        let mut aborted = 0;
        // The whole bucket, filtered here: MinIO only honours an empty prefix or a whole
        // key in `ListMultipartUploads` (a folder prefix lists nothing), and the list of
        // unfinished uploads is short.
        let folder = self.folder(rel);
        for upload in self
            .client
            .list_uploads("", &detached())
            .await?
            .into_iter()
            .filter(|u| u.key.starts_with(&folder))
        {
            let rel_key = self.unprefixed(&upload.key);
            let young = upload
                .initiated
                .is_some_and(|at| now.saturating_sub(at) < grace.as_secs());
            if busy.contains(&rel_key) || young {
                continue;
            }
            self.client
                .abort_upload(&upload.key, &upload.upload_id, &detached())
                .await?;
            tracing::info!(key = %upload.key, "s3: unfinished upload aborted");
            aborted += 1;
        }
        Ok(aborted)
    }
}

// --- WebDAV -----------------------------------------------------------------------------------

/// A folder of a collection.
pub(crate) struct WebDavBackend {
    pub client: WebDavClient,
    pub url: String,
    /// Without leading or trailing `/` (`""`: the collection itself).
    pub root: String,
}

impl WebDavBackend {
    fn path(&self, rel: &str) -> String {
        join(&self.root, rel)
    }

    fn parent(path: &str) -> &str {
        path.rsplit_once('/').map_or("", |(dir, _)| dir)
    }

    fn unrooted(&self, path: &str) -> String {
        if self.root.is_empty() {
            path.to_owned()
        } else {
            path.strip_prefix(&format!("{}/", self.root))
                .unwrap_or(path)
                .to_owned()
        }
    }

    /// A hidden temporary name next to `path` (`.<name>.arka-<id>.partial`).
    pub(crate) fn temporary(path: &str) -> String {
        let dir = Self::parent(path);
        let name = last_segment(path);
        let temp = format!(".{name}.arka-{}.partial", uuid::Uuid::now_v7().simple());
        join(dir, &temp)
    }
}

#[async_trait]
#[allow(clippy::too_many_arguments)]
impl ObjectBackend for WebDavBackend {
    fn describe(&self) -> String {
        if self.root.is_empty() {
            self.url.clone()
        } else {
            format!("{}/{}", self.url, self.root)
        }
    }

    async fn reach(&self, cancel: &CancellationToken) -> EResult<Option<(u64, u64)>> {
        let found = self.client.propfind("", 0, cancel).await?;
        let Some((_, quota)) = found else {
            return Err(EngineError::NotFound(
                "webdav: the collection does not exist".into(),
            ));
        };
        Ok(match (quota.used, quota.available) {
            (Some(used), Some(free)) => Some((used.saturating_add(free), free)),
            _ => None,
        })
    }

    async fn put_file(
        &self,
        rel: &str,
        path: &Path,
        size: u64,
        replace: bool,
        progress: Arc<dyn Fn(u64) + Send + Sync>,
        pace: Option<arka_engines::pace::Pace>,
        cancel: &CancellationToken,
    ) -> EResult<()> {
        let target = self.path(rel);
        self.client
            .create_dirs(Self::parent(&target), cancel)
            .await?;
        let temp = Self::temporary(&target);
        let result = async {
            self.client
                .put_file(&temp, path, size, progress, pace, cancel)
                .await?;
            // `Overwrite: F`: the final name is never replaced unless asked.
            self.client.move_to(&temp, &target, replace, cancel).await
        }
        .await;
        if result.is_err() {
            match self.client.delete(&temp, &detached()).await {
                Ok(()) | Err(EngineError::NotFound(_)) => {}
                Err(e) => tracing::debug!(error = %e, "webdav: temporary file not removed"),
            }
        }
        result
    }

    async fn put_bytes(&self, rel: &str, bytes: Bytes) -> EResult<()> {
        let target = self.path(rel);
        let cancel = detached();
        self.client
            .create_dirs(Self::parent(&target), &cancel)
            .await?;
        let temp = Self::temporary(&target);
        self.client.put_bytes(&temp, bytes, &cancel).await?;
        match self.client.move_to(&temp, &target, true, &cancel).await {
            Ok(()) => Ok(()),
            Err(e) => {
                let _ = self.client.delete(&temp, &cancel).await;
                Err(e)
            }
        }
    }

    async fn size(&self, rel: &str) -> EResult<Option<u64>> {
        Ok(self
            .client
            .stat(&self.path(rel), &detached())
            .await?
            .filter(|e| !e.is_dir)
            .map(|e| e.size))
    }

    async fn read(&self, rel: &str, cancel: &CancellationToken) -> EResult<BodyReader> {
        self.client.get(&self.path(rel), cancel).await
    }

    async fn read_range(
        &self,
        rel: &str,
        offset: u64,
        len: u64,
        cancel: &CancellationToken,
    ) -> EResult<(BodyReader, bool)> {
        self.client
            .get_range(&self.path(rel), offset, len, cancel)
            .await
    }

    async fn files_under(&self, rel: &str) -> EResult<Vec<(ObjectEntry, Option<String>)>> {
        // Folder by folder (`Depth: infinity` is often refused), hidden ones included.
        let mut out = Vec::new();
        let mut pending = vec![self.path(rel)];
        let mut visited = 0;
        while let Some(dir) = pending.pop() {
            visited += 1;
            if visited > 10_000 {
                return Err(EngineError::Protocol(
                    "webdav: folder too large to walk".into(),
                ));
            }
            let entries = self
                .client
                .list(&dir, &detached())
                .await?
                .unwrap_or_default();
            for e in entries {
                if e.is_dir {
                    pending.push(e.path);
                } else {
                    out.push((
                        ObjectEntry {
                            name: last_segment(&e.path),
                            path: self.unrooted(&e.path),
                            is_dir: false,
                            size: e.size,
                        },
                        None,
                    ));
                }
            }
        }
        Ok(out)
    }

    async fn read_small(&self, rel: &str, limit: usize) -> EResult<Option<Bytes>> {
        self.client
            .get_bytes(&self.path(rel), limit, &detached())
            .await
    }

    async fn delete(&self, rel: &str) -> EResult<bool> {
        match self.client.delete(&self.path(rel), &detached()).await {
            Ok(()) => Ok(true),
            Err(EngineError::NotFound(_)) => Ok(false),
            Err(e) => Err(e),
        }
    }

    async fn files_in(&self, rel: &str) -> EResult<Vec<ObjectEntry>> {
        let entries = self
            .client
            .list(&self.path(rel), &detached())
            .await?
            .unwrap_or_default();
        Ok(entries
            .into_iter()
            .filter(|e| !e.is_dir)
            .map(|e| ObjectEntry {
                name: last_segment(&e.path),
                path: self.unrooted(&e.path),
                is_dir: false,
                size: e.size,
            })
            .collect())
    }

    async fn all_files(&self) -> EResult<Vec<ObjectEntry>> {
        // `Depth: infinity` is often refused: walk folder by folder (bounded).
        let mut out = Vec::new();
        let mut pending = vec![self.root.clone()];
        let mut visited = 0;
        while let Some(dir) = pending.pop() {
            visited += 1;
            if visited > 10_000 {
                return Err(EngineError::Protocol(
                    "webdav: repository too large to walk".into(),
                ));
            }
            let entries = self
                .client
                .list(&dir, &detached())
                .await?
                .unwrap_or_default();
            for e in entries {
                if e.is_dir {
                    if !last_segment(&e.path).starts_with('.') {
                        pending.push(e.path);
                    }
                } else {
                    out.push(ObjectEntry {
                        name: last_segment(&e.path),
                        path: self.unrooted(&e.path),
                        is_dir: false,
                        size: e.size,
                    });
                }
            }
        }
        Ok(out)
    }

    async fn browse(&self, dir: &str) -> EResult<Vec<ObjectEntry>> {
        let dir = dir.trim_matches('/');
        let entries = self
            .client
            .list(dir, &detached())
            .await?
            .ok_or_else(|| EngineError::NotFound(format!("webdav: {dir} does not exist")))?;
        Ok(entries
            .into_iter()
            .map(|e| ObjectEntry {
                name: last_segment(&e.path),
                path: e.path,
                is_dir: e.is_dir,
                size: e.size,
            })
            .collect())
    }

    async fn has_marker(&self, dir: &str) -> bool {
        let path = join(dir, crate::repository::fs_ops::MARKER_FILE);
        matches!(self.client.stat(&path, &detached()).await, Ok(Some(_)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn joins_and_temporaries() {
        assert_eq!(join("", "a/b"), "a/b");
        assert_eq!(join("arka/", "/a"), "arka/a");
        assert_eq!(join("arka", ""), "arka");
        assert_eq!(last_segment("a/b/c.zip"), "c.zip");
        assert_eq!(last_segment("a/b/"), "b");
        let t = WebDavBackend::temporary("Arka/web/x.zip");
        assert!(t.starts_with("Arka/web/.x.zip.arka-"), "{t}");
        assert!(t.ends_with(".partial"));
        assert!(WebDavBackend::temporary("x.zip").starts_with(".x.zip.arka-"));
    }
}
