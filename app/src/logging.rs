//! Logs (SDD §17), in `~/Library/Logs/Arka` on macOS and `%LOCALAPPDATA%\Arka\logs` on
//! Windows (`AppPaths::logs_dir`):
//! - stderr and a daily file `arka.log.<date>` (`RUST_LOG` overrides the default filter,
//!   `info`);
//! - the detailed log of each run, `runs/<run_id>.log` (SDD §8.2): every event of the Arka
//!   crates emitted inside the pipeline span ([`RUN_LOG_SPAN`]).

use std::fmt::Write as _;
use std::path::Path;

use arka_application::execution::RUN_LOG_SPAN;
use arka_application::ports::RunLogLevel;
use arka_domain::shared::RunId;
use arka_infrastructure::execution::FileRunLog;
use chrono::Utc;
use tracing::field::{Field, Visit};
use tracing::span::{Attributes, Id};
use tracing::{Event, Level, Subscriber};
use tracing_appender::non_blocking::WorkerGuard;
use tracing_subscriber::filter::{LevelFilter, Targets};
use tracing_subscriber::layer::{Context, SubscriberExt};
use tracing_subscriber::registry::LookupSpan;
use tracing_subscriber::util::SubscriberInitExt;
use tracing_subscriber::{EnvFilter, Layer, fmt};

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
        if let Err(e) = self.log.append(run, Utc::now(), level, &line) {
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

/// Installs the global subscriber. Keep the guard alive: it flushes the file on drop.
#[must_use]
pub fn init(logs_dir: &Path) -> Option<WorkerGuard> {
    let file = std::fs::create_dir_all(logs_dir).ok().map(|()| {
        tracing_appender::non_blocking(tracing_appender::rolling::daily(logs_dir, "arka.log"))
    });
    let (file_layer, guard) = match file {
        Some((writer, guard)) => (
            Some(
                fmt::layer()
                    .with_ansi(false)
                    .with_writer(writer)
                    .with_filter(env_filter()),
            ),
            Some(guard),
        ),
        None => (None, None),
    };
    let _ = tracing_subscriber::registry()
        .with(
            fmt::layer()
                .with_writer(std::io::stderr)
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
}
