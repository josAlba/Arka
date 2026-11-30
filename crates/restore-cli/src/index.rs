//! Where each chunk is (format §6): the union of the index segments, or, when they are lost
//! or a chunk is missing, the tables at the end of the packs themselves.

use std::collections::{BTreeMap, HashMap};
use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use arka_dedup::pack::{PackEntry, PackReader, decode_blob};
use arka_dedup::repo::{INDEX_DIR, PACKS_DIR, pack_id_from_name, pack_path};
use arka_dedup::segment::{Segment, SegmentPack};
use arka_dedup::{ChunkId, KeyId, Keys, PackId};

use crate::error::{CliError, Result, dedup, io};
use crate::repo::{Repository, sha256_file};
use crate::unlock::Unlocked;

/// Where a chunk is.
#[derive(Debug, Clone)]
pub struct Location {
    pub pack: PathBuf,
    pub encrypted: bool,
    pub key_id: KeyId,
    pub entry: PackEntry,
}

/// The pack files of the repository: id → (path, encrypted).
pub fn pack_files(repo: &Repository) -> Result<BTreeMap<PackId, (PathBuf, bool)>> {
    let mut out = BTreeMap::new();
    let packs = repo.path(PACKS_DIR);
    let Ok(dirs) = fs::read_dir(&packs) else {
        return Ok(out);
    };
    for dir in dirs.flatten() {
        let Ok(files) = fs::read_dir(dir.path()) else {
            continue;
        };
        for file in files.flatten() {
            let name = file.file_name().to_string_lossy().into_owned();
            if let Some(id) = pack_id_from_name(&name) {
                out.insert(id, (file.path(), name.ends_with(".age")));
            }
        }
    }
    Ok(out)
}

/// Reads a whole small object, decrypting it if it is an `age` file.
pub fn read_object(path: &Path, unlocked: Option<&Unlocked>) -> Result<Vec<u8>> {
    let bytes = fs::read(path).map_err(|e| io(path.display(), &e))?;
    if path.extension().is_some_and(|e| e == "age") {
        let unlocked = unlocked.ok_or_else(|| {
            CliError::other(format!(
                "{} está cifrado: hace falta la contraseña",
                path.display()
            ))
        })?;
        return unlocked
            .opener
            .open_bytes(&bytes)
            .map_err(|e| dedup(path.display(), e));
    }
    Ok(bytes)
}

/// The decrypted pack, readable with seeks: in place if it is in clear, decrypted to a
/// temporary file if not.
pub fn open_pack(
    path: &Path,
    encrypted: bool,
    unlocked: Option<&Unlocked>,
    scratch: &Path,
) -> Result<(File, Option<tempfile::TempPath>)> {
    if !encrypted {
        let file = File::open(path).map_err(|e| io(path.display(), &e))?;
        return Ok((file, None));
    }
    let unlocked = unlocked.ok_or_else(|| {
        CliError::other(format!(
            "{} está cifrado: hace falta la contraseña",
            path.display()
        ))
    })?;
    let temp = tempfile::Builder::new()
        .prefix("pack-")
        .tempfile_in(scratch)
        .map_err(|e| io(scratch.display(), &e))?
        .into_temp_path();
    unlocked
        .opener
        .open_file(path, &temp)
        .map_err(|e| dedup(path.display(), e))?;
    let file = File::open(&temp).map_err(|e| io(temp.display(), &e))?;
    Ok((file, Some(temp)))
}

/// What a segment or pack scan found wrong (shown, never fatal while reading).
#[derive(Debug, Default)]
pub struct Problems(pub Vec<String>);

/// The chunk index of a repository.
pub struct ChunkIndex {
    map: HashMap<ChunkId, Location>,
    packs: BTreeMap<PackId, (PathBuf, bool)>,
    /// Whether the tables of the packs were already read (the fallback).
    from_packs: bool,
    /// The last pack opened in clear (chunks of a file are usually in the same pack).
    open: Option<(PathBuf, File)>,
    pub problems: Problems,
}

impl ChunkIndex {
    /// The union of the segments of `index/` whose packs exist.
    pub fn load(repo: &Repository, unlocked: Option<&Unlocked>) -> Result<Self> {
        let mut index = Self {
            map: HashMap::new(),
            packs: pack_files(repo)?,
            from_packs: false,
            open: None,
            problems: Problems::default(),
        };
        let repo_id = repo.repo_id()?;
        let dir = repo.path(INDEX_DIR);
        let mut names: Vec<PathBuf> = fs::read_dir(&dir)
            .map(|d| d.flatten().map(|e| e.path()).collect())
            .unwrap_or_default();
        names.sort();
        for path in names {
            let name = path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            if name.starts_with('.') || !(name.ends_with(".idx") || name.ends_with(".idx.age")) {
                continue;
            }
            let segment = read_object(&path, unlocked)
                .and_then(|bytes| Segment::decode(&bytes).map_err(|e| dedup(&name, e)));
            match segment {
                Ok(s) if repo_id.is_none_or(|id| s.repo_id == id) => {
                    for pack in &s.packs {
                        index.add(pack);
                    }
                }
                Ok(_) => index
                    .problems
                    .0
                    .push(format!("el segmento {name} es de otro repositorio")),
                Err(e) => index.problems.0.push(format!("segmento ignorado: {e}")),
            }
        }
        Ok(index)
    }

    fn add(&mut self, pack: &SegmentPack) {
        let Some((path, encrypted)) = self.packs.get(&pack.pack_id).cloned() else {
            return; // The pack is gone: another copy of the chunk may be elsewhere.
        };
        for entry in &pack.entries {
            self.map.entry(entry.id).or_insert_with(|| Location {
                pack: path.clone(),
                encrypted,
                key_id: pack.key_id,
                entry: *entry,
            });
        }
    }

    /// Number of chunks known.
    #[must_use]
    pub fn len(&self) -> usize {
        self.map.len()
    }

    /// Whether no chunk is known.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.map.is_empty()
    }

    /// Whether the chunk is indexed.
    #[must_use]
    pub fn contains(&self, id: &ChunkId) -> bool {
        self.map.contains_key(id)
    }

    /// Reads the table of every pack (format §6: the index rebuilt from the packs).
    pub fn scan_packs(
        &mut self,
        unlocked: Option<&Unlocked>,
        scratch: &Path,
    ) -> Result<Vec<SegmentPack>> {
        let mut found = Vec::new();
        let packs = self.packs.clone();
        for (id, (path, encrypted)) in &packs {
            match describe_pack(*id, path, *encrypted, unlocked, scratch) {
                Ok(pack) => {
                    self.add(&pack);
                    found.push(pack);
                }
                Err(e) => self.problems.0.push(e.to_string()),
            }
        }
        self.from_packs = true;
        Ok(found)
    }

    /// Where a chunk is, reading the tables of the packs once if the segments do not know
    /// it.
    fn locate(
        &mut self,
        id: &ChunkId,
        unlocked: Option<&Unlocked>,
        scratch: &Path,
    ) -> Result<Location> {
        if !self.map.contains_key(id) && !self.from_packs {
            eprintln!(
                "Aviso: el índice no conoce algún fragmento; se leen las tablas de los \
                 paquetes (puede tardar)."
            );
            self.scan_packs(unlocked, scratch)?;
        }
        self.map.get(id).cloned().ok_or_else(|| {
            CliError::damaged(format!(
                "falta el fragmento {id}: no está en ningún paquete del repositorio"
            ))
        })
    }

    /// The bytes of a chunk, checked (length, zstd checksum and, with its key, its HMAC).
    pub fn read_chunk(
        &mut self,
        id: &ChunkId,
        unlocked: Option<&Unlocked>,
        scratch: &Path,
    ) -> Result<Vec<u8>> {
        let loc = self.locate(id, unlocked, scratch)?;
        let what = || loc.pack.display().to_string();
        let blob = if loc.encrypted {
            let unlocked = unlocked.ok_or_else(|| {
                CliError::other(format!("{} está cifrado: hace falta la contraseña", what()))
            })?;
            let file = File::open(&loc.pack).map_err(|e| io(what(), &e))?;
            unlocked
                .opener
                .read_range(
                    file,
                    u64::from(loc.entry.offset),
                    u64::from(loc.entry.stored_len),
                )
                .map_err(|e| dedup(what(), e))?
        } else {
            if self.open.as_ref().is_none_or(|(p, _)| *p != loc.pack) {
                let file = File::open(&loc.pack).map_err(|e| io(what(), &e))?;
                self.open = Some((loc.pack.clone(), file));
            }
            let Some((_, file)) = self.open.as_mut() else {
                return Err(CliError::other("internal: no pack open"));
            };
            file.seek(SeekFrom::Start(u64::from(loc.entry.offset)))
                .map_err(|e| io(what(), &e))?;
            let mut blob = vec![0u8; loc.entry.stored_len as usize];
            file.read_exact(&mut blob).map_err(|e| {
                if e.kind() == std::io::ErrorKind::UnexpectedEof {
                    CliError::damaged(format!("{} está truncado", what()))
                } else {
                    io(what(), &e)
                }
            })?;
            blob
        };
        let raw = decode_blob(&loc.entry, &blob)
            .map_err(|e| dedup(format!("el fragmento {id} de {}", what()), e))?;
        if let Some(keys) = unlocked.and_then(|u| u.keys.get(&loc.key_id))
            && !keys.verify(id, &raw)
        {
            return Err(CliError::damaged(format!(
                "el fragmento {id} de {} no coincide con su HMAC",
                what()
            )));
        }
        Ok(raw)
    }
}

/// Reads the table of a pack after checking that its SHA-256 is its name.
pub fn describe_pack(
    id: PackId,
    path: &Path,
    encrypted: bool,
    unlocked: Option<&Unlocked>,
    scratch: &Path,
) -> Result<SegmentPack> {
    let stored_size = fs::metadata(path)
        .map_err(|e| io(path.display(), &e))?
        .len();
    if sha256_file(path)? != id.to_hex() {
        return Err(CliError::damaged(format!(
            "el paquete {} está dañado: su SHA-256 no es su nombre",
            path.display()
        )));
    }
    let (file, _temp) = open_pack(path, encrypted, unlocked, scratch)?;
    let reader = PackReader::open(file).map_err(|e| dedup(path.display(), e))?;
    Ok(SegmentPack {
        pack_id: id,
        stored_size,
        key_id: reader.header().key_id,
        entries: reader.entries().to_vec(),
    })
}

/// Reads back every chunk of a pack (`check --read-data`).
pub fn verify_pack(
    path: &Path,
    encrypted: bool,
    unlocked: Option<&Unlocked>,
    keys: &HashMap<KeyId, Keys>,
    scratch: &Path,
) -> Result<usize> {
    let (file, _temp) = open_pack(path, encrypted, unlocked, scratch)?;
    let mut reader = PackReader::open(file).map_err(|e| dedup(path.display(), e))?;
    let key = keys.get(&reader.header().key_id);
    reader.verify(key).map_err(|e| dedup(path.display(), e))?;
    Ok(reader.entries().len())
}

/// Where a pack would be (for messages).
#[must_use]
pub fn expected_pack_path(repo: &Repository, id: &PackId) -> PathBuf {
    repo.path(&pack_path(id, repo.dedup_encrypted()))
}
