//! Logs (SDD §17), in `~/Library/Logs/Arka` on macOS and `%LOCALAPPDATA%\Arka\logs` on
//! Windows (`AppPaths::logs_dir`):
//! - stderr and a daily file `arka.log.<date>` (`RUST_LOG` overrides the default filter,
//!   `info`);
//! - the detailed log of each run, `runs/<run_id>.log` (SDD §8.2): every event of the Arka
//!   crates emitted inside the pipeline span ([`RUN_LOG_SPAN`]).
//!
//! Every line goes through [`redact`] first (SDD §16): a password, token or key that slipped
//! into a message or a field (`password=…`, `PGPASSWORD=…`, `user:pass@host`,
//! `Bearer …`) is written as `***`.

use arka_time::Timestamp;
use std::borrow::Cow;
use std::fmt::Write as _;
use std::io;
use std::path::Path;

use arka_application::execution::RUN_LOG_SPAN;
use arka_application::ports::RunLogLevel;
use arka_domain::shared::RunId;
use arka_infrastructure::execution::FileRunLog;
use tracing::field::{Field, Visit};
use tracing::span::{Attributes, Id};
use tracing::{Event, Level, Subscriber};
use tracing_appender::non_blocking::WorkerGuard;
use tracing_subscriber::filter::{LevelFilter, Targets};
use tracing_subscriber::fmt::MakeWriter;
use tracing_subscriber::layer::{Context, SubscriberExt};
use tracing_subscriber::registry::LookupSpan;
use tracing_subscriber::util::SubscriberInitExt;
use tracing_subscriber::{EnvFilter, Layer, fmt};

/// What replaces a secret.
const MASK: &str = "***";

/// A `name=value` (or `name: value`) whose value is a secret: `password`, `PGPASSWORD`,
/// `MYSQL_PWD`, `api_key`, `client_secret`, `refresh_token`, `passphrase`… References and
/// ids (`secret_ref`, `key_id`) are not secrets.
fn is_secret_name(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    if name.ends_with("ref") || name.ends_with("_id") || name.ends_with("-id") {
        return false;
    }
    [
        "password",
        "passwd",
        "passphrase",
        "secret",
        "token",
        "credential",
    ]
    .iter()
    .any(|word| name.contains(word))
        || ["pwd", "pass", "apikey", "api_key", "api-key", "auth"]
            .iter()
            .any(|word| {
                name == *word
                    || name.strip_suffix(word).is_some_and(|rest| {
                        rest.ends_with('_') || rest.ends_with('-') || rest.ends_with('.')
                    })
            })
}

const fn is_name_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.')
}

/// The end of an unquoted value.
const fn ends_value(b: u8) -> bool {
    b.is_ascii_whitespace() || matches!(b, b'"' | b'\'' | b'&' | b';' | b',' | b')' | b'}' | b']')
}

/// Removes secrets from a log line: the value of a secret `name=value` / `name: value`
/// (also quoted and in JSON), the password of `scheme://user:password@host` and the token
/// of `Bearer …` / `Basic …`. Lines without any are returned as they are.
#[must_use]
pub fn redact(line: &str) -> Cow<'_, str> {
    let bytes = line.as_bytes();
    // (start, end) of every value to mask, in order and without overlaps.
    let mut spans: Vec<(usize, usize)> = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        // `name` [`"`] [spaces] (`=` | `:`) [spaces] value
        if is_name_byte(bytes[i]) && (i == 0 || !is_name_byte(bytes[i - 1])) {
            let start = i;
            let mut j = i;
            while j < bytes.len() && is_name_byte(bytes[j]) {
                j += 1;
            }
            let name = &line[start..j];
            let mut k = j;
            if k < bytes.len() && matches!(bytes[k], b'"' | b'\'') {
                k += 1;
            }
            while k < bytes.len() && bytes[k] == b' ' {
                k += 1;
            }
            let separator = k < bytes.len()
                && (bytes[k] == b'=' || (bytes[k] == b':' && !line[k..].starts_with("://")));
            if separator && is_secret_name(name) {
                k += 1;
                while k < bytes.len() && bytes[k] == b' ' {
                    k += 1;
                }
                let (value_start, value_end) = match bytes.get(k) {
                    Some(&quote @ (b'"' | b'\'')) => {
                        let end = line[k + 1..]
                            .find(quote as char)
                            .map_or(bytes.len(), |e| k + 1 + e);
                        (k + 1, end)
                    }
                    _ => {
                        let mut end = k;
                        while end < bytes.len() && !ends_value(bytes[end]) {
                            end += 1;
                        }
                        (k, end)
                    }
                };
                if value_end > value_start {
                    spans.push((value_start, value_end));
                }
                i = value_end.max(j);
                continue;
            }
            // `Bearer <token>` / `Basic <base64>`.
            let lower = name.to_ascii_lowercase();
            if (lower == "bearer" || lower == "basic") && bytes.get(j) == Some(&b' ') {
                let token_start = j + 1;
                let mut end = token_start;
                while end < bytes.len()
                    && (bytes[end].is_ascii_alphanumeric()
                        || matches!(bytes[end], b'-' | b'.' | b'_' | b'~' | b'+' | b'/' | b'='))
                {
                    end += 1;
                }
                let long_enough = if lower == "bearer" { 1 } else { 12 };
                if end - token_start >= long_enough {
                    spans.push((token_start, end));
                    i = end;
                    continue;
                }
            }
            i = j;
            continue;
        }
        // `scheme://user:password@host`
        if bytes[i..].starts_with(b"://") {
            let start = i + 3;
            let mut end = start;
            while end < bytes.len() && !bytes[end].is_ascii_whitespace() && bytes[end] != b'/' {
                end += 1;
            }
            if let Some(at) = line[start..end].rfind('@')
                && let Some(colon) = line[start..start + at].find(':')
            {
                let (from, to) = (start + colon + 1, start + at);
                if to > from {
                    spans.push((from, to));
                }
            }
            i = end;
            continue;
        }
        i += 1;
    }
    if spans.is_empty() {
        return Cow::Borrowed(line);
    }
    let mut out = String::with_capacity(line.len());
    let mut last = 0;
    for (from, to) in spans {
        out.push_str(&line[last..from]);
        out.push_str(MASK);
        last = to;
    }
    out.push_str(&line[last..]);
    Cow::Owned(out)
}

/// A writer that redacts what it writes. The `fmt` layers write each event with a single
/// `write_all`, so a secret is never split between two calls.
pub struct RedactingWriter<W>(W);

impl<W: io::Write> io::Write for RedactingWriter<W> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        match std::str::from_utf8(buf) {
            Ok(text) => self.0.write_all(redact(text).as_bytes())?,
            Err(_) => self
                .0
                .write_all(redact(&String::from_utf8_lossy(buf)).as_bytes())?,
        }
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        self.0.flush()
    }
}

/// [`MakeWriter`] of [`RedactingWriter`]s.
pub struct Redacting<M>(pub M);

impl<'a, M: MakeWriter<'a>> MakeWriter<'a> for Redacting<M> {
    type Writer = RedactingWriter<M::Writer>;

    fn make_writer(&'a self) -> Self::Writer {
        RedactingWriter(self.0.make_writer())
    }
}

fn env_filter() -> EnvFilter {
    EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info"))
}

/// The run of a pipeline span (span extension).
struct RunOfSpan(RunId);

#[derive(Default)]
struct RunIdVisitor(Option<String>);

impl Visit for RunIdVisitor {
    fn record_str(&mut self, field: &Field, value: &str) {
        if field.name() == "run_id" {
            self.0 = Some(value.to_owned());
        }
    }

    fn record_debug(&mut self, field: &Field, value: &dyn std::fmt::Debug) {
        if field.name() == "run_id" {
            self.0 = Some(format!("{value:?}"));
        }
    }
}

/// `message k=v k=v` (without `run_id`, implied by the file).
#[derive(Default)]
struct MessageVisitor {
    message: String,
    fields: String,
}

impl Visit for MessageVisitor {
    fn record_debug(&mut self, field: &Field, value: &dyn std::fmt::Debug) {
        match field.name() {
            "message" => {
                let _ = write!(self.message, "{value:?}");
            }
            "run_id" => {}
            name => {
                let _ = write!(self.fields, " {name}={value:?}");
            }
        }
    }

    fn record_str(&mut self, field: &Field, value: &str) {
        match field.name() {
            "message" => self.message.push_str(value),
            "run_id" => {}
            name => {
                let _ = write!(self.fields, " {name}={value}");
            }
        }
    }
}

/// Writes the events of each run to its own file.
pub struct RunLogLayer {
    log: FileRunLog,
}

impl RunLogLayer {
    #[must_use]
    pub fn new(dir: &Path) -> Self {
        Self {
            log: FileRunLog::new(dir),
        }
    }
}

impl<S> Layer<S> for RunLogLayer
where
    S: Subscriber + for<'a> LookupSpan<'a>,
{
    fn on_new_span(&self, attrs: &Attributes<'_>, id: &Id, ctx: Context<'_, S>) {
        if attrs.metadata().name() != RUN_LOG_SPAN {
            return;
        }
        let mut visitor = RunIdVisitor::default();
        attrs.record(&mut visitor);
        if let (Some(run), Some(span)) = (
            visitor.0.and_then(|raw| raw.parse::<RunId>().ok()),
            ctx.span(id),
        ) {
            span.extensions_mut().insert(RunOfSpan(run));
        }
    }

    fn on_event(&self, event: &Event<'_>, ctx: Context<'_, S>) {
        let Some(scope) = ctx.event_scope(event) else {
            return;
        };
        let Some(run) = scope
            .from_root()
            .find_map(|span| span.extensions().get::<RunOfSpan>().map(|r| r.0))
        else {
            return;
        };
        let mut visitor = MessageVisitor::default();
        event.record(&mut visitor);
        let level = match *event.metadata().level() {
            Level::ERROR => RunLogLevel::Error,
            Level::WARN => RunLogLevel::Warn,
            Level::INFO => RunLogLevel::Info,
            Level::DEBUG | Level::TRACE => RunLogLevel::Debug,
        };
        let line = format!("{}{}", visitor.message, visitor.fields);
        if let Err(e) = self
            .log
            .append(run, Timestamp::now(), level, &redact(&line))
        {
            eprintln!("run log not written: {e}");
        }
    }
}

/// Filter of the run logs: the Arka crates, debug and up.
#[must_use]
pub fn run_log_targets() -> Targets {
    Targets::new()
        .with_target("arka_application", LevelFilter::DEBUG)
        .with_target("arka_infrastructure", LevelFilter::DEBUG)
        .with_target("arka_engines", LevelFilter::DEBUG)
}

/// Days of `arka.log.<date>` kept: older files are deleted when the day changes.
const MAX_LOG_FILES: usize = 14;

/// The most `arka.log` grows in a day (SDD §17).
const MAX_LOG_BYTES_PER_DAY: u64 = 50_000_000;

/// A writer that stops writing once a day has used its budget: a component that logs in a
/// loop must never fill the disk. The day is the UTC day, the same one the daily file
/// rotates on. Past the cap, one line says so and the rest of the day is dropped.
pub struct DailyCap<W> {
    inner: W,
    cap: u64,
    day: u64,
    written: u64,
    dropped: bool,
    today: fn() -> u64,
}

fn utc_day() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() / 86_400)
}

impl<W: io::Write> DailyCap<W> {
    #[must_use]
    pub fn new(inner: W, cap: u64) -> Self {
        Self::with_clock(inner, cap, utc_day)
    }

    fn with_clock(inner: W, cap: u64, today: fn() -> u64) -> Self {
        Self {
            inner,
            cap,
            day: today(),
            written: 0,
            dropped: false,
            today,
        }
    }
}

impl<W: io::Write> io::Write for DailyCap<W> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let day = (self.today)();
        if day != self.day {
            self.day = day;
            self.written = 0;
            self.dropped = false;
        }
        if self.written + buf.len() as u64 > self.cap {
            if !self.dropped {
                self.dropped = true;
                let note = format!(
                    "log limit reached: arka.log already has {} MB today; later lines are dropped until tomorrow\n",
                    self.cap / 1_000_000
                );
                self.inner.write_all(note.as_bytes())?;
            }
            // Pretend it was written: the caller must not retry.
            return Ok(buf.len());
        }
        let n = self.inner.write(buf)?;
        self.written += n as u64;
        Ok(n)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

/// Installs the global subscriber. Keep the guard alive: it flushes the file on drop.
#[must_use]
pub fn init(logs_dir: &Path) -> Option<WorkerGuard> {
    let file = std::fs::create_dir_all(logs_dir)
        .ok()
        .and_then(|()| {
            tracing_appender::rolling::Builder::new()
                .rotation(tracing_appender::rolling::Rotation::DAILY)
                .filename_prefix("arka.log")
                .max_log_files(MAX_LOG_FILES)
                .build(logs_dir)
                .map_err(|e| eprintln!("log file not opened: {e}"))
                .ok()
        })
        .map(|appender| {
            tracing_appender::non_blocking(DailyCap::new(appender, MAX_LOG_BYTES_PER_DAY))
        });
    let (file_layer, guard) = match file {
        Some((writer, guard)) => (
            Some(
                fmt::layer()
                    .with_ansi(false)
                    .with_writer(Redacting(writer))
                    .with_filter(env_filter()),
            ),
            Some(guard),
        ),
        None => (None, None),
    };
    let _ = tracing_subscriber::registry()
        .with(
            fmt::layer()
                .with_writer(Redacting(std::io::stderr))
                .with_filter(env_filter()),
        )
        .with(file_layer)
        .with(RunLogLayer::new(&logs_dir.join("runs")).with_filter(run_log_targets()))
        .try_init();
    guard
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use std::io::Write as _;
    use std::sync::atomic::{AtomicU64, Ordering};

    static DAY: AtomicU64 = AtomicU64::new(1);

    fn fake_day() -> u64 {
        DAY.load(Ordering::SeqCst)
    }

    #[test]
    fn the_daily_cap_drops_lines_until_the_next_day() {
        let mut w = super::DailyCap::with_clock(Vec::new(), 100, fake_day);
        for _ in 0..50 {
            w.write_all(b"0123456789\n").unwrap();
        }
        let text = String::from_utf8(w.inner.clone()).unwrap();
        assert_eq!(text.matches("0123456789").count(), 9, "{text}");
        assert_eq!(text.matches("log limit reached").count(), 1, "{text}");
        DAY.store(2, Ordering::SeqCst);
        w.write_all(b"new day\n").unwrap();
        assert!(
            String::from_utf8(w.inner.clone())
                .unwrap()
                .ends_with("new day\n")
        );
    }

    use arka_application::ports::RunLogReader;

    use super::*;

    #[tokio::test]
    async fn events_inside_a_run_span_go_to_its_log() {
        let dir = tempfile::tempdir().unwrap();
        let subscriber = tracing_subscriber::registry()
            .with(RunLogLayer::new(dir.path()).with_filter(LevelFilter::DEBUG));
        let run = RunId::new();
        tracing::subscriber::with_default(subscriber, || {
            tracing::info!("outside any run");
            let span = tracing::info_span!(RUN_LOG_SPAN, run_id = %run);
            let _entered = span.enter();
            tracing::info!("Extracción: inicio");
            let inner = tracing::debug_span!("phase");
            let _inner = inner.enter();
            tracing::warn!(path = "/var/www/a.txt", "file vanished");
        });
        let lines = FileRunLog::new(dir.path()).read(run).await.unwrap();
        assert_eq!(lines.len(), 2, "{lines:?}");
        assert_eq!(lines[0].message, "Extracción: inicio");
        assert_eq!(lines[1].level, RunLogLevel::Warn);
        assert_eq!(lines[1].message, "file vanished path=/var/www/a.txt");
    }

    #[test]
    fn secrets_are_redacted() {
        let cases = [
            (
                "connect password=hunter2 host=db",
                "connect password=*** host=db",
            ),
            (
                "env PGPASSWORD=s3cr3t MYSQL_PWD=x1 PATH=/bin",
                "env PGPASSWORD=*** MYSQL_PWD=*** PATH=/bin",
            ),
            (
                "dsn mysql://root:toor@10.0.0.1:3306/shop",
                "dsn mysql://root:***@10.0.0.1:3306/shop",
            ),
            (
                "https://user:p%40ss@host/x and more",
                "https://user:***@host/x and more",
            ),
            (
                "Authorization: Bearer eyJhbGciOi.abc-_",
                "Authorization: Bearer ***",
            ),
            ("header Basic dXNlcjpwYXNzd29yZA==", "header Basic ***"),
            (
                "{\"password\":\"a b\",\"user\":\"x\"}",
                "{\"password\":\"***\",\"user\":\"x\"}",
            ),
            (
                "api_key='k 1' token: abc,next",
                "api_key='***' token: ***,next",
            ),
            (
                "client_secret=zz&refresh_token=yy",
                "client_secret=***&refresh_token=***",
            ),
            ("--password=pw --user=root", "--password=*** --user=root"),
            ("Conexión ñ://x:clave@h", "Conexión ñ://x:***@h"),
        ];
        for (input, expected) in cases {
            assert_eq!(redact(input), expected, "{input}");
        }
    }

    #[test]
    fn ordinary_lines_are_left_alone() {
        for line in [
            "Extracción: inicio",
            "file vanished path=/var/www/a.txt",
            "secret_ref=arka/destination/1/encryption key_id=ab12",
            "https://example.com/a:b@c is a path, not credentials",
            "ssh://deploy@web-01:22",
            "basic preset chosen",
            "PWD_dir=/x passive=true",
            "ratio: 0.85",
            "Extracción: inicio · ñandú=sí",
        ] {
            assert!(matches!(redact(line), Cow::Borrowed(_)), "{line}");
        }
    }

    #[test]
    fn the_writers_and_the_run_log_redact() {
        use std::io::Write as _;
        let mut out = Vec::new();
        RedactingWriter(&mut out)
            .write_all(b"pass=abc ok\n")
            .unwrap();
        assert_eq!(out, b"pass=*** ok\n");

        let dir = tempfile::tempdir().unwrap();
        let subscriber = tracing_subscriber::registry()
            .with(RunLogLayer::new(dir.path()).with_filter(LevelFilter::DEBUG));
        let run = RunId::new();
        tracing::subscriber::with_default(subscriber, || {
            let span = tracing::info_span!(RUN_LOG_SPAN, run_id = %run);
            let _entered = span.enter();
            tracing::info!(dsn = "postgres://a:pw@h/db", "connect PGPASSWORD=pw");
        });
        let log = std::fs::read_to_string(dir.path().join(format!("{run}.log"))).unwrap();
        assert!(!log.contains("pw@") && !log.contains("=pw"), "{log}");
        assert!(log.contains("PGPASSWORD=***"), "{log}");
    }
}
