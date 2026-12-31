//! Databases inside Docker containers (RF-33): `docker exec` over SSH (or on this Mac) runs
//! the dump tool **inside** the container and streams its output to this Mac; a restore
//! streams the dump back into `mysql` / `psql` of the container.
//!
//! - **Credentials**: the login given by the user. The password travels as the **first line
//!   of the standard input** of the command and becomes `MYSQL_PWD` / `PGPASSWORD` inside the
//!   container only: it never appears in a command line (`ps`, `docker inspect`) and the
//!   environment of the container is never read.
//! - **Fixed scripts**: the shell script that runs in the container is built here from
//!   constants and single-quoted values ([`crate::ssh_exec::quote`]); the container name is
//!   validated like Docker does. This is a third list, apart from the read-only list of the
//!   monitor and the actions list: only `docker exec -i <container> sh -c <script>` with the
//!   scripts of this module.
//! - **Tools**: MySQL images bring `mysqldump` / `mysql`, MariaDB 11 images
//!   `mariadb-dump` / `mariadb` (the script picks whichever exists); PostgreSQL images bring
//!   `pg_dump` / `psql`.

use std::pin::Pin;
use std::process::Stdio;
use std::task::{Context, Poll};
use std::time::Duration;

use russh::ChannelMsg;
use secrecy::{ExposeSecret, SecretString};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, ReadBuf};
use tokio_util::sync::CancellationToken;

use super::DockerTarget;
use crate::common::{EngineError, Result};
use crate::postgres::dump::DumpScanner;
use crate::ssh_exec::quote;

/// Time to open the SSH connection.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(20);
/// Time of a short query (list databases, count rows).
const QUERY_TIMEOUT: Duration = Duration::from_secs(120);
/// Bytes of a query answer kept.
const MAX_QUERY_OUTPUT: usize = 4 * 1024 * 1024;
/// Exit code of the scripts when the password line is missing.
const NO_PASSWORD: u32 = 97;
const STANDARD_SOCKET: &str = "/var/run/docker.sock";

/// Engine of the database in the container.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DbExecEngine {
    /// MySQL or MariaDB.
    MySql,
    Postgres,
}

/// Where the database is and how to log in.
#[derive(Debug, Clone)]
pub struct DbExecTarget {
    /// The Docker engine (SSH login and socket, or this Mac).
    pub docker: DockerTarget,
    pub container: String,
    pub engine: DbExecEngine,
    pub user: String,
    pub password: SecretString,
}

/// What to dump.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DbDumpOptions {
    /// `None`: every table.
    pub tables: Option<Vec<String>>,
    /// Tables dumped without rows.
    pub exclude_data: Vec<String>,
}

/// Rows and bytes of one dumped table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DbTableStats {
    pub name: String,
    pub rows: u64,
    pub bytes: u64,
}

/// What a dump wrote.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DbDumpStats {
    pub bytes: u64,
    /// In dump order.
    pub tables: Vec<DbTableStats>,
}

/// A database of the container.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DbDatabase {
    pub name: String,
    pub size: Option<u64>,
}

/// Docker's own rule for a container name.
#[must_use]
pub fn valid_container_name(name: &str) -> bool {
    let mut chars = name.chars();
    chars.next().is_some_and(|c| c.is_ascii_alphanumeric())
        && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-'))
        && name.len() <= 255
}

fn invalid(message: impl Into<String>) -> EngineError {
    EngineError::InvalidInput(format!("docker exec: {}", message.into()))
}

fn check_value(what: &str, value: &str) -> Result<()> {
    if value.is_empty() || value.len() > 255 || value.chars().any(char::is_control) {
        return Err(invalid(format!("invalid {what}")));
    }
    Ok(())
}

/// A database or table name for the MySQL tools: they take it as a positional argument, so a
/// leading `-` would be read as an option (`--init-command=…`). Such names are refused.
fn check_mysql_name(what: &str, value: &str) -> Result<()> {
    check_value(what, value)?;
    if value.starts_with('-') {
        return Err(invalid(format!("a {what} cannot start with '-'")));
    }
    Ok(())
}

/// Checks a database name (and, for MySQL, refuses a leading `-`).
fn check_database(engine: DbExecEngine, db: &str) -> Result<()> {
    match engine {
        DbExecEngine::MySql => check_mysql_name("database", db),
        // `--dbname` gets a conninfo (`dbname='…'`): a name with `=` or `-` stays a name.
        DbExecEngine::Postgres => check_value("database", db),
    }
}

/// `--dbname=dbname='…'` (a bare name with `=` would be read as a connection string).
fn pg_dbname(db: &str) -> String {
    format!("--dbname={}", quote(&crate::postgres::conninfo_dbname(db)))
}

fn validate(target: &DbExecTarget) -> Result<()> {
    if !valid_container_name(&target.container) {
        return Err(invalid(format!(
            "invalid container name {:?}",
            target.container
        )));
    }
    check_value("user", &target.user)?;
    let password = target.password.expose_secret();
    if password.contains(['\n', '\r', '\0']) {
        return Err(invalid("the password cannot contain line breaks"));
    }
    Ok(())
}

fn socket_of(target: &DockerTarget) -> &str {
    match target {
        DockerTarget::Ssh { socket, .. } | DockerTarget::Local { socket } => socket,
    }
}

/// `docker [-H unix://<socket>] exec -i <container> sh -c <script>`.
#[must_use]
pub fn docker_args(socket: &str, container: &str, script: &str) -> Vec<String> {
    let mut args = vec!["docker".to_owned()];
    if socket != STANDARD_SOCKET {
        args.push("-H".to_owned());
        args.push(format!("unix://{socket}"));
    }
    args.extend(
        ["exec", "-i", container, "sh", "-c", script]
            .into_iter()
            .map(str::to_owned),
    );
    args
}

/// The first line of the input becomes the password variable of the tool.
fn read_password(variable: &str) -> String {
    format!(
        "IFS= read -r ARKA_PW || exit {NO_PASSWORD}; {variable}=\"$ARKA_PW\"; export {variable}; unset ARKA_PW; "
    )
}

const MYSQL_TOOLS: &str = "if command -v mariadb-dump >/dev/null 2>&1; then D=mariadb-dump; C=mariadb; \
else D='mysqldump --set-gtid-purged=OFF'; C=mysql; fi; ";

/// `` `name` `` (MySQL identifier).
fn backticked(name: &str) -> String {
    format!("`{}`", name.replace('`', "``"))
}

/// `"name"` (PostgreSQL identifier).
fn double_quoted(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

/// `-t "schema"."table"` pattern of `pg_dump`.
fn pg_pattern(table: &str) -> String {
    let (schema, name) = crate::postgres::split_table(table);
    format!("{}.{}", double_quoted(&schema), double_quoted(&name))
}

/// The script that dumps `db` to the standard output.
pub fn dump_script(
    engine: DbExecEngine,
    user: &str,
    db: &str,
    opts: &DbDumpOptions,
) -> Result<String> {
    check_database(engine, db)?;
    for t in opts.tables.iter().flatten().chain(&opts.exclude_data) {
        match engine {
            DbExecEngine::MySql => check_mysql_name("table", t)?,
            DbExecEngine::Postgres => check_value("table", t)?,
        }
    }
    Ok(match engine {
        DbExecEngine::MySql => {
            let base = format!(
                "$D --user={} --single-transaction --routines --triggers --events --hex-blob \
                 --no-tablespaces --default-character-set=utf8mb4",
                quote(user)
            );
            let mut first = format!("{base} {}", quote(db));
            for t in &opts.exclude_data {
                first.push_str(&format!(" --ignore-table={}", quote(&format!("{db}.{t}"))));
            }
            for t in opts.tables.iter().flatten() {
                if !opts.exclude_data.contains(t) {
                    first.push(' ');
                    first.push_str(&quote(t));
                }
            }
            let mut script = format!("{}{MYSQL_TOOLS}{first}", read_password("MYSQL_PWD"));
            if !opts.exclude_data.is_empty() {
                let only: Vec<String> = opts
                    .exclude_data
                    .iter()
                    .filter(|t| opts.tables.as_ref().is_none_or(|list| list.contains(t)))
                    .map(|t| quote(t))
                    .collect();
                if !only.is_empty() {
                    script.push_str(&format!(
                        " && {base} --no-data {} {}",
                        quote(db),
                        only.join(" ")
                    ));
                }
            }
            script
        }
        DbExecEngine::Postgres => {
            let mut cmd = format!(
                "exec pg_dump --username={} --format=plain --no-owner --no-privileges --clean \
                 --if-exists --encoding=UTF8 --no-password",
                quote(user)
            );
            for t in opts.tables.iter().flatten() {
                cmd.push_str(&format!(" --table={}", quote(&pg_pattern(t))));
            }
            for t in &opts.exclude_data {
                cmd.push_str(&format!(" --exclude-table-data={}", quote(&pg_pattern(t))));
            }
            cmd.push(' ');
            cmd.push_str(&pg_dbname(db));
            format!("{}{cmd}", read_password("PGPASSWORD"))
        }
    })
}

/// The script that runs the dump read from the rest of the standard input into `db` (which
/// must exist: a new one is created first with [`create_database`]).
pub fn restore_script(engine: DbExecEngine, user: &str, db: &str) -> Result<String> {
    check_database(engine, db)?;
    Ok(match engine {
        DbExecEngine::MySql => {
            let login = format!("$C --user={} --default-character-set=utf8mb4", quote(user));
            format!(
                "{}{MYSQL_TOOLS}exec {login} {}",
                read_password("MYSQL_PWD"),
                quote(db)
            )
        }
        DbExecEngine::Postgres => {
            let login = format!(
                "psql --username={} --no-password -v ON_ERROR_STOP=1 -q",
                quote(user)
            );
            format!(
                "{}exec {login} --single-transaction {} >/dev/null",
                read_password("PGPASSWORD"),
                pg_dbname(db)
            )
        }
    })
}

/// `CREATE DATABASE` of `db` (it fails if the name is taken).
pub fn create_sql(engine: DbExecEngine, db: &str) -> Result<String> {
    check_value("database", db)?;
    Ok(match engine {
        DbExecEngine::MySql => format!("CREATE DATABASE {}", backticked(db)),
        DbExecEngine::Postgres => format!("CREATE DATABASE {}", double_quoted(db)),
    })
}

/// Creates `db` in the container (it must not exist).
pub async fn create_database(target: &DbExecTarget, db: &str) -> Result<()> {
    query(target, None, &create_sql(target.engine, db)?)
        .await
        .map(drop)
}

/// The script of a query; its rows come one per line, columns separated by tabs (MySQL) or
/// `|` (PostgreSQL).
pub fn query_script(
    engine: DbExecEngine,
    user: &str,
    db: Option<&str>,
    sql: &str,
) -> Result<String> {
    if let Some(db) = db {
        check_database(engine, db)?;
    }
    Ok(match engine {
        DbExecEngine::MySql => format!(
            "{}{MYSQL_TOOLS}exec $C --user={} --default-character-set=utf8mb4 -N -B -e {}{}",
            read_password("MYSQL_PWD"),
            quote(user),
            quote(sql),
            db.map(|d| format!(" {}", quote(d))).unwrap_or_default()
        ),
        DbExecEngine::Postgres => format!(
            "{}exec psql --username={} --no-password -v ON_ERROR_STOP=1 -At -F '|' {} -c {}",
            read_password("PGPASSWORD"),
            quote(user),
            pg_dbname(db.unwrap_or("postgres")),
            quote(sql)
        ),
    })
}

/// Classifies a failed run from its exit code and standard error.
fn failure(code: Option<u32>, stderr: &str, container: &str) -> EngineError {
    let text: String = stderr.trim().chars().take(400).collect();
    let lower = text.to_ascii_lowercase();
    if code == Some(NO_PASSWORD) {
        return invalid("the password was not sent");
    }
    if lower.contains("access denied")
        || lower.contains("password authentication failed")
        || lower.contains("authentication failed")
    {
        return EngineError::Auth(format!("docker exec: {text}"));
    }
    if lower.contains("no such container") {
        return EngineError::NotFound(format!("docker exec: no such container {container}"));
    }
    if lower.contains("is not running") || lower.contains("is paused") {
        return EngineError::NotFound(format!(
            "docker exec: the container {container} is not running"
        ));
    }
    if lower.contains("cannot connect to the docker daemon") {
        return super::no_daemon("(docker CLI)");
    }
    if lower.contains("permission denied") && lower.contains("docker") {
        return super::socket_denied("(docker CLI)");
    }
    if code == Some(127)
        || lower.contains("command not found")
        || lower.contains("executable file not found")
    {
        return EngineError::NotFound(format!("docker exec: command not found ({text})"));
    }
    if lower.contains("unknown database") || lower.contains("does not exist") {
        return EngineError::NotFound(format!("docker exec: {text}"));
    }
    EngineError::Protocol(format!(
        "docker exec exited with {}: {text}",
        code.map_or_else(|| "?".to_owned(), |c| c.to_string())
    ))
}

/// Counts the bytes read from the input (progress of a restore).
struct Counting<'a, R: ?Sized> {
    inner: &'a mut R,
    count: u64,
    report: &'a (dyn Fn(u64) + Send + Sync),
}

impl<R: AsyncRead + Unpin + ?Sized> AsyncRead for Counting<'_, R> {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        let me = self.get_mut();
        let before = buf.filled().len();
        let poll = Pin::new(&mut *me.inner).poll_read(cx, buf);
        if let Poll::Ready(Ok(())) = poll {
            let n = (buf.filled().len() - before) as u64;
            if n > 0 {
                me.count += n;
                (me.report)(me.count);
            }
        }
        poll
    }
}

/// What a run gets and gives.
struct Io<'a> {
    input: Option<&'a mut (dyn AsyncRead + Unpin + Send)>,
    on_input: &'a (dyn Fn(u64) + Send + Sync),
    out: &'a mut (dyn AsyncWrite + Unpin + Send),
    /// Sees every chunk of the output before it is written.
    tap: &'a mut (dyn FnMut(&[u8]) + Send),
    cancel: &'a CancellationToken,
}

/// Runs `script` in the container: the password line, then `input`, go to its standard
/// input; its standard output goes to `out`.
async fn run(target: &DbExecTarget, script: &str, io: Io<'_>) -> Result<()> {
    validate(target)?;
    let args = docker_args(socket_of(&target.docker), &target.container, script);
    let mut first = target.password.expose_secret().as_bytes().to_vec();
    first.push(b'\n');
    match &target.docker {
        DockerTarget::Ssh { ssh, .. } => {
            let (handle, _) =
                tokio::time::timeout(CONNECT_TIMEOUT, crate::ssh_tunnel::connect_ssh(ssh))
                    .await
                    .map_err(|_| {
                        EngineError::Timeout(format!("docker exec: ssh to {}", ssh.host))
                    })??;
            let result = run_ssh(&handle, &args, first, io, &target.container).await;
            let _ = handle
                .disconnect(russh::Disconnect::ByApplication, "", "en")
                .await;
            result
        }
        DockerTarget::Local { .. } => run_local(&args, first, io, &target.container).await,
    }
}

async fn run_ssh(
    handle: &russh::client::Handle<crate::ssh_tunnel::Checker>,
    args: &[String],
    first: Vec<u8>,
    io: Io<'_>,
    container: &str,
) -> Result<()> {
    let line = args.iter().map(|a| quote(a)).collect::<Vec<_>>().join(" ");
    let channel = handle
        .channel_open_session()
        .await
        .map_err(crate::ssh_tunnel::map_ssh_err)?;
    channel
        .exec(true, line.as_str())
        .await
        .map_err(crate::ssh_tunnel::map_ssh_err)?;
    let (mut read, write) = channel.split();
    let Io {
        input,
        on_input,
        out,
        tap,
        cancel,
    } = io;
    let pump = async {
        write
            .data(&first[..])
            .await
            .map_err(crate::ssh_tunnel::map_ssh_err)?;
        if let Some(input) = input {
            let counting = Counting {
                inner: input,
                count: 0,
                report: on_input,
            };
            write
                .data(counting)
                .await
                .map_err(crate::ssh_tunnel::map_ssh_err)?;
        }
        write.eof().await.map_err(crate::ssh_tunnel::map_ssh_err)?;
        Ok::<_, EngineError>(())
    };
    tokio::pin!(pump);
    let mut pumped = false;
    let mut err = Vec::new();
    let mut status = None;
    loop {
        tokio::select! {
            () = cancel.cancelled() => {
                let _ = write.close().await;
                return Err(EngineError::Cancelled);
            }
            r = &mut pump, if !pumped => {
                pumped = true;
                // A failed input (the remote ended early) is explained by its exit status.
                if let Err(e) = r {
                    tracing::debug!(error = %e, "docker exec: input not fully sent");
                }
            }
            msg = read.wait() => match msg {
                Some(ChannelMsg::Data { data }) => {
                    tap(&data);
                    out.write_all(&data).await.map_err(|e| EngineError::from_io(&e, "docker exec output"))?;
                }
                Some(ChannelMsg::ExtendedData { data, .. }) => {
                    if err.len() < 8192 {
                        err.extend_from_slice(&data);
                    }
                }
                Some(ChannelMsg::ExitStatus { exit_status }) => status = Some(exit_status),
                Some(ChannelMsg::Close) | None => break,
                Some(_) => {}
            }
        }
    }
    out.flush()
        .await
        .map_err(|e| EngineError::from_io(&e, "docker exec output"))?;
    match status {
        Some(0) => Ok(()),
        code => Err(failure(code, &String::from_utf8_lossy(&err), container)),
    }
}

async fn run_local(args: &[String], first: Vec<u8>, io: Io<'_>, container: &str) -> Result<()> {
    let (program, rest) = args.split_first().ok_or_else(|| invalid("empty command"))?;
    let mut child = crate::process::command(program)
        .args(rest)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(|e| {
            if e.kind() == std::io::ErrorKind::NotFound {
                EngineError::NotFound(
                    "docker: the docker CLI is not installed on this computer".to_owned(),
                )
            } else {
                EngineError::from_io(&e, "docker exec")
            }
        })?;
    let mut stdin = child.stdin.take().ok_or_else(|| invalid("no stdin"))?;
    let mut stdout = child.stdout.take().ok_or_else(|| invalid("no stdout"))?;
    let stderr = crate::postgres::dump::collect_stderr(child.stderr.take());
    let Io {
        input,
        on_input,
        out,
        tap,
        cancel,
    } = io;
    let pump = async {
        stdin.write_all(&first).await?;
        if let Some(input) = input {
            let mut counting = Counting {
                inner: input,
                count: 0,
                report: on_input,
            };
            tokio::io::copy(&mut counting, &mut stdin).await?;
        }
        stdin.shutdown().await?;
        drop(stdin);
        Ok::<_, std::io::Error>(())
    };
    tokio::pin!(pump);
    let mut pumped = false;
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        tokio::select! {
            () = cancel.cancelled() => {
                let _ = child.kill().await;
                return Err(EngineError::Cancelled);
            }
            r = &mut pump, if !pumped => {
                pumped = true;
                if let Err(e) = r {
                    tracing::debug!(error = %e, "docker exec: input not fully sent");
                }
            }
            n = stdout.read(&mut buf) => {
                let n = n.map_err(|e| EngineError::from_io(&e, "docker exec output"))?;
                if n == 0 {
                    break;
                }
                let data = buf.get(..n).unwrap_or_default();
                tap(data);
                out.write_all(data).await.map_err(|e| EngineError::from_io(&e, "docker exec output"))?;
            }
        }
    }
    out.flush()
        .await
        .map_err(|e| EngineError::from_io(&e, "docker exec output"))?;
    let status = child
        .wait()
        .await
        .map_err(|e| EngineError::from_io(&e, "docker exec"))?;
    let stderr = stderr.await.unwrap_or_default();
    if status.success() {
        Ok(())
    } else {
        Err(failure(
            status.code().and_then(|c| u32::try_from(c).ok()),
            &stderr,
            container,
        ))
    }
}

/// Counts tables and rows of a `mysqldump` output as it passes: tables from
/// `-- Table structure for table` markers, rows from the tuples of its `INSERT`s.
#[derive(Debug, Default)]
pub(crate) struct MysqlDumpScanner {
    head: Vec<u8>,
    at_line_start: bool,
    skipping_line: bool,
    in_insert: bool,
    depth: u32,
    quote: Option<u8>,
    escaped: bool,
    current_insert: Option<String>,
    pub(crate) tables: Vec<DbTableStats>,
}

const MARKER: &[u8] = b"-- Table structure for table `";
const INSERT: &[u8] = b"INSERT INTO `";

impl MysqlDumpScanner {
    pub(crate) fn new() -> Self {
        Self {
            at_line_start: true,
            ..Self::default()
        }
    }

    fn table(&mut self, name: &str) -> usize {
        if let Some(i) = self.tables.iter().position(|t| t.name == name) {
            return i;
        }
        self.tables.push(DbTableStats {
            name: name.to_owned(),
            rows: 0,
            bytes: 0,
        });
        self.tables.len() - 1
    }

    fn name_after(head: &[u8], prefix: &[u8]) -> Option<String> {
        let rest = head.get(prefix.len()..)?;
        let end = rest.iter().position(|b| *b == b'`')?;
        Some(String::from_utf8_lossy(rest.get(..end)?).into_owned())
    }

    pub(crate) fn push(&mut self, chunk: &[u8]) {
        for &b in chunk {
            if let Some(t) = self.tables.last_mut() {
                t.bytes += 1;
            }
            if self.in_insert {
                self.insert_byte(b);
                continue;
            }
            if b == b'\n' {
                if !self.skipping_line
                    && self.head.starts_with(MARKER)
                    && let Some(name) = Self::name_after(&self.head, MARKER)
                {
                    let i = self.table(&name);
                    // Bytes count from the marker of each table.
                    let last = self.tables.len() - 1;
                    if i != last {
                        let t = self.tables.remove(i);
                        self.tables.push(t);
                    }
                }
                self.head.clear();
                self.at_line_start = true;
                self.skipping_line = false;
                continue;
            }
            if self.skipping_line {
                continue;
            }
            self.head.push(b);
            let n = self.head.len();
            let could_be = |p: &[u8]| p.get(..n.min(p.len())) == self.head.get(..n.min(p.len()));
            if !could_be(MARKER) && !could_be(INSERT) {
                self.skipping_line = true;
                continue;
            }
            if self.head.starts_with(INSERT) && b == b'`' && n > INSERT.len() {
                if let Some(name) = Self::name_after(&self.head, INSERT) {
                    self.table(&name);
                    self.current_insert = Some(name);
                }
                self.in_insert = true;
                self.depth = 0;
                self.quote = None;
                self.escaped = false;
            }
            if n > 512 {
                self.skipping_line = true;
            }
        }
    }

    fn insert_byte(&mut self, b: u8) {
        if let Some(q) = self.quote {
            if self.escaped {
                self.escaped = false;
            } else if b == b'\\' {
                self.escaped = true;
            } else if b == q {
                self.quote = None;
            }
            return;
        }
        match b {
            b'\'' | b'"' => self.quote = Some(b),
            b'(' => {
                self.depth += 1;
                if self.depth == 1
                    && let Some(name) = self.current_insert.clone()
                {
                    let i = self.table(&name);
                    if let Some(t) = self.tables.get_mut(i) {
                        t.rows += 1;
                    }
                }
            }
            b')' => self.depth = self.depth.saturating_sub(1),
            b';' if self.depth == 0 => {
                self.in_insert = false;
                self.current_insert = None;
                self.head.clear();
                self.skipping_line = true;
            }
            _ => {}
        }
    }
}

/// The tables of a dump with their rows (both engines).
enum Scanner {
    MySql(MysqlDumpScanner),
    Postgres(DumpScanner),
}

impl Scanner {
    fn tables(self) -> Vec<DbTableStats> {
        match self {
            Self::MySql(s) => s.tables,
            Self::Postgres(s) => s
                .tables
                .into_iter()
                .map(|t| DbTableStats {
                    name: t.name,
                    rows: t.rows,
                    bytes: t.bytes,
                })
                .collect(),
        }
    }
}

/// Dumps `db` from the container to `out`. `progress` gets the bytes written.
pub async fn dump(
    target: &DbExecTarget,
    db: &str,
    opts: &DbDumpOptions,
    out: &mut (dyn AsyncWrite + Unpin + Send),
    progress: &(dyn Fn(u64) + Send + Sync),
    cancel: &CancellationToken,
) -> Result<DbDumpStats> {
    let script = dump_script(target.engine, &target.user, db, opts)?;
    let mut scanner = match target.engine {
        DbExecEngine::MySql => Scanner::MySql(MysqlDumpScanner::new()),
        DbExecEngine::Postgres => Scanner::Postgres(DumpScanner::default()),
    };
    let mut bytes = 0u64;
    {
        let mut tap = |chunk: &[u8]| {
            bytes += chunk.len() as u64;
            match &mut scanner {
                Scanner::MySql(s) => s.push(chunk),
                Scanner::Postgres(s) => s.push(chunk),
            }
            progress(bytes);
        };
        run(
            target,
            &script,
            Io {
                input: None,
                on_input: &|_| {},
                out,
                tap: &mut tap,
                cancel,
            },
        )
        .await?;
    }
    Ok(DbDumpStats {
        bytes,
        tables: scanner.tables(),
    })
}

/// Runs the dump read from `sql` in the container (`create`: creates `db` first, and sets
/// `created` once it exists because of this call; the statement fails on a taken name).
/// `progress` gets the bytes read. Returns them.
pub async fn restore(
    target: &DbExecTarget,
    db: &str,
    create: bool,
    sql: &mut (dyn AsyncRead + Unpin + Send),
    progress: &(dyn Fn(u64) + Send + Sync),
    cancel: &CancellationToken,
    created: &std::sync::atomic::AtomicBool,
) -> Result<u64> {
    let script = restore_script(target.engine, &target.user, db)?;
    if create {
        crate::common::check_cancelled(cancel)?;
        create_database(target, db).await?;
        created.store(true, std::sync::atomic::Ordering::SeqCst);
    }
    let read = std::sync::atomic::AtomicU64::new(0);
    let on_input = |n: u64| {
        read.store(n, std::sync::atomic::Ordering::Relaxed);
        progress(n);
    };
    let mut sink = tokio::io::sink();
    run(
        target,
        &script,
        Io {
            input: Some(sql),
            on_input: &on_input,
            out: &mut sink,
            tap: &mut |_| {},
            cancel,
        },
    )
    .await?;
    Ok(read.load(std::sync::atomic::Ordering::Relaxed))
}

/// Runs a query; one row per line.
pub async fn query(target: &DbExecTarget, db: Option<&str>, sql: &str) -> Result<Vec<String>> {
    let script = query_script(target.engine, &target.user, db, sql)?;
    let mut out = Vec::new();
    let mut too_big = false;
    let cancel = CancellationToken::new();
    // The result is collected (bounded) by `tap`: the raw output goes to the sink, so a huge
    // answer does not allocate past the limit.
    let mut sink = tokio::io::sink();
    tokio::time::timeout(
        QUERY_TIMEOUT,
        run(
            target,
            &script,
            Io {
                input: None,
                on_input: &|_| {},
                out: &mut sink,
                tap: &mut |chunk: &[u8]| {
                    if out.len() + chunk.len() <= MAX_QUERY_OUTPUT {
                        out.extend_from_slice(chunk);
                    } else {
                        too_big = true;
                    }
                },
                cancel: &cancel,
            },
        ),
    )
    .await
    .map_err(|_| EngineError::Timeout("docker exec: query".to_owned()))??;
    if too_big {
        return Err(EngineError::Protocol(
            "docker exec: answer too large".to_owned(),
        ));
    }
    Ok(String::from_utf8_lossy(&out)
        .lines()
        .filter(|l| !l.is_empty())
        .map(str::to_owned)
        .collect())
}

/// The databases of the container (system ones excluded), with their size.
pub async fn list_databases(target: &DbExecTarget) -> Result<Vec<DbDatabase>> {
    let (sql, sep) = match target.engine {
        DbExecEngine::MySql => (
            "SELECT s.schema_name, COALESCE(SUM(t.data_length + t.index_length), 0) \
             FROM information_schema.schemata s LEFT JOIN information_schema.tables t \
             ON t.table_schema = s.schema_name WHERE s.schema_name NOT IN \
             ('mysql','information_schema','performance_schema','sys') \
             GROUP BY s.schema_name ORDER BY s.schema_name",
            '\t',
        ),
        DbExecEngine::Postgres => (
            "SELECT datname, pg_database_size(datname) FROM pg_database \
             WHERE NOT datistemplate AND datallowconn AND datname <> 'postgres' ORDER BY datname",
            '|',
        ),
    };
    Ok(query(target, None, sql)
        .await?
        .into_iter()
        .filter_map(|line| {
            let (name, size) = line.rsplit_once(sep)?;
            Some(DbDatabase {
                name: name.to_owned(),
                size: size.trim().parse().ok(),
            })
        })
        .collect())
}

/// Whether `db` exists.
pub async fn database_exists(target: &DbExecTarget, db: &str) -> Result<bool> {
    let sql = match target.engine {
        DbExecEngine::MySql => format!(
            "SELECT COUNT(*) FROM information_schema.schemata WHERE schema_name = '{}'",
            db.replace('\\', "\\\\").replace('\'', "''")
        ),
        DbExecEngine::Postgres => format!(
            "SELECT COUNT(*) FROM pg_database WHERE datname = '{}'",
            db.replace('\'', "''")
        ),
    };
    let rows = query(target, None, &sql).await?;
    Ok(rows.first().is_some_and(|r| r.trim() != "0"))
}

/// The base tables of `db` (`schema.table` outside `public` in PostgreSQL).
pub async fn tables(target: &DbExecTarget, db: &str) -> Result<Vec<String>> {
    let sql = match target.engine {
        DbExecEngine::MySql => format!(
            "SELECT table_name FROM information_schema.tables WHERE table_schema = '{}' \
             AND table_type = 'BASE TABLE' ORDER BY table_name",
            db.replace('\\', "\\\\").replace('\'', "''")
        ),
        DbExecEngine::Postgres => "SELECT table_schema || '.' || table_name FROM information_schema.tables \
             WHERE table_type = 'BASE TABLE' AND table_schema NOT IN ('pg_catalog','information_schema') \
             ORDER BY 1"
            .to_owned(),
    };
    let rows = query(target, Some(db), &sql).await?;
    Ok(match target.engine {
        DbExecEngine::MySql => rows,
        DbExecEngine::Postgres => rows
            .into_iter()
            .map(|r| {
                let (schema, name) = crate::postgres::split_table(&r);
                crate::postgres::display_name(&schema, &name)
            })
            .collect(),
    })
}

/// Exact rows of each table (one query).
pub async fn count_rows(
    target: &DbExecTarget,
    db: &str,
    tables: &[String],
) -> Result<Vec<(String, u64)>> {
    if tables.is_empty() {
        return Ok(Vec::new());
    }
    let parts: Vec<String> = tables
        .iter()
        .enumerate()
        .map(|(i, t)| match target.engine {
            DbExecEngine::MySql => format!("SELECT {i}, COUNT(*) FROM {}", backticked(t)),
            DbExecEngine::Postgres => {
                let (schema, name) = crate::postgres::split_table(t);
                format!(
                    "SELECT {i}, COUNT(*) FROM {}.{}",
                    double_quoted(&schema),
                    double_quoted(&name)
                )
            }
        })
        .collect();
    let sep = match target.engine {
        DbExecEngine::MySql => '\t',
        DbExecEngine::Postgres => '|',
    };
    let rows = query(target, Some(db), &parts.join(" UNION ALL ")).await?;
    let mut out = Vec::new();
    for row in rows {
        let Some((i, n)) = row.split_once(sep) else {
            continue;
        };
        if let (Ok(i), Ok(n)) = (i.trim().parse::<usize>(), n.trim().parse::<u64>())
            && let Some(name) = tables.get(i)
        {
            out.push((name.clone(), n));
        }
    }
    Ok(out)
}

/// Drops `db` (only to undo a `CreateNew` of Arka).
pub async fn drop_database(target: &DbExecTarget, db: &str) -> Result<()> {
    let sql = match target.engine {
        DbExecEngine::MySql => format!("DROP DATABASE IF EXISTS {}", backticked(db)),
        DbExecEngine::Postgres => format!("DROP DATABASE IF EXISTS {}", double_quoted(db)),
    };
    query(target, None, &sql).await.map(drop)
}

/// Bytes of the data and indexes of `db` (Preparing).
pub async fn estimate(target: &DbExecTarget, db: &str) -> Result<u64> {
    let sql = match target.engine {
        DbExecEngine::MySql => format!(
            "SELECT COALESCE(SUM(data_length + index_length), 0) FROM information_schema.tables \
             WHERE table_schema = '{}'",
            db.replace('\\', "\\\\").replace('\'', "''")
        ),
        DbExecEngine::Postgres => "SELECT pg_database_size(current_database())".to_owned(),
    };
    let rows = query(target, Some(db), &sql).await?;
    Ok(rows
        .first()
        .and_then(|r| r.trim().parse().ok())
        .unwrap_or(0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_password_never_reaches_a_command_line() {
        let opts = DbDumpOptions {
            tables: None,
            exclude_data: vec!["logs".into()],
        };
        let script = dump_script(DbExecEngine::MySql, "root", "shop", &opts).unwrap();
        assert!(script.starts_with("IFS= read -r ARKA_PW || exit 97; MYSQL_PWD=\"$ARKA_PW\""));
        assert!(script.contains("--ignore-table='shop.logs'"));
        assert!(script.contains("--no-data 'shop' 'logs'"));
        assert!(!script.contains("--password"));
        let args = docker_args("/var/run/docker.sock", "shop-db", &script);
        assert_eq!(&args[..5], ["docker", "exec", "-i", "shop-db", "sh"]);
        let args = docker_args("/run/user/1000/docker.sock", "db", "true");
        assert_eq!(
            &args[..3],
            ["docker", "-H", "unix:///run/user/1000/docker.sock"]
        );
        let pg = dump_script(
            DbExecEngine::Postgres,
            "postgres",
            "crm",
            &DbDumpOptions {
                tables: Some(vec!["users".into(), "audit.log".into()]),
                exclude_data: vec![],
            },
        )
        .unwrap();
        assert!(pg.contains("PGPASSWORD=\"$ARKA_PW\""));
        assert!(pg.contains("--table='\"public\".\"users\"'"));
        assert!(pg.contains("--table='\"audit\".\"log\"'"));
        assert!(pg.ends_with("--dbname='dbname='\\''crm'\\'''"));
    }

    #[test]
    fn values_are_quoted_and_validated() {
        let script = restore_script(DbExecEngine::MySql, "o'neil", "shop`x").unwrap();
        assert!(script.contains("--user='o'\\''neil'"));
        assert!(!script.contains("CREATE DATABASE"));
        assert_eq!(
            create_sql(DbExecEngine::MySql, "shop`x").unwrap(),
            "CREATE DATABASE `shop``x`"
        );
        assert_eq!(
            create_sql(DbExecEngine::Postgres, "crm").unwrap(),
            "CREATE DATABASE \"crm\""
        );
        assert!(create_sql(DbExecEngine::MySql, "a\nb").is_err());
        assert!(
            dump_script(
                DbExecEngine::MySql,
                "root",
                "a\nb",
                &DbDumpOptions::default()
            )
            .is_err()
        );
        assert!(valid_container_name("shop-db_1.2"));
        assert!(!valid_container_name("-x"));
        assert!(!valid_container_name("x; reboot"));
        let target = DbExecTarget {
            docker: DockerTarget::Local {
                socket: STANDARD_SOCKET.into(),
            },
            container: "db".into(),
            engine: DbExecEngine::MySql,
            user: "root".into(),
            password: SecretString::from("a\nb".to_owned()),
        };
        assert!(validate(&target).is_err());
        let q = query_script(DbExecEngine::Postgres, "postgres", None, "SELECT 1").unwrap();
        assert!(q.contains("--dbname='dbname='\\''postgres'\\'''"));
    }

    #[test]
    fn names_cannot_turn_into_options() {
        let none = DbDumpOptions::default();
        // MySQL takes the database and the tables as positional arguments.
        for db in ["-e", "--init-command=DROP DATABASE x", "-hevil"] {
            assert!(
                dump_script(DbExecEngine::MySql, "root", db, &none).is_err(),
                "{db}"
            );
            assert!(restore_script(DbExecEngine::MySql, "root", db).is_err());
            assert!(query_script(DbExecEngine::MySql, "root", Some(db), "SELECT 1").is_err());
        }
        let tables = DbDumpOptions {
            tables: Some(vec!["--where=1".into()]),
            exclude_data: vec![],
        };
        assert!(dump_script(DbExecEngine::MySql, "root", "shop", &tables).is_err());
        let excluded = DbDumpOptions {
            tables: None,
            exclude_data: vec!["-x".into()],
        };
        assert!(dump_script(DbExecEngine::MySql, "root", "shop", &excluded).is_err());
        // PostgreSQL: a name with `=` (a conninfo) or a leading `-` stays a database name.
        let pg = dump_script(DbExecEngine::Postgres, "p", "host=evil dbname=x", &none).unwrap();
        assert!(pg.ends_with("--dbname='dbname='\\''host=evil dbname=x'\\'''"));
        let pg = restore_script(DbExecEngine::Postgres, "p", "-x").unwrap();
        assert!(pg.contains("--single-transaction --dbname='dbname='\\''-x'\\''' >/dev/null"));
        let pg = query_script(DbExecEngine::Postgres, "p", Some("a'b"), "SELECT 1").unwrap();
        assert!(pg.contains("--dbname='dbname='\\''a\\'\\''b'\\'''"));
    }

    #[test]
    fn failures_are_classified() {
        assert!(matches!(
            failure(
                Some(1),
                "mysqldump: Got error: 1045: Access denied for user 'root'@'localhost'",
                "db"
            ),
            EngineError::Auth(_)
        ));
        assert!(matches!(
            failure(
                Some(2),
                "pg_dump: error: FATAL:  password authentication failed for user \"x\"",
                "db"
            ),
            EngineError::Auth(_)
        ));
        assert!(matches!(
            failure(
                Some(1),
                "Error response from daemon: No such container: db",
                "db"
            ),
            EngineError::NotFound(_)
        ));
        assert!(matches!(
            failure(Some(1), "boom", "db"),
            EngineError::Protocol(_)
        ));
        assert!(matches!(
            failure(Some(97), "", "db"),
            EngineError::InvalidInput(_)
        ));
    }

    #[test]
    fn the_mysql_scanner_counts_tables_and_rows() {
        let dump = "-- MySQL dump\n\
            --\n-- Table structure for table `orders`\n--\n\
            CREATE TABLE `orders` (\n  `id` int\n);\n\
            INSERT INTO `orders` VALUES (1,'a;(b)'),(2,'it\\'s'),(3,\"x)\");\n\
            INSERT INTO `orders` VALUES (4,NULL);\n\
            --\n-- Table structure for table `empty`\n--\n\
            CREATE TABLE `empty` (`id` int);\n";
        let mut scanner = MysqlDumpScanner::new();
        for chunk in dump.as_bytes().chunks(7) {
            scanner.push(chunk);
        }
        let tables: Vec<(String, u64)> = scanner
            .tables
            .iter()
            .map(|t| (t.name.clone(), t.rows))
            .collect();
        assert_eq!(tables, vec![("orders".into(), 4), ("empty".into(), 0)]);
        assert!(scanner.tables[0].bytes > 0);
    }
}
