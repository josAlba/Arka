//! Pure helpers of the file explorer: paths and names, the text codec of the editor
//! (encodings, line endings, BOM, binary detection), secret-looking names, "conservar ambos"
//! names, and resolving the connection of a server.

use std::path::PathBuf;
use std::time::Duration;

use arka_domain::DomainError;
use arka_domain::inventory::Server;
use arka_domain::shared::ServerId;
use arka_domain::tasks::{BackupPlan, RemotePath, Source};
use chrono::{DateTime, Utc};

use super::dto::{FsAccessDto, FsEncodingDto, FsLineEndingDto, FsStampDto};
use crate::dto::timestamp;
use crate::error::AppError;
use crate::ports::{RemoteStat, ResolvedAccess, SecretStore, ServerRepository};
use crate::support::{load_server, parse_id};

/// Largest file the editor opens (SDD §14.12): above it, "Descargar".
pub const MAX_TEXT_BYTES: u64 = 5 * 1024 * 1024;
/// Connect timeout of the explorer.
pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
/// Bytes inspected to tell text from binary.
const SNIFF_BYTES: usize = 8 * 1024;

fn invalid(field: &'static str, reason: impl Into<String>) -> AppError {
    DomainError::InvalidValue {
        field,
        reason: reason.into(),
    }
    .into()
}

// --- Paths and names ---------------------------------------------------------------------------

/// A dropped path: absolute, on this computer.
pub fn local_path(raw: &str) -> Result<PathBuf, AppError> {
    let path = PathBuf::from(raw);
    if !path.is_absolute()
        || raw.chars().any(char::is_control)
        || path
            .components()
            .any(|c| matches!(c, std::path::Component::ParentDir))
    {
        return Err(arka_domain::DomainError::InvalidValue {
            field: "localPath",
            reason: "must be an absolute path of this computer".into(),
        }
        .into());
    }
    Ok(path)
}

/// A path sent by the UI: absolute, normalised, without `..` nor control characters.
pub fn parse_path(raw: &str) -> Result<RemotePath, AppError> {
    RemotePath::new(raw).map_err(Into::into)
}

/// A new file or folder name: not empty, not `.`/`..`, no `/` or `\`, no control
/// characters, at most 255 bytes, and no leading or trailing spaces.
pub fn validate_name(name: &str) -> Result<&str, AppError> {
    if name.is_empty() || name == "." || name == ".." {
        return Err(invalid("name", "empty or reserved name"));
    }
    if name
        .chars()
        .any(|c| c.is_control() || c == '/' || c == '\\')
    {
        return Err(invalid(
            "name",
            "a name cannot contain '/', '\\' or control characters",
        ));
    }
    if name.len() > 255 {
        return Err(invalid("name", "longer than 255 bytes"));
    }
    if name.trim() != name {
        return Err(invalid("name", "a name cannot start or end with a space"));
    }
    Ok(name)
}

/// The last segment (`""` for `/`).
#[must_use]
pub fn file_name(path: &RemotePath) -> &str {
    path.as_str().rsplit('/').next().unwrap_or_default()
}

/// The parent folder (`None` at `/` and at a Windows drive root such as `/C:`).
#[must_use]
pub fn parent(path: &RemotePath) -> Option<RemotePath> {
    let s = path.as_str();
    if path.is_root() || is_drive_root(s) {
        return None;
    }
    let (dir, _) = s.rsplit_once('/')?;
    RemotePath::new(if dir.is_empty() { "/" } else { dir }).ok()
}

fn is_drive_root(s: &str) -> bool {
    matches!(s.as_bytes(), [b'/', letter, b':'] if letter.is_ascii_alphabetic())
}

/// `dir/name` with a validated name.
pub fn join(dir: &RemotePath, name: &str) -> Result<RemotePath, AppError> {
    let name = validate_name(name)?;
    let joined = if dir.is_root() {
        format!("/{name}")
    } else {
        format!("{}/{name}", dir.as_str())
    };
    parse_path(&joined)
}

/// `path` is `root` or inside it.
#[must_use]
pub fn is_within(path: &RemotePath, root: &RemotePath) -> bool {
    root.is_root()
        || path == root
        || path
            .as_str()
            .strip_prefix(root.as_str())
            .is_some_and(|rest| rest.starts_with('/'))
}

/// `path` relative to `root` (`""` for the root itself; `None` outside it).
#[must_use]
pub fn relative_to(path: &RemotePath, root: &RemotePath) -> Option<String> {
    if !is_within(path, root) {
        return None;
    }
    if root.is_root() {
        return Some(path.as_str().trim_start_matches('/').to_owned());
    }
    Some(
        path.as_str()[root.as_str().len()..]
            .trim_start_matches('/')
            .to_owned(),
    )
}

/// "informe.pdf" → "informe (1).pdf"; ".env" → ".env (1)"; "notas" → "notas (1)".
#[must_use]
pub fn keep_both_name(name: &str, n: u32) -> String {
    match name.rfind('.') {
        Some(dot) if dot > 0 => format!("{} ({n}){}", &name[..dot], &name[dot..]),
        _ => format!("{name} ({n})"),
    }
}

// --- Secrets -----------------------------------------------------------------------------------

/// Names that usually hold secrets (`.env`, `wp-config.php`, keys…): the editor shows a
/// discreet warning and their content never reaches a log.
#[must_use]
pub fn is_secret_like(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    const EXACT: [&str; 14] = [
        ".env",
        "wp-config.php",
        ".htpasswd",
        ".pgpass",
        ".my.cnf",
        ".netrc",
        "credentials",
        "credentials.json",
        "secrets.yml",
        "secrets.yaml",
        "settings.php",
        "local.xml",
        "id_rsa",
        "id_ed25519",
    ];
    EXACT.contains(&lower.as_str())
        || lower.starts_with(".env.")
        || lower.ends_with(".env")
        || lower.ends_with(".pem")
        || lower.ends_with(".key")
        || lower.ends_with(".p12")
        || lower.ends_with(".pfx")
        || (lower.starts_with("id_") && !lower.contains('.'))
        || lower.contains("secret")
}

// --- Text codec ----------------------------------------------------------------------------------

/// A text file as the editor sees it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DecodedText {
    /// With `\n` line endings.
    pub content: String,
    pub encoding: FsEncodingDto,
    pub line_ending: FsLineEndingDto,
    pub bom: bool,
}

const UTF8_BOM: &[u8] = b"\xEF\xBB\xBF";

/// Text or binary? A NUL byte, a UTF-16/32 BOM or many control characters in the first
/// 8 KiB mean binary.
#[must_use]
pub fn looks_binary(bytes: &[u8]) -> bool {
    if bytes.starts_with(b"\xFF\xFE") || bytes.starts_with(b"\xFE\xFF") {
        return true;
    }
    let head = &bytes[..bytes.len().min(SNIFF_BYTES)];
    if head.contains(&0) {
        return true;
    }
    let control = head
        .iter()
        .filter(|&&b| b < 0x20 && !matches!(b, b'\t' | b'\n' | b'\r' | 0x0C | 0x1B))
        .count();
    control * 10 > head.len().max(1)
}

/// Decodes the bytes of a text file: UTF-8 (with or without BOM) or, when they are not valid
/// UTF-8, Latin-1. `None` for binary files.
#[must_use]
pub fn decode_text(bytes: &[u8]) -> Option<DecodedText> {
    let (bom, body) = match bytes.strip_prefix(UTF8_BOM) {
        Some(rest) => (true, rest),
        None => (false, bytes),
    };
    if looks_binary(body) {
        return None;
    }
    let (raw, encoding) = match std::str::from_utf8(body) {
        Ok(s) => (s.to_owned(), FsEncodingDto::Utf8),
        Err(_) if !bom => (
            body.iter().map(|&b| char::from(b)).collect(),
            FsEncodingDto::Latin1,
        ),
        Err(_) => return None,
    };
    let crlf = raw.matches("\r\n").count();
    let lf = raw.matches('\n').count() - crlf;
    let line_ending = if crlf > 0 && crlf >= lf {
        FsLineEndingDto::Crlf
    } else {
        FsLineEndingDto::Lf
    };
    Some(DecodedText {
        content: raw.replace("\r\n", "\n"),
        encoding,
        line_ending,
        bom,
    })
}

/// The bytes to save: the editor's text with the file's line endings, encoding and BOM. A
/// character Latin-1 cannot hold is a validation error (the UI offers UTF-8 instead).
pub fn encode_text(
    content: &str,
    encoding: FsEncodingDto,
    line_ending: FsLineEndingDto,
    bom: bool,
) -> Result<Vec<u8>, AppError> {
    let normalised = content.replace("\r\n", "\n");
    let text = match line_ending {
        FsLineEndingDto::Lf => normalised,
        FsLineEndingDto::Crlf => normalised.replace('\n', "\r\n"),
    };
    let mut out = Vec::with_capacity(text.len() + 3);
    match encoding {
        FsEncodingDto::Utf8 => {
            if bom {
                out.extend_from_slice(UTF8_BOM);
            }
            out.extend_from_slice(text.as_bytes());
        }
        FsEncodingDto::Latin1 => {
            for (line, chunk) in text.split('\n').enumerate() {
                if line > 0 {
                    out.push(b'\n');
                }
                for c in chunk.chars() {
                    let byte = u8::try_from(u32::from(c)).map_err(|_| {
                        invalid(
                            "content",
                            format!("line {}: '{c}' does not exist in Latin-1", line + 1),
                        )
                    })?;
                    out.push(byte);
                }
            }
        }
    }
    Ok(out)
}

/// The stamp of what was read.
#[must_use]
pub fn stamp(size: u64, modified: Option<DateTime<Utc>>, sha256: String) -> FsStampDto {
    FsStampDto {
        size,
        modified_at: modified.map(timestamp),
        sha256,
    }
}

/// The stamp of a [`RemoteStat`] after a write (with the hash of what was written).
#[must_use]
pub fn stamp_of(stat: &RemoteStat, sha256: String) -> FsStampDto {
    stamp(stat.size, stat.modified, sha256)
}

// --- Connections ---------------------------------------------------------------------------------

/// The server, the access the explorer uses (the requested one, or SFTP → FTP → local) and
/// its connection with the secrets resolved.
pub async fn connect(
    servers: &dyn ServerRepository,
    secrets: &dyn SecretStore,
    server_id: &str,
    access: Option<FsAccessDto>,
) -> Result<(Server, FsAccessDto, ResolvedAccess), AppError> {
    let id: ServerId = parse_id(server_id)?;
    let server = load_server(servers, id).await?;
    let kind = match access {
        Some(a) if server.has_access(a.kind()) => a,
        Some(a) => {
            return Err(DomainError::AccessNotFound(a.kind().as_str()).into());
        }
        None => default_access(&server)
            .ok_or_else(|| invalid("access", "the server has no SFTP, FTP or local access"))?,
    };
    let Some(spec) = server.effective_access(kind.kind()) else {
        return Err(DomainError::AccessNotFound(kind.kind().as_str()).into());
    };
    let conn =
        crate::resolve_access(secrets, server.id(), server.host(), &spec, CONNECT_TIMEOUT).await?;
    Ok((server, kind, conn))
}

/// SFTP, then FTP, then local folders.
#[must_use]
pub fn default_access(server: &Server) -> Option<FsAccessDto> {
    FsAccessDto::PREFERENCE
        .into_iter()
        .find(|a| server.has_access(a.kind()))
}

/// The files tasks of a server whose root covers `path` (deepest root first).
#[must_use]
pub fn covering_plans<'a>(
    plans: &'a [BackupPlan],
    path: &RemotePath,
) -> Vec<(&'a BackupPlan, RemotePath)> {
    let mut out: Vec<(&BackupPlan, RemotePath)> = plans
        .iter()
        .filter(|p| !p.is_deleted())
        .filter_map(|p| match p.source() {
            Source::Files { root, .. } if is_within(path, root) => Some((p, root.clone())),
            _ => None,
        })
        .collect();
    out.sort_by_key(|p| std::cmp::Reverse(p.1.as_str().len()));
    out
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    fn p(s: &str) -> RemotePath {
        RemotePath::new(s).unwrap()
    }

    #[test]
    fn paths_are_validated_and_joined() {
        assert!(parse_path("relative/x").is_err());
        assert!(parse_path("/a/../etc").is_err());
        assert!(parse_path("/a/\u{7}b").is_err());
        assert_eq!(parse_path("/var//www/./x/").unwrap().as_str(), "/var/www/x");
        assert_eq!(join(&p("/"), "a").unwrap().as_str(), "/a");
        assert_eq!(
            join(&p("/var/www"), "index.php").unwrap().as_str(),
            "/var/www/index.php"
        );
        for bad in ["", ".", "..", "a/b", "a\\b", "x\ny", " lead", "trail "] {
            assert!(join(&p("/var"), bad).is_err(), "{bad:?}");
        }
        assert!(validate_name(&"a".repeat(256)).is_err());
        assert!(validate_name("informe (1).pdf").is_ok());
        assert_eq!(parent(&p("/var/www")).unwrap().as_str(), "/var");
        assert_eq!(parent(&p("/var")).unwrap().as_str(), "/");
        assert_eq!(parent(&p("/")), None);
        assert_eq!(parent(&p("C:\\Users")).unwrap().as_str(), "/C:");
        assert_eq!(parent(&p("/C:")), None);
        assert_eq!(file_name(&p("/var/www/a.php")), "a.php");
    }

    #[test]
    fn roots_cover_their_tree() {
        assert!(is_within(&p("/var/www/a"), &p("/var/www")));
        assert!(is_within(&p("/var/www"), &p("/var/www")));
        assert!(!is_within(&p("/var/wwwx"), &p("/var/www")));
        assert!(is_within(&p("/etc"), &p("/")));
        assert_eq!(
            relative_to(&p("/var/www/a/b.txt"), &p("/var/www")).unwrap(),
            "a/b.txt"
        );
        assert_eq!(relative_to(&p("/var/www"), &p("/var/www")).unwrap(), "");
        assert_eq!(relative_to(&p("/x/y"), &p("/")).unwrap(), "x/y");
        assert_eq!(relative_to(&p("/x"), &p("/var")), None);
    }

    #[test]
    fn keep_both_names() {
        assert_eq!(keep_both_name("informe.pdf", 1), "informe (1).pdf");
        assert_eq!(keep_both_name(".env", 2), ".env (2)");
        assert_eq!(keep_both_name("notas", 1), "notas (1)");
    }

    #[test]
    fn secret_like_names() {
        for name in [
            ".env",
            ".env.production",
            "wp-config.php",
            "server.key",
            "cert.PEM",
            "id_rsa",
            "app.env",
            "client_secret.json",
        ] {
            assert!(is_secret_like(name), "{name}");
        }
        for name in ["index.php", "README.md", "id_list.txt", "nginx.conf"] {
            assert!(!is_secret_like(name), "{name}");
        }
    }

    #[test]
    fn utf8_with_bom_and_crlf_round_trips() {
        let bytes = b"\xEF\xBB\xBFhola\r\nma\xC3\xB1ana\r\n";
        let d = decode_text(bytes).unwrap();
        assert_eq!(d.content, "hola\nmañana\n");
        assert_eq!(d.encoding, FsEncodingDto::Utf8);
        assert_eq!(d.line_ending, FsLineEndingDto::Crlf);
        assert!(d.bom);
        let back = encode_text(&d.content, d.encoding, d.line_ending, d.bom).unwrap();
        assert_eq!(back, bytes);
    }

    #[test]
    fn latin1_is_detected_and_kept() {
        let bytes = b"caf\xE9\nni\xF1o\n";
        let d = decode_text(bytes).unwrap();
        assert_eq!(d.content, "café\nniño\n");
        assert_eq!(d.encoding, FsEncodingDto::Latin1);
        assert_eq!(d.line_ending, FsLineEndingDto::Lf);
        assert!(!d.bom);
        assert_eq!(
            encode_text(&d.content, d.encoding, d.line_ending, false).unwrap(),
            bytes
        );
        let err = encode_text("€", FsEncodingDto::Latin1, FsLineEndingDto::Lf, false).unwrap_err();
        assert_eq!(err.code(), "validation");
    }

    #[test]
    fn binaries_are_refused() {
        assert!(decode_text(b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR").is_none());
        assert!(decode_text(b"\xFF\xFEh\0i\0").is_none());
        assert!(decode_text(&[1, 2, 3, 4, 5, 6, 7, 8, b'a']).is_none());
        assert!(decode_text(b"").is_some());
        // Mixed endings: the majority wins, lone `\r` stays.
        let d = decode_text(b"a\nb\nc\r\n").unwrap();
        assert_eq!(d.line_ending, FsLineEndingDto::Lf);
        assert_eq!(d.content, "a\nb\nc\n");
    }
}
