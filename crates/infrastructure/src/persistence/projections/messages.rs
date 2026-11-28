//! Spanish labels of the activity log (SDD §8.2). Pure.

use arka_application::dto::{ActivityCategory, ActivityLevel};
use arka_domain::catalog::RetentionRule;
use arka_domain::execution::RunPhase;
use arka_domain::tasks::RetentionPolicy;

pub(crate) const fn category_str(category: ActivityCategory) -> &'static str {
    match category {
        ActivityCategory::Run => "run",
        ActivityCategory::Retention => "retention",
        ActivityCategory::Health => "health",
        ActivityCategory::Config => "config",
        ActivityCategory::System => "system",
        ActivityCategory::Restore => "restore",
        ActivityCategory::Terminal => "terminal",
        ActivityCategory::Files => "files",
        ActivityCategory::Git => "git",
        ActivityCategory::Containers => "containers",
    }
}

pub(crate) fn category_of(raw: &str) -> Option<ActivityCategory> {
    Some(match raw {
        "run" => ActivityCategory::Run,
        "retention" => ActivityCategory::Retention,
        "health" => ActivityCategory::Health,
        "config" => ActivityCategory::Config,
        "system" => ActivityCategory::System,
        "restore" => ActivityCategory::Restore,
        "terminal" => ActivityCategory::Terminal,
        "files" => ActivityCategory::Files,
        "git" => ActivityCategory::Git,
        "containers" => ActivityCategory::Containers,
        _ => return None,
    })
}

pub(crate) const fn level_int(level: ActivityLevel) -> i64 {
    match level {
        ActivityLevel::Info => 0,
        ActivityLevel::Warn => 1,
        ActivityLevel::Error => 2,
    }
}

pub(crate) const fn level_of(raw: i64) -> Option<ActivityLevel> {
    match raw {
        0 => Some(ActivityLevel::Info),
        1 => Some(ActivityLevel::Warn),
        2 => Some(ActivityLevel::Error),
        _ => None,
    }
}

/// `"mysql"` → `"MySQL"`.
pub(super) fn access_label(kind: &str) -> &'static str {
    match kind {
        "mysql" => "MySQL",
        "postgres" => "PostgreSQL",
        "sftp" => "SFTP",
        "ftp" => "FTP",
        "local" => "Local",
        "docker" => "Docker",
        _ => "desconocido",
    }
}

pub(super) const fn phase_label(phase: RunPhase) -> &'static str {
    match phase {
        RunPhase::Preparing => "Preparación",
        RunPhase::Extracting => "Extracción",
        RunPhase::Compressing => "Compresión",
        RunPhase::Verifying => "Verificación",
        RunPhase::Storing => "Guardado",
        RunPhase::Cataloging => "Catalogación",
        RunPhase::Retention => "Retención",
        RunPhase::Cleanup => "Limpieza",
    }
}

/// `151_000` → `"2 min 31 s"`; `45_000` → `"45 s"`; `3_900_000` → `"1 h 5 min"`.
pub(super) fn duration(ms: i64) -> String {
    let secs = ms.max(0) / 1000;
    if secs < 60 {
        return format!("{secs} s");
    }
    if secs < 3600 {
        let (m, s) = (secs / 60, secs % 60);
        return if s == 0 {
            format!("{m} min")
        } else {
            format!("{m} min {s} s")
        };
    }
    let (h, m) = (secs / 3600, (secs % 3600) / 60);
    if m == 0 {
        format!("{h} h")
    } else {
        format!("{h} h {m} min")
    }
}

/// The rule that deleted a version: `"últimas 7"`, `"últimos 30 días"`, `"GFS 7·4·6·1"`,
/// `"máx. 20 GB"`.
pub(super) fn rule_label(rule: RetentionRule, policy: Option<&RetentionPolicy>) -> String {
    match rule {
        RetentionRule::DestinationQuota => "espacio máximo del destino".to_owned(),
        RetentionRule::MaxTotalSize => policy
            .and_then(RetentionPolicy::max_total_size)
            .map_or_else(
                || "límite de espacio".to_owned(),
                |max| format!("máx. {}", arka_application::format::bytes(max)),
            ),
        RetentionRule::KeepRules => {
            let Some(policy) = policy else {
                return "reglas de conservación".to_owned();
            };
            let mut parts = Vec::new();
            if let Some(n) = policy.keep_last() {
                parts.push(if n.get() == 1 {
                    "la última".to_owned()
                } else {
                    format!("últimas {n}")
                });
            }
            if let Some(d) = policy.keep_within_days() {
                parts.push(if d.get() == 1 {
                    "último día".to_owned()
                } else {
                    format!("últimos {d} días")
                });
            }
            if let Some(g) = policy.gfs() {
                parts.push(format!(
                    "GFS {}·{}·{}·{}",
                    g.daily(),
                    g.weekly(),
                    g.monthly(),
                    g.yearly()
                ));
            }
            if parts.is_empty() {
                "reglas de conservación".to_owned()
            } else {
                parts.join(" + ")
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::num::NonZeroU32;

    use super::*;

    #[test]
    fn durations() {
        assert_eq!(duration(151_000), "2 min 31 s");
        assert_eq!(duration(45_400), "45 s");
        assert_eq!(duration(120_000), "2 min");
        assert_eq!(duration(3_900_000), "1 h 5 min");
        assert_eq!(duration(-5), "0 s");
    }

    #[test]
    fn rules() {
        let basic = RetentionPolicy::basic();
        assert_eq!(
            rule_label(RetentionRule::KeepRules, Some(&basic)),
            "últimas 7"
        );
        let one = RetentionPolicy::keep_last_n(NonZeroU32::MIN);
        assert_eq!(
            rule_label(RetentionRule::KeepRules, Some(&one)),
            "la última"
        );
        assert_eq!(
            rule_label(
                RetentionRule::KeepRules,
                Some(&RetentionPolicy::recommended())
            ),
            "GFS 7·4·6·1"
        );
        assert_eq!(
            rule_label(
                RetentionRule::MaxTotalSize,
                Some(&RetentionPolicy::limited_space())
            ),
            "máx. 21,5 GB"
        );
        assert_eq!(
            rule_label(RetentionRule::KeepRules, None),
            "reglas de conservación"
        );
    }
}
