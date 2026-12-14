//! Tipos comunes a las fuentes de ficheros (SFTP y FS local), filtros *glob*
//! y copia en *streaming* de ficheros a un zip.

use std::time::{Duration, Instant};

use async_trait::async_trait;
use bytes::BytesMut;
use globset::{Glob, GlobBuilder, GlobSet, GlobSetBuilder};
use tokio::io::{AsyncRead, AsyncReadExt};

use crate::archive::{EntryMeta, ZipSender};
use crate::common::{CancellationToken, EngineError, Progress, ProgressSink, Result};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EntryKind {
    File,
    Dir,
    Symlink,
}

/// Entrada de un listado (local o remoto).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteEntry {
    /// Ruta completa para abrir el fichero con [`FileReader::open_file`].
    pub path: String,
    /// Ruta relativa a la raíz listada, con `/` como separador.
    pub rel_path: String,
    /// Bytes (0 en directorios; longitud del destino en enlaces).
    pub size: u64,
    /// Fecha de modificación, segundos Unix.
    pub mtime: Option<i64>,
    /// Permisos Unix (12 bits bajos).
    pub mode: Option<u32>,
    pub kind: EntryKind,
    /// Destino del enlace simbólico (solo `kind == Symlink`).
    pub link_target: Option<String>,
    /// Resto de metadatos que da el origen (índice de la versión, SDD §12.3).
    pub stat: FileStat,
}

/// Metadatos de una entrada más allá del tamaño, `mtime` y modo. `None` donde el origen no
/// los da: SFTP v3 tiene `atime`, uid/gid (y a veces los nombres) pero no `ctime` ni la
/// fecha de creación; FTP solo `mtime`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FileStat {
    /// Segundos Unix.
    pub atime: Option<i64>,
    /// Cambio del inodo.
    pub ctime: Option<i64>,
    /// Creación (`btime`: macOS, Windows y algunos sistemas de ficheros de Linux).
    pub btime: Option<i64>,
    /// Nanosegundos de `mtime` y `ctime` (orígenes locales: la detección de cambios de las
    /// copias incrementales exige más precisión que el segundo, ADR-013 §9).
    pub mtime_nsec: Option<u32>,
    pub ctime_nsec: Option<u32>,
    pub uid: Option<u32>,
    pub gid: Option<u32>,
    pub owner: Option<String>,
    pub group: Option<String>,
    /// Inode and device (local sources on Unix): the change detection of the incremental
    /// copies (ADR-013).
    pub ino: Option<u64>,
    pub dev: Option<u64>,
}

/// Opciones de listado.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ListOptions {
    /// Seguir enlaces simbólicos (con protección frente a ciclos). Por defecto
    /// los enlaces se listan como `Symlink` y se guardan como tales en el zip.
    pub follow_symlinks: bool,
}

/// Listado con los avisos de lo que no se pudo leer (subdirectorios sin
/// permiso, enlaces rotos, nombres no UTF-8...).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Listing {
    pub entries: Vec<RemoteEntry>,
    pub warnings: Vec<String>,
}

impl Listing {
    /// Total de bytes de los ficheros del listado.
    pub fn total_bytes(&self) -> u64 {
        self.entries
            .iter()
            .filter(|e| e.kind == EntryKind::File)
            .map(|e| e.size)
            .sum()
    }

    pub(crate) fn sort(&mut self) {
        self.entries.sort_by(|a, b| a.rel_path.cmp(&b.rel_path));
    }
}

/// What the walker read of an ignore file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IgnoreFileContent {
    Bytes(Vec<u8>),
    /// Larger than [`IgnoreHook::max_bytes`] (its size): not read.
    TooLarge(u64),
    /// It could not be read (why).
    Unreadable(String),
}

/// Ignore files (`.arkaignore`, SDD §6.3.2) applied while listing. In each directory the
/// walker reads the ignore files named [`Self::file_names`] **before** its entries, then asks
/// for every entry the filters of the task let through: an ignored entry is skipped and an
/// ignored directory is not descended. The engines know nothing of the rules (the hook does).
pub trait IgnoreHook: Send + Sync {
    /// Names of the ignore files, in load order.
    fn file_names(&self) -> &[String];
    /// Largest ignore file read (bytes).
    fn max_bytes(&self) -> u64;
    /// The ignore file `name` of `dir` (relative to the root, `""` = the root).
    fn load(&self, dir: &str, name: &str, content: IgnoreFileContent);
    /// `rel` (relative to the root) is ignored. `size` is that of a file (0 for a folder).
    fn ignored(&self, rel: &str, is_dir: bool, size: u64) -> bool;
}

/// What a recursive listing has found so far (Preparing, SDD §10.4).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ScanProgress {
    /// Folders read.
    pub dirs: u64,
    /// Files listed (those the filters let through).
    pub files: u64,
    /// Bytes of those files.
    pub bytes: u64,
    /// The folder being read (full path of the source).
    pub current_dir: String,
}

/// Where a listing reports what it has found while it walks the tree.
pub trait ScanSink: Send + Sync {
    fn scanned(&self, progress: &ScanProgress);
}

/// Interval between two reports of a listing (the last one is always sent).
pub(crate) const SCAN_REPORT_INTERVAL: Duration = Duration::from_millis(100);

/// Counts what a listing finds and reports it to its [`ScanSink`] at most every
/// [`SCAN_REPORT_INTERVAL`].
pub(crate) struct ScanMeter<'a> {
    sink: Option<&'a dyn ScanSink>,
    progress: ScanProgress,
    last: Option<Instant>,
}

impl<'a> ScanMeter<'a> {
    pub(crate) fn new(sink: Option<&'a dyn ScanSink>) -> Self {
        Self {
            sink,
            progress: ScanProgress::default(),
            last: None,
        }
    }

    /// A folder is being read.
    pub(crate) fn enter(&mut self, dir: &str) {
        self.progress.dirs += 1;
        if self.sink.is_some() {
            dir.clone_into(&mut self.progress.current_dir);
        }
        self.maybe_report();
    }

    /// An entry was listed.
    pub(crate) fn entry(&mut self, kind: EntryKind, size: u64) {
        if kind == EntryKind::File {
            self.progress.files += 1;
            self.progress.bytes = self.progress.bytes.saturating_add(size);
        }
        self.maybe_report();
    }

    fn maybe_report(&mut self) {
        let Some(sink) = self.sink else { return };
        if self
            .last
            .is_none_or(|t| t.elapsed() >= SCAN_REPORT_INTERVAL)
        {
            self.last = Some(Instant::now());
            sink.scanned(&self.progress);
        }
    }

    /// The last report, with the totals.
    pub(crate) fn finish(&mut self) {
        if let Some(sink) = self.sink {
            sink.scanned(&self.progress);
        }
    }
}

/// What a listing calls while it walks: the ignore files and the progress sink.
#[derive(Clone, Default)]
pub struct ListHooks {
    pub ignore: Option<std::sync::Arc<dyn IgnoreHook>>,
    pub progress: Option<std::sync::Arc<dyn ScanSink>>,
}

impl std::fmt::Debug for ListHooks {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ListHooks")
            .field("ignore", &self.ignore.is_some())
            .field("progress", &self.progress.is_some())
            .finish()
    }
}

impl ListHooks {
    /// Only the ignore files (no progress).
    #[must_use]
    pub fn ignoring(ignore: Option<std::sync::Arc<dyn IgnoreHook>>) -> Self {
        Self {
            ignore,
            progress: None,
        }
    }
}

/// The ignore files among the names of a directory, in the order of the hook.
pub(crate) fn ignore_files_in(hook: &dyn IgnoreHook, names: impl Fn(&str) -> bool) -> Vec<&str> {
    hook.file_names()
        .iter()
        .map(String::as_str)
        .filter(|n| names(n))
        .collect()
}

/// Filtro de rutas relativas a la raíz.
///
/// Semántica (al estilo `.gitignore`):
/// - Un patrón **sin** `/` se compara con el nombre del fichero o directorio
///   en cualquier nivel (`*.log`, `node_modules`).
/// - Un patrón **con** `/` se compara con la ruta relativa completa
///   (`cache/**`, `src/*.php`); una `/` o un `./` inicial se ignoran.
/// - Una `/` final (`node_modules/`) se ignora: el patrón se compara por nombre.
/// - `*` y `?` no cruzan `/`; `**` sí.
/// - Una entrada se incluye si `include` está vacío o algún patrón coincide,
///   y ningún patrón de `exclude` coincide. Un directorio excluido se poda
///   (no se recorre su contenido); `include` no poda directorios.
#[derive(Debug, Clone)]
pub struct PathFilter {
    include_any: bool,
    include_name: GlobSet,
    include_path: GlobSet,
    exclude_name: GlobSet,
    exclude_path: GlobSet,
}

fn build_sets(patterns: &[String]) -> Result<(GlobSet, GlobSet)> {
    let mut by_name = GlobSetBuilder::new();
    let mut by_path = GlobSetBuilder::new();
    for raw in patterns {
        let p = raw.trim();
        if p.is_empty() {
            continue;
        }
        // `./x` and `/x` are relative to the root; `dir/` (gitignore: "a directory") is
        // matched by name like `dir`.
        let mut anchored = p;
        while let Some(rest) = anchored.strip_prefix("./") {
            anchored = rest;
        }
        let anchored = anchored.trim_start_matches('/').trim_end_matches('/');
        if anchored.is_empty() {
            continue;
        }
        let glob: Glob = GlobBuilder::new(anchored)
            .literal_separator(true)
            .backslash_escape(true)
            .build()
            .map_err(|e| EngineError::InvalidInput(format!("invalid glob {p:?}: {e}")))?;
        if anchored.contains('/') {
            by_path.add(glob);
        } else {
            by_name.add(glob);
        }
    }
    let build = |b: GlobSetBuilder| {
        b.build()
            .map_err(|e| EngineError::InvalidInput(format!("invalid glob set: {e}")))
    };
    Ok((build(by_name)?, build(by_path)?))
}

impl PathFilter {
    pub fn new(include: &[String], exclude: &[String]) -> Result<Self> {
        let (include_name, include_path) = build_sets(include)?;
        let (exclude_name, exclude_path) = build_sets(exclude)?;
        Ok(Self {
            include_any: include_name.is_empty() && include_path.is_empty(),
            include_name,
            include_path,
            exclude_name,
            exclude_path,
        })
    }

    fn name_of(rel: &str) -> &str {
        rel.rsplit('/').next().unwrap_or(rel)
    }

    /// `true` si la ruta coincide con algún patrón de exclusión.
    pub fn is_excluded(&self, rel: &str) -> bool {
        self.exclude_name.is_match(Self::name_of(rel)) || self.exclude_path.is_match(rel)
    }

    /// `true` si la entrada debe aparecer en el listado.
    pub fn matches(&self, rel: &str) -> bool {
        if self.is_excluded(rel) {
            return false;
        }
        self.include_any
            || self.include_name.is_match(Self::name_of(rel))
            || self.include_path.is_match(rel)
    }
}

/// Lector de ficheros de una fuente (SFTP, local...). Es *dyn-compatible*
/// para que `copy_files_to_zip` acepte cualquier fuente.
#[async_trait]
pub trait FileReader: Send + Sync {
    async fn open_file(&self, path: &str) -> Result<Box<dyn AsyncRead + Unpin + Send>>;
}

/// Aviso de un fichero que no se pudo copiar o que cambió durante la copia.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CopyWarning {
    pub rel_path: String,
    pub message: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CopyStats {
    pub files: u64,
    pub dirs: u64,
    pub symlinks: u64,
    pub bytes: u64,
    pub warnings: Vec<CopyWarning>,
}

/// Intervalo mínimo entre informes de progreso.
const PROGRESS_INTERVAL: Duration = Duration::from_millis(100);
const READ_CHUNK: usize = 256 * 1024;

/// Copia las entradas listadas a un zip en *streaming* (ADR-008).
///
/// Cada entrada se escribe como `entry_prefix + rel_path` (p. ej. `files/`).
/// Un fichero que desaparece o no se puede abrir por permisos, o cuyo tamaño
/// cambia durante la copia, se registra como aviso y la copia continúa
/// (SDD §10.3). Cualquier otro error (red, disco lleno...) aborta la copia.
/// La cancelación se comprueba entre ficheros y en cada bloque.
pub async fn copy_files_to_zip(
    source: &dyn FileReader,
    entries: &[RemoteEntry],
    sender: &mut ZipSender,
    entry_prefix: &str,
    progress: &dyn ProgressSink,
    cancel: &CancellationToken,
) -> Result<CopyStats> {
    let bytes_total: u64 = entries
        .iter()
        .filter(|e| e.kind == EntryKind::File)
        .map(|e| e.size)
        .sum();
    let items_total = entries.len() as u64;
    let mut stats = CopyStats::default();
    let mut last_report = Instant::now()
        .checked_sub(PROGRESS_INTERVAL)
        .unwrap_or_else(Instant::now);
    let report =
        |stats: &CopyStats, done_items: u64, current: &str, force: bool, last: &mut Instant| {
            if force || last.elapsed() >= PROGRESS_INTERVAL {
                *last = Instant::now();
                progress.report(Progress {
                    bytes_done: stats.bytes,
                    bytes_total: Some(bytes_total),
                    items_done: done_items,
                    items_total: Some(items_total),
                    current_item: Some(current.to_owned()),
                });
            }
        };

    for (idx, entry) in entries.iter().enumerate() {
        crate::common::check_cancelled(cancel)?;
        let name = format!("{entry_prefix}{}", entry.rel_path);
        let meta = EntryMeta {
            mtime: entry.mtime,
            unix_mode: entry.mode,
            size_hint: Some(entry.size),
        };
        let warn = |stats: &mut CopyStats, message: String| {
            tracing::warn!(path = %entry.rel_path, "{message}");
            stats.warnings.push(CopyWarning {
                rel_path: entry.rel_path.clone(),
                message,
            });
        };
        match entry.kind {
            EntryKind::Dir => match sender.add_directory(&name, meta).await {
                Ok(_) => stats.dirs += 1,
                // A name the zip cannot represent is a failed copy, not a silent warning:
                // the version would not be what the source holds.
                Err(e) => return Err(e),
            },
            EntryKind::Symlink => {
                let target = entry.link_target.clone().unwrap_or_default();
                // An absolute target or one that climbs out of the root would make the whole
                // version unrestorable (the reader rejects it): it is left out with a warning.
                if target.starts_with('/')
                    || target.split('/').any(|s| s == "..")
                    || target.contains('\0')
                {
                    warn(
                        &mut stats,
                        format!(
                            "symlink not stored (its target leaves the root): {} -> {target}",
                            entry.rel_path
                        ),
                    );
                    continue;
                }
                match sender.add_symlink(&name, &target, meta).await {
                    Ok(_) => stats.symlinks += 1,
                    Err(e) => return Err(e),
                }
            }
            EntryKind::File => {
                report(&stats, idx as u64, &entry.rel_path, false, &mut last_report);
                let mut reader = match source.open_file(&entry.path).await {
                    Ok(r) => r,
                    Err(EngineError::NotFound(m)) => {
                        warn(&mut stats, format!("file disappeared before copy: {m}"));
                        continue;
                    }
                    Err(EngineError::PermissionDenied(m)) => {
                        warn(&mut stats, format!("file not readable: {m}"));
                        continue;
                    }
                    Err(e) => return Err(e),
                };
                match sender.start_entry(&name, meta).await {
                    Ok(()) => {}
                    Err(e) => return Err(e),
                }
                let mut copied: u64 = 0;
                let outcome: Result<()> = async {
                    loop {
                        crate::common::check_cancelled(cancel)?;
                        let mut buf = BytesMut::with_capacity(READ_CHUNK);
                        let n = reader
                            .read_buf(&mut buf)
                            .await
                            .map_err(|e| EngineError::from_io(&e, &entry.rel_path))?;
                        if n == 0 {
                            return Ok(());
                        }
                        copied += n as u64;
                        stats.bytes += n as u64;
                        sender.send_chunk(buf.freeze()).await?;
                        report(&stats, idx as u64, &entry.rel_path, false, &mut last_report);
                    }
                }
                .await;
                match outcome {
                    Ok(()) => {
                        sender.end_entry().await?;
                        stats.files += 1;
                        if copied != entry.size {
                            warn(
                                &mut stats,
                                format!(
                                    "file changed during copy (listed {} bytes, copied {copied})",
                                    entry.size
                                ),
                            );
                        }
                    }
                    Err(EngineError::NotFound(m)) => {
                        sender.abort_entry().await?;
                        stats.bytes -= copied;
                        warn(&mut stats, format!("file disappeared during copy: {m}"));
                    }
                    Err(e) => {
                        let _ = sender.abort_entry().await;
                        return Err(e);
                    }
                }
            }
        }
    }
    report(&stats, items_total, "", true, &mut last_report);
    Ok(stats)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn f(include: &[&str], exclude: &[&str]) -> PathFilter {
        let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        PathFilter::new(&s(include), &s(exclude)).unwrap()
    }

    /// `.gitignore` habits: `node_modules/` (directory) and `./cache/**` (relative to the
    /// root) used to match nothing at all, so the excluded trees were copied.
    #[test]
    fn trailing_slash_and_dot_slash_patterns_match() {
        let p = f(&[], &["node_modules/", "./cache/**"]);
        assert!(p.is_excluded("node_modules"));
        assert!(p.is_excluded("web/node_modules"));
        assert!(p.is_excluded("cache/a.bin"));
        assert!(!p.is_excluded("web/cache/a.bin"));
        assert!(p.matches("web/index.php"));
        let only = f(&["src/"], &[]);
        assert!(only.matches("src"));
    }

    #[test]
    fn empty_filter_matches_everything() {
        let p = f(&[], &[]);
        assert!(p.matches("a"));
        assert!(p.matches("a/b/c.txt"));
    }

    #[test]
    fn name_patterns_match_at_any_depth() {
        let p = f(&["*.php"], &["*.log", "node_modules"]);
        assert!(p.matches("index.php"));
        assert!(p.matches("src/app/x.php"));
        assert!(!p.matches("src/app/x.js"));
        assert!(!p.matches("a/b/debug.log"));
        assert!(p.is_excluded("web/node_modules"));
        assert!(!p.is_excluded("web/node_modules_old"));
    }

    #[test]
    fn path_patterns_are_anchored() {
        let p = f(&["/src/*.php", "assets/**"], &["cache/**"]);
        assert!(p.matches("src/a.php"));
        assert!(!p.matches("src/sub/a.php"), "* does not cross /");
        assert!(!p.matches("other/src/a.php"));
        assert!(p.matches("assets/img/logo.png"));
        assert!(p.is_excluded("cache/a"));
        assert!(p.is_excluded("cache/a/b"));
        assert!(!p.is_excluded("cache"));
    }

    #[test]
    fn invalid_glob_is_rejected() {
        let err = PathFilter::new(&["a[".to_owned()], &[]).unwrap_err();
        assert!(matches!(err, EngineError::InvalidInput(_)));
    }
}
