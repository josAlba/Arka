//! The activity entries of the space watch (SDD §8.2, §10.9): its transitions and its
//! configuration. The measures themselves are never written.

use arka_application::dto::{ActivityCategory, ActivityLevel};
use arka_application::format;
use arka_domain::ops::{SpaceEvent, SpaceLevel, SpaceSubject};
use arka_domain::shared::ServerId;
use serde_json::{Value, json};

/// One entry of the activity log.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct SpaceEntry {
    pub category: ActivityCategory,
    pub level: ActivityLevel,
    pub server_id: Option<ServerId>,
    pub key: &'static str,
    pub params: Value,
    pub message: String,
}

/// `name`: the name of the server (`None` for this computer).
pub(crate) fn describe(event: &SpaceEvent, name: Option<&str>) -> Option<SpaceEntry> {
    let subject = event.subject();
    let who = name.unwrap_or(format::THIS_COMPUTER).to_owned();
    let category = match subject {
        SpaceSubject::Server(_) => ActivityCategory::Health,
        _ => ActivityCategory::System,
    };
    let entry = |level, key, params, message| SpaceEntry {
        category,
        level,
        server_id: subject.server(),
        key,
        params,
        message,
    };
    match event {
        SpaceEvent::SpaceObserved { .. } => None,
        SpaceEvent::SpaceLevelChanged {
            path,
            to,
            free,
            total,
            shortfall,
            ..
        } => {
            let params = json!({
                "subject": who,
                "path": path.as_str(),
                "level": to.as_str(),
                "free": free.map(|f| f.bytes()),
                "total": total.map(|t| t.bytes()),
            });
            Some(match to {
                SpaceLevel::Low | SpaceLevel::Critical => {
                    let level = if *to == SpaceLevel::Critical {
                        ActivityLevel::Error
                    } else {
                        ActivityLevel::Warn
                    };
                    let message = match (shortfall, free, total) {
                        (Some(s), _, _) => format!(
                            "{who}: la próxima copia de {} (~{}) no cabe en {path}: quedan {}",
                            s.plan_name,
                            format::bytes(s.needed),
                            format::bytes(s.free)
                        ),
                        (None, Some(free), Some(total)) if total.bytes() > 0 => format!(
                            "{who}: queda un {} % libre en {path} ({} de {})",
                            free.bytes().saturating_mul(100) / total.bytes(),
                            format::bytes(*free),
                            format::bytes(*total)
                        ),
                        (None, Some(free), _) => {
                            format!("{who}: quedan {} libres en {path}", format::bytes(*free))
                        }
                        (None, None, _) => format!("{who}: poco espacio en {path}"),
                    };
                    let key = if *to == SpaceLevel::Critical {
                        "space.critical"
                    } else {
                        "space.low"
                    };
                    entry(level, key, params, message)
                }
                SpaceLevel::Ok => entry(
                    ActivityLevel::Info,
                    "space.recovered",
                    params,
                    format!("{who} vuelve a tener espacio en {path}"),
                ),
                SpaceLevel::Unknown => entry(
                    ActivityLevel::Info,
                    "space.forgotten",
                    params,
                    format!("{who}: ya no se vigila el espacio de {path}"),
                ),
            })
        }
        SpaceEvent::SpaceWatchChanged {
            enabled, policy, ..
        } => Some(SpaceEntry {
            category: ActivityCategory::Config,
            ..entry(
                ActivityLevel::Info,
                "space.watch",
                json!({ "subject": who, "enabled": enabled, "custom": policy.is_some() }),
                match (enabled, policy) {
                    (false, _) => format!("Vigilancia del espacio de {who} desactivada"),
                    (true, Some(p)) => format!(
                        "Vigilancia del espacio de {who} con umbrales propios: aviso por debajo del {} % o {}, crítico por debajo del {} % o {}",
                        p.low().percent(),
                        format::bytes(p.low().bytes()),
                        p.critical().percent(),
                        format::bytes(p.critical().bytes())
                    ),
                    (true, None) => {
                        format!("Vigilancia del espacio de {who} con los umbrales generales")
                    }
                },
            )
        }),
    }
}

#[cfg(test)]
mod tests {
    use arka_domain::ops::{SpacePath, SpaceSubject};
    use arka_domain::shared::ByteSize;
    use arka_time::Timestamp;

    use super::*;

    #[test]
    fn transitions_read_well() {
        let event = SpaceEvent::SpaceLevelChanged {
            subject: SpaceSubject::Server(ServerId::new()),
            path: SpacePath::new("/").unwrap(),
            from: SpaceLevel::Ok,
            to: SpaceLevel::Critical,
            free: Some(ByteSize::new(3_100_000_000)),
            total: Some(ByteSize::new(80_000_000_000)),
            shortfall: None,
            occurred_at: Timestamp::now(),
        };
        let e = describe(&event, Some("web-01")).unwrap();
        assert_eq!(e.level, ActivityLevel::Error);
        assert!(
            e.message.starts_with("web-01: queda un 3 % libre en /"),
            "{}",
            e.message
        );
        let back = SpaceEvent::SpaceLevelChanged {
            subject: SpaceSubject::ThisMac,
            path: SpacePath::new("/Volumes/Backup").unwrap(),
            from: SpaceLevel::Low,
            to: SpaceLevel::Ok,
            free: None,
            total: None,
            shortfall: None,
            occurred_at: Timestamp::now(),
        };
        let e = describe(&back, None).unwrap();
        assert_eq!(
            e.message,
            format!(
                "{} vuelve a tener espacio en /Volumes/Backup",
                format::THIS_COMPUTER
            )
        );
        assert_eq!(e.category, ActivityCategory::System);
    }
}
