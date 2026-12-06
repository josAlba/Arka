//! The speed limits in the configuration file (SDD §9.5, §10.17).

use arka_domain::DomainError;
use arka_domain::inventory::ServerBandwidth;
use arka_domain::shared::{BandwidthPolicy, BandwidthWindow, DaySet, RateLimit};
use arka_time::Weekday;
use arka_time::civil::Time;

use super::document::{BandwidthNode, BandwidthWindowNode};

const DAYS: [(Weekday, &str); 7] = [
    (Weekday::Monday, "mon"),
    (Weekday::Tuesday, "tue"),
    (Weekday::Wednesday, "wed"),
    (Weekday::Thursday, "thu"),
    (Weekday::Friday, "fri"),
    (Weekday::Saturday, "sat"),
    (Weekday::Sunday, "sun"),
];

fn invalid(field: &'static str, reason: impl Into<String>) -> DomainError {
    DomainError::InvalidValue {
        field,
        reason: reason.into(),
    }
}

fn rate(field: &'static str, raw: Option<&String>) -> Result<Option<RateLimit>, DomainError> {
    raw.map(|r| {
        let bps = r
            .trim()
            .parse::<u64>()
            .map_err(|_| invalid(field, format!("'{r}' is not a number")))?;
        RateLimit::new(bps)
    })
    .transpose()
}

fn time(field: &'static str, raw: &str) -> Result<Time, DomainError> {
    Time::strptime("%H:%M", raw.trim())
        .map_err(|_| invalid(field, format!("'{raw}' is not a time (HH:MM)")))
}

fn days(raw: &str) -> Result<DaySet, DomainError> {
    let days = raw
        .split(',')
        .map(str::trim)
        .filter(|d| !d.is_empty())
        .map(|d| {
            DAYS.iter()
                .find(|(_, name)| *name == d)
                .map(|(day, _)| *day)
                .ok_or_else(|| invalid("days", format!("unknown day '{d}'")))
        })
        .collect::<Result<Vec<_>, _>>()?;
    DaySet::from_days(days)
}

fn day_names(set: DaySet) -> String {
    set.iter()
        .filter_map(|d| DAYS.iter().find(|(day, _)| *day == d).map(|(_, n)| *n))
        .collect::<Vec<_>>()
        .join(",")
}

/// The node of a policy (`apply_to_databases` only for servers).
pub(crate) fn node(policy: &BandwidthPolicy, apply_to_databases: Option<bool>) -> BandwidthNode {
    let bps = |r: Option<RateLimit>| r.map(|r| r.bytes_per_sec().to_string());
    BandwidthNode {
        upload: bps(policy.upload()),
        download: bps(policy.download()),
        apply_to_databases: apply_to_databases.map(|a| a.to_string()),
        windows: policy
            .windows()
            .iter()
            .map(|w| BandwidthWindowNode {
                days: day_names(w.days()),
                from: w.from().strftime("%H:%M").to_string(),
                to: w.to().strftime("%H:%M").to_string(),
                upload: bps(w.upload()),
                download: bps(w.download()),
            })
            .collect(),
    }
}

/// The policy of a node, validated like the editor does (`None` when it limits nothing).
pub(crate) fn policy(node: &BandwidthNode) -> Result<Option<BandwidthPolicy>, DomainError> {
    let windows = node
        .windows
        .iter()
        .map(|w| {
            BandwidthWindow::new(
                days(&w.days)?,
                time("from", &w.from)?,
                time("to", &w.to)?,
                rate("upload", w.upload.as_ref())?,
                rate("download", w.download.as_ref())?,
            )
        })
        .collect::<Result<Vec<_>, _>>()?;
    let policy = BandwidthPolicy::new(
        rate("upload", node.upload.as_ref())?,
        rate("download", node.download.as_ref())?,
        windows,
    )?;
    Ok((!policy.is_unlimited()).then_some(policy))
}

/// The limit of a server of the file.
pub(crate) fn server(node: Option<&BandwidthNode>) -> Result<Option<ServerBandwidth>, DomainError> {
    let Some(node) = node else { return Ok(None) };
    let apply = match node.apply_to_databases.as_deref().map(str::trim) {
        None | Some("false") => false,
        Some("true") => true,
        Some(other) => {
            return Err(invalid(
                "apply-to-databases",
                format!("'{other}' is not true or false"),
            ));
        }
    };
    Ok(policy(node)?.map(|p| ServerBandwidth::new(p, apply)))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    #[test]
    fn a_policy_round_trips_through_its_node() {
        let window = BandwidthWindow::new(
            DaySet::WEEKDAYS,
            Time::new(8, 0, 0, 0).unwrap(),
            Time::new(20, 0, 0, 0).unwrap(),
            Some(RateLimit::new(1_000_000).unwrap()),
            None,
        )
        .unwrap();
        let p = BandwidthPolicy::new(None, Some(RateLimit::new(5_000_000).unwrap()), vec![window])
            .unwrap();
        let n = node(&p, Some(true));
        assert_eq!(n.windows[0].days, "mon,tue,wed,thu,fri");
        assert_eq!(policy(&n).unwrap(), Some(p.clone()));
        let s = server(Some(&n)).unwrap().unwrap();
        assert!(s.applies_to_databases());
        assert_eq!(s.policy(), &p);
    }

    #[test]
    fn bad_nodes_are_rejected() {
        let mut n = BandwidthNode {
            upload: Some("10".into()),
            ..Default::default()
        };
        assert!(policy(&n).is_err());
        n.upload = None;
        assert_eq!(policy(&n).unwrap(), None, "no rate is no limit");
        n.windows.push(BandwidthWindowNode {
            days: "mon,funday".into(),
            from: "08:00".into(),
            to: "20:00".into(),
            upload: Some("1000000".into()),
            download: None,
        });
        assert!(policy(&n).is_err());
    }
}
