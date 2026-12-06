//! The calendar of copies (SDD §14.16, RF-54): the pure model behind the "Calendario" tab of
//! Tareas — the occurrences of every task in a range with its average duration, the runs
//! that already happened, the overlaps that can slow the copies down (same server, more than
//! the concurrency allows, same destination), and how a dragged block becomes a new cron.

use std::collections::{BTreeMap, BTreeSet};

use arka_domain::shared::{PlanId, ServerId};
use arka_domain::storage::THIS_MAC_DESTINATION;
use arka_domain::tasks::{CronExpr, PlanTargets, Schedule};
use arka_time::CivilDateTime;
use arka_time::{SignedDuration, Timestamp};

/// What kind of overlap.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum OverlapKind {
    /// More copies of one server than its limit (1 by default): they wait for each other.
    Server,
    /// More copies at once than the global limit.
    Concurrency,
    /// Two copies writing to the same destination.
    Destination,
}

impl OverlapKind {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Server => "server",
            Self::Concurrency => "concurrency",
            Self::Destination => "destination",
        }
    }
}

/// One block of the calendar (a run that happened, is running or is scheduled).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Block {
    pub plan_id: PlanId,
    pub server_id: ServerId,
    pub start: Timestamp,
    pub end: Timestamp,
    /// The destinations it writes to ([`written_destinations`]).
    pub destinations: Vec<String>,
}

/// A stretch of time where blocks overlap beyond a limit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Overlap {
    pub kind: OverlapKind,
    pub start: Timestamp,
    pub end: Timestamp,
    pub plans: Vec<PlanId>,
    /// The server (for [`OverlapKind::Server`]) or the destination.
    pub server_id: Option<ServerId>,
    pub destination: Option<String>,
    /// How many may run at once.
    pub limit: usize,
}

/// An interval of a plan.
pub type Item = (Timestamp, Timestamp, PlanId);
/// A stretch over the limit and the plans in it.
pub type Stretch = (Timestamp, Timestamp, Vec<PlanId>);

/// The stretches where more than `limit` of `items` (start, end, plan) are active. Touching
/// intervals (one ends when the other starts) do not overlap. Adjacent stretches merge.
#[must_use]
pub fn over_limit(items: &[Item], limit: usize) -> Vec<Stretch> {
    // (instant, +1 start / -1 end, index). Ends sort before starts at the same instant.
    let mut events: Vec<(Timestamp, i8, usize)> = Vec::with_capacity(items.len() * 2);
    for (i, (start, end, _)) in items.iter().enumerate() {
        if end > start {
            events.push((*start, 1, i));
            events.push((*end, -1, i));
        }
    }
    events.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.cmp(&b.1)));
    let mut active: BTreeSet<usize> = BTreeSet::new();
    let mut out: Vec<Stretch> = Vec::new();
    let mut open: Option<(Timestamp, BTreeSet<PlanId>)> = None;
    for (at, delta, index) in events {
        if delta > 0 {
            active.insert(index);
        } else {
            active.remove(&index);
        }
        let over = active.len() > limit;
        match (&mut open, over) {
            (Some((_, plans)), true) => plans.extend(active.iter().map(|i| items[*i].2)),
            (None, true) => {
                open = Some((at, active.iter().map(|i| items[*i].2).collect()));
            }
            (Some(_), false) => {
                if let Some((start, plans)) = open.take()
                    && at > start
                {
                    match out.last_mut() {
                        Some(last) if last.1 == start => {
                            last.1 = at;
                            for p in plans {
                                if !last.2.contains(&p) {
                                    last.2.push(p);
                                }
                            }
                        }
                        _ => out.push((start, at, plans.into_iter().collect())),
                    }
                }
            }
            (None, false) => {}
        }
    }
    out
}

/// The destinations a plan writes to, by id: its primary and its copies. *Este Mac* does not
/// count: every task shares it, and its delivery is a local move.
#[must_use]
pub fn written_destinations(targets: &PlanTargets) -> Vec<String> {
    targets
        .iter()
        .map(|t| t.destination())
        .filter(|d| *d != THIS_MAC_DESTINATION)
        .map(|d| d.to_string())
        .collect()
}

/// Every overlap of `blocks`: per server (with its limit), globally and per destination.
#[must_use]
pub fn overlaps(
    blocks: &[Block],
    server_limit: &dyn Fn(ServerId) -> usize,
    global_limit: usize,
) -> Vec<Overlap> {
    let mut out = Vec::new();
    let mut by_server: BTreeMap<ServerId, Vec<Item>> = BTreeMap::new();
    let mut by_destination: BTreeMap<String, Vec<Item>> = BTreeMap::new();
    let mut all = Vec::with_capacity(blocks.len());
    for b in blocks {
        let item = (b.start, b.end, b.plan_id);
        by_server.entry(b.server_id).or_default().push(item);
        for d in &b.destinations {
            by_destination.entry(d.clone()).or_default().push(item);
        }
        all.push(item);
    }
    for (server, items) in by_server {
        let limit = server_limit(server).max(1);
        for (start, end, plans) in over_limit(&items, limit) {
            out.push(Overlap {
                kind: OverlapKind::Server,
                start,
                end,
                plans,
                server_id: Some(server),
                destination: None,
                limit,
            });
        }
    }
    for (start, end, plans) in over_limit(&all, global_limit.max(1)) {
        out.push(Overlap {
            kind: OverlapKind::Concurrency,
            start,
            end,
            plans,
            server_id: None,
            destination: None,
            limit: global_limit.max(1),
        });
    }
    for (destination, items) in by_destination {
        for (start, end, plans) in over_limit(&items, 1) {
            out.push(Overlap {
                kind: OverlapKind::Destination,
                start,
                end,
                plans,
                server_id: None,
                destination: Some(destination.clone()),
                limit: 1,
            });
        }
    }
    out.sort_by(|a, b| a.start.cmp(&b.start).then(a.kind.cmp(&b.kind)));
    out
}

/// The scheduled fires of `schedule` in `[from, to)`, given the first fires after `from`
/// (at most `max`).
#[must_use]
pub fn occurrences(
    upcoming: impl Fn(Timestamp, usize) -> Vec<Timestamp>,
    from: Timestamp,
    to: Timestamp,
    max: usize,
) -> Vec<Timestamp> {
    let mut out = Vec::new();
    let mut after = from - SignedDuration::from_secs(1);
    while out.len() < max {
        let batch = upcoming(after, 64);
        if batch.is_empty() {
            break;
        }
        for at in &batch {
            if *at >= to || out.len() >= max {
                return out;
            }
            out.push(*at);
        }
        let Some(last) = batch.last() else { break };
        after = *last;
    }
    out
}

/// How a dragged block changes the schedule of its task.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Retime {
    /// The new cron expression.
    Cron(String),
    /// The schedule is not a simple time of day: the editor opens.
    Complex(&'static str),
}

fn plain_number(field: &str, max: u32) -> Option<u32> {
    field.parse::<u32>().ok().filter(|n| *n <= max)
}

/// The schedule after dragging an occurrence from `from` to `to` (both in local time).
/// Supported: crons whose minute and hour are single numbers — daily (`M H * * *`), on
/// some weekdays (`M H * * 1-5`, the day kept), on one weekday (`M H * * 1`, the day moves
/// with the block) or one day of the month (`M H 15 * *`, idem). The rest (intervals, steps,
/// lists of hours…) opens the editor.
#[must_use]
pub fn retime(schedule: &Schedule, from: CivilDateTime, to: CivilDateTime) -> Retime {
    let Schedule::Cron(expr) = schedule else {
        return Retime::Complex(match schedule {
            Schedule::Interval(_) => "interval",
            _ => "manual",
        });
    };
    let fields: Vec<&str> = expr.as_str().split_whitespace().collect();
    let [minute, hour, dom, month, dow] = fields.as_slice() else {
        return Retime::Complex("cron");
    };
    if plain_number(minute, 59).is_none() || plain_number(hour, 23).is_none() || *month != "*" {
        return Retime::Complex("cron");
    }
    let same_day = from.date() == to.date();
    let (dom, dow) = match (*dom, *dow) {
        ("*", "*") => ("*".to_owned(), "*".to_owned()),
        ("*", d) if same_day => ("*".to_owned(), d.to_owned()),
        ("*", d) if plain_number(d, 7).is_some() => {
            ("*".to_owned(), (to.weekday() as i8 % 7).to_string())
        }
        (m, "*") if same_day => (m.to_owned(), "*".to_owned()),
        (m, "*") if plain_number(m, 31).is_some() && to.day() <= 28 => {
            (to.day().to_string(), "*".to_owned())
        }
        _ => return Retime::Complex("cron"),
    };
    let cron = format!("{} {} {dom} * {dow}", to.minute(), to.hour());
    match CronExpr::new(&cron) {
        Ok(_) => Retime::Cron(cron),
        Err(_) => Retime::Complex("cron"),
    }
}

#[cfg(test)]
mod tests {
    use arka_time::civil::Date;

    use super::*;

    fn t(h: u32, m: u32) -> Timestamp {
        arka_time::utc_at(2026, 11, 30, h, m, 0).unwrap()
    }

    fn block(plan: PlanId, server: ServerId, from: Timestamp, to: Timestamp) -> Block {
        Block {
            plan_id: plan,
            server_id: server,
            start: from,
            end: to,
            destinations: vec![],
        }
    }

    #[test]
    fn touching_blocks_do_not_overlap_and_stretches_merge() {
        let (a, b, c) = (PlanId::new(), PlanId::new(), PlanId::new());
        let items = vec![(t(3, 0), t(3, 30), a), (t(3, 30), t(4, 0), b)];
        assert!(over_limit(&items, 1).is_empty());
        let items = vec![
            (t(3, 0), t(4, 0), a),
            (t(3, 15), t(3, 45), b),
            (t(3, 30), t(5, 0), c),
        ];
        let segs = over_limit(&items, 1);
        assert_eq!(segs.len(), 1);
        assert_eq!((segs[0].0, segs[0].1), (t(3, 15), t(4, 0)));
        let mut plans = segs[0].2.clone();
        plans.sort();
        let mut expected = vec![a, b, c];
        expected.sort();
        assert_eq!(plans, expected);
        let segs = over_limit(&items, 2);
        assert_eq!(segs, vec![(t(3, 30), t(3, 45), vec![a, b, c])]);
    }

    #[test]
    fn overlaps_per_server_concurrency_and_destination() {
        let (web, db) = (ServerId::new(), ServerId::new());
        let (shop, files, crm) = (PlanId::new(), PlanId::new(), PlanId::new());
        let mut blocks = vec![
            block(shop, web, t(3, 0), t(3, 30)),
            block(files, web, t(3, 10), t(3, 40)),
            block(crm, db, t(3, 20), t(3, 50)),
        ];
        blocks[1].destinations = vec!["nas".into()];
        blocks[2].destinations = vec!["nas".into()];
        let found = overlaps(&blocks, &|_| 1, 2);
        let kinds: Vec<_> = found.iter().map(|o| o.kind).collect();
        assert_eq!(
            kinds,
            vec![
                OverlapKind::Server,
                OverlapKind::Concurrency,
                OverlapKind::Destination
            ]
        );
        assert_eq!(found[0].server_id, Some(web));
        assert_eq!((found[0].start, found[0].end), (t(3, 10), t(3, 30)));
        assert_eq!((found[1].start, found[1].end), (t(3, 20), t(3, 30)));
        assert_eq!(found[2].destination.as_deref(), Some("nas"));
        assert_eq!((found[2].start, found[2].end), (t(3, 20), t(3, 40)));
        // A server allowed 2 at once: no server overlap.
        let found = overlaps(&blocks, &|s| if s == web { 2 } else { 1 }, 4);
        assert_eq!(
            found.iter().map(|o| o.kind).collect::<Vec<_>>(),
            vec![OverlapKind::Destination]
        );
    }

    #[test]
    fn occurrences_in_a_range() {
        let every_hour = |after: Timestamp, n: usize| {
            (1..=n)
                .map(|i| {
                    let secs = after.as_second();
                    arka_time::from_unix_seconds(secs - secs.rem_euclid(3600)).unwrap()
                        + SignedDuration::from_hours(i64::try_from(i).unwrap())
                })
                .collect()
        };
        let got = occurrences(every_hour, t(0, 0), t(5, 0), 100);
        assert_eq!(got, vec![t(0, 0), t(1, 0), t(2, 0), t(3, 0), t(4, 0)]);
        assert_eq!(occurrences(every_hour, t(0, 0), t(23, 0), 3).len(), 3);
    }

    fn local(d: u32, h: u32, m: u32) -> CivilDateTime {
        Date::new(2026, 11, i8::try_from(d).unwrap()).unwrap().at(
            i8::try_from(h).unwrap(),
            i8::try_from(m).unwrap(),
            0,
            0,
        )
    }

    fn cron(expr: &str) -> Schedule {
        Schedule::Cron(CronExpr::new(expr).unwrap())
    }

    #[test]
    fn dragging_changes_simple_crons_only() {
        // Monday 30/11 03:15 → 04:30 the same day.
        let (from, later) = (local(30, 3, 15), local(30, 4, 30));
        assert_eq!(
            retime(&cron("15 3 * * *"), from, later),
            Retime::Cron("30 4 * * *".into())
        );
        assert_eq!(
            retime(&cron("15 3 * * 1-5"), from, later),
            Retime::Cron("30 4 * * 1-5".into())
        );
        // To Wednesday: a weekly cron moves its day; a daily one only its time.
        let wednesday = local(25, 22, 0);
        assert_eq!(
            retime(&cron("15 3 * * 1"), from, wednesday),
            Retime::Cron("0 22 * * 3".into())
        );
        assert_eq!(
            retime(&cron("15 3 * * *"), from, wednesday),
            Retime::Cron("0 22 * * *".into())
        );
        assert_eq!(
            retime(&cron("15 3 30 * *"), from, wednesday),
            Retime::Cron("0 22 25 * *".into())
        );
        assert!(matches!(
            retime(&cron("15 3 * * 1-5"), from, wednesday),
            Retime::Complex(_)
        ));
        assert!(matches!(
            retime(&cron("0 */6 * * *"), from, later),
            Retime::Complex(_)
        ));
        assert!(matches!(
            retime(&cron("0 3,15 * * *"), from, later),
            Retime::Complex(_)
        ));
        assert!(matches!(
            retime(&Schedule::Manual, from, later),
            Retime::Complex("manual")
        ));
    }

    #[test]
    fn written_destinations_are_the_targets_but_this_mac() {
        use arka_domain::shared::DestinationId;
        use arka_domain::tasks::PlanTarget;

        assert!(written_destinations(&PlanTargets::this_mac()).is_empty());
        let (nas, usb) = (DestinationId::new(), DestinationId::new());
        let targets = PlanTargets::new(vec![
            PlanTarget::primary(nas),
            PlanTarget::copy(THIS_MAC_DESTINATION),
            PlanTarget::copy(usb),
        ])
        .unwrap();
        assert_eq!(
            written_destinations(&targets),
            vec![nas.to_string(), usb.to_string()]
        );
        // Two plans that copy to the same pendrive overlap there; Este Mac alone never does.
        let (web, db) = (ServerId::new(), ServerId::new());
        let (a, b) = (PlanId::new(), PlanId::new());
        let mut blocks = vec![
            block(a, web, t(3, 0), t(3, 30)),
            block(b, db, t(3, 10), t(3, 40)),
        ];
        blocks[0].destinations = written_destinations(&targets);
        blocks[1].destinations =
            written_destinations(&PlanTargets::new(vec![PlanTarget::primary(usb)]).unwrap());
        let found = overlaps(&blocks, &|_| 1, 4);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].kind, OverlapKind::Destination);
        assert_eq!(found[0].destination, Some(usb.to_string()));
        blocks[0].destinations = written_destinations(&PlanTargets::this_mac());
        blocks[1].destinations = written_destinations(&PlanTargets::this_mac());
        assert!(overlaps(&blocks, &|_| 1, 4).is_empty());
    }
}
