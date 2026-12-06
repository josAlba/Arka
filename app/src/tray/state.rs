//! What the tray shows for a [`TrayStatusDto`] (SDD §14.15): the state of the icon, chosen by
//! priority, and its texts (tooltip, the status line of the native menu, "Notificaciones
//! (n)"), so the icon never depends on the drawing alone. Pure: the clock and the local time
//! zone come in as arguments.

use arka_application::background::dto::{SchedulePauseDto, TrayStatusDto};
use arka_application::dto::RunProgressDto;
use arka_time::ZonedDateTime;

/// The state of the icon. When several hold, the first one wins: copying (or restoring) >
/// critical > warning > paused > idle. Each is a still image (`controller::glyph_of`): a
/// green, red or amber dot, the pause bars, or the plain ship.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum IconState {
    Copying,
    Critical,
    Warning,
    Paused,
    Idle,
}

impl IconState {
    /// The winning state of the facts.
    #[must_use]
    pub const fn resolve(copying: bool, critical: bool, warning: bool, paused: bool) -> Self {
        if copying {
            Self::Copying
        } else if critical {
            Self::Critical
        } else if warning {
            Self::Warning
        } else if paused {
            Self::Paused
        } else {
            Self::Idle
        }
    }
}

/// Everything the tray shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrayView {
    pub icon: IconState,
    /// `Arka · copiando shop (62 %)`.
    pub tooltip: String,
    /// The status line of the native menu (not selectable).
    pub status: String,
    /// "Notificaciones (n)": open alerts.
    pub open_alerts: u64,
    /// Whether the copies are paused (the "Pausar copias ▸" submenu shows "Reanudar").
    pub paused: bool,
}

fn plural(n: u64, one: &str, many: &str) -> String {
    if n == 1 {
        format!("1 {one}")
    } else {
        format!("{n} {many}")
    }
}

/// `hasta las 18:00`, `hasta mañana a las 08:00`, `hasta el 30/11 a las 08:00` or
/// `hasta que las reanudes`, in the local time of `now`.
#[must_use]
pub fn until_label(pause: &SchedulePauseDto, now: &ZonedDateTime) -> String {
    let Some(until) = pause
        .until
        .as_deref()
        .and_then(|u| arka_time::parse(u).ok())
    else {
        return "hasta que las reanudes".to_owned();
    };
    let until = until.to_zoned_datetime(now.time_zone().clone());
    let today = now.date();
    let hour = format!("{:02}:{:02}", until.hour(), until.minute());
    if until.date() == today {
        format!("hasta las {hour}")
    } else if today
        .tomorrow()
        .is_ok_and(|tomorrow| until.date() == tomorrow)
    {
        format!("hasta mañana a las {hour}")
    } else {
        format!("hasta el {}/{} a las {hour}", until.day(), until.month())
    }
}

/// Percentage of a copy in progress, if its size is known.
fn percent(sample: &RunProgressDto) -> Option<u64> {
    if let Some(percent) = sample.percent {
        return Some(u64::from(percent));
    }
    let total = sample.bytes_total.filter(|t| *t > 0)?;
    Some((sample.bytes_done.min(total) * 100) / total)
}

/// The view of a status. `progress` is the last `run://progress` sample (the percentage of
/// the tooltip); `now` gives the local time of the pause.
#[must_use]
pub fn view(status: &TrayStatusDto, progress: &[RunProgressDto], now: &ZonedDateTime) -> TrayView {
    let copying = !status.runs.is_empty() || !status.restores.is_empty() || !progress.is_empty();
    let critical = status.alerts.open_critical > 0;
    let warning = status.alerts.open_warning > 0;
    let paused = status.pause.is_some();
    let icon = IconState::resolve(copying, critical, warning, paused);
    let pause = status.pause.as_ref().map(|p| until_label(p, now));

    let busy = status.runs.len() + status.restores.len();
    let doing = if let [run] = status.runs.as_slice()
        && status.restores.is_empty()
    {
        let pct = progress
            .iter()
            .find(|s| s.run_id == run.run_id)
            .and_then(percent);
        Some(match pct {
            Some(p) => format!("copiando {} ({p} %)", run.plan_name),
            None => format!("copiando {}", run.plan_name),
        })
    } else if status.runs.is_empty() && !status.restores.is_empty() {
        Some(match status.restores.as_slice() {
            [one] if !one.server_names.is_empty() => {
                format!("restaurando en {}", one.server_names.join(", "))
            }
            _ => plural(
                status.restores.len() as u64,
                "restauración en curso",
                "restauraciones en curso",
            ),
        })
    } else if busy > 0 {
        Some(plural(busy as u64, "copia en curso", "copias en curso"))
    } else if !progress.is_empty() {
        // The sample arrived before the read model: still copying.
        Some(plural(
            progress.len() as u64,
            "copia en curso",
            "copias en curso",
        ))
    } else {
        None
    };

    let alerts = status.alerts.open;
    let headline = if let Some(doing) = &doing {
        doing.clone()
    } else if status.plans.failed > 0 {
        plural(
            u64::from(status.plans.failed),
            "copia fallida",
            "copias fallidas",
        )
    } else if alerts > 0 {
        plural(alerts, "alerta", "alertas")
    } else if let Some(pause) = &pause {
        format!("copias en pausa {pause}")
    } else if status.plans.total == 0 {
        "sin tareas todavía".to_owned()
    } else {
        "todo al día".to_owned()
    };

    let mut tooltip = format!("Arka · {headline}");
    if doing.is_some() && alerts > 0 {
        tooltip.push_str(&format!(" · {}", plural(alerts, "alerta", "alertas")));
    }
    if let Some(pause) = &pause
        && !headline.starts_with("copias en pausa")
    {
        tooltip.push_str(&format!(" · en pausa {pause}"));
    }

    let mut status_line = capitalise(&headline);
    if doing.is_none() && status.plans.failed == 0 && alerts == 0 && pause.is_none() {
        if status.plans.total > 0 {
            status_line.push_str(&format!(
                " · {}",
                plural(u64::from(status.plans.total), "tarea", "tareas")
            ));
        }
    } else if doing.is_some() && status.plans.total > 0 && busy > 0 {
        status_line = format!(
            "{} · {busy} de {}",
            capitalise(&headline),
            status.plans.total
        );
    }

    TrayView {
        icon,
        tooltip,
        status: status_line,
        open_alerts: alerts,
        paused,
    }
}

fn capitalise(s: &str) -> String {
    let mut chars = s.chars();
    chars.next().map_or_else(String::new, |c| {
        c.to_uppercase().collect::<String>() + chars.as_str()
    })
}

#[cfg(test)]
pub(crate) mod tests {
    #![allow(clippy::unwrap_used)]
    use arka_time::TimeZone;

    use arka_application::background::dto::{
        TrayDiskDto, TrayPlansDto, TrayRestoreDto, TrayRunDto,
    };
    use arka_application::dto::{IdentityDto, RunPhaseDto, SourceKindDto};
    use arka_application::ops::alerts::dto::AlertSummaryDto;

    use super::*;

    pub(crate) fn status() -> TrayStatusDto {
        TrayStatusDto {
            plans: TrayPlansDto {
                total: 12,
                enabled: 12,
                busy: 0,
                failed: 0,
                warnings: 0,
                offline: 0,
            },
            runs: vec![],
            restores: vec![],
            alerts: AlertSummaryDto {
                unread: 0,
                unread_critical: 0,
                open: 0,
                open_critical: 0,
                open_warning: 0,
            },
            latest_alerts: vec![],
            next_runs: vec![],
            pause: None,
            disk: TrayDiskDto {
                mounted: true,
                free_bytes: 1,
                total_bytes: 2,
            },
        }
    }

    pub(crate) fn run(name: &str) -> TrayRunDto {
        TrayRunDto {
            run_id: format!("run-{name}"),
            plan_id: format!("plan-{name}"),
            plan_name: name.to_owned(),
            server_id: "s".into(),
            server_name: "web-01".into(),
            kind: SourceKindDto::Database,
            identity: IdentityDto::accent(),
        }
    }

    pub(crate) fn sample(run_id: &str, done: u64, total: u64) -> RunProgressDto {
        RunProgressDto {
            retry_attempt: None,
            percent: None,
            files_per_second: None,
            run_id: run_id.to_owned(),
            plan_id: "p".into(),
            server_id: "s".into(),
            phase: RunPhaseDto::Extracting,
            bytes_done: done,
            bytes_total: Some(total),
            items_done: 0,
            items_total: None,
            throughput_bps: 0,
            eta_s: None,
            current_item: None,
            limit_bps: None,
            step: None,
            found_bytes: None,
            found_dirs: None,
        }
    }

    fn now() -> ZonedDateTime {
        let madrid = TimeZone::fixed(arka_time::Offset::from_seconds(3600).unwrap());
        arka_time::parse("2026-11-27T12:00:00+01:00")
            .unwrap()
            .to_zoned_datetime(madrid)
    }

    /// Every combination of the four facts, and the one that wins.
    #[test]
    fn the_priority_of_the_states() {
        for bits in 0u8..16 {
            let (copying, critical, warning, paused) =
                (bits & 1 != 0, bits & 2 != 0, bits & 4 != 0, bits & 8 != 0);
            let expected = if copying {
                IconState::Copying
            } else if critical {
                IconState::Critical
            } else if warning {
                IconState::Warning
            } else if paused {
                IconState::Paused
            } else {
                IconState::Idle
            };
            assert_eq!(
                IconState::resolve(copying, critical, warning, paused),
                expected
            );
            let mut s = status();
            if copying {
                s.runs.push(run("shop"));
            }
            if critical {
                s.alerts.open_critical = 1;
                s.alerts.open += 1;
            }
            if warning {
                s.alerts.open_warning = 1;
                s.alerts.open += 1;
            }
            if paused {
                s.pause = Some(SchedulePauseDto {
                    since: "2026-11-27T10:00:00Z".into(),
                    until: None,
                });
            }
            let v = view(&s, &[], &now());
            assert_eq!(v.icon, expected, "{bits:04b}");
            assert_eq!(v.paused, paused);
            assert!(v.tooltip.starts_with("Arka · "));
        }
    }

    #[test]
    fn the_texts_say_what_the_icon_shows() {
        let mut s = status();
        let v = view(&s, &[], &now());
        assert_eq!(v.tooltip, "Arka · todo al día");
        assert_eq!(v.status, "Todo al día · 12 tareas");

        s.runs.push(run("shop"));
        let v = view(&s, &[sample("run-shop", 62, 100)], &now());
        assert_eq!(v.tooltip, "Arka · copiando shop (62 %)");
        assert_eq!(v.status, "Copiando shop (62 %) · 1 de 12");
        s.runs.push(run("crm"));
        s.alerts.open = 2;
        s.alerts.open_warning = 2;
        let v = view(&s, &[], &now());
        assert_eq!(v.tooltip, "Arka · 2 copias en curso · 2 alertas");
        assert_eq!(v.icon, IconState::Copying);

        s.runs.clear();
        let v = view(&s, &[], &now());
        assert_eq!(v.tooltip, "Arka · 2 alertas");
        assert_eq!(v.icon, IconState::Warning);
        assert_eq!(v.open_alerts, 2);

        s.plans.failed = 1;
        assert_eq!(view(&s, &[], &now()).status, "1 copia fallida");

        let mut s = status();
        s.restores.push(TrayRestoreDto {
            restore_id: "r".into(),
            server_names: vec!["web-01".into()],
            items: 2,
        });
        assert_eq!(
            view(&s, &[], &now()).tooltip,
            "Arka · restaurando en web-01"
        );

        let mut s = status();
        s.pause = Some(SchedulePauseDto {
            since: "2026-11-27T10:00:00Z".into(),
            until: Some("2026-11-27T17:00:00Z".into()),
        });
        let v = view(&s, &[], &now());
        assert_eq!(v.tooltip, "Arka · copias en pausa hasta las 18:00");
        assert_eq!(v.status, "Copias en pausa hasta las 18:00");
        assert_eq!(v.icon, IconState::Paused);
        s.alerts.open = 1;
        s.alerts.open_warning = 1;
        assert_eq!(
            view(&s, &[], &now()).tooltip,
            "Arka · 1 alerta · en pausa hasta las 18:00"
        );

        let mut s = status();
        s.plans.total = 0;
        assert_eq!(view(&s, &[], &now()).status, "Sin tareas todavía");
    }

    #[test]
    fn pause_labels_in_local_time() {
        let pause = |until: Option<&str>| SchedulePauseDto {
            since: "2026-11-27T10:00:00Z".into(),
            until: until.map(str::to_owned),
        };
        let now = now();
        assert_eq!(
            until_label(&pause(Some("2026-11-27T22:59:00Z")), &now),
            "hasta las 23:59"
        );
        assert_eq!(
            until_label(&pause(Some("2026-11-28T07:00:00Z")), &now),
            "hasta mañana a las 08:00"
        );
        assert_eq!(
            until_label(&pause(Some("2026-11-30T07:00:00Z")), &now),
            "hasta el 30/11 a las 08:00"
        );
        assert_eq!(until_label(&pause(None), &now), "hasta que las reanudes");
        let utc = arka_time::utc_at(2026, 11, 27, 12, 0, 0)
            .unwrap()
            .to_zoned_datetime(TimeZone::UTC);
        assert_eq!(
            until_label(&pause(Some("2026-11-27T13:00:00Z")), &utc),
            "hasta las 13:00"
        );
    }
}
