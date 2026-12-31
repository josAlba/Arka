//! Spanish, pre-formatted labels that the contract carries as strings (`scheduleLabel`,
//! `retentionLabel`, `contents`). Projectors in the infrastructure reuse them.

use arka_domain::catalog::ContentsSummary;
use arka_domain::shared::ByteSize;
use arka_domain::tasks::{RetentionPolicy, Schedule};

/// The computer Arka runs on, as the user reads it: the name of its default destination and
/// the subject of the texts about its disk. The UI adapts its own texts (`lib/platform.ts`).
pub const THIS_COMPUTER: &str = if cfg!(target_os = "macos") {
    "Este Mac"
} else {
    "Este equipo"
};

/// Where the system keeps the passwords, for "en el …".
pub const SECRET_STORE: &str = if cfg!(windows) {
    "Administrador de credenciales"
} else {
    "llavero"
};

/// Whether `name` is one of the default names of the destination of this computer, on any
/// system (the database and the exported configurations may come from another one).
#[must_use]
pub fn is_default_computer_name(name: &str) -> bool {
    matches!(name, "Este Mac" | "Este equipo")
}

/// `1.234.567` (Spanish digit grouping).
#[must_use]
pub fn integer(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push('.');
        }
        out.push(c);
    }
    out
}

/// One decimal with a comma: `1,8`.
fn one_decimal(value: u64, unit: u64) -> String {
    let unit = unit.max(1);
    let tenths = (u128::from(value) * 10 + u128::from(unit) / 2) / u128::from(unit);
    let tenths = u64::try_from(tenths).unwrap_or(u64::MAX);
    let (whole, frac) = (tenths / 10, tenths % 10);
    if frac == 0 {
        integer(whole)
    } else {
        format!("{},{frac}", integer(whole))
    }
}

/// Large counts: `1,8 M` from a million on, grouped digits below.
#[must_use]
pub fn compact(n: u64) -> String {
    if n >= 1_000_000 {
        format!("{} M", one_decimal(n, 1_000_000))
    } else {
        integer(n)
    }
}

/// Decimal sizes as macOS shows them: `212 MB`, `1,4 GB`.
#[must_use]
pub fn bytes(size: ByteSize) -> String {
    const UNITS: [(u64, &str); 4] = [
        (1_000_000_000_000, "TB"),
        (1_000_000_000, "GB"),
        (1_000_000, "MB"),
        (1_000, "KB"),
    ];
    let b = size.bytes();
    for (unit, name) in UNITS {
        if b >= unit {
            return format!("{} {name}", one_decimal(b, unit));
        }
    }
    format!("{b} B")
}

fn plural(n: u64, one: &str, many: &str) -> String {
    if n == 1 {
        format!("1 {one}")
    } else {
        format!("{} {many}", compact(n))
    }
}

/// `"42 tablas · 1,8 M filas"` / `"18.240 ficheros"`.
#[must_use]
pub fn contents_label(contents: &ContentsSummary) -> String {
    match contents {
        ContentsSummary::Database { tables, rows, .. } => format!(
            "{} · {}",
            plural(u64::from(*tables), "tabla", "tablas"),
            plural(*rows, "fila", "filas")
        ),
        ContentsSummary::Files { files, .. } => plural(*files, "fichero", "ficheros"),
    }
}

const WEEKDAYS: [&str; 7] = [
    "domingo",
    "lunes",
    "martes",
    "miércoles",
    "jueves",
    "viernes",
    "sábado",
];

fn weekday(field: &str) -> Option<&'static str> {
    let index = match field.to_ascii_lowercase().as_str() {
        "0" | "7" | "sun" => 0,
        "1" | "mon" => 1,
        "2" | "tue" => 2,
        "3" | "wed" => 3,
        "4" | "thu" => 4,
        "5" | "fri" => 5,
        "6" | "sat" => 6,
        _ => return None,
    };
    WEEKDAYS.get(index).copied()
}

fn number(field: &str) -> Option<u32> {
    field.parse().ok()
}

fn cron_label(expr: &str) -> Option<String> {
    let fields: Vec<&str> = expr.split_whitespace().collect();
    let [minute, hour, dom, month, dow] = fields.as_slice() else {
        return None;
    };
    let any = |f: &str| f == "*";
    if let (Some(m), Some(h)) = (number(minute), number(hour)) {
        let time = format!("{h:02}:{m:02}");
        if any(dom) && any(month) {
            if any(dow) {
                return Some(format!("Cada día a las {time}"));
            }
            if *dow == "1-5" || dow.eq_ignore_ascii_case("mon-fri") {
                return Some(format!("De lunes a viernes a las {time}"));
            }
            if let Some(day) = weekday(dow) {
                return Some(format!("Cada {day} a las {time}"));
            }
        }
        if any(month)
            && any(dow)
            && let Some(d) = number(dom)
        {
            return Some(format!("El día {d} de cada mes a las {time}"));
        }
        return None;
    }
    if !(any(dom) && any(month) && any(dow)) {
        return None;
    }
    if let Some(m) = number(minute) {
        if any(hour) {
            return Some(format!("Cada hora, en el minuto {m}"));
        }
        if let Some(n) = hour.strip_prefix("*/").and_then(number) {
            return Some(format!("Cada {n} h"));
        }
    }
    if any(hour)
        && let Some(n) = minute.strip_prefix("*/").and_then(number)
    {
        return Some(format!("Cada {n} min"));
    }
    None
}

/// `"Manual"`, `"Cada día a las 03:15"`, `"Cada 6 h"`…
#[must_use]
pub fn schedule_label(schedule: &Schedule) -> String {
    match schedule {
        Schedule::Manual => "Manual".to_owned(),
        Schedule::WhenConnected { .. } => "Al conectarlo".to_owned(),
        Schedule::Interval(every) => {
            let secs = every.get().as_secs();
            match secs {
                86_400 => "Cada día".to_owned(),
                s if s % 86_400 == 0 => format!("Cada {} días", s / 86_400),
                3_600 => "Cada hora".to_owned(),
                s if s % 3_600 == 0 => format!("Cada {} h", s / 3_600),
                s => format!("Cada {} min", s / 60),
            }
        }
        Schedule::Cron(cron) => {
            cron_label(cron.as_str()).unwrap_or_else(|| format!("Cron: {}", cron.as_str()))
        }
    }
}

/// `"Últimas 7 copias"`, `"GFS 7 · 4 · 6 · 1"`, `"Conservar todas"`…
#[must_use]
pub fn retention_label(policy: &RetentionPolicy) -> String {
    if !policy.may_delete() {
        return "Conservar todas".to_owned();
    }
    let mut parts = Vec::new();
    if let Some(n) = policy.keep_last() {
        parts.push(if n.get() == 1 {
            "Última copia".to_owned()
        } else {
            format!("Últimas {n} copias")
        });
    }
    if let Some(d) = policy.keep_within_days() {
        parts.push(if d.get() == 1 {
            "Último día".to_owned()
        } else {
            format!("Últimos {d} días")
        });
    }
    if let Some(g) = policy.gfs() {
        parts.push(format!(
            "GFS {} · {} · {} · {}",
            g.daily(),
            g.weekly(),
            g.monthly(),
            g.yearly()
        ));
    }
    if let Some(max) = policy.max_total_size() {
        parts.push(format!("máx. {}", bytes(max)));
    }
    parts.join(" · ")
}

/// Most versions a policy keeps, when it is a plain count (`keep_last`), for the
/// `▮▮▮▮▮▮▯ 6/7` bar.
#[must_use]
pub fn versions_max(policy: &RetentionPolicy) -> Option<u32> {
    if policy.keep_within_days().is_some() || policy.gfs().is_some() {
        return None;
    }
    policy.keep_last().map(std::num::NonZeroU32::get)
}

#[cfg(test)]
mod tests {
    use std::num::NonZeroU32;
    use std::time::Duration;

    use arka_domain::tasks::{CronExpr, ScheduleInterval};

    use super::*;

    #[test]
    fn numbers_and_sizes() {
        assert_eq!(integer(18_240), "18.240");
        assert_eq!(integer(999), "999");
        assert_eq!(compact(1_830_211), "1,8 M");
        assert_eq!(compact(2_000_000), "2 M");
        assert_eq!(bytes(ByteSize::new(212_000_000)), "212 MB");
        assert_eq!(bytes(ByteSize::new(1_381_000_000)), "1,4 GB");
        assert_eq!(bytes(ByteSize::new(12)), "12 B");
    }

    #[test]
    fn contents() {
        let db = ContentsSummary::Database {
            tables: 42,
            rows: 1_830_211,
            excluded_data: vec![],
            server_version: None,
            breakdown: vec![],
        };
        assert_eq!(contents_label(&db), "42 tablas · 1,8 M filas");
        let files = ContentsSummary::Files {
            files: 18_240,
            directories: 3,
            breakdown: vec![],
        };
        assert_eq!(contents_label(&files), "18.240 ficheros");
        let one = ContentsSummary::Files {
            files: 1,
            directories: 0,
            breakdown: vec![],
        };
        assert_eq!(contents_label(&one), "1 fichero");
    }

    fn cron(expr: &str) -> String {
        schedule_label(&Schedule::Cron(CronExpr::new(expr).unwrap()))
    }

    #[test]
    fn schedules() {
        assert_eq!(schedule_label(&Schedule::Manual), "Manual");
        assert_eq!(cron("15 3 * * *"), "Cada día a las 03:15");
        assert_eq!(cron("0 4 * * 1"), "Cada lunes a las 04:00");
        assert_eq!(cron("30 22 * * 1-5"), "De lunes a viernes a las 22:30");
        assert_eq!(cron("0 2 1 * *"), "El día 1 de cada mes a las 02:00");
        assert_eq!(cron("10 * * * *"), "Cada hora, en el minuto 10");
        assert_eq!(cron("0 */6 * * *"), "Cada 6 h");
        assert_eq!(cron("*/15 * * * *"), "Cada 15 min");
        assert_eq!(cron("0 3 * 1 *"), "Cron: 0 3 * 1 *");
        let every = |s| Schedule::Interval(ScheduleInterval::new(Duration::from_secs(s)).unwrap());
        assert_eq!(schedule_label(&every(3600)), "Cada hora");
        assert_eq!(schedule_label(&every(6 * 3600)), "Cada 6 h");
        assert_eq!(schedule_label(&every(86_400)), "Cada día");
        assert_eq!(schedule_label(&every(900)), "Cada 15 min");
    }

    #[test]
    fn retention() {
        assert_eq!(
            retention_label(&RetentionPolicy::keep_all()),
            "Conservar todas"
        );
        assert_eq!(
            retention_label(&RetentionPolicy::basic()),
            "Últimas 7 copias"
        );
        assert_eq!(
            retention_label(&RetentionPolicy::recommended()),
            "GFS 7 · 4 · 6 · 1"
        );
        assert_eq!(
            retention_label(&RetentionPolicy::limited_space()),
            "Últimas 5 copias · máx. 21,5 GB"
        );
        assert_eq!(versions_max(&RetentionPolicy::basic()), Some(7));
        assert_eq!(versions_max(&RetentionPolicy::recommended()), None);
        let one = RetentionPolicy::keep_last_n(NonZeroU32::MIN);
        assert_eq!(retention_label(&one), "Última copia");
    }
}
