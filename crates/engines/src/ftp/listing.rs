//! Recursive listing over FTP: `MLSD` (RFC 3659) when the server has it, else `LIST -a`.

use std::collections::{HashSet, VecDeque};
use std::time::UNIX_EPOCH;

use suppaftp::Status;
use suppaftp::list::ListParser;
use tokio::io::BufReader;

use super::{FtpClient, join, map_ftp_err, parse_ftp_time};
use crate::common::{EngineError, Result};
use crate::files::{
    EntryKind, FileStat, IgnoreFileContent, IgnoreHook, ListOptions, Listing, PathFilter,
    RemoteEntry, ScanMeter, ScanSink, ignore_files_in,
};

/// Depth limit (also stops symbolic link loops the server resolves for us).
const MAX_DEPTH: usize = 64;

/// One line of a directory listing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListedEntry {
    pub name: String,
    pub kind: EntryKind,
    pub size: u64,
    pub mtime: Option<i64>,
    pub mode: Option<u32>,
    pub link_target: Option<String>,
    /// Owner and group (`UNIX.uid`/`UNIX.owner` facts, or the columns of `LIST`).
    pub stat: FileStat,
}

/// A user or group column of `LIST`: a number is an id, anything else a name.
fn owner_column(raw: Option<&str>, id: &mut Option<u32>, name: &mut Option<String>) {
    if let Some(raw) = raw {
        match raw.parse::<u32>() {
            Ok(n) => *id = Some(n),
            Err(_) => *name = Some(raw.to_owned()),
        }
    }
}

/// An `MLSD` line: `type=file;size=12;modify=20241126120000;UNIX.mode=0644; name`.
/// `.`/`..` (`cdir`/`pdir`) and unknown types give `None`.
#[must_use]
pub fn parse_mlsd_line(line: &str) -> Option<ListedEntry> {
    let line = line.trim_end_matches(['\r', '\n']);
    let (facts, name) = line.split_once(' ')?;
    if name.is_empty() || name == "." || name == ".." {
        return None;
    }
    let mut kind = None;
    let mut size = 0;
    let mut mtime = None;
    let mut mode = None;
    let mut link_target = None;
    let mut stat = FileStat::default();
    for fact in facts.split(';').filter(|f| !f.is_empty()) {
        let (key, value) = fact.split_once('=')?;
        match key.to_ascii_lowercase().as_str() {
            "type" => {
                let v = value.to_ascii_lowercase();
                kind = match v.as_str() {
                    "file" => Some(EntryKind::File),
                    "dir" => Some(EntryKind::Dir),
                    "cdir" | "pdir" => return None,
                    _ if v.starts_with("os.unix=slink") || v == "os.unix=symlink" => {
                        link_target = value
                            .split_once("slink:")
                            .map(|(_, t)| t.to_owned())
                            .filter(|t| !t.is_empty());
                        Some(EntryKind::Symlink)
                    }
                    _ => None,
                };
            }
            "size" => size = value.parse().unwrap_or(0),
            "modify" => mtime = parse_ftp_time(value),
            "unix.mode" => mode = u32::from_str_radix(value.trim_start_matches("0o"), 8).ok(),
            "unix.uid" => stat.uid = value.parse().ok(),
            "unix.gid" => stat.gid = value.parse().ok(),
            "unix.owner" => owner_column(Some(value), &mut stat.uid, &mut stat.owner),
            "unix.group" => owner_column(Some(value), &mut stat.gid, &mut stat.group),
            _ => {}
        }
    }
    Some(ListedEntry {
        name: name.to_owned(),
        kind: kind?,
        size,
        mtime,
        mode: mode.map(|m| m & 0o7777),
        link_target,
        stat,
    })
}

/// `rwxr-xr-x` (+ an optional ACL/xattr marker) → mode bits.
fn mode_of(perms: &str) -> Option<u32> {
    let bytes = perms.as_bytes();
    if bytes.len() < 10 {
        return None;
    }
    let mut mode = 0u32;
    for (i, &c) in bytes.get(1..10)?.iter().enumerate() {
        let bit = 1 << (8 - i);
        match c {
            b'r' | b'w' | b'x' => mode |= bit,
            b's' | b't' => mode |= bit,
            b'-' | b'S' | b'T' => {}
            _ => return None,
        }
        match (i, c) {
            (2, b's' | b'S') => mode |= 0o4000,
            (5, b's' | b'S') => mode |= 0o2000,
            (8, b't' | b'T') => mode |= 0o1000,
            _ => {}
        }
    }
    Some(mode)
}

/// A `LIST` line (Unix `ls -l` or DOS/IIS format). `total N`, `.` and `..` give `None`.
#[must_use]
pub fn parse_list_line(line: &str) -> Option<ListedEntry> {
    let line = line.trim_end_matches(['\r', '\n']);
    if line.is_empty() || line.starts_with("total ") {
        return None;
    }
    let file = ListParser::parse_posix(line)
        .or_else(|_| ListParser::parse_dos(line))
        .ok()?;
    let name = file.name().to_owned();
    if name == "." || name == ".." {
        return None;
    }
    let kind = if file.is_symlink() {
        EntryKind::Symlink
    } else if file.is_directory() {
        EntryKind::Dir
    } else if file.is_file() {
        EntryKind::File
    } else {
        return None;
    };
    let mtime = file
        .modified()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|d| i64::try_from(d.as_secs()).ok())
        .filter(|s| *s > 0);
    Some(ListedEntry {
        name,
        kind,
        size: if kind == EntryKind::File {
            file.size() as u64
        } else {
            0
        },
        mtime,
        mode: line.split_whitespace().next().and_then(mode_of),
        link_target: file.symlink().map(|p| p.to_string_lossy().into_owned()),
        stat: {
            let mut stat = FileStat::default();
            if line.split_whitespace().next().and_then(mode_of).is_some() {
                let mut cols = line.split_whitespace().skip(2);
                owner_column(cols.next(), &mut stat.uid, &mut stat.owner);
                owner_column(cols.next(), &mut stat.gid, &mut stat.group);
            }
            stat
        },
    })
}

/// One level of `dir`.
pub(super) async fn read_dir(client: &mut FtpClient, dir: &str) -> Result<Vec<ListedEntry>> {
    client
        .stream()
        .cwd(dir)
        .await
        .map_err(|e| map_ftp_err(e, dir))?;
    if client.supports_mlst() {
        let lines = client
            .stream()
            .mlsd(None)
            .await
            .map_err(|e| map_ftp_err(e, dir))?;
        return Ok(lines.iter().filter_map(|l| parse_mlsd_line(l)).collect());
    }
    let lines = match list_all(client).await {
        Ok(lines) => lines,
        // `-a` taken as a path by some servers: a plain `LIST` (without dot files).
        Err(_) => client
            .stream()
            .list(None)
            .await
            .map_err(|e| map_ftp_err(e, dir))?,
    };
    Ok(lines.iter().filter_map(|l| parse_list_line(l)).collect())
}

/// `LIST -a` of the working directory (dot files included).
async fn list_all(client: &mut FtpClient) -> Result<Vec<String>> {
    let (_, mut transfer) = client
        .stream()
        .custom_data_command("LIST -a", &[Status::AboutToSend, Status::AlreadyOpen])
        .await
        .map_err(|e| map_ftp_err(e, "LIST -a"))?;
    let lines = {
        let mut reader = BufReader::new(&mut transfer);
        super::Stream::get_lines_from_stream(&mut reader)
            .await
            .map_err(|e| map_ftp_err(e, "LIST -a"))?
    };
    transfer
        .finish()
        .await
        .map_err(|e| map_ftp_err(e, "LIST -a"))?;
    Ok(lines)
}

/// What a path is: a folder (`CWD` works) or a file (`SIZE` works, with its size).
pub(super) async fn probe_path(client: &mut FtpClient, path: &str) -> Result<Option<(bool, u64)>> {
    match client.stream().cwd(path).await {
        Ok(()) => return Ok(Some((true, 0))),
        Err(e) => match map_ftp_err(e, path) {
            EngineError::NotFound(_) | EngineError::PermissionDenied(_) => {}
            other => return Err(other),
        },
    }
    match client.stream().size(path).await {
        Ok(size) => Ok(Some((false, size as u64))),
        Err(e) => match map_ftp_err(e, path) {
            EngineError::NotFound(_) | EngineError::PermissionDenied(_) => Ok(None),
            other => Err(other),
        },
    }
}

fn entry(path: String, rel: String, e: &ListedEntry, kind: EntryKind) -> RemoteEntry {
    RemoteEntry {
        path,
        rel_path: rel,
        size: match kind {
            EntryKind::File => e.size,
            EntryKind::Dir => 0,
            EntryKind::Symlink => e.link_target.as_ref().map_or(0, |t| t.len() as u64),
        },
        mtime: e.mtime,
        mode: e.mode,
        kind,
        link_target: if kind == EntryKind::Symlink {
            e.link_target.clone()
        } else {
            None
        },
        stat: crate::files::FileStat::default(),
    }
}

/// The first bytes of a small remote file (an ignore file), on the listing connection.
async fn read_small(client: &mut FtpClient, path: &str, max: u64) -> Result<IgnoreFileContent> {
    use tokio::io::AsyncReadExt;
    let mut transfer = match client.stream().retr_as_stream(path).await {
        Ok(t) => t,
        Err(e) => {
            return match map_ftp_err(e, path) {
                e if e.is_transient() => Err(e),
                e => Ok(IgnoreFileContent::Unreadable(e.to_string())),
            };
        }
    };
    let mut bytes = Vec::new();
    let read = (&mut transfer).take(max + 1).read_to_end(&mut bytes).await;
    match read {
        Ok(n) if n as u64 > max => {
            client
                .stream()
                .abort(transfer)
                .await
                .map_err(|e| map_ftp_err(e, path))?;
            Ok(IgnoreFileContent::TooLarge(n as u64))
        }
        Ok(_) => {
            transfer.finish().await.map_err(|e| map_ftp_err(e, path))?;
            Ok(IgnoreFileContent::Bytes(bytes))
        }
        Err(e) => Err(EngineError::Network(format!("{path}: {e}"))),
    }
}

/// Recursive listing (same semantics as SFTP: filters, pruning, warnings, sorted), applying
/// the ignore files of the tree when `ignore` is given (SDD §6.3.2).
pub(super) async fn list(
    client: &mut FtpClient,
    root: &str,
    include: &[String],
    exclude: &[String],
    opts: ListOptions,
    ignore: Option<&dyn IgnoreHook>,
    progress: Option<&dyn ScanSink>,
) -> Result<Listing> {
    let filter = PathFilter::new(include, exclude)?;
    let mut listing = Listing::default();
    let mut meter = ScanMeter::new(progress);
    match probe_path(client, root).await? {
        None => {
            return Err(EngineError::NotFound(format!(
                "{root}: no such file or folder"
            )));
        }
        Some((false, size)) => {
            let name = root.rsplit('/').find(|s| !s.is_empty()).unwrap_or(root);
            let mtime = super::mdtm(client, root).await;
            listing.entries.push(RemoteEntry {
                path: root.to_owned(),
                rel_path: name.to_owned(),
                size,
                mtime,
                mode: None,
                kind: EntryKind::File,
                link_target: None,
                stat: crate::files::FileStat::default(),
            });
            return Ok(listing);
        }
        Some((true, _)) => {}
    }
    let mut visited: HashSet<String> = HashSet::new();
    visited.insert(root.trim_end_matches('/').to_owned());
    let mut queue: VecDeque<(String, String, usize)> = VecDeque::new();
    queue.push_back((root.to_owned(), String::new(), 0));
    while let Some((dir, rel_dir, depth)) = queue.pop_front() {
        meter.enter(&dir);
        let items = match read_dir(client, &dir).await {
            Ok(items) => items,
            Err(e) if depth > 0 && !e.is_transient() => {
                listing.warnings.push(e.to_string());
                continue;
            }
            Err(e) => return Err(e),
        };
        if let Some(hook) = ignore {
            let found = |name: &str| {
                items
                    .iter()
                    .find(|i| i.name == name && i.kind != EntryKind::Dir)
                    .map(|i| i.size)
            };
            for name in ignore_files_in(hook, |n| found(n).is_some()) {
                let size = found(name).unwrap_or(0);
                let content = if size > hook.max_bytes() {
                    IgnoreFileContent::TooLarge(size)
                } else {
                    read_small(client, &join(&dir, name), hook.max_bytes()).await?
                };
                hook.load(&rel_dir, name, content);
            }
        }
        for item in items {
            let path = join(&dir, &item.name);
            let rel = if rel_dir.is_empty() {
                item.name.clone()
            } else {
                format!("{rel_dir}/{}", item.name)
            };
            let mut kind = item.kind;
            let mut resolved = item.clone();
            if kind == EntryKind::Symlink && opts.follow_symlinks {
                match probe_path(client, &path).await? {
                    Some((true, _)) => kind = EntryKind::Dir,
                    Some((false, size)) => {
                        kind = EntryKind::File;
                        resolved.size = size;
                    }
                    None => {
                        listing.warnings.push(format!("{rel}: broken symlink"));
                        continue;
                    }
                }
            }
            if kind == EntryKind::Dir {
                if filter.is_excluded(&rel) || ignore.is_some_and(|h| h.ignored(&rel, true, 0)) {
                    continue;
                }
                if !visited.insert(path.clone()) {
                    listing
                        .warnings
                        .push(format!("{rel}: symlink loop, skipped"));
                    continue;
                }
                if depth + 1 < MAX_DEPTH {
                    queue.push_back((path.clone(), rel.clone(), depth + 1));
                } else {
                    listing.warnings.push(format!("{rel}: too deep, skipped"));
                }
            }
            if filter.matches(&rel)
                && !(kind != EntryKind::Dir
                    && ignore.is_some_and(|h| h.ignored(&rel, false, resolved.size)))
            {
                let entry = entry(path, rel, &resolved, kind);
                meter.entry(entry.kind, entry.size);
                listing.entries.push(entry);
            }
        }
    }
    meter.finish();
    listing.sort();
    Ok(listing)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mlsd_lines() {
        let f = parse_mlsd_line(
            "type=file;size=1024;modify=20240229120000;UNIX.mode=0640;UNIX.owner=1001; a b.txt",
        )
        .unwrap();
        assert_eq!(f.name, "a b.txt");
        assert_eq!(f.kind, EntryKind::File);
        assert_eq!(f.size, 1024);
        assert_eq!(f.mtime, Some(1_709_208_000));
        assert_eq!(f.mode, Some(0o640));
        assert_eq!(f.stat.uid, Some(1001));
        let d = parse_mlsd_line("type=dir;modify=20240101000000; src").unwrap();
        assert_eq!(d.kind, EntryKind::Dir);
        let l = parse_mlsd_line("type=OS.unix=slink:/srv/target;size=11; link").unwrap();
        assert_eq!(l.kind, EntryKind::Symlink);
        assert_eq!(l.link_target.as_deref(), Some("/srv/target"));
        assert!(parse_mlsd_line("type=cdir;modify=20240101000000; .").is_none());
        assert!(parse_mlsd_line("type=pdir; ..").is_none());
        assert!(parse_mlsd_line("garbage").is_none());
    }

    #[test]
    fn unix_list_lines() {
        let f = parse_list_line("-rw-r-----    1 1001     100          5 Feb 29  2024 índex é.php")
            .unwrap();
        assert_eq!(f.name, "índex é.php");
        assert_eq!(f.kind, EntryKind::File);
        assert_eq!(f.size, 5);
        assert_eq!(f.mode, Some(0o640));
        assert!(f.mtime.is_some());
        assert_eq!((f.stat.uid, f.stat.gid), (Some(1001), Some(100)));
        let named =
            parse_list_line("-rw-r--r--    1 www-data www-data   5 Feb 29  2024 a").unwrap();
        assert_eq!(named.stat.owner.as_deref(), Some("www-data"));
        let d =
            parse_list_line("drwxr-xr-x    2 1001     100       4096 Nov 26 12:00 cache").unwrap();
        assert_eq!(d.kind, EntryKind::Dir);
        assert_eq!(d.mode, Some(0o755));
        let l = parse_list_line(
            "lrwxrwxrwx    1 1001     100         11 Nov 26 12:00 cur -> releases/1",
        )
        .unwrap();
        assert_eq!(l.kind, EntryKind::Symlink);
        assert_eq!(l.name, "cur");
        assert_eq!(l.link_target.as_deref(), Some("releases/1"));
        assert!(parse_list_line("total 12").is_none());
        assert!(parse_list_line("drwxr-xr-x    2 0 0 4096 Nov 26 12:00 .").is_none());
        let s = parse_list_line("-rwsr-xr-t    1 0 0 1 Nov 26 12:00 suid").unwrap();
        assert_eq!(s.mode, Some(0o5755));
    }

    #[test]
    fn dos_list_lines() {
        let f = parse_list_line("11-26-24  12:00PM                 1024 report.pdf").unwrap();
        assert_eq!(f.kind, EntryKind::File);
        assert_eq!(f.size, 1024);
        let d = parse_list_line("11-26-24  12:00PM       <DIR>          logs").unwrap();
        assert_eq!(d.kind, EntryKind::Dir);
    }
}
