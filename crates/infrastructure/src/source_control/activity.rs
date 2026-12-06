//! The activity entries of the Git events (SDD §8.2, category `git`): who detected, added or
//! removed a repository and every operation with its result (audit).

use arka_application::dto::{ActivityCategory, ActivityLevel};
use arka_domain::shared::ServerId;
use arka_domain::source_control::{
    GitMode, GitOperation, OperationOutcome, PullStrategy, SafetyCopy, SourceControlEvent,
};
use serde_json::{Value, json};

/// One entry of the activity log.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct GitEntry {
    pub category: ActivityCategory,
    pub level: ActivityLevel,
    pub server_id: ServerId,
    pub key: &'static str,
    pub params: Value,
    pub message: String,
}

const fn mode_label(mode: GitMode) -> &'static str {
    match mode {
        GitMode::Commands => "con comandos",
        GitMode::ReadOnly => "solo lectura",
    }
}

fn operation_label(op: &GitOperation) -> String {
    match op {
        GitOperation::Fetch => "fetch".to_owned(),
        GitOperation::Pull { strategy } => format!(
            "pull ({})",
            match strategy {
                PullStrategy::FastForwardOnly => "solo avance rápido",
                PullStrategy::Merge => "merge",
                PullStrategy::Rebase => "rebase",
            }
        ),
        GitOperation::Checkout { branch } => format!("checkout de {branch}"),
        GitOperation::ForceCheckout { branch } => format!("checkout forzado de {branch}"),
        GitOperation::ResetHard { to } => format!("reset --hard a {to}"),
    }
}

fn safety_label(safety: &SafetyCopy) -> Option<&'static str> {
    match safety {
        SafetyCopy::None => None,
        SafetyCopy::Backup { .. } => Some("con copia previa"),
        SafetyCopy::Stash { stashed: true } => Some("cambios guardados con git stash"),
        SafetyCopy::Stash { stashed: false } => Some("sin cambios que guardar"),
    }
}

/// The entry of an event (`server` is the name of its server at that point).
pub(crate) fn describe(event: &SourceControlEvent, server: &str) -> GitEntry {
    use SourceControlEvent as E;
    let entry = |level, key, params, message| GitEntry {
        category: ActivityCategory::Git,
        level,
        server_id: event.server_id(),
        key,
        params,
        message,
    };
    match event {
        E::GitRepositoryDetected { path, mode, .. } => entry(
            ActivityLevel::Info,
            "git.repository_detected",
            json!({ "server": server, "path": path.as_str(), "mode": mode.as_str() }),
            format!(
                "Repositorio Git detectado en {server}: {path} ({})",
                mode_label(*mode)
            ),
        ),
        E::GitRepositoryAdded { path, mode, .. } => entry(
            ActivityLevel::Info,
            "git.repository_added",
            json!({ "server": server, "path": path.as_str(), "mode": mode.as_str() }),
            format!(
                "Repositorio Git añadido en {server}: {path} ({})",
                mode_label(*mode)
            ),
        ),
        E::GitRepositoryRemoved { path, .. } => entry(
            ActivityLevel::Info,
            "git.repository_removed",
            json!({ "server": server, "path": path.as_str() }),
            format!(
                "Repositorio Git olvidado en {server}: {path} (los ficheros siguen en el servidor)"
            ),
        ),
        E::GitOperationPerformed {
            path,
            operation,
            from_commit,
            to_commit,
            outcome,
            safety,
            ..
        } => {
            let what = operation_label(operation);
            let moved = match (from_commit, to_commit) {
                (Some(a), Some(b)) if a != b => format!(" · {} → {}", a.short(), b.short()),
                _ => String::new(),
            };
            let safety_text = safety_label(safety)
                .map(|s| format!(" · {s}"))
                .unwrap_or_default();
            let params = json!({
                "server": server,
                "path": path.as_str(),
                "operation": operation.name(),
                "detail": operation.detail(),
                "from": from_commit.as_ref().map(|c| c.as_str().to_owned()),
                "to": to_commit.as_ref().map(|c| c.as_str().to_owned()),
            });
            match outcome {
                OperationOutcome::Succeeded => entry(
                    if operation.always_destructive() {
                        ActivityLevel::Warn
                    } else {
                        ActivityLevel::Info
                    },
                    "git.operation",
                    params,
                    format!("Git en {server} ({path}): {what}{moved}{safety_text}"),
                ),
                OperationOutcome::Failed { message } => entry(
                    ActivityLevel::Error,
                    "git.operation_failed",
                    params,
                    format!(
                        "Git en {server} ({path}): {what} falló: {}",
                        message.chars().take(300).collect::<String>()
                    ),
                ),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use arka_time::Timestamp;

    use arka_domain::shared::GitRepoId;
    use arka_domain::source_control::{BranchName, CommitId, CommitRef};
    use arka_domain::tasks::RemotePath;

    use super::*;

    #[test]
    fn operations_are_readable_and_failures_are_errors() {
        let base = |operation, outcome, safety| SourceControlEvent::GitOperationPerformed {
            repo_id: GitRepoId::new(),
            server_id: ServerId::new(),
            path: RemotePath::new("/var/www/shop").unwrap(),
            operation,
            from_commit: Some(CommitId::new("aaaaaaaaaa").unwrap()),
            to_commit: Some(CommitId::new("bbbbbbbbbb").unwrap()),
            outcome,
            safety,
            occurred_at: Timestamp::now(),
        };
        let ok = describe(
            &base(
                GitOperation::ResetHard {
                    to: CommitRef::parse("origin/main").unwrap(),
                },
                OperationOutcome::Succeeded,
                SafetyCopy::Stash { stashed: true },
            ),
            "web-01",
        );
        assert_eq!(ok.category, ActivityCategory::Git);
        assert_eq!(ok.level, ActivityLevel::Warn);
        assert_eq!(
            ok.message,
            "Git en web-01 (/var/www/shop): reset --hard a origin/main · aaaaaaa → bbbbbbb · cambios guardados con git stash"
        );
        let failed = describe(
            &base(
                GitOperation::Checkout {
                    branch: BranchName::new("dev").unwrap(),
                },
                OperationOutcome::Failed {
                    message: "would be overwritten".into(),
                },
                SafetyCopy::None,
            ),
            "web-01",
        );
        assert_eq!(failed.level, ActivityLevel::Error);
        assert_eq!(failed.key, "git.operation_failed");
        assert!(failed.message.contains("checkout de dev falló"));
    }
}
