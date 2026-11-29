//! Remote and local command execution for the Git view (SDD §6.14, §11.6 `RemoteCommand`,
//! §16): a program and its arguments, **never** a command line built by a caller.
//!
//! - Over SSH the `exec` request is read by the login shell of the server, so the line is
//!   built here from fixed syntax (`cd … && exec env … program args…`) and every value is
//!   single-quoted ([`quote`]). The program must be a plain name or an absolute path.
//! - On this computer the program runs directly (`tokio::process`, no shell).
//! - A fixed environment keeps `git` from ever waiting for a password or a pager
//!   ([`GIT_ENV`]), a timeout bounds the run and the output is capped ([`ExecLimits`]).

mod local;
mod ssh;

use std::time::Duration;

pub(crate) use local::native as native_path;
pub use local::run_local;
pub use ssh::{EXEC_REFUSED, SshExec, connect};

use crate::common::{EngineError, Result};

/// The environment of every `git` run: English messages (they are parsed), no prompt for
/// credentials and no pager.
pub const GIT_ENV: [(&str, &str); 3] = [
    ("LC_ALL", "C"),
    ("GIT_TERMINAL_PROMPT", "0"),
    ("GIT_PAGER", "cat"),
];

/// What to run.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ExecRequest {
    /// Absolute working folder (`None`: the login folder over SSH, the app's on this Mac).
    pub cwd: Option<String>,
    /// Extra variables (names `[A-Z_][A-Z0-9_]*`).
    pub env: Vec<(String, String)>,
    /// A plain name looked up in the `PATH` (`git`) or an absolute path.
    pub program: String,
    pub args: Vec<String>,
}

impl ExecRequest {
    /// `program args…` with the [`GIT_ENV`] environment.
    #[must_use]
    pub fn new(program: &str, args: impl IntoIterator<Item = impl Into<String>>) -> Self {
        Self {
            cwd: None,
            env: GIT_ENV
                .iter()
                .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
                .collect(),
            program: program.to_owned(),
            args: args.into_iter().map(Into::into).collect(),
        }
    }

    #[must_use]
    pub fn in_dir(mut self, cwd: impl Into<String>) -> Self {
        self.cwd = Some(cwd.into());
        self
    }

    #[must_use]
    pub fn with_env(mut self, key: &str, value: &str) -> Self {
        self.env.retain(|(k, _)| k != key);
        self.env.push((key.to_owned(), value.to_owned()));
        self
    }
}

/// Bounds of a run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ExecLimits {
    pub timeout: Duration,
    /// Bytes of stdout kept; the rest is dropped and [`ExecOutput::truncated`] set.
    pub max_output: usize,
}

impl Default for ExecLimits {
    fn default() -> Self {
        Self {
            timeout: Duration::from_secs(30),
            max_output: 8 * 1024 * 1024,
        }
    }
}

/// Bytes of stderr kept (error messages).
pub const MAX_STDERR: usize = 64 * 1024;

/// The result of a run.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ExecOutput {
    /// Exit status (`None` when the program was killed by a signal).
    pub status: Option<i32>,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
    /// The output was longer than [`ExecLimits::max_output`].
    pub truncated: bool,
}

impl ExecOutput {
    #[must_use]
    pub const fn success(&self) -> bool {
        matches!(self.status, Some(0))
    }

    #[must_use]
    pub fn stdout_text(&self) -> String {
        String::from_utf8_lossy(&self.stdout).into_owned()
    }

    #[must_use]
    pub fn stderr_text(&self) -> String {
        String::from_utf8_lossy(&self.stderr).trim().to_owned()
    }
}

/// A POSIX single-quoted word: the shell reads it literally (`'` becomes `'\''`).
#[must_use]
pub fn quote(value: &str) -> String {
    let mut out = String::with_capacity(value.len() + 2);
    out.push('\'');
    for c in value.chars() {
        if c == '\'' {
            out.push_str("'\\''");
        } else {
            out.push(c);
        }
    }
    out.push('\'');
    out
}

fn valid_program(program: &str) -> bool {
    let plain = !program.is_empty()
        && program
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._+-".contains(&b))
        && !program.starts_with('-');
    let absolute = program.starts_with('/')
        && program.len() > 1
        && !program.split('/').any(|s| s == "..")
        && !program.chars().any(|c| c.is_control() || c == '\'');
    plain || absolute
}

fn valid_env_name(name: &str) -> bool {
    let mut bytes = name.bytes();
    bytes
        .next()
        .is_some_and(|b| b.is_ascii_uppercase() || b == b'_')
        && bytes.all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_')
}

/// Checks a request (shared by both executors).
pub(crate) fn validate(request: &ExecRequest) -> Result<()> {
    let invalid = |what: String| Err(EngineError::InvalidInput(format!("exec: {what}")));
    if !valid_program(&request.program) {
        return invalid(format!("invalid program {:?}", request.program));
    }
    if let Some(cwd) = &request.cwd
        && (!cwd.starts_with('/') && !is_drive(cwd) || cwd.contains('\0'))
    {
        return invalid(format!("the working folder must be absolute: {cwd:?}"));
    }
    if let Some((name, _)) = request.env.iter().find(|(k, _)| !valid_env_name(k)) {
        return invalid(format!("invalid variable name {name:?}"));
    }
    if request
        .args
        .iter()
        .chain(request.env.iter().map(|(_, v)| v))
        .any(|a| a.contains('\0'))
    {
        return invalid("a value contains a NUL byte".to_owned());
    }
    Ok(())
}

fn is_drive(path: &str) -> bool {
    matches!(path.as_bytes(), [l, b':', b'\\' | b'/', ..] if l.is_ascii_alphabetic())
}

/// The line sent with the SSH `exec` request. Only constant syntax and quoted values:
/// `cd '<cwd>' && exec env 'K=V'… '<program>' '<arg>'…`.
pub fn command_line(request: &ExecRequest) -> Result<String> {
    validate(request)?;
    let mut line = String::new();
    if let Some(cwd) = &request.cwd {
        line.push_str("cd ");
        line.push_str(&quote(cwd));
        line.push_str(" && ");
    }
    line.push_str("exec env");
    for (k, v) in &request.env {
        line.push(' ');
        line.push_str(&quote(&format!("{k}={v}")));
    }
    line.push(' ');
    line.push_str(&quote(&request.program));
    for arg in &request.args {
        line.push(' ');
        line.push_str(&quote(arg));
    }
    Ok(line)
}

/// Appends `chunk` to `buf` without going over `max`; `true` when something was dropped.
pub(crate) fn push_capped(buf: &mut Vec<u8>, chunk: &[u8], max: usize) -> bool {
    let room = max.saturating_sub(buf.len());
    if chunk.len() > room {
        buf.extend_from_slice(chunk.get(..room).unwrap_or_default());
        true
    } else {
        buf.extend_from_slice(chunk);
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quoting_neutralises_the_shell() {
        assert_eq!(quote("main"), "'main'");
        assert_eq!(quote("it's"), "'it'\\''s'");
        assert_eq!(quote("$(rm -rf /)"), "'$(rm -rf /)'");
        assert_eq!(quote("a;b|c&&d`e`"), "'a;b|c&&d`e`'");
    }

    #[test]
    fn the_line_has_only_fixed_syntax() {
        let line = command_line(
            &ExecRequest::new("git", ["-C", "/srv/my app", "log", "--format=%H"])
                .in_dir("/srv/my app"),
        )
        .unwrap();
        assert_eq!(
            line,
            "cd '/srv/my app' && exec env 'LC_ALL=C' 'GIT_TERMINAL_PROMPT=0' 'GIT_PAGER=cat' \
             'git' '-C' '/srv/my app' 'log' '--format=%H'"
        );
    }

    #[test]
    fn programs_folders_and_variables_are_checked() {
        for bad in ["", "git status", "rm;ls", "../git", "-x", "git'"] {
            assert!(
                command_line(&ExecRequest::new(bad, [""; 0])).is_err(),
                "{bad:?}"
            );
        }
        assert!(command_line(&ExecRequest::new("/usr/bin/git", ["--version"])).is_ok());
        assert!(command_line(&ExecRequest::new("git", ["x"]).in_dir("relative")).is_err());
        assert!(command_line(&ExecRequest::new("git", ["x"]).with_env("bad name", "1")).is_err());
        assert!(command_line(&ExecRequest::new("git", ["a\0b"])).is_err());
        let env = ExecRequest::new("git", [""; 0]).with_env("LC_ALL", "C.UTF-8");
        assert_eq!(env.env.iter().filter(|(k, _)| k == "LC_ALL").count(), 1);
    }

    #[test]
    fn output_is_capped() {
        let mut buf = Vec::new();
        assert!(!push_capped(&mut buf, b"abc", 5));
        assert!(push_capped(&mut buf, b"def", 5));
        assert_eq!(buf, b"abcde");
        assert!(push_capped(&mut buf, b"g", 5));
    }
}
