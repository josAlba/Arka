//! The periodic report (SDD §10.14, RF-53): a pure summary over the read models — copies
//! made and failed, tasks without a correct copy for longer than their period, the space of
//! the storage and its growth, open alerts and the verification — its schedule, and its HTML
//! and plain text. It never contains secrets nor file contents: names, figures and `arka://`
//! links.

use std::collections::BTreeMap;
use std::fmt::Write as _;

use arka_domain::ops::Severity;
use arka_domain::shared::{ByteSize, PlanId};
use arka_time::civil::Date;
use arka_time::{SignedDuration, Span, TimeZone, Timestamp};

use super::ports::{
    DrillReportSummary, OpenAlert, ReportFrequency, ReportSchedule, RunSpan, SpaceSample,
    SpanOutcome, VerificationSummary,
};
use crate::format;
use crate::ports::{ResourceRow, ServerRow};

// --- Schedule --------------------------------------------------------------------------------

/// The first report time of `schedule` strictly after `after`, in the time zone `tz`.
#[must_use]
pub fn next_report(
    schedule: &ReportSchedule,
    after: Timestamp,
    tz: &TimeZone,
) -> Option<Timestamp> {
    let local = after.to_zoned_datetime(tz.clone()).date();
    // At most a month and a bit ahead; DST gaps skip a day.
    for offset in 0..40 {
        let day = local + SignedDuration::from_hours(24 * (offset));
        if !matches_day(schedule, day) {
            continue;
        }
        let hour = i8::try_from(schedule.hour.min(23)).ok()?;
        let minute = i8::try_from(schedule.minute.min(59)).ok()?;
        let Some(time) = jiff_time(hour, minute) else {
            continue;
        };
        let Some(at) = day.to_datetime(time).to_zoned_datetime(tz.clone()).ok() else {
            continue;
        };
        let at = at.timestamp();
        if at > after {
            return Some(at);
        }
    }
    None
}

fn jiff_time(hour: i8, minute: i8) -> Option<arka_time::civil::Time> {
    arka_time::civil::Time::new(hour, minute, 0, 0).ok()
}

fn matches_day(schedule: &ReportSchedule, day: Date) -> bool {
    match schedule.frequency {
        ReportFrequency::Daily => true,
        ReportFrequency::Weekly => u8::try_from(day.weekday() as i8).ok() == Some(schedule.weekday),
        ReportFrequency::Monthly => {
            u8::try_from(day.day()).ok() == Some(schedule.day_of_month.clamp(1, 28))
        }
    }
}

/// The period a report sent at `to` covers: the last day, week or month.
#[must_use]
pub fn report_period(frequency: ReportFrequency, to: Timestamp) -> (Timestamp, Timestamp) {
    let from = match frequency {
        ReportFrequency::Daily => to - SignedDuration::from_hours(24),
        ReportFrequency::Weekly => to - SignedDuration::from_hours(168),
        ReportFrequency::Monthly => to
            .to_zoned_datetime(TimeZone::UTC)
            .checked_sub(Span::new().months(1))
            .map(|z| z.timestamp())
            .unwrap_or(to - SignedDuration::from_hours(720)),
    };
    (from, to)
}

/// Whether a report is due at `now` (`last` is when the previous one went out).
#[must_use]
pub fn report_due(
    schedule: &ReportSchedule,
    last: Timestamp,
    now: Timestamp,
    tz: &TimeZone,
) -> bool {
    schedule.enabled && next_report(schedule, last, tz).is_some_and(|due| due <= now)
}

// --- Content ---------------------------------------------------------------------------------

/// Counts of the runs of the period.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct RunTotals {
    pub succeeded: u32,
    /// Correct, with warnings.
    pub warnings: u32,
    pub failed: u32,
    pub cancelled: u32,
    /// Stored by the versions of the period.
    pub stored_bytes: u64,
}

/// A task that failed in the period.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReportFailure {
    pub plan_id: PlanId,
    pub plan_name: String,
    pub server_name: String,
    pub failures: u32,
    pub last_at: Timestamp,
}

/// A task without a correct copy for longer than its period.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StalePlan {
    pub plan_id: PlanId,
    pub plan_name: String,
    pub server_name: String,
    pub last_success: Option<Timestamp>,
    /// Its period (the gap between two fires).
    pub every: SignedDuration,
}

/// Where the copies are stored, with the growth of the period.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StorageLine {
    pub name: String,
    pub used_bytes: u64,
    /// May be negative (retention freed space).
    pub growth_bytes: i64,
    pub free_bytes: Option<u64>,
    pub total_bytes: Option<u64>,
    pub level: String,
}

/// An open alert, by severity.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReportAlert {
    pub title: String,
    pub severity: Severity,
    pub count: u32,
}

/// The report.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WeeklyReport {
    pub from: Timestamp,
    pub to: Timestamp,
    /// The computer that makes the copies.
    pub host: String,
    pub runs: RunTotals,
    pub failures: Vec<ReportFailure>,
    pub stale: Vec<StalePlan>,
    pub storage: Vec<StorageLine>,
    /// Servers low on space.
    pub low_space: Vec<SpaceSample>,
    pub alerts: Vec<ReportAlert>,
    pub verification: VerificationSummary,
    /// Enabled tasks.
    pub plans: u32,
    /// The restore drills of the period (SDD §10.11).
    pub drills: DrillReportSummary,
}

impl WeeklyReport {
    /// Nothing needs attention.
    #[must_use]
    pub fn all_good(&self) -> bool {
        self.runs.failed == 0
            && self.stale.is_empty()
            && self.low_space.is_empty()
            && self.alerts.is_empty()
            && self.verification.damaged_now == 0
            && self.drills.failed == 0
    }
}

/// What the report is built from.
pub struct ReportInputs<'a> {
    pub from: Timestamp,
    pub to: Timestamp,
    pub host: String,
    pub resources: &'a [ResourceRow],
    pub servers: &'a [ServerRow],
    pub runs: &'a [RunSpan],
    /// The period of each scheduled plan.
    pub periods: &'a BTreeMap<PlanId, SignedDuration>,
    pub stored_now: u64,
    pub stored_before: u64,
    pub space: &'a [SpaceSample],
    pub alerts: &'a [OpenAlert],
    pub verification: VerificationSummary,
    pub drills: DrillReportSummary,
}

/// A task is late after 1.5 periods plus an hour of margin without a correct copy.
fn is_stale(last: Option<Timestamp>, every: SignedDuration, ran: bool, now: Timestamp) -> bool {
    let limit = every + every / 2 + SignedDuration::from_hours(1);
    match last {
        Some(at) => now - at > limit,
        // Never correct: only a task that already tried (a new one is not late).
        None => ran,
    }
}

/// Builds the report (pure).
#[must_use]
pub fn build_report(input: &ReportInputs<'_>) -> WeeklyReport {
    let server_name = |id| {
        input
            .servers
            .iter()
            .find(|s| s.id == id)
            .map_or_else(|| "un servidor".to_owned(), |s| s.name.clone())
    };
    let resource = |id: PlanId| input.resources.iter().find(|r| r.plan_id == id);
    let mut runs = RunTotals::default();
    let mut failures: BTreeMap<PlanId, ReportFailure> = BTreeMap::new();
    for span in input.runs {
        let Some(ended) = span.finished_at else {
            continue;
        };
        if ended < input.from || ended >= input.to {
            continue;
        }
        match span.outcome {
            SpanOutcome::Succeeded => runs.succeeded += 1,
            SpanOutcome::Warning => runs.warnings += 1,
            SpanOutcome::Cancelled => runs.cancelled += 1,
            SpanOutcome::Running => {}
            SpanOutcome::Failed => {
                runs.failed += 1;
                let entry = failures
                    .entry(span.plan_id)
                    .or_insert_with(|| ReportFailure {
                        plan_id: span.plan_id,
                        plan_name: resource(span.plan_id)
                            .map_or_else(|| "una tarea".to_owned(), |r| r.plan_name.clone()),
                        server_name: server_name(span.server_id),
                        failures: 0,
                        last_at: ended,
                    });
                entry.failures += 1;
                entry.last_at = entry.last_at.max(ended);
            }
        }
        if matches!(span.outcome, SpanOutcome::Succeeded | SpanOutcome::Warning) {
            runs.stored_bytes += span.stored_bytes.unwrap_or(0);
        }
    }
    let mut failures: Vec<_> = failures.into_values().collect();
    failures.sort_by(|a, b| b.failures.cmp(&a.failures).then(b.last_at.cmp(&a.last_at)));

    let mut stale: Vec<StalePlan> = input
        .resources
        .iter()
        .filter(|r| r.enabled)
        .filter_map(|r| {
            let every = *input.periods.get(&r.plan_id)?;
            is_stale(r.last_success_at, every, r.last_run.is_some(), input.to).then(|| StalePlan {
                plan_id: r.plan_id,
                plan_name: r.plan_name.clone(),
                server_name: server_name(r.server_id),
                last_success: r.last_success_at,
                every,
            })
        })
        .collect();
    stale.sort_by_key(|s| s.last_success);

    let this_mac = input.space.iter().find(|s| s.storage).cloned();
    let storage = vec![StorageLine {
        name: crate::format::THIS_COMPUTER.to_owned(),
        used_bytes: input.stored_now,
        growth_bytes: i64::try_from(input.stored_now).unwrap_or(i64::MAX)
            - i64::try_from(input.stored_before).unwrap_or(i64::MAX),
        free_bytes: this_mac.as_ref().and_then(|s| s.free_bytes),
        total_bytes: this_mac.as_ref().and_then(|s| s.total_bytes),
        level: this_mac.map_or_else(|| "unknown".to_owned(), |s| s.level),
    }];
    let low_space = input
        .space
        .iter()
        .filter(|s| !s.storage && matches!(s.level.as_str(), "low" | "critical"))
        .cloned()
        .collect();
    let mut alerts: Vec<ReportAlert> = input
        .alerts
        .iter()
        .map(|a| ReportAlert {
            title: alert_title(a),
            severity: a.severity,
            count: a.count,
        })
        .collect();
    alerts.sort_by(|a, b| b.severity.cmp(&a.severity).then(b.count.cmp(&a.count)));

    WeeklyReport {
        from: input.from,
        to: input.to,
        host: input.host.clone(),
        runs,
        failures,
        stale,
        storage,
        low_space,
        alerts,
        verification: input.verification,
        plans: u32::try_from(input.resources.iter().filter(|r| r.enabled).count())
            .unwrap_or(u32::MAX),
        drills: input.drills.clone(),
    }
}

fn alert_title(alert: &OpenAlert) -> String {
    use arka_domain::ops::AlertKind as K;
    let what = match alert.kind {
        K::RunFailed => "Copia fallida",
        K::RestoreFailed => "Restauración fallida",
        K::ServerDown => "Servidor caído",
        K::HostKeyChanged => "Huella cambiada",
        K::LowSpace => "Poco espacio",
        K::VersionDamaged => "Versión dañada",
        K::RetentionQuota => "Cuota de retención superada",
        K::ContainerProblem => "Contenedor con problemas",
        K::CopiesPending => "Copias pendientes",
        K::CopyFailed => "Copia a un destino fallida",
        K::DestinationDisconnected => "Destino desconectado",
        K::DestinationError => "Destino con error",
        K::MissedSchedule => "Copia programada perdida",
        K::DestinationQuota => "Destino en su espacio máximo",
        K::DrillFailed => "Prueba de restauración fallida",
    };
    if alert.subject.is_empty() {
        what.to_owned()
    } else {
        format!("{what} · {}", alert.subject)
    }
}

// --- Rendering -------------------------------------------------------------------------------

fn date(at: Timestamp) -> String {
    at.to_zoned_datetime(arka_time::TimeZone::system())
        .strftime("%d/%m/%Y")
        .to_string()
}

fn datetime(at: Timestamp) -> String {
    at.to_zoned_datetime(arka_time::TimeZone::system())
        .strftime("%d/%m/%Y %H:%M")
        .to_string()
}

fn signed_bytes(n: i64) -> String {
    let abs = format::bytes(ByteSize::new(n.unsigned_abs()));
    if n < 0 {
        format!("−{abs}")
    } else {
        format!("+{abs}")
    }
}

fn every_label(every: SignedDuration) -> String {
    let hours = every.as_hours();
    if hours >= 48 {
        format!("cada {} días", (hours + 12) / 24)
    } else if hours >= 1 {
        format!("cada {hours} h")
    } else {
        format!("cada {} min", every.as_mins().max(1))
    }
}

/// The subject of the e-mail.
#[must_use]
pub fn report_subject(report: &WeeklyReport) -> String {
    let state = if report.all_good() {
        "todo en orden".to_owned()
    } else {
        // The same things `all_good` looks at: a report with a failed run, an open alert or
        // a damaged version is never "0 cosas que revisar".
        let problems = usize::try_from(report.runs.failed).unwrap_or(usize::MAX)
            + report.stale.len()
            + report.low_space.len()
            + report.alerts.len()
            + usize::try_from(report.verification.damaged_now).unwrap_or(usize::MAX)
            + report.drills.failures.len();
        format!("{problems} cosas que revisar")
    };
    format!(
        "Arka · informe del {} al {} · {state}",
        date(report.from),
        date(report.to)
    )
}

/// One or two lines for the system notification.
#[must_use]
pub fn report_summary(report: &WeeklyReport) -> String {
    let r = &report.runs;
    let ok = r.succeeded + r.warnings;
    let mut out = format!("{ok} copias correctas, {} fallidas", r.failed);
    if !report.stale.is_empty() {
        let _ = write!(out, " · {} tareas sin copia reciente", report.stale.len());
    }
    if let Some(storage) = report.storage.first() {
        let _ = write!(
            out,
            " · {} ({})",
            format::bytes(ByteSize::new(storage.used_bytes)),
            signed_bytes(storage.growth_bytes)
        );
    }
    out
}

/// The report as plain text (the text part of the e-mail).
#[must_use]
pub fn render_text(report: &WeeklyReport) -> String {
    let mut out = String::new();
    let _ = writeln!(
        out,
        "Informe de Arka en {} · del {} al {}\n",
        report.host,
        date(report.from),
        date(report.to)
    );
    let r = &report.runs;
    let _ = writeln!(
        out,
        "Copias: {} correctas, {} con avisos, {} fallidas, {} canceladas · {} guardados",
        r.succeeded,
        r.warnings,
        r.failed,
        r.cancelled,
        format::bytes(ByteSize::new(r.stored_bytes))
    );
    if !report.failures.is_empty() {
        let _ = writeln!(out, "\nFallos:");
        for f in &report.failures {
            let _ = writeln!(
                out,
                "  · {} ({}): {} fallos, el último el {} — arka://plan/{}",
                f.plan_name,
                f.server_name,
                f.failures,
                datetime(f.last_at),
                f.plan_id
            );
        }
    }
    if !report.stale.is_empty() {
        let _ = writeln!(out, "\nTareas sin copia correcta reciente:");
        for s in &report.stale {
            let last = s.last_success.map_or_else(|| "nunca".to_owned(), datetime);
            let _ = writeln!(
                out,
                "  · {} ({}): última correcta {last}, se copia {} — arka://plan/{}",
                s.plan_name,
                s.server_name,
                every_label(s.every),
                s.plan_id
            );
        }
    }
    let _ = writeln!(out, "\nEspacio:");
    for s in &report.storage {
        let free = s.free_bytes.map_or_else(String::new, |f| {
            format!(", {} libres", format::bytes(ByteSize::new(f)))
        });
        let _ = writeln!(
            out,
            "  · {}: {} de copias ({}){free}",
            s.name,
            format::bytes(ByteSize::new(s.used_bytes)),
            signed_bytes(s.growth_bytes)
        );
    }
    for s in &report.low_space {
        let free = s
            .free_bytes
            .map_or_else(|| "poco".to_owned(), |f| format::bytes(ByteSize::new(f)));
        let _ = writeln!(out, "  · {} ({}): quedan {free}", s.subject, s.path);
    }
    if !report.alerts.is_empty() {
        let _ = writeln!(out, "\nAlertas abiertas:");
        for a in &report.alerts {
            let _ = writeln!(out, "  · {} ({} veces)", a.title, a.count);
        }
    }
    let v = &report.verification;
    let _ = writeln!(
        out,
        "\nVerificación: {} pasadas, {} versiones dañadas en el periodo, {} ahora.",
        v.passes, v.damaged, v.damaged_now
    );
    let d = &report.drills;
    if d.passed + d.failed + d.skipped > 0 {
        let _ = writeln!(
            out,
            "Pruebas de restauración: {} correctas, {} fallidas, {} sin hacer.",
            d.passed, d.failed, d.skipped
        );
        for f in &d.failures {
            let _ = writeln!(
                out,
                "  · La copia de {} ({}) del {} no se pudo restaurar: {} — arka://plan/{}",
                f.plan_name,
                f.server_name,
                date(f.version_created_at),
                f.reason,
                f.plan_id
            );
        }
    }
    let _ = writeln!(out, "\nAbrir Arka: arka://alerts");
    out
}

fn esc(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for c in raw.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(c),
        }
    }
    out
}

const STYLE: &str = "\
:root{color-scheme:light dark;--bg:#F5F6F8;--card:#FFFFFF;--fg:#0E1218;--fg2:#485062;--line:#E3E6EB;--ok:#0E9F6E;--warn:#B7791F;--err:#D92D3F}\
@media (prefers-color-scheme:dark){:root{--bg:#0A0D12;--card:#161B24;--fg:#E8EBF0;--fg2:#A0A8B8;--line:#1C222D;--ok:#34D399;--warn:#FBBF24;--err:#F87171}}\
body{margin:0;padding:32px;background:var(--bg);color:var(--fg);font:14px/1.5 Inter,-apple-system,Segoe UI,sans-serif}\
main{max-width:720px;margin:0 auto}h1{font-size:20px;margin:0 0 4px}h2{font-size:15px;margin:24px 0 8px}\
p.sub{color:var(--fg2);margin:0 0 20px}.kpis{display:flex;gap:12px;flex-wrap:wrap}\
.kpi{background:var(--card);border:1px solid var(--line);border-radius:12px;padding:12px 16px;min-width:120px}\
.kpi b{display:block;font-size:22px;font-variant-numeric:tabular-nums}.ok{color:var(--ok)}.warn{color:var(--warn)}.err{color:var(--err)}\
table{width:100%;border-collapse:collapse;background:var(--card);border:1px solid var(--line);border-radius:12px;overflow:hidden}\
td,th{padding:8px 12px;border-bottom:1px solid var(--line);text-align:left}th{color:var(--fg2);font-weight:500}\
td.n{text-align:right;font-variant-numeric:tabular-nums}a{color:inherit}footer{margin-top:28px;color:var(--fg2);font-size:12px}";

/// The report as a self-contained HTML page (no scripts, light and dark), for the e-mail and
/// for "Exportar a HTML".
#[must_use]
pub fn render_html(report: &WeeklyReport) -> String {
    let r = &report.runs;
    let mut out = String::new();
    let _ = write!(
        out,
        "<!DOCTYPE html><html lang=\"es\"><head><meta charset=\"utf-8\">\
         <meta name=\"viewport\" content=\"width=device-width,initial-scale=1\">\
         <title>{}</title><style>{STYLE}</style></head><body><main>",
        esc(&report_subject(report))
    );
    let _ = write!(
        out,
        "<h1>Informe de Arka</h1><p class=\"sub\">{} · del {} al {} · {} tareas activas</p>",
        esc(&report.host),
        date(report.from),
        date(report.to),
        report.plans
    );
    let state = if report.all_good() {
        "<b class=\"ok\">✓</b>Todo en orden"
    } else {
        "<b class=\"warn\">⚠</b>Hay cosas que revisar"
    };
    let _ = write!(
        out,
        "<div class=\"kpis\"><div class=\"kpi\">{state}</div>\
         <div class=\"kpi\"><b class=\"ok\">{}</b>copias correctas</div>\
         <div class=\"kpi\"><b class=\"{}\">{}</b>fallidas</div>\
         <div class=\"kpi\"><b>{}</b>guardados</div></div>",
        r.succeeded + r.warnings,
        if r.failed > 0 { "err" } else { "ok" },
        r.failed,
        format::bytes(ByteSize::new(r.stored_bytes))
    );
    if !report.failures.is_empty() {
        out.push_str("<h2>Fallos</h2><table><tr><th>Tarea</th><th>Servidor</th><th>Fallos</th><th>Último</th></tr>");
        for f in &report.failures {
            let _ = write!(
                out,
                "<tr><td><a href=\"arka://plan/{}\">{}</a></td><td>{}</td><td class=\"n err\">{}</td><td>{}</td></tr>",
                f.plan_id,
                esc(&f.plan_name),
                esc(&f.server_name),
                f.failures,
                datetime(f.last_at)
            );
        }
        out.push_str("</table>");
    }
    if !report.stale.is_empty() {
        out.push_str("<h2>Tareas sin copia correcta reciente</h2><table><tr><th>Tarea</th><th>Servidor</th><th>Última correcta</th><th>Periodo</th></tr>");
        for s in &report.stale {
            let _ = write!(
                out,
                "<tr><td><a href=\"arka://plan/{}\">{}</a></td><td>{}</td><td class=\"warn\">{}</td><td>{}</td></tr>",
                s.plan_id,
                esc(&s.plan_name),
                esc(&s.server_name),
                s.last_success.map_or_else(|| "nunca".to_owned(), datetime),
                every_label(s.every)
            );
        }
        out.push_str("</table>");
    }
    out.push_str("<h2>Espacio</h2><table><tr><th>Dónde</th><th>Copias</th><th>Crecimiento</th><th>Libre</th></tr>");
    for s in &report.storage {
        let _ = write!(
            out,
            "<tr><td>{}</td><td class=\"n\">{}</td><td class=\"n\">{}</td><td class=\"n {}\">{}</td></tr>",
            esc(&s.name),
            format::bytes(ByteSize::new(s.used_bytes)),
            signed_bytes(s.growth_bytes),
            match s.level.as_str() {
                "critical" => "err",
                "low" => "warn",
                _ => "",
            },
            s.free_bytes
                .map_or_else(|| "—".to_owned(), |f| format::bytes(ByteSize::new(f)))
        );
    }
    for s in &report.low_space {
        let _ = write!(
            out,
            "<tr><td>{} <small>{}</small></td><td></td><td></td><td class=\"n {}\">{}</td></tr>",
            esc(&s.subject),
            esc(&s.path),
            if s.level == "critical" { "err" } else { "warn" },
            s.free_bytes
                .map_or_else(|| "—".to_owned(), |f| format::bytes(ByteSize::new(f)))
        );
    }
    out.push_str("</table>");
    if !report.alerts.is_empty() {
        out.push_str("<h2>Alertas abiertas</h2><table>");
        for a in &report.alerts {
            let class = match a.severity {
                Severity::Critical => "err",
                Severity::Warning => "warn",
                Severity::Info => "",
            };
            let _ = write!(
                out,
                "<tr><td class=\"{class}\">{}</td><td class=\"n\">{} veces</td></tr>",
                esc(&a.title),
                a.count
            );
        }
        out.push_str("</table>");
    }
    let v = &report.verification;
    let _ = write!(
        out,
        "<h2>Verificación</h2><p>{} pasadas · {} versiones dañadas en el periodo · {} dañadas ahora</p>",
        v.passes, v.damaged, v.damaged_now
    );
    let d = &report.drills;
    if d.passed + d.failed + d.skipped > 0 {
        let _ = write!(
            out,
            "<h2>Pruebas de restauración</h2><p><b class=\"ok\">{}</b> correctas · \
             <b class=\"{}\">{}</b> fallidas · {} sin hacer</p>",
            d.passed,
            if d.failed > 0 { "err" } else { "ok" },
            d.failed,
            d.skipped
        );
        if !d.failures.is_empty() {
            out.push_str("<table><tr><th>Tarea</th><th>Copia del</th><th>Motivo</th></tr>");
            for f in &d.failures {
                let _ = write!(
                    out,
                    "<tr><td><a href=\"arka://plan/{}\">{}</a> <small>{}</small></td><td>{}</td><td class=\"err\">{}</td></tr>",
                    f.plan_id,
                    esc(&f.plan_name),
                    esc(&f.server_name),
                    date(f.version_created_at),
                    esc(&f.reason)
                );
            }
            out.push_str("</table>");
        }
    }
    out.push_str(
        "<footer>Generado por Arka. Sin contraseñas ni contenido de ficheros. \
         <a href=\"arka://alerts\">Abrir Arka</a></footer></main></body></html>",
    );
    out
}

#[cfg(test)]
mod tests {
    use arka_domain::inventory::ServerHealth;
    use arka_domain::ops::AlertKind;
    use arka_domain::shared::{Appearance, RunId, ServerId};
    use arka_domain::tasks::{RetentionPolicy, Schedule, SourceKind};
    use arka_time::{Offset, TimeZone};

    use super::*;
    use crate::ports::LastRunRow;

    fn at(d: u32, h: u32) -> Timestamp {
        arka_time::utc_at(2026, 11, d, h, 0, 0).unwrap()
    }

    #[test]
    fn next_report_follows_the_schedule_in_local_time() {
        let madrid = TimeZone::fixed(Offset::from_seconds(3600).unwrap());
        let weekly = ReportSchedule::default();
        // Thursday 26/11/2026 → Monday 30/11 09:00 local = 08:00 UTC.
        assert_eq!(next_report(&weekly, at(26, 12), &madrid), Some(at(30, 8)));
        assert_eq!(
            next_report(&weekly, at(30, 8), &madrid),
            Some(at(30, 8) + SignedDuration::from_hours(168))
        );
        let daily = ReportSchedule {
            frequency: ReportFrequency::Daily,
            hour: 7,
            minute: 30,
            ..weekly
        };
        assert_eq!(
            next_report(&daily, at(26, 12), &madrid),
            Some(arka_time::utc_at(2026, 11, 27, 6, 30, 0).unwrap())
        );
        let monthly = ReportSchedule {
            frequency: ReportFrequency::Monthly,
            day_of_month: 1,
            ..weekly
        };
        assert_eq!(
            next_report(&monthly, at(26, 12), &madrid),
            Some(arka_time::utc_at(2026, 12, 1, 8, 0, 0).unwrap())
        );
        assert!(report_due(&weekly, at(26, 12), at(30, 9), &madrid));
        assert!(!report_due(&weekly, at(26, 12), at(30, 7), &madrid));
        let off = ReportSchedule {
            enabled: false,
            ..weekly
        };
        assert!(!report_due(&off, at(1, 0), at(30, 9), &madrid));
        assert_eq!(
            report_period(ReportFrequency::Weekly, at(30, 8)).0,
            at(23, 8)
        );
        assert_eq!(
            report_period(ReportFrequency::Monthly, at(30, 8)).0,
            arka_time::utc_at(2026, 10, 30, 8, 0, 0).unwrap()
        );
    }

    fn server(name: &str) -> ServerRow {
        ServerRow {
            id: ServerId::new(),
            name: name.into(),
            host: "10.0.0.1".into(),
            tags: vec![],
            health: ServerHealth::Online,
            latency_ms: None,
            offline_since: None,
            accesses: vec![],
            plan_count: 1,
            group_id: None,
            appearance: Appearance::default(),
            group_color: None,
        }
    }

    fn resource(server: &ServerRow, name: &str, last_success: Option<Timestamp>) -> ResourceRow {
        ResourceRow {
            plan_id: PlanId::new(),
            plan_name: name.into(),
            server_id: server.id,
            kind: SourceKind::Database,
            access: arka_domain::inventory::AccessKind::MySql,
            title: name.into(),
            engine: None,
            engine_version: None,
            size_bytes: None,
            item_count: None,
            schedule: Schedule::Manual,
            retention: RetentionPolicy::basic(),
            enabled: true,
            next_run_at: None,
            last_run: Some(LastRunRow {
                run_id: RunId::new(),
                finished_at: at(20, 3),
                succeeded: last_success.is_some(),
                duration_ms: 1000,
                error: None,
                warnings: 0,
            }),
            last_success_at: last_success,
            active_run: None,
            versions_kept: 1,
            stored_bytes: ByteSize::new(0),
            quota_exceeded: false,
            damaged_versions: 0,
            format: arka_domain::shared::VersionFormat::Zip,
            transit: None,
            targets: Vec::new(),
            source_volume: None,
        }
    }

    fn span(r: &ResourceRow, outcome: SpanOutcome, end: Timestamp, bytes: u64) -> RunSpan {
        RunSpan {
            run_id: RunId::new(),
            plan_id: r.plan_id,
            server_id: r.server_id,
            started_at: end - SignedDuration::from_mins(3),
            finished_at: Some(end),
            outcome,
            stored_bytes: Some(bytes),
        }
    }

    /// A fixture week: two tasks, one failing twice and late, space and alerts.
    #[test]
    fn the_report_of_a_week() {
        let web = server("web-01");
        let shop = resource(&web, "shop", Some(at(29, 3)));
        let crm = resource(&web, "crm", Some(at(21, 3)));
        let resources = vec![shop.clone(), crm.clone()];
        let runs = vec![
            span(&shop, SpanOutcome::Succeeded, at(27, 3), 100),
            span(&shop, SpanOutcome::Warning, at(28, 3), 50),
            span(&crm, SpanOutcome::Failed, at(27, 4), 0),
            span(&crm, SpanOutcome::Failed, at(28, 4), 0),
            span(&crm, SpanOutcome::Cancelled, at(29, 4), 0),
            // Outside the period.
            span(&shop, SpanOutcome::Failed, at(10, 3), 0),
        ];
        let periods = BTreeMap::from([
            (shop.plan_id, SignedDuration::from_hours(24)),
            (crm.plan_id, SignedDuration::from_hours(24)),
        ]);
        let space = vec![
            SpaceSample {
                subject: "Este Mac".into(),
                path: "/Users/ana/ArkaBackups".into(),
                free_bytes: Some(500),
                total_bytes: Some(1000),
                level: "ok".into(),
                storage: true,
            },
            SpaceSample {
                subject: "web-01".into(),
                path: "/".into(),
                free_bytes: Some(3),
                total_bytes: Some(100),
                level: "critical".into(),
                storage: false,
            },
        ];
        let alerts = vec![OpenAlert {
            kind: AlertKind::RunFailed,
            severity: Severity::Critical,
            subject: "crm".into(),
            count: 2,
            first_at: at(27, 4),
        }];
        let report = build_report(&ReportInputs {
            from: at(23, 8),
            to: at(30, 8),
            host: "Mac mini de Ana".into(),
            resources: &resources,
            servers: &[web],
            runs: &runs,
            periods: &periods,
            stored_now: 2000,
            stored_before: 1500,
            space: &space,
            alerts: &alerts,
            verification: VerificationSummary {
                passes: 1,
                damaged: 0,
                damaged_now: 0,
            },
            drills: DrillReportSummary {
                passed: 3,
                failed: 1,
                skipped: 1,
                reduced: 0,
                failures: vec![super::super::ports::DrillFailureLine {
                    plan_id: shop.plan_id,
                    plan_name: "shop".into(),
                    server_name: "web-01".into(),
                    version_created_at: at(26, 3),
                    reason: "La tabla `orders` tiene 3 filas y la copia tenía 4".into(),
                    at: at(28, 2),
                }],
            },
        });
        assert_eq!(report.drills.failed, 1);
        assert!(
            render_html(&report).contains("Pruebas de restauración"),
            "the drills section"
        );
        assert!(render_text(&report).contains("La copia de shop (web-01) del "));
        assert_eq!(
            report.runs,
            RunTotals {
                succeeded: 1,
                warnings: 1,
                failed: 2,
                cancelled: 1,
                stored_bytes: 150
            }
        );
        assert_eq!(report.failures.len(), 1);
        assert_eq!(report.failures[0].plan_name, "crm");
        assert_eq!(report.failures[0].failures, 2);
        assert_eq!(report.stale.len(), 1, "crm: last correct copy 9 days ago");
        assert_eq!(report.stale[0].plan_id, crm.plan_id);
        assert_eq!(report.storage[0].growth_bytes, 500);
        assert_eq!(report.storage[0].free_bytes, Some(500));
        assert_eq!(report.low_space.len(), 1);
        assert_eq!(report.alerts[0].title, "Copia fallida · crm");
        assert!(!report.all_good());

        let html = render_html(&report);
        assert!(html.starts_with("<!DOCTYPE html>"));
        assert!(!html.contains("<script"), "no scripts");
        assert!(html.contains(&format!("arka://plan/{}", crm.plan_id)));
        assert!(html.contains("Mac mini de Ana"));
        let text = render_text(&report);
        assert!(
            text.contains("1 correctas, 1 con avisos, 2 fallidas, 1 canceladas"),
            "{text}"
        );
        let problems = report.runs.failed as usize
            + report.stale.len()
            + report.low_space.len()
            + report.alerts.len()
            + report.verification.damaged_now as usize
            + report.drills.failures.len();
        assert!(
            report_subject(&report).contains(&format!("{problems} cosas que revisar")),
            "{}",
            report_subject(&report)
        );
        assert!(report_summary(&report).starts_with("2 copias correctas, 2 fallidas"));
    }

    #[test]
    fn names_are_escaped_and_new_tasks_are_not_late() {
        assert_eq!(
            esc("<a href=\"x\">&'"),
            "&lt;a href=&quot;x&quot;&gt;&amp;&#39;"
        );
        assert!(!is_stale(
            None,
            SignedDuration::from_hours(24),
            false,
            at(30, 0)
        ));
        assert!(is_stale(
            None,
            SignedDuration::from_hours(24),
            true,
            at(30, 0)
        ));
        assert!(!is_stale(
            Some(at(29, 0)),
            SignedDuration::from_hours(24),
            true,
            at(30, 0)
        ));
    }
}
