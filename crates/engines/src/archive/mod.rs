//! Escritura y verificación de zips (SDD §10.2, §12.2 y ADR-008).
//!
//! La API de este módulo es **síncrona**: está pensada para llamarse dentro de
//! `tokio::task::spawn_blocking`. Para hacer *streaming* desde código async
//! (ficheros remotos → zip sin staging) está [`spawn_streaming_zip`].
//!
//! Todas las entradas que pueden superar 4 GiB (o cuyo tamaño no se conoce)
//! se escriben con extensiones zip64.

mod extract;
mod streaming;

use std::collections::HashSet;
use std::fs::File;
use std::io::{self, BufReader, BufWriter, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use sha2::{Digest, Sha256};
use zip::write::FullFileOptions;
use zip::{ZipArchive, ZipWriter};

pub use extract::{
    ZipEntry, ZipEntryKind, ZipEntryReader, ZipReader, link_stays_inside, list_entries,
    safe_relative_path, windows_unsafe_segment,
};
pub use streaming::{ZipSender, spawn_streaming_zip};

use crate::common::{CancellationToken, EngineError, NoProgress, Progress, ProgressSink, Result};

/// Tamaño de los bloques de lectura/escritura.
pub(crate) const CHUNK_SIZE: usize = 256 * 1024;
/// A partir de este tamaño (o si es desconocido) la entrada usa zip64.
const LARGE_FILE_THRESHOLD: u64 = 0xF000_0000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CompressionMethod {
    /// Sin compresión.
    Stored,
    #[default]
    Deflate,
    Zstd,
}

impl CompressionMethod {
    /// Nombre para el manifiesto (`"deflate"`, `"zstd"`, `"stored"`).
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Stored => "stored",
            Self::Deflate => "deflate",
            Self::Zstd => "zstd",
        }
    }

    fn to_zip(self) -> zip::CompressionMethod {
        match self {
            Self::Stored => zip::CompressionMethod::Stored,
            Self::Deflate => zip::CompressionMethod::Deflated,
            Self::Zstd => zip::CompressionMethod::Zstd,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ArchiveOptions {
    pub method: CompressionMethod,
    /// Nivel de compresión (Deflate 0–9, Zstd 1–22); `None` = por defecto del método.
    pub level: Option<i64>,
}

/// Metadatos de una entrada.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct EntryMeta {
    /// Fecha de modificación en segundos Unix (UTC).
    pub mtime: Option<i64>,
    /// Permisos Unix (`0o644`...). Solo se guardan los 12 bits bajos.
    pub unix_mode: Option<u32>,
    /// Tamaño esperado; si falta o es ≥ ~3,75 GiB la entrada usa zip64.
    pub size_hint: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EntrySummary {
    pub name: String,
    /// Tamaño sin comprimir.
    pub size: u64,
    pub crc32: u32,
    /// SHA-256 del contenido, calculado al vuelo mientras se comprime (solo entradas con
    /// datos: ficheros y `add_bytes`).
    pub sha256: Option<[u8; 32]>,
}

/// The file of a zip being written, recording every `stream_position` the zip writer asks
/// for: right after starting an entry the last two are where its local header and its data
/// begin, which gives the compressed size of each entry (SDD §12.3: `stored_size`).
struct Tracked<W> {
    inner: W,
    positions: Arc<Mutex<Vec<u64>>>,
}

impl<W: Write> Write for Tracked<W> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.inner.write(buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

impl<W: Seek> Seek for Tracked<W> {
    fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
        self.inner.seek(pos)
    }

    fn stream_position(&mut self) -> io::Result<u64> {
        let p = self.inner.stream_position()?;
        if let Ok(mut positions) = self.positions.lock() {
            positions.push(p);
        }
        Ok(p)
    }
}

type Writer = ZipWriter<Tracked<BufWriter<File>>>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArchiveSummary {
    pub entries: Vec<EntrySummary>,
    /// Suma de los tamaños sin comprimir.
    pub original_size: u64,
    /// Tamaño final del fichero zip.
    pub stored_size: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifiedEntry {
    pub name: String,
    pub size: u64,
    pub compressed_size: u64,
    pub crc32: u32,
    pub is_dir: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifiedArchive {
    /// SHA-256 del fichero completo, en hexadecimal (minúsculas).
    pub sha256_hex: String,
    pub entries: Vec<VerifiedEntry>,
    pub file_size: u64,
}

fn zip_write_err(err: zip::result::ZipError, context: &str) -> EngineError {
    match err {
        zip::result::ZipError::Io(e) => EngineError::from_io(&e, context),
        other => EngineError::InvalidInput(format!("{context}: {other}")),
    }
}

fn zip_read_err(err: zip::result::ZipError, context: &str) -> EngineError {
    match err {
        zip::result::ZipError::Io(e) if e.kind() == io::ErrorKind::InvalidData => {
            EngineError::CorruptArchive(format!("{context}: {e}"))
        }
        zip::result::ZipError::Io(e) => EngineError::from_io(&e, context),
        other => EngineError::CorruptArchive(format!("{context}: {other}")),
    }
}

/// Comment of an entry whose name is stored encoded (see [`stored_name`]).
const ENCODED_NAME: &str = "arka:name=percent";

/// The name an entry has inside the zip. A backslash is an ordinary character of a POSIX
/// name, but unzip tools and Windows read it as a separator: a name with one is stored with
/// `\` as `%5C` (and `%` as `%25`), and the entry carries [`ENCODED_NAME`] as its comment, so
/// that a file really called `a%5Cb` is never taken for an encoded one.
fn stored_name(name: &str) -> (std::borrow::Cow<'_, str>, bool) {
    if name.contains('\\') {
        let encoded = name.replace('%', "%25").replace('\\', "%5C");
        (encoded.into(), true)
    } else {
        (name.into(), false)
    }
}

/// The real name of an entry stored as `stored` with `comment` (inverse of [`stored_name`]).
fn real_name(stored: String, comment: &str) -> String {
    if comment == ENCODED_NAME {
        stored.replace("%5C", "\\").replace("%25", "%")
    } else {
        stored
    }
}

/// Valida un nombre de entrada: relativo, con `/`, sin `..` ni componentes vacíos.
pub(crate) fn validate_entry_name(name: &str) -> Result<()> {
    let trimmed = name.strip_suffix('/').unwrap_or(name);
    let bad = trimmed.is_empty()
        || trimmed.starts_with('/')
        || trimmed.contains('\0')
        || trimmed
            .split('/')
            .any(|c| c.is_empty() || c == "." || c == "..");
    if bad {
        Err(EngineError::InvalidInput(format!(
            "invalid zip entry name: {name:?}"
        )))
    } else {
        Ok(())
    }
}

/// Convierte segundos Unix (UTC) a fecha civil (algoritmo de H. Hinnant).
fn civil_from_unix(secs: i64) -> (i64, u32, u32, u32, u32, u32) {
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let y = if m <= 2 { y + 1 } else { y };
    (
        y,
        m,
        d,
        (rem / 3600) as u32,
        ((rem % 3600) / 60) as u32,
        (rem % 60) as u32,
    )
}

fn dos_datetime(mtime: i64) -> Option<zip::DateTime> {
    let (y, mo, d, h, mi, s) = civil_from_unix(mtime);
    zip::DateTime::from_date_and_time(
        u16::try_from(y).ok()?,
        u8::try_from(mo).ok()?,
        u8::try_from(d).ok()?,
        u8::try_from(h).ok()?,
        u8::try_from(mi).ok()?,
        u8::try_from(s).ok()?,
    )
    .ok()
}

fn now_unix() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(0))
}

/// Marks the entry as stored with an encoded name (see [`stored_name`]).
fn marked(
    options: FullFileOptions<'static, 'static>,
    encoded: bool,
) -> FullFileOptions<'static, 'static> {
    if encoded {
        options.with_file_comment(ENCODED_NAME)
    } else {
        options
    }
}

/// Constructor de zips síncrono.
pub struct ZipBuilder {
    writer: Option<Writer>,
    /// Positions asked by the zip writer (see [`Tracked`]).
    positions: Arc<Mutex<Vec<u64>>>,
    /// `(name, header start, data start)` of every entry started, in order.
    starts: Vec<(String, u64, u64)>,
    path: PathBuf,
    opts: ArchiveOptions,
    entries: Vec<EntrySummary>,
    names: HashSet<String>,
    current: Option<OpenEntry>,
    cancel: Option<CancellationToken>,
}

struct OpenEntry {
    name: String,
    hasher: crc32fast::Hasher,
    sha256: Sha256,
    size: u64,
}

impl std::fmt::Debug for ZipBuilder {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ZipBuilder")
            .field("path", &self.path)
            .field("opts", &self.opts)
            .field("entries", &self.entries.len())
            .finish()
    }
}

impl ZipBuilder {
    /// Crea (o trunca) el fichero `path_partial`, normalmente `<versión>.zip.partial`.
    pub fn create(path_partial: &Path, opts: ArchiveOptions) -> Result<Self> {
        let file = File::create(path_partial)
            .map_err(|e| EngineError::from_io(&e, &path_partial.display().to_string()))?;
        let positions = Arc::new(Mutex::new(Vec::new()));
        let writer = ZipWriter::new(Tracked {
            inner: BufWriter::with_capacity(CHUNK_SIZE, file),
            positions: Arc::clone(&positions),
        });
        Ok(Self {
            writer: Some(writer),
            positions,
            starts: Vec::new(),
            path: path_partial.to_path_buf(),
            opts,
            entries: Vec::new(),
            names: HashSet::new(),
            current: None,
            cancel: None,
        })
    }

    /// Token que se comprueba en cada bloque de `add_path`/`add_reader`.
    pub fn set_cancellation(&mut self, cancel: CancellationToken) {
        self.cancel = Some(cancel);
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Entradas ya cerradas (útil para construir el `manifest.json`).
    pub fn entries(&self) -> &[EntrySummary] {
        &self.entries
    }

    /// Records where the entry just started begins (call right after starting it).
    fn note_start(&mut self, name: &str) {
        let Ok(mut positions) = self.positions.lock() else {
            return;
        };
        if let [.., header, data] = positions.as_slice() {
            self.starts.push((name.to_owned(), *header, *data));
        }
        positions.clear();
    }

    /// Compressed size (bytes of data in the zip) of every entry already closed: an entry
    /// is closed once the next one starts.
    pub fn stored_sizes(&self) -> Vec<(String, u64)> {
        self.starts
            .windows(2)
            .filter_map(|pair| match pair {
                [(name, _, data), (_, next_header, _)] => {
                    Some((name.clone(), next_header.saturating_sub(*data)))
                }
                _ => None,
            })
            .collect()
    }

    fn writer(&mut self) -> Result<&mut Writer> {
        self.writer
            .as_mut()
            .ok_or_else(|| EngineError::Internal("zip writer already finished".to_owned()))
    }

    fn check_cancel(&self) -> Result<()> {
        match &self.cancel {
            Some(c) => crate::common::check_cancelled(c),
            None => Ok(()),
        }
    }

    fn file_options(&self, meta: &EntryMeta) -> Result<FullFileOptions<'static, 'static>> {
        let mtime = meta.mtime.unwrap_or_else(now_unix);
        let large = meta.size_hint.is_none_or(|s| s >= LARGE_FILE_THRESHOLD);
        let mut options = FullFileOptions::default()
            .compression_method(self.opts.method.to_zip())
            .compression_level(self.opts.level)
            .large_file(large);
        if let Some(dt) = dos_datetime(mtime) {
            options = options.last_modified_time(dt);
        }
        if let Some(mode) = meta.unix_mode {
            // Marked as a Unix entry on every system: on Windows the zip crate would write a
            // DOS entry by default, whose reader ignores the mode (it only knows read-only).
            options = options
                .unix_permissions(mode & 0o7777)
                .system(zip::System::Unix);
        }
        if let Ok(ts) = u32::try_from(mtime) {
            options = options
                .with_extended_timestamp(Some(ts), None, None)
                .map_err(|e| zip_write_err(e, "extended timestamp"))?;
        }
        Ok(options)
    }

    fn register_name(&mut self, name: &str) -> Result<()> {
        validate_entry_name(name)?;
        if self.current.is_some() {
            return Err(EngineError::Internal(format!(
                "cannot start entry {name}: another entry is open"
            )));
        }
        // By its stored form: `a\b` and a real `a%5Cb` would be the same entry of the zip.
        if !self.names.insert(stored_name(name).0.into_owned()) {
            return Err(EngineError::InvalidInput(format!(
                "duplicate zip entry: {name}"
            )));
        }
        Ok(())
    }

    /// Abre una entrada para escribirla por bloques con [`write_chunk`](Self::write_chunk).
    pub fn start_entry(&mut self, name: &str, meta: EntryMeta) -> Result<()> {
        self.register_name(name)?;
        let (stored, encoded) = stored_name(name);
        let options = marked(self.file_options(&meta)?, encoded);
        let res = self.writer()?.start_file(&*stored, options);
        if let Err(e) = res {
            self.names.remove(&*stored);
            return Err(zip_write_err(e, name));
        }
        self.note_start(name);
        self.current = Some(OpenEntry {
            name: name.to_owned(),
            hasher: crc32fast::Hasher::new(),
            sha256: Sha256::new(),
            size: 0,
        });
        Ok(())
    }

    /// Escribe un bloque en la entrada abierta.
    pub fn write_chunk(&mut self, data: &[u8]) -> Result<()> {
        let writer = self
            .writer
            .as_mut()
            .ok_or_else(|| EngineError::Internal("zip writer already finished".to_owned()))?;
        let current = self
            .current
            .as_mut()
            .ok_or_else(|| EngineError::Internal("no open zip entry".to_owned()))?;
        writer
            .write_all(data)
            .map_err(|e| EngineError::from_io(&e, &current.name))?;
        current.hasher.update(data);
        current.sha256.update(data);
        current.size += data.len() as u64;
        Ok(())
    }

    /// Cierra la entrada abierta y devuelve su resumen.
    pub fn end_entry(&mut self) -> Result<EntrySummary> {
        let current = self
            .current
            .take()
            .ok_or_else(|| EngineError::Internal("no open zip entry".to_owned()))?;
        // El ZipWriter cierra la entrada (CRC y tamaños) al empezar la
        // siguiente o en `finish`; aquí solo se registra el resumen.
        let summary = EntrySummary {
            name: current.name,
            size: current.size,
            crc32: current.hasher.finalize(),
            sha256: Some(current.sha256.finalize().into()),
        };
        self.entries.push(summary.clone());
        Ok(summary)
    }

    /// Descarta la entrada abierta (p. ej. el fichero remoto desapareció).
    pub fn abort_entry(&mut self) -> Result<()> {
        let Some(current) = self.current.take() else {
            return Ok(());
        };
        self.names.remove(&*stored_name(&current.name).0);
        if self
            .starts
            .last()
            .is_some_and(|(n, _, _)| *n == current.name)
        {
            self.starts.pop();
        }
        if let Ok(mut positions) = self.positions.lock() {
            positions.clear();
        }
        self.writer()?
            .abort_file()
            .map_err(|e| zip_write_err(e, &current.name))
    }

    /// Añade un fichero local (p. ej. el `.sql` del staging).
    pub fn add_path(
        &mut self,
        entry_name: &str,
        fs_path: &Path,
        progress: &dyn ProgressSink,
    ) -> Result<EntrySummary> {
        let ctx = fs_path.display().to_string();
        let file = File::open(fs_path).map_err(|e| EngineError::from_io(&e, &ctx))?;
        let md = file
            .metadata()
            .map_err(|e| EngineError::from_io(&e, &ctx))?;
        let mtime = md
            .modified()
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .and_then(|d| i64::try_from(d.as_secs()).ok());
        #[cfg(unix)]
        let mode = {
            use std::os::unix::fs::PermissionsExt;
            Some(md.permissions().mode())
        };
        #[cfg(not(unix))]
        let mode = None;
        let meta = EntryMeta {
            mtime,
            unix_mode: mode,
            size_hint: Some(md.len()),
        };
        self.copy_reader(entry_name, file, meta, progress)
    }

    /// Añade el contenido de un lector síncrono.
    pub fn add_reader(
        &mut self,
        entry_name: &str,
        reader: impl Read,
        meta: EntryMeta,
    ) -> Result<EntrySummary> {
        self.copy_reader(entry_name, reader, meta, &NoProgress)
    }

    /// Igual que [`add_reader`](Self::add_reader) informando del progreso.
    pub fn add_reader_with_progress(
        &mut self,
        entry_name: &str,
        reader: impl Read,
        meta: EntryMeta,
        progress: &dyn ProgressSink,
    ) -> Result<EntrySummary> {
        self.copy_reader(entry_name, reader, meta, progress)
    }

    fn copy_reader(
        &mut self,
        entry_name: &str,
        mut reader: impl Read,
        meta: EntryMeta,
        progress: &dyn ProgressSink,
    ) -> Result<EntrySummary> {
        self.check_cancel()?;
        self.start_entry(entry_name, meta)?;
        let res = (|| {
            let mut buf = vec![0u8; CHUNK_SIZE];
            let mut done: u64 = 0;
            loop {
                let n = match reader.read(&mut buf) {
                    Ok(0) => break,
                    Ok(n) => n,
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                    Err(e) => return Err(EngineError::from_io(&e, entry_name)),
                };
                self.write_chunk(buf.get(..n).unwrap_or_default())?;
                done += n as u64;
                progress.report(Progress {
                    bytes_done: done,
                    bytes_total: meta.size_hint,
                    items_done: 0,
                    items_total: Some(1),
                    current_item: Some(entry_name.to_owned()),
                });
                self.check_cancel()?;
            }
            Ok(())
        })();
        match res {
            Ok(()) => self.end_entry(),
            Err(e) => {
                let _ = self.abort_entry();
                Err(e)
            }
        }
    }

    /// Añade una entrada pequeña desde memoria (p. ej. `manifest.json`).
    pub fn add_bytes(&mut self, entry_name: &str, bytes: &[u8]) -> Result<EntrySummary> {
        let meta = EntryMeta {
            mtime: None,
            unix_mode: Some(0o644),
            size_hint: Some(bytes.len() as u64),
        };
        self.start_entry(entry_name, meta)?;
        if let Err(e) = self.write_chunk(bytes) {
            let _ = self.abort_entry();
            return Err(e);
        }
        self.end_entry()
    }

    /// Añade un directorio (vacío o no) para conservar el árbol.
    pub fn add_directory(&mut self, entry_name: &str, meta: EntryMeta) -> Result<EntrySummary> {
        let name = format!("{}/", entry_name.trim_end_matches('/'));
        self.register_name(&name)?;
        let (stored, encoded) = stored_name(&name);
        let options = self.file_options(&EntryMeta {
            size_hint: Some(0),
            ..meta
        })?;
        let options = marked(options, encoded);
        if let Err(e) = self.writer()?.add_directory(&*stored, options) {
            self.names.remove(&*stored);
            return Err(zip_write_err(e, &name));
        }
        self.note_start(&name);
        let summary = EntrySummary {
            name,
            size: 0,
            crc32: 0,
            sha256: None,
        };
        self.entries.push(summary.clone());
        Ok(summary)
    }

    /// Añade un enlace simbólico (el destino se guarda como contenido).
    pub fn add_symlink(
        &mut self,
        entry_name: &str,
        target: &str,
        meta: EntryMeta,
    ) -> Result<EntrySummary> {
        self.register_name(entry_name)?;
        let options = self.file_options(&EntryMeta {
            size_hint: Some(target.len() as u64),
            ..meta
        })?;
        let (stored, encoded) = stored_name(entry_name);
        let options = marked(options, encoded);
        if let Err(e) = self.writer()?.add_symlink(&*stored, target, options) {
            self.names.remove(&*stored);
            return Err(zip_write_err(e, entry_name));
        }
        self.note_start(entry_name);
        let summary = EntrySummary {
            name: entry_name.to_owned(),
            size: target.len() as u64,
            crc32: crc32fast::hash(target.as_bytes()),
            sha256: None,
        };
        self.entries.push(summary.clone());
        Ok(summary)
    }

    /// Escribe el directorio central, sincroniza a disco y devuelve el resumen.
    pub fn finish(mut self) -> Result<ArchiveSummary> {
        if self.current.is_some() {
            self.abort_entry()?;
        }
        let writer = self
            .writer
            .take()
            .ok_or_else(|| EngineError::Internal("zip writer already finished".to_owned()))?;
        let buffered = writer
            .finish()
            .map_err(|e| zip_write_err(e, "finishing zip"))?;
        let file = buffered
            .inner
            .into_inner()
            .map_err(|e| EngineError::from_io(e.error(), "flushing zip"))?;
        file.sync_all()
            .map_err(|e| EngineError::from_io(&e, "syncing zip"))?;
        let stored_size = file
            .metadata()
            .map_err(|e| EngineError::from_io(&e, "zip metadata"))?
            .len();
        let original_size = self.entries.iter().map(|e| e.size).sum();
        Ok(ArchiveSummary {
            entries: std::mem::take(&mut self.entries),
            original_size,
            stored_size,
        })
    }
}

/// Copies the entry `name` of the zip at `path` to `dest` (created or truncated), checking its
/// CRC. `Ok(false)` if the zip has no such entry. Synchronous: call it inside
/// `spawn_blocking`. Used to regenerate the sidecar index of a version from the copy inside
/// the zip (SDD §12.3).
pub fn extract_entry(path: &Path, name: &str, dest: &Path) -> Result<bool> {
    let ctx = path.display().to_string();
    let file = File::open(path).map_err(|e| EngineError::from_io(&e, &ctx))?;
    let mut archive = ZipArchive::new(BufReader::new(file)).map_err(|e| zip_read_err(e, &ctx))?;
    let mut entry = match archive.by_name(name) {
        Ok(entry) => entry,
        Err(zip::result::ZipError::FileNotFound) => return Ok(false),
        Err(e) => return Err(zip_read_err(e, name)),
    };
    let dest_ctx = dest.display().to_string();
    let out = File::create(dest).map_err(|e| EngineError::from_io(&e, &dest_ctx))?;
    let mut out = BufWriter::new(out);
    io::copy(&mut entry, &mut out).map_err(|e| {
        if e.kind() == io::ErrorKind::InvalidData {
            EngineError::CorruptArchive(format!("{name}: {e}"))
        } else {
            EngineError::from_io(&e, &dest_ctx)
        }
    })?;
    out.flush()
        .map_err(|e| EngineError::from_io(&e, &dest_ctx))?;
    Ok(true)
}

/// Relee el zip completo comprobando el CRC de todas las entradas y calcula
/// el SHA-256 del fichero. Síncrono: llamar dentro de `spawn_blocking`.
pub fn verify(path: &Path, progress: &dyn ProgressSink) -> Result<VerifiedArchive> {
    verify_with_cancel(path, progress, &CancellationToken::new())
}

/// Como [`verify`], comprobando la cancelación en cada bloque.
pub fn verify_with_cancel(
    path: &Path,
    progress: &dyn ProgressSink,
    cancel: &CancellationToken,
) -> Result<VerifiedArchive> {
    let ctx = path.display().to_string();
    let file = File::open(path).map_err(|e| EngineError::from_io(&e, &ctx))?;
    let file_size = file
        .metadata()
        .map_err(|e| EngineError::from_io(&e, &ctx))?
        .len();
    let mut archive = ZipArchive::new(BufReader::new(file)).map_err(|e| zip_read_err(e, &ctx))?;

    let mut entries = Vec::with_capacity(archive.len());
    let mut uncompressed_total: u64 = 0;
    for i in 0..archive.len() {
        let f = archive.by_index_raw(i).map_err(|e| zip_read_err(e, &ctx))?;
        uncompressed_total = uncompressed_total.saturating_add(f.size());
    }
    let total = file_size.saturating_add(uncompressed_total);
    let item_total = archive.len() as u64 + 1;
    let mut done: u64 = 0;
    let mut buf = vec![0u8; CHUNK_SIZE];

    // 1. SHA-256 del fichero completo.
    let mut hasher = Sha256::new();
    {
        let mut raw = File::open(path).map_err(|e| EngineError::from_io(&e, &ctx))?;
        loop {
            crate::common::check_cancelled(cancel)?;
            let n = match raw.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => n,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(EngineError::from_io(&e, &ctx)),
            };
            hasher.update(buf.get(..n).unwrap_or_default());
            done += n as u64;
            progress.report(Progress {
                bytes_done: done,
                bytes_total: Some(total),
                items_done: 0,
                items_total: Some(item_total),
                current_item: None,
            });
        }
    }
    let sha256_hex = crate::common::to_hex(&hasher.finalize());

    // 2. Descomprimir cada entrada; el lector de `zip` valida el CRC al final.
    let mut last_report = done;
    for i in 0..archive.len() {
        crate::common::check_cancelled(cancel)?;
        let mut f = archive.by_index(i).map_err(|e| zip_read_err(e, &ctx))?;
        let name = f
            .name()
            .map(|n| n.into_owned())
            .unwrap_or_else(|_| String::from_utf8_lossy(f.name_raw()).into_owned());
        let name = real_name(name, f.comment());
        let declared = f.size();
        let mut read: u64 = 0;
        loop {
            let n = match f.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => n,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) if e.kind() == io::ErrorKind::InvalidData => {
                    return Err(EngineError::CorruptArchive(format!("{name}: {e}")));
                }
                Err(e) => {
                    // Un error de descompresión también indica corrupción.
                    let err = EngineError::from_io(&e, &name);
                    return Err(match err {
                        EngineError::Io(msg) => EngineError::CorruptArchive(msg),
                        other => other,
                    });
                }
            };
            read += n as u64;
            done += n as u64;
            if done - last_report >= 4 * CHUNK_SIZE as u64 {
                last_report = done;
                crate::common::check_cancelled(cancel)?;
                progress.report(Progress {
                    bytes_done: done,
                    bytes_total: Some(total),
                    items_done: i as u64 + 1,
                    items_total: Some(item_total),
                    current_item: Some(name.clone()),
                });
            }
        }
        if read != declared {
            return Err(EngineError::CorruptArchive(format!(
                "{name}: size mismatch (declared {declared}, read {read})"
            )));
        }
        entries.push(VerifiedEntry {
            name,
            size: declared,
            compressed_size: f.compressed_size(),
            crc32: f.crc32(),
            is_dir: f.is_dir(),
        });
    }
    progress.report(Progress {
        bytes_done: total,
        bytes_total: Some(total),
        items_done: item_total,
        items_total: Some(item_total),
        current_item: None,
    });
    Ok(VerifiedArchive {
        sha256_hex,
        entries,
        file_size,
    })
}

/// Lee una entrada pequeña del zip (p. ej. `manifest.json`), con un límite de tamaño para no
/// cargar en memoria una entrada enorme. `NotFound` si la entrada no existe. Síncrono.
pub fn read_entry(path: &Path, name: &str, max_bytes: u64) -> Result<Vec<u8>> {
    let ctx = path.display().to_string();
    let file = File::open(path).map_err(|e| EngineError::from_io(&e, &ctx))?;
    let mut archive = ZipArchive::new(BufReader::new(file)).map_err(|e| zip_read_err(e, &ctx))?;
    let entry = match archive.by_name(name) {
        Ok(entry) => entry,
        Err(zip::result::ZipError::FileNotFound) => {
            return Err(EngineError::NotFound(format!("{ctx}: no {name}")));
        }
        Err(e) => return Err(zip_read_err(e, &ctx)),
    };
    if entry.size() > max_bytes {
        return Err(EngineError::InvalidInput(format!(
            "{ctx}: {name} is too big ({} bytes)",
            entry.size()
        )));
    }
    let mut out = Vec::with_capacity(usize::try_from(entry.size()).unwrap_or(0));
    entry
        .take(max_bytes.saturating_add(1))
        .read_to_end(&mut out)
        .map_err(|e| EngineError::CorruptArchive(format!("{ctx}: {name}: {e}")))?;
    Ok(out)
}

/// Lee el `<hex>` de un fichero `.sha256` (formato de `shasum -a 256`). `None` si no existe
/// o no tiene ese formato.
pub fn read_sha256_sidecar(path: &Path) -> Option<String> {
    let mut sidecar = path.as_os_str().to_owned();
    sidecar.push(".sha256");
    let text = std::fs::read_to_string(PathBuf::from(sidecar)).ok()?;
    let hex = text.split_whitespace().next()?.to_ascii_lowercase();
    (hex.len() == 64 && hex.bytes().all(|b| b.is_ascii_hexdigit())).then_some(hex)
}

/// Escribe `<path>.sha256` con el formato de `shasum -a 256` (`<hex>  <nombre>`).
/// La escritura es atómica (fichero temporal + rename). Devuelve la ruta.
pub fn write_sha256_sidecar(path: &Path, hex: &str) -> Result<PathBuf> {
    if hex.len() != 64 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(EngineError::InvalidInput(format!(
            "not a sha256 hex digest: {hex}"
        )));
    }
    let file_name = path
        .file_name()
        .ok_or_else(|| EngineError::InvalidInput(format!("no file name: {}", path.display())))?
        .to_string_lossy()
        .into_owned();
    let mut sidecar = path.as_os_str().to_owned();
    sidecar.push(".sha256");
    let sidecar = PathBuf::from(sidecar);
    let mut tmp = sidecar.as_os_str().to_owned();
    tmp.push(".tmp");
    let tmp = PathBuf::from(tmp);
    let content = format!("{}  {file_name}\n", hex.to_ascii_lowercase());
    let ctx = sidecar.display().to_string();
    {
        let mut f = File::create(&tmp).map_err(|e| EngineError::from_io(&e, &ctx))?;
        f.write_all(content.as_bytes())
            .map_err(|e| EngineError::from_io(&e, &ctx))?;
        f.sync_all().map_err(|e| EngineError::from_io(&e, &ctx))?;
    }
    std::fs::rename(&tmp, &sidecar).map_err(|e| EngineError::from_io(&e, &ctx))?;
    Ok(sidecar)
}

#[cfg(test)]
mod tests;
