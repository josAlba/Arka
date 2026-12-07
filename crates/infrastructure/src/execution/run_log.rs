//! The detailed log of each run (SDD §8.2): one text file per run,
//! `~/Library/Logs/Arka/runs/<run_id>.log`, one line per event:
//! `<RFC 3339>\t<LEVEL>\t<message>`.
//!
//! The app appends the events of the pipeline span (a tracing layer); `GetRunDetail` reads
//! them back through [`RunLogReader`].

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use arka_application::ports::{
    Clock, RunLogLevel, RunLogLine, RunLogReader, Settings, SettingsRepository, StoreError,
};
use arka_domain::shared::RunId;
use arka_time::{SignedDuration, Timestamp};
use async_trait::async_trait;
use tokio::sync::Notify;
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

/// Lines read at most (the newest are kept).
pub const MAX_LINES: usize = 5_000;

/// Run logs not modified for this long are deleted ([`spawn_run_log_rotation`]).
pub const RUN_LOG_MAX_AGE: SignedDuration = SignedDuration::from_hours(2160);

/// How often the rotation runs (besides at start-up).
pub const RUN_LOG_ROTATION_EVERY: Duration = Duration::from_secs(24 * 3600);

/// Run logs in a folder.
/// The most a run log grows (SDD §17).
pub const MAX_RUN_LOG_BYTES: u64 = 20_000_000;

#[derive(Debug, Clone)]
pub struct FileRunLog {
    dir: PathBuf,
}

const fn level_str(level: RunLogLevel) -> &'static str {
    match level {
        RunLogLevel::Debug => "DEBUG",
        RunLogLevel::Info => "INFO",
        RunLogLevel::Warn => "WARN",
        RunLogLevel::Error => "ERROR",
    }
}

fn level_of(raw: &str) -> Option<RunLogLevel> {
    Some(match raw {
        "TRACE" | "DEBUG" => RunLogLevel::Debug,
        "INFO" => RunLogLevel::Info,
        "WARN" => RunLogLevel::Warn,
        "ERROR" => RunLogLevel::Error,
        _ => return None,
    })
}

fn parse_line(line: &str) -> Option<RunLogLine> {
    let mut parts = line.splitn(3, '\t');
    let at = arka_time::parse(parts.next()?).ok()?;
    let level = level_of(parts.next()?)?;
    Some(RunLogLine {
        at,
        level,
        message: parts.next().unwrap_or_default().to_owned(),
    })
}

impl FileRunLog {
    #[must_use]
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self { dir: dir.into() }
    }

    #[must_use]
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// `<dir>/<run_id>.log`.
    #[must_use]
    pub fn path(&self, run: RunId) -> PathBuf {
        self.dir.join(format!("{run}.log"))
    }

    /// Appends one line (blocking; called from a tracing layer). Newlines in the message
    /// are flattened so every event stays on one line.
    pub fn append(
        &self,
        run: RunId,
        at: Timestamp,
        level: RunLogLevel,
        message: &str,
    ) -> std::io::Result<()> {
        std::fs::create_dir_all(&self.dir)?;
        let mut file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(self.path(run))?;
        // A run that logs in a loop must not fill the disk: past the cap, one last line says
        // so and the rest is dropped.
        let len = file.metadata()?.len();
        if len >= MAX_RUN_LOG_BYTES {
            return Ok(());
        }
        let message = message.replace(['\n', '\r'], " ").replace('\t', " ");
        let line = format!(
            "{}\t{}\t{message}\n",
            arka_time::format_millis(at),
            level_str(level)
        );
        if len + line.len() as u64 > MAX_RUN_LOG_BYTES {
            return writeln!(
                file,
                "{}\t{}\tlog truncated: it reached {} MB, later lines were dropped",
                arka_time::format_millis(at),
                level_str(RunLogLevel::Warn),
                MAX_RUN_LOG_BYTES / 1_000_000
            );
        }
        file.write_all(line.as_bytes())
    }
}

impl FileRunLog {
    /// Deletes the `*.log` files of the folder last modified before `now - max_age`.
    /// Returns how many were deleted. A missing folder is not an error.
    pub async fn purge_older_than(
        &self,
        max_age: SignedDuration,
        now: Timestamp,
    ) -> std::io::Result<u32> {
        let dir = self.dir.clone();
        let limit = now - max_age;
        tokio::task::spawn_blocking(move || {
            let entries = match std::fs::read_dir(&dir) {
                Ok(entries) => entries,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(0),
                Err(e) => return Err(e),
            };
            let mut removed = 0;
            for entry in entries.flatten() {
                let path = entry.path();
                if path.extension().is_none_or(|ext| ext != "log") {
                    continue;
                }
                let Ok(meta) = entry.metadata() else { continue };
                if !meta.is_file() {
                    continue;
                }
                let Ok(modified) = meta.modified() else {
                    continue;
                };
                if Timestamp::try_from(modified).unwrap_or(Timestamp::UNIX_EPOCH) < limit {
                    match std::fs::remove_file(&path) {
                        Ok(()) => removed += 1,
                        Err(e) => {
                            tracing::warn!(path = %path.display(), error = %e, "run log not purged");
                        }
                    }
                }
            }
            Ok(removed)
        })
        .await
        .map_err(std::io::Error::other)?
    }
}

/// Purges the run logs older than [`RUN_LOG_MAX_AGE`] now and then every `every`, until
/// `cancel`.
pub fn spawn_run_log_rotation(
    log: FileRunLog,
    clock: Arc<dyn Clock>,
    every: Duration,
    cancel: CancellationToken,
) -> JoinHandle<()> {
    tokio::spawn(async move {
        let mut ticker = tokio::time::interval(every);
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            tokio::select! {
                biased;
                () = cancel.cancelled() => break,
                _ = ticker.tick() => {}
            }
            match log.purge_older_than(RUN_LOG_MAX_AGE, clock.now()).await {
                Ok(0) => {}
                Ok(n) => tracing::info!(removed = n, "old run logs purged"),
                Err(e) => tracing::warn!(error = %e, "run logs not purged"),
            }
        }
    })
}

/// Like [`spawn_run_log_rotation`], but the age comes from the settings
/// (`run_log_retention_days`, Ajustes → Ejecución) and `wake` purges again right away (after
/// the user changed the days).
pub fn spawn_run_log_rotation_with_settings(
    log: FileRunLog,
    clock: Arc<dyn Clock>,
    settings: Arc<dyn SettingsRepository>,
    every: Duration,
    wake: Arc<Notify>,
    cancel: CancellationToken,
) -> JoinHandle<()> {
    tokio::spawn(async move {
        let mut ticker = tokio::time::interval(every);
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            tokio::select! {
                biased;
                () = cancel.cancelled() => break,
                _ = ticker.tick() => {}
                () = wake.notified() => {}
            }
            let days = match settings.get().await {
                Ok(s) => s.run_log_retention_days,
                Err(e) => {
                    tracing::warn!(error = %e, "run log retention unknown; keeping the default");
                    Settings::DEFAULT_RUN_LOG_RETENTION_DAYS
                }
            };
            let max_age = SignedDuration::from_hours(24 * (i64::from(days.max(1))));
            match log.purge_older_than(max_age, clock.now()).await {
                Ok(0) => {}
                Ok(n) => tracing::info!(removed = n, days, "old run logs purged"),
                Err(e) => tracing::warn!(error = %e, "run logs not purged"),
            }
        }
    })
}

#[async_trait]
impl RunLogReader for FileRunLog {
    fn location(&self, run: RunId) -> String {
        self.path(run).to_string_lossy().into_owned()
    }

    async fn read(&self, run: RunId) -> Result<Vec<RunLogLine>, StoreError> {
        let path = self.path(run);
        let text = match tokio::fs::read_to_string(&path).await {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => return Err(StoreError::Io(format!("{}: {e}", path.display()))),
        };
        let lines: Vec<RunLogLine> = text.lines().filter_map(parse_line).collect();
        let skip = lines.len().saturating_sub(MAX_LINES);
        Ok(lines.into_iter().skip(skip).collect())
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    #[tokio::test]
    async fn appends_and_reads_back() {
        let dir = tempfile::tempdir().unwrap();
        let log = FileRunLog::new(dir.path().join("runs"));
        let run = RunId::new();
        assert!(log.read(run).await.unwrap().is_empty(), "no log yet");
        let at = Timestamp::now();
        log.append(run, at, RunLogLevel::Info, "Preparación: inicio")
            .unwrap();
        log.append(run, at, RunLogLevel::Warn, "a\nb\tc").unwrap();
        let lines = log.read(run).await.unwrap();
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0].message, "Preparación: inicio");
        assert_eq!(lines[1].level, RunLogLevel::Warn);
        assert_eq!(lines[1].message, "a b c");
        // A native path: `…\runs\<id>.log` on Windows.
        assert!(
            std::path::Path::new(&log.location(run))
                .ends_with(std::path::Path::new("runs").join(format!("{run}.log")))
        );
        assert!(parse_line("garbage").is_none());
    }

    #[tokio::test]
    async fn a_run_log_stops_growing_at_its_cap() {
        let dir = tempfile::tempdir().unwrap();
        let log = FileRunLog::new(dir.path());
        let run = RunId::new();
        let at = Timestamp::now();
        let chunk = "x".repeat(100_000);
        for _ in 0..(MAX_RUN_LOG_BYTES / 100_000 + 50) {
            log.append(run, at, RunLogLevel::Debug, &chunk).unwrap();
        }
        let size = std::fs::metadata(log.path(run)).unwrap().len();
        assert!(size <= MAX_RUN_LOG_BYTES + 200, "{size}");
        let lines = log.read(run).await.unwrap();
        assert!(lines.last().unwrap().message.starts_with("log truncated"));
    }

    #[tokio::test]
    async fn purges_only_old_run_logs() {
        let dir = tempfile::tempdir().unwrap();
        let log = FileRunLog::new(dir.path());
        let now = Timestamp::now();
        let old = dir.path().join("old.log");
        let recent = dir.path().join("recent.log");
        let other = dir.path().join("old.txt");
        for f in [&old, &recent, &other] {
            std::fs::write(f, "x").unwrap();
        }
        let long_ago = std::time::SystemTime::now() - Duration::from_secs(91 * 24 * 3600);
        for f in [&old, &other] {
            std::fs::File::options()
                .write(true)
                .open(f)
                .unwrap()
                .set_modified(long_ago)
                .unwrap();
        }
        assert_eq!(log.purge_older_than(RUN_LOG_MAX_AGE, now).await.unwrap(), 1);
        assert!(!old.exists());
        assert!(recent.exists() && other.exists());
        let missing = FileRunLog::new(dir.path().join("missing"));
        assert_eq!(
            missing
                .purge_older_than(RUN_LOG_MAX_AGE, now)
                .await
                .unwrap(),
            0
        );
    }
}
