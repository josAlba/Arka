//! Scripts before and after a copy (SDD §10.12, RF-51).
//!
//! A [`HookCommand`] is a program and its arguments, **separate**: never a command line handed
//! to a shell. The arguments may use `{plan}`, `{server}`, `{run_id}` and, in the script after
//! the copy, `{outcome}` (`succeeded` | `failed` | `cancelled`). Secrets must not be written in
//! the arguments: what looks like a password, a token or a key is rejected (the script should
//! read it on the server).

use std::fmt;
use std::time::Duration;

use crate::inventory::{AccessKind, Server};
use crate::shared::DomainError;

/// What happens when a hook fails (non-zero exit, timeout, cannot start).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum HookFailurePolicy {
    /// The run fails without extracting anything (the "before" hook), or fails (the "after"
    /// hook of a correct copy keeps its version: the copy is already made).
    AbortRun,
    /// A warning in the run log; the copy goes on.
    #[default]
    WarnAndContinue,
}

impl HookFailurePolicy {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::AbortRun => "abort_run",
            Self::WarnAndContinue => "warn_and_continue",
        }
    }

    #[must_use]
    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "abort_run" => Some(Self::AbortRun),
            "warn_and_continue" => Some(Self::WarnAndContinue),
            _ => None,
        }
    }
}

/// Which of the two hooks (the variables differ: `{outcome}` only exists after the copy).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum HookStage {
    Before,
    After,
}

impl HookStage {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Before => "before",
            Self::After => "after",
        }
    }
}

/// How a run ended, for `{outcome}`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum HookOutcome {
    Succeeded,
    Failed,
    Cancelled,
}

impl HookOutcome {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Succeeded => "succeeded",
            Self::Failed => "failed",
            Self::Cancelled => "cancelled",
        }
    }
}

/// The values of the variables of a hook.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HookVariables {
    pub plan: String,
    pub server: String,
    pub run_id: String,
    /// Only after the copy.
    pub outcome: Option<HookOutcome>,
}

/// The variables a hook may use.
pub const HOOK_VARIABLES: [&str; 4] = ["plan", "server", "run_id", "outcome"];

/// Program names that are a shell: allowed (`sh -c '…'` written explicitly), but the editor
/// warns that the user is now quoting by hand.
const SHELLS: [&str; 11] = [
    "sh",
    "bash",
    "zsh",
    "dash",
    "ksh",
    "fish",
    "cmd",
    "cmd.exe",
    "powershell",
    "powershell.exe",
    "pwsh",
];

/// A command before or after a copy.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct HookCommand {
    program: String,
    args: Vec<String>,
    timeout: Duration,
    on_failure: HookFailurePolicy,
}

impl HookCommand {
    pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(60);
    pub const MAX_TIMEOUT: Duration = Duration::from_secs(600);
    pub const MIN_TIMEOUT: Duration = Duration::from_secs(1);
    pub const MAX_ARGS: usize = 32;
    pub const MAX_ARG_LEN: usize = 2048;
    pub const MAX_PROGRAM_LEN: usize = 255;
    /// Output kept in the run log (stdout and stderr together).
    pub const MAX_OUTPUT: usize = 64 * 1024;

    /// Validates the program, the arguments (variables and secrets) and the timeout
    /// (1 s..=10 min).
    pub fn new(
        stage: HookStage,
        program: impl Into<String>,
        args: Vec<String>,
        timeout: Duration,
        on_failure: HookFailurePolicy,
    ) -> Result<Self, DomainError> {
        let program = program.into();
        let trimmed = program.trim();
        if trimmed.is_empty() {
            return Err(DomainError::invalid("hook_program", "must not be empty"));
        }
        if trimmed != program {
            return Err(DomainError::invalid(
                "hook_program",
                "must not start or end with spaces",
            ));
        }
        if program.len() > Self::MAX_PROGRAM_LEN {
            return Err(DomainError::invalid("hook_program", "too long"));
        }
        if program.starts_with('-') {
            return Err(DomainError::invalid(
                "hook_program",
                "must not start with '-'",
            ));
        }
        if program.chars().any(char::is_control) {
            return Err(DomainError::invalid(
                "hook_program",
                "must not contain control characters",
            ));
        }
        if program.chars().any(char::is_whitespace) {
            return Err(DomainError::invalid(
                "hook_program",
                "a program without spaces; put the arguments apart",
            ));
        }
        if args.len() > Self::MAX_ARGS {
            return Err(DomainError::invalid("hook_args", "at most 32 arguments"));
        }
        for arg in &args {
            if arg.len() > Self::MAX_ARG_LEN {
                return Err(DomainError::invalid("hook_args", "an argument is too long"));
            }
            if arg.contains('\0') {
                return Err(DomainError::invalid(
                    "hook_args",
                    "an argument contains a NUL byte",
                ));
            }
            check_variables(stage, arg)?;
        }
        if let Some(index) = find_secret(&args) {
            return Err(DomainError::invalid(
                "hook_secret",
                format!("argument {} looks like a secret", index + 1),
            ));
        }
        if !(Self::MIN_TIMEOUT..=Self::MAX_TIMEOUT).contains(&timeout) {
            return Err(DomainError::invalid(
                "hook_timeout",
                "must be between 1 s and 10 min",
            ));
        }
        Ok(Self {
            program,
            args,
            timeout,
            on_failure,
        })
    }

    #[must_use]
    pub fn program(&self) -> &str {
        &self.program
    }

    #[must_use]
    pub fn args(&self) -> &[String] {
        &self.args
    }

    #[must_use]
    pub const fn timeout(&self) -> Duration {
        self.timeout
    }

    #[must_use]
    pub const fn on_failure(&self) -> HookFailurePolicy {
        self.on_failure
    }

    /// The program is a shell (`sh`, `bash`, `cmd`, `powershell`…): the editor warns.
    #[must_use]
    pub fn is_shell(&self) -> bool {
        is_shell(&self.program)
    }

    /// The arguments with their variables replaced.
    #[must_use]
    pub fn expand(&self, vars: &HookVariables) -> Vec<String> {
        self.args.iter().map(|a| expand(a, vars)).collect()
    }

    /// `program arg1 arg2…` for the run log and the audit (arguments with spaces quoted).
    #[must_use]
    pub fn display(&self) -> String {
        let mut out = self.program.clone();
        for arg in &self.args {
            out.push(' ');
            if arg.is_empty() || arg.chars().any(char::is_whitespace) {
                out.push('\'');
                out.push_str(&arg.replace('\'', "'\\''"));
                out.push('\'');
            } else {
                out.push_str(arg);
            }
        }
        out
    }
}

impl fmt::Display for HookCommand {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.display())
    }
}

/// The two hooks of a plan.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default)]
pub struct PlanHooks {
    pub before: Option<HookCommand>,
    pub after: Option<HookCommand>,
}

impl PlanHooks {
    pub const NONE: Self = Self {
        before: None,
        after: None,
    };

    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.before.is_none() && self.after.is_none()
    }
}

/// Program names that are a shell.
#[must_use]
pub fn is_shell(program: &str) -> bool {
    let name = program
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(program)
        .to_ascii_lowercase();
    SHELLS.contains(&name.as_str())
}

/// The access hooks run through on `server`: SSH (the SFTP access) or this computer (`Local`).
/// `None`: the server cannot run commands (only database or FTP accesses).
#[must_use]
pub fn hook_access(server: &Server) -> Option<AccessKind> {
    [AccessKind::Sftp, AccessKind::Local]
        .into_iter()
        .find(|k| server.has_access(*k))
}

/// A plan with hooks needs a server that can run commands (SDD §10.12).
pub fn check_hooks_on_server(hooks: &PlanHooks, server: &Server) -> Result<(), DomainError> {
    if hooks.is_empty() || hook_access(server).is_some() {
        return Ok(());
    }
    Err(DomainError::invalid(
        "hook_access",
        "the scripts need an SSH (SFTP) or local access on the server",
    ))
}

/// `{name}` placeholders of an argument (lower-case letters and `_` between braces).
fn placeholders(arg: &str) -> impl Iterator<Item = &str> {
    let mut rest = arg;
    std::iter::from_fn(move || {
        loop {
            let start = rest.find('{')?;
            let after = &rest[start + 1..];
            let Some(end) = after.find('}') else {
                rest = "";
                return None;
            };
            let name = &after[..end];
            if !name.is_empty() && name.chars().all(|c| c.is_ascii_lowercase() || c == '_') {
                rest = &after[end + 1..];
                return Some(name);
            }
            rest = after;
        }
    })
}

fn check_variables(stage: HookStage, arg: &str) -> Result<(), DomainError> {
    for name in placeholders(arg) {
        if !HOOK_VARIABLES.contains(&name) {
            return Err(DomainError::invalid(
                "hook_variable",
                format!("unknown variable {{{name}}}"),
            ));
        }
        if name == "outcome" && stage == HookStage::Before {
            return Err(DomainError::invalid(
                "hook_variable",
                "{outcome} only exists after the copy",
            ));
        }
    }
    Ok(())
}

fn expand(arg: &str, vars: &HookVariables) -> String {
    let mut out = arg.replace("{plan}", &vars.plan);
    out = out.replace("{server}", &vars.server);
    out = out.replace("{run_id}", &vars.run_id);
    if let Some(outcome) = vars.outcome {
        out = out.replace("{outcome}", outcome.as_str());
    }
    out
}

/// Names that say the value next to them is a secret.
const SECRET_WORDS: [&str; 14] = [
    "password",
    "passwd",
    "pass",
    "pwd",
    "secret",
    "token",
    "apikey",
    "api_key",
    "api-key",
    "access_key",
    "access-key",
    "private_key",
    "private-key",
    "auth",
];

/// Prefixes of well-known credentials (GitHub, Slack, OpenAI-style, AWS access key ids…).
const SECRET_PREFIXES: [&str; 7] = [
    "ghp_",
    "gho_",
    "github_pat_",
    "xoxb-",
    "xoxp-",
    "sk-",
    "AKIA",
];

fn is_secret_word(name: &str) -> bool {
    let name = name.trim_start_matches('-').to_ascii_lowercase();
    // `MYSQL_PWD`, `PGPASSWORD`, `db_password`, `--api-token`…
    SECRET_WORDS.iter().any(|w| {
        // `PWD` alone is the working directory, not a password.
        (name == *w && *w != "pwd")
            || name.ends_with(&format!("_{w}"))
            || name.ends_with(&format!("-{w}"))
            || name.ends_with(w) && name.len() > w.len() && matches!(*w, "password" | "pwd")
    })
}

/// Whether one argument (alone) carries a secret.
fn arg_is_secret(arg: &str) -> bool {
    // `name=value` / `--name=value` with a secret name and a value.
    if let Some((name, value)) = arg.split_once('=')
        && !value.is_empty()
        && !value.starts_with('{')
        && is_secret_word(name)
    {
        return true;
    }
    // `scheme://user:password@host`.
    if let Some((_, rest)) = arg.split_once("://")
        && let Some((auth, _)) = rest.split_once('@')
        && let Some((_, pass)) = auth.split_once(':')
        && !pass.is_empty()
    {
        return true;
    }
    // `-pS3cret` (the MySQL client), but not `-p5432`, `-p` alone or bundled flags
    // (`-pr`, `-prune`).
    if let Some(value) = arg.strip_prefix("-p")
        && !arg.starts_with("--")
        && value.len() >= 4
        && !value.chars().all(|c| c.is_ascii_digit())
        && value
            .chars()
            .any(|c| c.is_ascii_digit() || c.is_ascii_uppercase() || !c.is_ascii_alphanumeric())
    {
        return true;
    }
    // `Authorization: Bearer …`, `Bearer …`.
    let lower = arg.to_ascii_lowercase();
    if lower.contains("bearer ") || lower.starts_with("authorization:") {
        return true;
    }
    SECRET_PREFIXES
        .iter()
        .any(|p| arg.starts_with(p) && arg.len() >= p.len() + 12)
}

/// The first argument that looks like a secret: on its own, or right after a flag that
/// names one (`--password S3cret`, `--token abc`).
#[must_use]
pub fn find_secret(args: &[String]) -> Option<usize> {
    for (i, arg) in args.iter().enumerate() {
        if arg_is_secret(arg) {
            return Some(i);
        }
        if i > 0 {
            let previous = &args[i - 1];
            if previous.starts_with('-')
                && !previous.contains('=')
                && is_secret_word(previous)
                && !arg.starts_with('-')
                && !arg.is_empty()
                && !arg.starts_with('{')
            {
                return Some(i);
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| (*s).to_owned()).collect()
    }

    fn hook(stage: HookStage, program: &str, list: &[&str]) -> Result<HookCommand, DomainError> {
        HookCommand::new(
            stage,
            program,
            args(list),
            HookCommand::DEFAULT_TIMEOUT,
            HookFailurePolicy::AbortRun,
        )
    }

    #[test]
    fn program_and_args_stay_apart() {
        let h = hook(
            HookStage::Before,
            "/usr/local/bin/maintenance",
            &["on", "--reason", "copia de {plan}"],
        )
        .unwrap();
        assert_eq!(h.program(), "/usr/local/bin/maintenance");
        assert_eq!(h.args().len(), 3);
        assert_eq!(
            h.display(),
            "/usr/local/bin/maintenance on --reason 'copia de {plan}'"
        );
        assert!(!h.is_shell());
        assert!(hook(HookStage::Before, "", &[]).is_err());
        assert!(
            hook(HookStage::Before, "echo hi", &[]).is_err(),
            "no command lines"
        );
        assert!(hook(HookStage::Before, "-rf", &[]).is_err());
        assert!(hook(HookStage::Before, " ls", &[]).is_err());
    }

    #[test]
    fn variables_are_checked_and_expanded() {
        let after = hook(
            HookStage::After,
            "notify",
            &[
                "{plan}@{server}",
                "run={run_id}",
                "{outcome}",
                "{\"json\":1}",
            ],
        )
        .unwrap();
        let vars = HookVariables {
            plan: "shop".into(),
            server: "web-01".into(),
            run_id: "r1".into(),
            outcome: Some(HookOutcome::Failed),
        };
        assert_eq!(
            after.expand(&vars),
            args(&["shop@web-01", "run=r1", "failed", "{\"json\":1}"])
        );
        let err = hook(HookStage::Before, "x", &["{outcome}"]).unwrap_err();
        assert!(err.to_string().contains("outcome"), "{err}");
        assert!(hook(HookStage::Before, "x", &["{plna}"]).is_err());
        assert!(hook(HookStage::Before, "x", &["{ not a var }", "a{b"]).is_ok());
    }

    #[test]
    fn secrets_are_rejected() {
        for bad in [
            &["--password=S3cret"][..],
            &["--password", "S3cret"],
            &["-pS3cret"],
            &["PGPASSWORD=x"],
            &["MYSQL_PWD=hunter2"],
            &["https://user:pw@example.com/hook"],
            &["--token", "abcdef"],
            &["api_key=123"],
            &["-H", "Authorization: Bearer abc"],
            &["ghp_0123456789abcdef0123"],
        ] {
            let err = hook(HookStage::Before, "x", bad).unwrap_err();
            assert!(
                matches!(
                    err,
                    DomainError::InvalidValue {
                        field: "hook_secret",
                        ..
                    }
                ),
                "{bad:?}"
            );
        }
        for good in [
            &["-p", "5432"][..],
            &["-p5432"],
            &["--password-file", "/etc/backup/pw"],
            &["--password", "{plan}"],
            &["https://example.com/hook?plan={plan}"],
            &["passive"],
            &["-pr", "a", "b"],
            &["-prune"],
            &["PWD=/srv"],
            &["compose", "-f", "/srv/app/docker-compose.yml", "pause"],
        ] {
            assert!(hook(HookStage::Before, "x", good).is_ok(), "{good:?}");
        }
    }

    #[test]
    fn limits() {
        let long = "a".repeat(HookCommand::MAX_ARG_LEN + 1);
        assert!(hook(HookStage::Before, "x", &[long.as_str()]).is_err());
        let many: Vec<&str> = vec!["a"; HookCommand::MAX_ARGS + 1];
        assert!(hook(HookStage::Before, "x", &many).is_err());
        let timeout = |t| {
            HookCommand::new(
                HookStage::Before,
                "x",
                vec![],
                t,
                HookFailurePolicy::WarnAndContinue,
            )
        };
        assert!(timeout(Duration::from_secs(600)).is_ok());
        assert!(timeout(Duration::from_secs(601)).is_err());
        assert!(timeout(Duration::ZERO).is_err());
    }

    #[test]
    fn shells_are_recognised() {
        assert!(is_shell("sh"));
        assert!(is_shell("/bin/bash"));
        assert!(is_shell("C:\\Windows\\System32\\cmd.exe"));
        assert!(is_shell("PowerShell.exe"));
        assert!(!is_shell("/usr/bin/docker"));
        assert_eq!(
            HookFailurePolicy::parse(HookFailurePolicy::AbortRun.as_str()),
            Some(HookFailurePolicy::AbortRun)
        );
    }
}
