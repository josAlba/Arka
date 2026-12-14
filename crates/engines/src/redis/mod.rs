//! Redis (RF-57, SDD §11.7): the RDB of the server, two ways.
//!
//! - **Through SSH** (the caller opens the tunnel and the SFTP session): `BGSAVE`, wait until
//!   `LASTSAVE` changes ([`bgsave_and_wait`]), then copy `CONFIG GET dir` + `dbfilename`.
//! - **Over the network**: `redis-cli --rdb` ([`fetch_rdb_with_cli`]), the replication
//!   protocol; the password travels in `REDISCLI_AUTH`, never on the command line.
//!
//! Restoring is guided: Arka uploads the RDB next to the live one and explains how to stop
//! Redis and replace it; it never restarts a service.

pub mod resp;

use std::process::Stdio;
use std::time::Duration;

use async_trait::async_trait;
use secrecy::{ExposeSecret, SecretString};
use tokio::io::{AsyncReadExt, AsyncWrite, AsyncWriteExt};

pub use self::resp::{Reply, RespClient};
use crate::cli_tools::{self, PrivateDir, REDIS_CLI};
use crate::common::{CancellationToken, EngineError, Progress, ProgressSink, Result};

/// Where and how to log in.
#[derive(Debug, Clone)]
pub struct RedisConnInfo {
    pub host: String,
    pub port: u16,
    /// ACL user (`None`: `default`).
    pub user: Option<String>,
    pub password: Option<SecretString>,
    pub connect_timeout: Duration,
}

impl RedisConnInfo {
    pub async fn connect(&self) -> Result<RespClient> {
        RespClient::connect(
            &self.host,
            self.port,
            self.user.as_deref(),
            self.password.as_ref(),
            self.connect_timeout,
        )
        .await
    }
}

/// What `INFO` says.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RedisInfo {
    pub version: String,
    /// `master` or `slave`.
    pub role: String,
    /// `db0` → keys.
    pub keyspace: Vec<(String, u64)>,
    pub used_memory: Option<u64>,
}

/// Parses the text of `INFO`.
#[must_use]
pub fn parse_info(text: &str) -> RedisInfo {
    let mut info = RedisInfo::default();
    for line in text.lines() {
        let line = line.trim();
        let Some((key, value)) = line.split_once(':') else {
            continue;
        };
        match key {
            "redis_version" | "valkey_version" if info.version.is_empty() => {
                value.clone_into(&mut info.version);
            }
            "role" => value.clone_into(&mut info.role),
            "used_memory" => info.used_memory = value.parse().ok(),
            k if k.starts_with("db") && k[2..].chars().all(|c| c.is_ascii_digit()) => {
                let keys = value
                    .split(',')
                    .find_map(|p| p.strip_prefix("keys="))
                    .and_then(|n| n.parse().ok())
                    .unwrap_or(0);
                info.keyspace.push((k.to_owned(), keys));
            }
            _ => {}
        }
    }
    info
}

/// `INFO` of the server.
pub async fn server_info(client: &mut RespClient) -> Result<RedisInfo> {
    let reply = client.command(&["INFO"]).await?;
    Ok(parse_info(&reply.text().unwrap_or_default()))
}

/// The state of persistence (`INFO persistence`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Persistence {
    pub bgsave_in_progress: bool,
    /// `rdb_last_bgsave_status:ok`.
    pub last_bgsave_ok: bool,
}

/// What `BGSAVE` answered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BgsaveReply {
    Started,
    /// Another save is running: wait for it and ask again.
    AlreadyInProgress,
}

/// The commands the save needs (a fake in the tests).
#[async_trait]
pub trait SaveProbe: Send {
    async fn server_time(&mut self) -> Result<i64>;
    async fn lastsave(&mut self) -> Result<i64>;
    async fn bgsave(&mut self) -> Result<BgsaveReply>;
    async fn persistence(&mut self) -> Result<Persistence>;
}

fn integer(reply: &Reply, what: &str) -> Result<i64> {
    match reply {
        Reply::Integer(n) => Ok(*n),
        other => Err(EngineError::Protocol(format!(
            "redis: unexpected reply to {what}: {other:?}"
        ))),
    }
}

#[async_trait]
impl SaveProbe for RespClient {
    async fn server_time(&mut self) -> Result<i64> {
        match self.command(&["TIME"]).await? {
            Reply::Array(Some(items)) => items
                .first()
                .and_then(Reply::text)
                .and_then(|t| t.parse().ok())
                .ok_or_else(|| EngineError::Protocol("redis: bad TIME".to_owned())),
            other => Err(EngineError::Protocol(format!("redis: bad TIME {other:?}"))),
        }
    }

    async fn lastsave(&mut self) -> Result<i64> {
        integer(&self.command(&["LASTSAVE"]).await?, "LASTSAVE")
    }

    async fn bgsave(&mut self) -> Result<BgsaveReply> {
        match self.call(&[b"BGSAVE"]).await? {
            Reply::Error(e) if e.to_ascii_lowercase().contains("already in progress") => {
                Ok(BgsaveReply::AlreadyInProgress)
            }
            Reply::Error(e) => Err(resp::reply_error(&e)),
            _ => Ok(BgsaveReply::Started),
        }
    }

    async fn persistence(&mut self) -> Result<Persistence> {
        let text = self
            .command(&["INFO", "persistence"])
            .await?
            .text()
            .unwrap_or_default();
        let field = |k: &str| {
            text.lines()
                .find_map(|l| l.trim().strip_prefix(k))
                .map(str::to_owned)
        };
        Ok(Persistence {
            bgsave_in_progress: field("rdb_bgsave_in_progress:").as_deref() == Some("1"),
            last_bgsave_ok: field("rdb_last_bgsave_status:").as_deref() != Some("err"),
        })
    }
}

async fn sleep_or_cancel(d: Duration, cancel: &CancellationToken) -> Result<()> {
    tokio::select! {
        biased;
        () = cancel.cancelled() => Err(EngineError::Cancelled),
        () = tokio::time::sleep(d) => Ok(()),
    }
}

/// `BGSAVE` and wait until `LASTSAVE` changes (at most `timeout`, polling every `poll`).
/// Returns the new `LASTSAVE`. A save already running is waited for and a new one started,
/// so the RDB is never older than this call.
pub async fn bgsave_and_wait(
    probe: &mut dyn SaveProbe,
    timeout: Duration,
    poll: Duration,
    cancel: &CancellationToken,
) -> Result<i64> {
    let deadline = tokio::time::Instant::now() + timeout;
    let expired = || {
        EngineError::Timeout(format!(
            "redis: BGSAVE did not finish within {} s",
            timeout.as_secs()
        ))
    };
    let mut before = probe.lastsave().await?;
    // `LASTSAVE` has whole seconds: a save that already finished in this second would hide
    // ours.
    if before >= probe.server_time().await? {
        sleep_or_cancel(Duration::from_millis(1100), cancel).await?;
    }
    loop {
        match probe.bgsave().await? {
            BgsaveReply::Started => break,
            BgsaveReply::AlreadyInProgress => {
                if tokio::time::Instant::now() >= deadline {
                    return Err(expired());
                }
                sleep_or_cancel(poll, cancel).await?;
                before = before.max(probe.lastsave().await?);
            }
        }
    }
    loop {
        if tokio::time::Instant::now() >= deadline {
            return Err(expired());
        }
        sleep_or_cancel(poll, cancel).await?;
        let now = probe.lastsave().await?;
        if now > before {
            let state = probe.persistence().await?;
            if !state.last_bgsave_ok {
                return Err(EngineError::Protocol(
                    "redis: BGSAVE failed (rdb_last_bgsave_status:err); check the disk and \
                     the log of Redis"
                        .to_owned(),
                ));
            }
            return Ok(now);
        }
        // A failed save never moves `LASTSAVE`: it is over when nothing is saving and the
        // last status is an error (ours, since ours was running when BGSAVE answered).
        let state = probe.persistence().await?;
        if !state.bgsave_in_progress && !state.last_bgsave_ok {
            return Err(EngineError::Protocol(
                "redis: BGSAVE failed (rdb_last_bgsave_status:err); check that Redis can \
                 write in its folder and its log"
                    .to_owned(),
            ));
        }
    }
}

/// Where the RDB lives on the server (`CONFIG GET dir` and `dbfilename`).
pub async fn rdb_path(client: &mut RespClient) -> Result<String> {
    let dir = config_get(client, "dir").await?;
    let file = config_get(client, "dbfilename").await?;
    if file.contains('/') || file.is_empty() || !dir.starts_with('/') {
        return Err(EngineError::Protocol(format!(
            "redis: unexpected RDB location {dir}/{file}"
        )));
    }
    Ok(format!("{}/{file}", dir.trim_end_matches('/')))
}

async fn config_get(client: &mut RespClient, name: &str) -> Result<String> {
    match client.command(&["CONFIG", "GET", name]).await {
        Ok(Reply::Array(Some(items))) => items
            .get(1)
            .and_then(Reply::text)
            .ok_or_else(|| EngineError::Protocol(format!("redis: CONFIG GET {name} is empty"))),
        Ok(other) => Err(EngineError::Protocol(format!(
            "redis: unexpected CONFIG reply {other:?}"
        ))),
        Err(EngineError::Protocol(m)) if m.to_ascii_lowercase().contains("unknown command") => {
            Err(EngineError::PermissionDenied(
                "redis: CONFIG is disabled on this server, so Arka cannot find the RDB; copy it \
                 over the network instead"
                    .to_owned(),
            ))
        }
        Err(e) => Err(e),
    }
}

/// The arguments of `redis-cli --rdb` (never the password: it goes in `REDISCLI_AUTH`).
#[must_use]
pub fn rdb_args(info: &RedisConnInfo, file: &std::path::Path) -> Vec<std::ffi::OsString> {
    let mut args: Vec<std::ffi::OsString> = vec![
        "-h".into(),
        info.host.clone().into(),
        "-p".into(),
        info.port.to_string().into(),
    ];
    if let Some(user) = &info.user {
        args.push("--user".into());
        args.push(user.into());
    }
    args.push("--no-auth-warning".into());
    args.push("--rdb".into());
    args.push(file.as_os_str().to_owned());
    args
}

/// The environment of `redis-cli`.
fn rdb_env(info: &RedisConnInfo) -> Vec<(&'static str, String)> {
    info.password
        .as_ref()
        .map(|p| vec![("REDISCLI_AUTH", p.expose_secret().to_owned())])
        .unwrap_or_default()
}

/// The RDB of the server over the network with `redis-cli --rdb`, written to `out`. Returns
/// the bytes.
pub async fn fetch_rdb_with_cli<W>(
    info: &RedisConnInfo,
    out: &mut W,
    progress: &dyn ProgressSink,
    cancel: &CancellationToken,
) -> Result<u64>
where
    W: AsyncWrite + Unpin + ?Sized,
{
    crate::common::check_cancelled(cancel)?;
    let tool = cli_tools::find(&REDIS_CLI).await?;
    let private = PrivateDir::new("arka-redis").await?;
    let file = private.path().join("dump.rdb");
    tracing::info!(host = %info.host, port = info.port, tool = %tool.version_text, "redis-cli --rdb started");
    let mut child = crate::process::command(&tool.path)
        .args(rdb_args(info, &file))
        .envs(rdb_env(info))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(|e| EngineError::from_io(&e, &tool.path.display().to_string()))?;
    // Drained in parallel: a `redis-cli` that writes more than a pipe holds would block
    // `wait` forever.
    let stderr = crate::postgres::dump::collect_stderr(child.stderr.take());
    let status = tokio::select! {
        biased;
        () = cancel.cancelled() => {
            let _ = child.kill().await;
            let _ = stderr.await;
            return Err(EngineError::Cancelled);
        }
        status = child.wait() => status.map_err(|e| EngineError::from_io(&e, "redis-cli"))?,
    };
    let err = stderr.await.unwrap_or_default();
    if !status.success() {
        let last = err
            .lines()
            .rev()
            .find(|l| !l.trim().is_empty())
            .unwrap_or("failed");
        let lower = err.to_ascii_lowercase();
        let message = format!("redis-cli: {}", last.trim());
        return Err(if lower.contains("auth") || lower.contains("wrongpass") {
            EngineError::Auth(message)
        } else if lower.contains("connection refused") || lower.contains("could not connect") {
            EngineError::Network(message)
        } else {
            EngineError::Protocol(message)
        });
    }
    let mut source = tokio::fs::File::open(&file)
        .await
        .map_err(|e| EngineError::from_io(&e, "redis RDB"))?;
    let bytes = copy(&mut source, out, progress, cancel).await?;
    drop(private);
    Ok(bytes)
}

/// Copies a reader to `out`, reporting bytes.
pub async fn copy<R, W>(
    from: &mut R,
    out: &mut W,
    progress: &dyn ProgressSink,
    cancel: &CancellationToken,
) -> Result<u64>
where
    R: tokio::io::AsyncRead + Unpin + ?Sized,
    W: AsyncWrite + Unpin + ?Sized,
{
    let mut buf = vec![0u8; 256 * 1024];
    let mut total = 0u64;
    loop {
        let n = tokio::select! {
            biased;
            () = cancel.cancelled() => return Err(EngineError::Cancelled),
            n = from.read(&mut buf) => n.map_err(|e| EngineError::from_io(&e, "redis RDB"))?,
        };
        if n == 0 {
            break;
        }
        out.write_all(buf.get(..n).unwrap_or_default())
            .await
            .map_err(|e| EngineError::from_io(&e, "dump output"))?;
        total += n as u64;
        progress.report(Progress {
            bytes_done: total,
            items_done: 0,
            ..Progress::default()
        });
    }
    out.flush()
        .await
        .map_err(|e| EngineError::from_io(&e, "dump output"))?;
    Ok(total)
}

/// An RDB starts with `REDIS` and a 4-digit version.
#[must_use]
pub fn looks_like_rdb(head: &[u8]) -> bool {
    head.len() >= 9 && &head[..5] == b"REDIS" && head[5..9].iter().all(u8::is_ascii_digit)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn info_is_parsed() {
        let text = "# Server\r\nredis_version:7.4.1\r\n# Replication\r\nrole:master\r\n\
                    # Memory\r\nused_memory:1048576\r\n# Keyspace\r\ndb0:keys=12,expires=1,avg_ttl=0\r\ndb3:keys=4,expires=0,avg_ttl=0\r\n";
        let info = parse_info(text);
        assert_eq!(info.version, "7.4.1");
        assert_eq!(info.role, "master");
        assert_eq!(info.used_memory, Some(1_048_576));
        assert_eq!(info.keyspace, vec![("db0".into(), 12), ("db3".into(), 4)]);
    }

    #[test]
    fn the_password_is_never_an_argument() {
        let info = RedisConnInfo {
            host: "cache.internal".into(),
            port: 6380,
            user: Some("backup".into()),
            password: Some(SecretString::from("s3cret")),
            connect_timeout: Duration::from_secs(5),
        };
        let args: Vec<String> = rdb_args(&info, std::path::Path::new("/tmp/d/dump.rdb"))
            .iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert!(!args.iter().any(|a| a.contains("s3cret")));
        assert_eq!(
            args,
            [
                "-h",
                "cache.internal",
                "-p",
                "6380",
                "--user",
                "backup",
                "--no-auth-warning",
                "--rdb",
                "/tmp/d/dump.rdb"
            ]
        );
        assert_eq!(rdb_env(&info), vec![("REDISCLI_AUTH", "s3cret".to_owned())]);
    }

    #[test]
    fn rdb_files_are_recognised() {
        assert!(looks_like_rdb(b"REDIS0011\xfa\x09redis-ver"));
        assert!(!looks_like_rdb(b"PK\x03\x04"));
    }

    /// LASTSAVE changes after `saves_after` polls (never with `None`).
    struct FakeProbe {
        lastsave: i64,
        time: i64,
        polls: u32,
        saves_after: Option<u32>,
        busy: u32,
        ok: bool,
        bgsaves: u32,
    }

    #[async_trait]
    impl SaveProbe for FakeProbe {
        async fn server_time(&mut self) -> Result<i64> {
            Ok(self.time)
        }
        async fn lastsave(&mut self) -> Result<i64> {
            self.polls += 1;
            if self.bgsaves > 0 && self.saves_after.is_some_and(|n| self.polls > n) {
                self.lastsave = self.time + 1;
            }
            Ok(self.lastsave)
        }
        async fn bgsave(&mut self) -> Result<BgsaveReply> {
            if self.busy > 0 {
                self.busy -= 1;
                return Ok(BgsaveReply::AlreadyInProgress);
            }
            self.bgsaves += 1;
            Ok(BgsaveReply::Started)
        }
        async fn persistence(&mut self) -> Result<Persistence> {
            Ok(Persistence {
                bgsave_in_progress: false,
                last_bgsave_ok: self.ok,
            })
        }
    }

    fn fake(saves_after: Option<u32>) -> FakeProbe {
        FakeProbe {
            lastsave: 1_000,
            time: 2_000,
            polls: 0,
            saves_after,
            busy: 0,
            ok: true,
            bgsaves: 0,
        }
    }

    #[tokio::test(start_paused = true)]
    async fn waits_until_lastsave_changes() {
        let mut p = fake(Some(3));
        let cancel = CancellationToken::new();
        let at = bgsave_and_wait(
            &mut p,
            Duration::from_secs(60),
            Duration::from_millis(500),
            &cancel,
        )
        .await
        .unwrap();
        assert_eq!(at, 2_001);
        assert_eq!(p.bgsaves, 1);
    }

    #[tokio::test(start_paused = true)]
    async fn a_save_that_never_ends_times_out() {
        let mut p = fake(None);
        let cancel = CancellationToken::new();
        let err = bgsave_and_wait(
            &mut p,
            Duration::from_secs(10),
            Duration::from_millis(500),
            &cancel,
        )
        .await
        .unwrap_err();
        assert!(
            matches!(err, EngineError::Timeout(ref m) if m.contains("10 s")),
            "{err:?}"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_save_that_fails_without_moving_lastsave_is_an_error_at_once() {
        let mut p = fake(None);
        p.ok = false;
        let cancel = CancellationToken::new();
        let err = bgsave_and_wait(
            &mut p,
            Duration::from_secs(1_800),
            Duration::from_millis(500),
            &cancel,
        )
        .await
        .unwrap_err();
        assert!(matches!(err, EngineError::Protocol(ref m) if m.contains("BGSAVE failed")));
        assert!(p.polls < 5, "no waiting until the timeout");
    }

    #[tokio::test(start_paused = true)]
    async fn a_running_save_is_waited_for_and_a_failed_one_is_an_error() {
        let mut p = fake(Some(2));
        p.busy = 2;
        let cancel = CancellationToken::new();
        bgsave_and_wait(
            &mut p,
            Duration::from_secs(60),
            Duration::from_millis(500),
            &cancel,
        )
        .await
        .unwrap();
        assert_eq!(p.bgsaves, 1, "a new save after the running one");
        let mut p = fake(Some(1));
        p.ok = false;
        assert!(
            bgsave_and_wait(
                &mut p,
                Duration::from_secs(60),
                Duration::from_millis(500),
                &cancel
            )
            .await
            .is_err()
        );
        let mut p = fake(None);
        cancel.cancel();
        assert!(matches!(
            bgsave_and_wait(
                &mut p,
                Duration::from_secs(60),
                Duration::from_millis(500),
                &cancel
            )
            .await,
            Err(EngineError::Cancelled)
        ));
    }

    #[tokio::test(start_paused = true)]
    async fn a_save_in_this_second_is_not_mistaken_for_ours() {
        let mut p = fake(Some(1));
        p.lastsave = 2_000; // == server time
        let cancel = CancellationToken::new();
        let at = bgsave_and_wait(
            &mut p,
            Duration::from_secs(60),
            Duration::from_millis(500),
            &cancel,
        )
        .await
        .unwrap();
        assert!(at > 2_000);
    }
}
