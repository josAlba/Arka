//! `pg_dump` in plain format, streamed to the writer of the version.

use std::process::Stdio;
use std::time::{Duration, Instant};

use tokio::io::{AsyncReadExt, AsyncWrite, AsyncWriteExt};

use super::filter::parse_toc_header;
use super::{PgConnInfo, conninfo_dbname, display_name, probe, quote_ident, split_table, tools};
use crate::common::{CancellationToken, EngineError, Progress, ProgressSink, Result};

const READ_CHUNK: usize = 256 * 1024;
const PROGRESS_INTERVAL: Duration = Duration::from_millis(100);
/// Most of the standard error kept for the error message.
const STDERR_LIMIT: usize = 64 * 1024;

/// What to dump.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PgDumpOptions {
    /// Only these tables (`orders`, `sales.orders`); `None` = the whole database.
    pub tables: Option<Vec<String>>,
    /// Tables dumped without their rows.
    pub exclude_data: Vec<String>,
}

/// Rows and bytes of one table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PgTableStats {
    pub name: String,
    pub rows: u64,
    /// Bytes of its `COPY` section.
    pub bytes: u64,
}

/// What a dump wrote.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PgDumpStats {
    pub server_version: String,
    /// `pg_dump (PostgreSQL) 18.6`.
    pub tool_version: String,
    pub total_rows: u64,
    pub total_bytes: u64,
    /// In dump order (tables dumped without rows included, with 0 rows).
    pub per_table: Vec<PgTableStats>,
}

/// `"schema"."table"`: an exact `-t` pattern (wildcards are literal inside quotes).
fn pattern(name: &str) -> String {
    let (schema, table) = split_table(name);
    format!("{}.{}", quote_ident(&schema), quote_ident(&table))
}

/// The arguments of `pg_dump` (the password is never one of them).
pub(crate) fn dump_args(info: &PgConnInfo, db: &str, opts: &PgDumpOptions) -> Vec<String> {
    let mut args = vec![
        "--format=plain".to_owned(),
        "--no-owner".to_owned(),
        "--no-privileges".to_owned(),
        "--clean".to_owned(),
        "--if-exists".to_owned(),
        "--encoding=UTF8".to_owned(),
        "--no-password".to_owned(),
        format!("--host={}", info.host),
        format!("--port={}", info.port),
        format!("--username={}", info.user),
        format!("--dbname={}", conninfo_dbname(db)),
    ];
    for table in opts.tables.iter().flatten() {
        args.push(format!("--table={}", pattern(table)));
    }
    for table in &opts.exclude_data {
        args.push(format!("--exclude-table-data={}", pattern(table)));
    }
    args
}

/// Counts tables, rows and bytes from the lines of the dump as they pass.
#[derive(Default)]
pub(crate) struct DumpScanner {
    line: Vec<u8>,
    in_copy: bool,
    current: Option<usize>,
    pub(crate) tables: Vec<PgTableStats>,
}

impl DumpScanner {
    pub(crate) fn push(&mut self, chunk: &[u8]) {
        for &b in chunk {
            if let Some(i) = self.current
                && let Some(t) = self.tables.get_mut(i)
            {
                t.bytes += 1;
            }
            if b == b'\n' {
                self.end_line();
            } else if self.line.len() < 1024 {
                self.line.push(b);
            }
        }
    }

    fn end_line(&mut self) {
        let line = std::mem::take(&mut self.line);
        if self.in_copy {
            if line == b"\\." {
                self.in_copy = false;
                self.current = None;
            } else if let Some(t) = self.current.and_then(|i| self.tables.get_mut(i)) {
                t.rows += 1;
            }
            return;
        }
        let text = String::from_utf8_lossy(&line);
        if text.starts_with("COPY ") && text.trim_end().ends_with("FROM stdin;") {
            self.in_copy = true;
            return;
        }
        if let Some(h) = parse_toc_header(&text) {
            let name = display_name(&h.schema, &h.name);
            match (h.kind.as_str(), h.data) {
                ("TABLE", false) => {
                    if !self.tables.iter().any(|t| t.name == name) {
                        self.tables.push(PgTableStats {
                            name,
                            rows: 0,
                            bytes: 0,
                        });
                    }
                    self.current = None;
                }
                ("TABLE DATA", true) => {
                    let idx = match self.tables.iter().position(|t| t.name == name) {
                        Some(i) => i,
                        None => {
                            self.tables.push(PgTableStats {
                                name,
                                rows: 0,
                                bytes: 0,
                            });
                            self.tables.len() - 1
                        }
                    };
                    self.current = Some(idx);
                }
                _ => self.current = None,
            }
        }
    }
}

/// Collects (a bounded part of) a child's standard error.
pub(crate) fn collect_stderr(
    stderr: Option<tokio::process::ChildStderr>,
) -> tokio::task::JoinHandle<String> {
    tokio::spawn(async move {
        let Some(mut stderr) = stderr else {
            return String::new();
        };
        let mut out = Vec::new();
        let mut buf = [0u8; 8192];
        loop {
            match stderr.read(&mut buf).await {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    if out.len() < STDERR_LIMIT {
                        out.extend_from_slice(buf.get(..n).unwrap_or_default());
                    }
                }
            }
        }
        String::from_utf8_lossy(&out).into_owned()
    })
}

/// Dumps `db` to `out` with `pg_dump` (see the module docs of [`super`]).
pub async fn dump<W>(
    info: &PgConnInfo,
    db: &str,
    opts: &PgDumpOptions,
    out: &mut W,
    progress: &dyn ProgressSink,
    cancel: &CancellationToken,
) -> Result<PgDumpStats>
where
    W: AsyncWrite + Unpin + ?Sized,
{
    crate::common::check_cancelled(cancel)?;
    let server = probe(info).await?;
    let tool = tools::find("pg_dump", Some(server.server_major)).await?;
    tracing::info!(db, tool = %tool.version_text, server = %server.server_version, "pg_dump started");
    let mut cmd = tokio::process::Command::new(&tool.path);
    cmd.args(dump_args(info, db, opts))
        .envs(info.env(tool.major))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    let mut child = cmd
        .spawn()
        .map_err(|e| EngineError::from_io(&e, &tool.path.display().to_string()))?;
    let stderr = collect_stderr(child.stderr.take());
    let mut stdout = child
        .stdout
        .take()
        .ok_or_else(|| EngineError::Internal("pg_dump without stdout".to_owned()))?;
    let mut scanner = DumpScanner::default();
    let mut total = 0u64;
    let mut last = Instant::now()
        .checked_sub(PROGRESS_INTERVAL)
        .unwrap_or_else(Instant::now);
    let mut buf = vec![0u8; READ_CHUNK];
    let copied: Result<()> = async {
        loop {
            let n = tokio::select! {
                biased;
                () = cancel.cancelled() => return Err(EngineError::Cancelled),
                n = stdout.read(&mut buf) => n.map_err(|e| EngineError::from_io(&e, "pg_dump"))?,
            };
            if n == 0 {
                return Ok(());
            }
            let chunk = buf.get(..n).unwrap_or_default();
            scanner.push(chunk);
            out.write_all(chunk)
                .await
                .map_err(|e| EngineError::from_io(&e, "dump output"))?;
            total += n as u64;
            if last.elapsed() >= PROGRESS_INTERVAL {
                last = Instant::now();
                progress.report(report(&scanner, total));
            }
        }
    }
    .await;
    if let Err(e) = copied {
        let _ = child.kill().await;
        return Err(e);
    }
    let status = tokio::select! {
        biased;
        () = cancel.cancelled() => {
            let _ = child.kill().await;
            return Err(EngineError::Cancelled);
        }
        status = child.wait() => status.map_err(|e| EngineError::from_io(&e, "pg_dump"))?,
    };
    let stderr = stderr.await.unwrap_or_default();
    if !status.success() {
        tracing::warn!(db, %status, "pg_dump failed");
        return Err(super::classify_tool_error("pg_dump", &stderr));
    }
    out.flush()
        .await
        .map_err(|e| EngineError::from_io(&e, "dump output"))?;
    progress.report(report(&scanner, total));
    Ok(PgDumpStats {
        server_version: server.server_version,
        tool_version: tool.version_text,
        total_rows: scanner.tables.iter().map(|t| t.rows).sum(),
        total_bytes: total,
        per_table: scanner.tables,
    })
}

fn report(scanner: &DumpScanner, bytes: u64) -> Progress {
    let current = scanner
        .current
        .and_then(|i| scanner.tables.get(i))
        .map(|t| t.name.clone());
    Progress {
        bytes_done: bytes,
        bytes_total: None,
        items_done: scanner.tables.len() as u64,
        items_total: None,
        current_item: current,
    }
}

#[cfg(test)]
mod tests {
    use secrecy::SecretString;

    use super::*;

    #[test]
    fn arguments_never_carry_the_password() {
        let info = PgConnInfo::new("db", 5433, "backup", SecretString::from("hunter2"));
        let args = dump_args(
            &info,
            "shop",
            &PgDumpOptions {
                tables: Some(vec!["orders".into(), "sales.we\"ird".into()]),
                exclude_data: vec!["logs".into()],
            },
        );
        assert!(!args.iter().any(|a| a.contains("hunter2")));
        assert!(args.contains(&"--table=\"public\".\"orders\"".to_owned()));
        assert!(args.contains(&"--table=\"sales\".\"we\"\"ird\"".to_owned()));
        assert!(args.contains(&"--exclude-table-data=\"public\".\"logs\"".to_owned()));
        assert!(args.contains(&"--dbname=dbname='shop'".to_owned()));
        assert!(args.contains(&"--clean".to_owned()));
    }

    #[test]
    fn the_scanner_counts_rows_per_table() {
        let dump = "--\n-- Name: orders; Type: TABLE; Schema: public; Owner: -\n--\n\nCREATE TABLE public.orders (id int);\n\n\
--\n-- Name: logs; Type: TABLE; Schema: app; Owner: -\n--\n\nCREATE TABLE app.logs (id int);\n\n\
--\n-- Data for Name: orders; Type: TABLE DATA; Schema: public; Owner: -\n--\n\nCOPY public.orders (id) FROM stdin;\n1\n2\n3\n\\.\n\n\
-- Name: x; Type: INDEX; Schema: public; Owner: -\n";
        let mut s = DumpScanner::default();
        for chunk in dump.as_bytes().chunks(7) {
            s.push(chunk);
        }
        let names: Vec<_> = s.tables.iter().map(|t| (t.name.as_str(), t.rows)).collect();
        assert_eq!(names, vec![("orders", 3), ("app.logs", 0)]);
        assert!(s.tables[0].bytes > 0);
    }
}
