//! Throttling of notifications: a burst of failures becomes one notification, not twenty.
//!
//! Per kind, the first notification goes out at once and opens a window. Those of the same
//! kind that arrive inside the window are held; when the window ends they leave as **one**
//! grouped notification ("3 copias más han fallado") and a new window opens, so a long
//! storm produces at most one notification per window. Pure: time comes in as `now`.

use std::collections::BTreeMap;

use chrono::{DateTime, TimeDelta, Utc};

use crate::ops::ports::{Notification, NotificationKind};

/// How long notifications of one kind are grouped after one goes out.
pub const DEFAULT_WINDOW: TimeDelta = TimeDelta::minutes(2);

#[derive(Debug, Clone)]
struct Bucket {
    opened_at: DateTime<Utc>,
    held: Vec<Notification>,
}

/// See the module docs.
#[derive(Debug, Clone)]
pub struct NotificationThrottle {
    window: TimeDelta,
    buckets: BTreeMap<NotificationKind, Bucket>,
}

impl Default for NotificationThrottle {
    fn default() -> Self {
        Self::new(DEFAULT_WINDOW)
    }
}

impl NotificationThrottle {
    #[must_use]
    pub const fn new(window: TimeDelta) -> Self {
        Self {
            window,
            buckets: BTreeMap::new(),
        }
    }

    /// A new notification: what must be delivered now (itself, or nothing if it is held;
    /// plus a grouped one if the window of its kind had expired).
    pub fn offer(&mut self, notification: Notification, now: DateTime<Utc>) -> Vec<Notification> {
        let mut out = self.flush(now);
        let kind = notification.kind;
        match self.buckets.get_mut(&kind) {
            Some(bucket) => bucket.held.push(notification),
            None => {
                self.buckets.insert(
                    kind,
                    Bucket {
                        opened_at: now,
                        held: Vec::new(),
                    },
                );
                out.push(notification);
            }
        }
        out
    }

    /// The grouped notifications whose window has ended (call it periodically).
    pub fn flush(&mut self, now: DateTime<Utc>) -> Vec<Notification> {
        let mut out = Vec::new();
        let expired: Vec<NotificationKind> = self
            .buckets
            .iter()
            .filter(|(_, b)| now - b.opened_at >= self.window)
            .map(|(k, _)| *k)
            .collect();
        for kind in expired {
            let Some(bucket) = self.buckets.remove(&kind) else {
                continue;
            };
            if let Some(grouped) = group(bucket.held, now) {
                out.push(grouped);
                // Keep grouping while the storm lasts.
                self.buckets.insert(
                    kind,
                    Bucket {
                        opened_at: now,
                        held: Vec::new(),
                    },
                );
            }
        }
        out
    }

    /// Notifications held right now (diagnostics and tests).
    #[must_use]
    pub fn held(&self) -> usize {
        self.buckets.values().map(|b| b.held.len()).sum()
    }
}

/// Up to three subjects: "a, b y 2 más".
fn subjects(titles: &[String]) -> String {
    let shown: Vec<&str> = titles.iter().take(3).map(String::as_str).collect();
    let rest = titles.len().saturating_sub(shown.len());
    match (shown.as_slice(), rest) {
        ([], _) => String::new(),
        ([one], 0) => (*one).to_owned(),
        (many, 0) => {
            let (last, first) = many.split_last().map_or((&"", &[][..]), |(l, f)| (l, f));
            format!("{} y {last}", first.join(", "))
        }
        (many, n) => format!("{} y {n} más", many.join(", ")),
    }
}

/// One notification for the held ones (`None` if there are none). A single one leaves as it
/// is.
fn group(mut held: Vec<Notification>, now: DateTime<Utc>) -> Option<Notification> {
    if held.len() <= 1 {
        return held.pop();
    }
    let first = held.first()?.clone();
    let count: u32 = held.iter().map(|n| n.count.max(1)).sum();
    let level = held.iter().map(|n| n.level).max().unwrap_or(first.level);
    let target = if held.iter().all(|n| n.target == first.target) {
        first.target
    } else {
        None
    };
    let mut names: Vec<String> = Vec::new();
    for n in &held {
        if let Some(subject) = n.title.split_once(": ").map(|(_, s)| s.to_owned())
            && !names.contains(&subject)
        {
            names.push(subject);
        }
    }
    let (title, lead) = match first.kind {
        NotificationKind::RunFailed => (format!("{count} copias más han fallado"), "Tareas"),
        NotificationKind::RunSucceeded => (format!("{count} copias más han terminado"), "Tareas"),
        NotificationKind::RestoreFailed => (
            format!("{count} restauraciones más han fallado"),
            "Restauraciones",
        ),
        NotificationKind::VerificationFailed => {
            (format!("{count} versiones más tienen problemas"), "Tareas")
        }
        NotificationKind::HostKeyChanged => {
            (format!("Han cambiado {count} huellas más"), "Servidores")
        }
        NotificationKind::LowSpace => ("Sigue habiendo poco espacio".to_owned(), "Repositorio"),
        NotificationKind::Report => (format!("{count} informes más"), "Informes"),
    };
    let body = if names.is_empty() {
        first.body.clone()
    } else {
        format!("{lead}: {}.", subjects(&names))
    };
    Some(Notification {
        kind: first.kind,
        level,
        title,
        body,
        target,
        count,
        occurred_at: now,
    })
}

#[cfg(test)]
mod tests {
    use arka_domain::shared::RunId;
    use chrono::TimeZone;
    use pretty_assertions::assert_eq;

    use super::*;
    use crate::ops::ports::{NotificationLevel, NotificationTarget};

    fn at(min: i64) -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 11, 27, 3, 0, 0).unwrap() + TimeDelta::minutes(min)
    }

    fn failed(plan: &str, run: RunId) -> Notification {
        Notification {
            kind: NotificationKind::RunFailed,
            level: NotificationLevel::Error,
            title: format!("Copia fallida: {plan}"),
            body: "web-01 · timeout".into(),
            target: Some(NotificationTarget::Run(run)),
            count: 1,
            occurred_at: at(0),
        }
    }

    #[test]
    fn the_first_goes_out_and_a_burst_is_grouped() {
        let mut t = NotificationThrottle::new(TimeDelta::minutes(2));
        let out = t.offer(failed("shop", RunId::new()), at(0));
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].title, "Copia fallida: shop");
        for (i, plan) in ["crm", "blog", "wiki", "api"].iter().enumerate() {
            let held = t.offer(
                failed(plan, RunId::new()),
                at(0) + TimeDelta::seconds(i as i64),
            );
            assert!(held.is_empty(), "held inside the window");
        }
        assert_eq!(t.held(), 4);
        assert!(t.flush(at(1)).is_empty(), "the window is still open");
        let grouped = t.flush(at(2));
        assert_eq!(grouped.len(), 1);
        let g = &grouped[0];
        assert_eq!(g.count, 4);
        assert_eq!(g.title, "4 copias más han fallado");
        assert_eq!(g.body, "Tareas: crm, blog, wiki y 1 más.");
        assert_eq!(g.target, None, "several runs: no single target");
        // The storm continues: still grouped, one per window.
        assert!(t.offer(failed("shop", RunId::new()), at(3)).is_empty());
        let next = t.flush(at(4));
        assert_eq!(next.len(), 1);
        assert_eq!(
            next[0].title, "Copia fallida: shop",
            "a single held one leaves as is"
        );
        // Quiet: the window closes and the next failure goes out at once.
        assert!(t.flush(at(6)).is_empty());
        assert_eq!(t.offer(failed("crm", RunId::new()), at(7)).len(), 1);
    }

    #[test]
    fn kinds_are_throttled_independently() {
        let mut t = NotificationThrottle::default();
        assert_eq!(t.offer(failed("shop", RunId::new()), at(0)).len(), 1);
        let mut corrupt = failed("shop", RunId::new());
        corrupt.kind = NotificationKind::VerificationFailed;
        corrupt.title = "Versión corrupta: shop".into();
        assert_eq!(t.offer(corrupt, at(0)).len(), 1);
    }

    #[test]
    fn grouping_names_and_target() {
        assert_eq!(subjects(&["a".into()]), "a");
        assert_eq!(subjects(&["a".into(), "b".into()]), "a y b");
        assert_eq!(subjects(&["a".into(), "b".into(), "c".into()]), "a, b y c");
        let run = RunId::new();
        let mut t = NotificationThrottle::default();
        t.offer(failed("shop", run), at(0));
        t.offer(failed("shop", run), at(0));
        t.offer(failed("shop", run), at(0));
        let g = t.flush(at(5)).pop().unwrap();
        assert_eq!(
            g.target,
            Some(NotificationTarget::Run(run)),
            "same target kept"
        );
        assert_eq!(g.body, "Tareas: shop.");
    }
}
