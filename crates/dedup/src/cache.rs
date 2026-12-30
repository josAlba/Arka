//! The local index cache of one repository (ADR-013 §3 and §4): a SQLite file in the cache
//! folder of this computer with the union of the segments (which chunk is in which pack),
//! the reference counts of the chunks named by the trees present in the destination, and
//! the packs this computer wrote but has not confirmed yet.
//!
//! **Confirmation per segment**: a pack recorded by a write ([`IndexCache::record_pack`])
//! is *unconfirmed* until a segment that names it is in the destination
//! ([`IndexCache::apply_segment`]). Lookups only see chunks of confirmed packs, and opening
//! the cache drops whatever is still unconfirmed (a write cut in the middle): a run never
//! deduplicates against a pack that a compaction could delete.
//!
//! The cache holds no file names, only keyed chunk ids, pack ids, positions and counts; it
//! can always be rebuilt from the segments.

use std::collections::BTreeSet;
use std::path::Path;

use rusqlite::{Connection, OptionalExtension, params};

use crate::keys::{ChunkId, KeyId, PackId};
use crate::pack::PackEntry;
use crate::segment::{Segment, SegmentKind};
use crate::{DedupError, Result};

/// `PRAGMA user_version` of the cache.
pub const CACHE_VERSION: i64 = 2;

/// Prefix of the `meta` rows that remember a segment a listing did not show.
const UNLISTED: &str = "unlisted/";

const SCHEMA: &str = r#"
CREATE TABLE meta (key TEXT PRIMARY KEY, value TEXT NOT NULL) WITHOUT ROWID;
CREATE TABLE packs (
    pack_id BLOB PRIMARY KEY, stored_size INTEGER NOT NULL, key_id BLOB NOT NULL,
    missing INTEGER NOT NULL DEFAULT 0
) WITHOUT ROWID;
CREATE TABLE chunks (
    id BLOB NOT NULL, pack_id BLOB NOT NULL, "offset" INTEGER NOT NULL,
    stored_len INTEGER NOT NULL, raw_len INTEGER NOT NULL, flags INTEGER NOT NULL,
    PRIMARY KEY (id, pack_id)
) WITHOUT ROWID;
CREATE INDEX chunks_by_pack ON chunks (pack_id);
CREATE TABLE segments (name TEXT PRIMARY KEY, kind INTEGER NOT NULL, created_at INTEGER NOT NULL) WITHOUT ROWID;
CREATE TABLE pack_segments (
    pack_id BLOB NOT NULL, segment TEXT NOT NULL, PRIMARY KEY (pack_id, segment)
) WITHOUT ROWID;
CREATE INDEX pack_segments_by_segment ON pack_segments (segment);
CREATE TABLE trees (
    tree INTEGER PRIMARY KEY, name TEXT NOT NULL UNIQUE, owner TEXT,
    size INTEGER NOT NULL DEFAULT 0
);
CREATE TABLE tree_chunks (tree INTEGER NOT NULL, id BLOB NOT NULL, PRIMARY KEY (tree, id)) WITHOUT ROWID;
CREATE TABLE refs (id BLOB PRIMARY KEY, count INTEGER NOT NULL) WITHOUT ROWID;
"#;

/// Packs that a segment confirms and that are present.
const LIVE_PACK: &str =
    "p.missing = 0 AND EXISTS (SELECT 1 FROM pack_segments s WHERE s.pack_id = p.pack_id)";

/// Where a chunk can be read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChunkLocation {
    pub pack_id: PackId,
    pub key_id: KeyId,
    pub offset: u32,
    pub stored_len: u32,
    pub raw_len: u32,
    pub flags: u8,
    /// Bytes of the pack as stored (an encrypted pack is larger than its plaintext).
    pub pack_size: u64,
}

/// Space of a repository according to the cache.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CacheStats {
    /// Confirmed packs present in the destination.
    pub packs: u64,
    /// Bytes of those packs as stored.
    pub physical_bytes: u64,
    /// Distinct chunks in those packs.
    pub chunks: u64,
    /// Blob bytes of chunks some tree references (each id once).
    pub referenced_bytes: u64,
    /// Blob bytes nobody needs: unreferenced chunks and extra copies of referenced ones.
    pub garbage_bytes: u64,
    /// Trees counted.
    pub trees: u64,
}

/// How much of a pack is alive (input of the compaction planner).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PackUsage {
    pub pack_id: PackId,
    pub stored_size: u64,
    /// Blob bytes of all its chunks.
    pub blob_bytes: u64,
    /// Blob bytes of its referenced chunks.
    pub live_bytes: u64,
}

/// A tree the cache counts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CountedTree {
    /// Its key in the destination.
    pub name: String,
    /// Its task.
    pub owner: Option<String>,
    /// Bytes stored (0 if unknown).
    pub size: u64,
}

/// A pack as the cache knows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CachedPack {
    pub pack_id: PackId,
    pub stored_size: u64,
    pub key_id: KeyId,
    /// A segment in the destination names it.
    pub confirmed: bool,
    /// Marked damaged or absent.
    pub missing: bool,
    /// Its table.
    pub entries: Vec<PackEntry>,
}

/// The index cache of a repository.
pub struct IndexCache {
    conn: Connection,
}

impl IndexCache {
    /// Opens (or creates) the cache of the repository `repo_id` at `path` and drops what
    /// is unconfirmed. A cache of another repository is [`DedupError::CacheMismatch`]: the
    /// caller deletes it and rebuilds it from the segments.
    pub fn open(path: &Path, repo_id: [u8; 16]) -> Result<Self> {
        let conn = Connection::open(path)?;
        conn.execute_batch("PRAGMA journal_mode = WAL; PRAGMA synchronous = NORMAL;")?;
        let version: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
        let repo_text = crate::repo::uuid_text(&repo_id);
        if version == 0 {
            conn.execute_batch(&format!(
                "BEGIN; {SCHEMA} PRAGMA user_version = {CACHE_VERSION};"
            ))?;
            conn.execute(
                "INSERT INTO meta (key, value) VALUES ('repo_id', ?1)",
                [&repo_text],
            )?;
            conn.execute_batch("COMMIT")?;
        } else if version != CACHE_VERSION {
            return Err(DedupError::unsupported(
                "index cache",
                format!("version {version}"),
            ));
        }
        let stored: Option<String> = conn
            .query_row("SELECT value FROM meta WHERE key = 'repo_id'", [], |r| {
                r.get(0)
            })
            .optional()?;
        if stored.as_deref() != Some(repo_text.as_str()) {
            return Err(DedupError::CacheMismatch);
        }
        let mut cache = Self { conn };
        cache.discard_unconfirmed()?;
        Ok(cache)
    }

    /// Records a pack written (and uploaded) by this computer, still unconfirmed.
    pub fn record_pack(
        &mut self,
        pack_id: &PackId,
        stored_size: u64,
        key_id: &KeyId,
        entries: &[PackEntry],
    ) -> Result<()> {
        let tx = self.conn.transaction()?;
        insert_pack(&tx, pack_id, stored_size, key_id, entries)?;
        tx.commit()?;
        Ok(())
    }

    /// Takes in a segment that is in the destination (`name` is its file name): its packs
    /// become confirmed. Idempotent. Also how a cache is rebuilt from the segments.
    pub fn apply_segment(&mut self, name: &str, segment: &Segment) -> Result<()> {
        let tx = self.conn.transaction()?;
        let kind = match segment.kind {
            SegmentKind::Write => 0,
            SegmentKind::Consolidated => 1,
        };
        tx.execute(
            "INSERT OR IGNORE INTO segments (name, kind, created_at) VALUES (?1, ?2, ?3)",
            params![name, kind, segment.created_at],
        )?;
        for p in &segment.packs {
            insert_pack(&tx, &p.pack_id, p.stored_size, &p.key_id, &p.entries)?;
            tx.execute(
                "INSERT OR IGNORE INTO pack_segments (pack_id, segment) VALUES (?1, ?2)",
                params![p.pack_id.0, name],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Names of the segments taken in.
    pub fn segments(&self) -> Result<Vec<String>> {
        let mut stmt = self
            .conn
            .prepare("SELECT name FROM segments ORDER BY name")?;
        let names = stmt
            .query_map([], |r| r.get(0))?
            .collect::<rusqlite::Result<Vec<String>>>()?;
        Ok(names)
    }

    /// Forgets a segment deleted from the destination (by a compaction, after its
    /// consolidated segment). Packs it was the only one to name become unconfirmed.
    pub fn forget_segment(&mut self, name: &str) -> Result<()> {
        let tx = self.conn.transaction()?;
        tx.execute("DELETE FROM pack_segments WHERE segment = ?1", [name])?;
        tx.execute("DELETE FROM segments WHERE name = ?1", [name])?;
        tx.execute(
            "DELETE FROM meta WHERE key = ?1",
            [format!("{UNLISTED}{name}")],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Takes in a listing of the segments of the destination: clears the "not listed"
    /// marks of the ones it shows and records the ones `missing` (known segments it does
    /// not show). Returns those that were missing once and those missing for the second
    /// time in a row. One partial or non authoritative listing (a server that truncates,
    /// eventual consistency) must not forget a segment: only the second one does.
    pub fn reconcile_listing(
        &mut self,
        listed: &[String],
        missing: &[String],
    ) -> Result<(Vec<String>, Vec<String>)> {
        let tx = self.conn.transaction()?;
        {
            let mut clear = tx.prepare_cached("DELETE FROM meta WHERE key = ?1")?;
            for name in listed {
                clear.execute([format!("{UNLISTED}{name}")])?;
            }
        }
        let mut once = Vec::new();
        let mut twice = Vec::new();
        {
            let mut seen = tx.prepare_cached("SELECT value FROM meta WHERE key = ?1")?;
            let mut mark = tx.prepare_cached(
                "INSERT INTO meta (key, value) VALUES (?1, '1')
                 ON CONFLICT (key) DO UPDATE SET value = '1'",
            )?;
            for name in missing {
                let key = format!("{UNLISTED}{name}");
                let was: Option<String> = seen.query_row([&key], |r| r.get(0)).optional()?;
                mark.execute([&key])?;
                if was.is_some() {
                    twice.push(name.clone());
                } else {
                    once.push(name.clone());
                }
            }
        }
        tx.commit()?;
        Ok((once, twice))
    }

    /// Forgets a pack deleted from the destination.
    pub fn remove_pack(&mut self, pack_id: &PackId) -> Result<()> {
        let tx = self.conn.transaction()?;
        tx.execute("DELETE FROM chunks WHERE pack_id = ?1", [pack_id.0])?;
        tx.execute("DELETE FROM pack_segments WHERE pack_id = ?1", [pack_id.0])?;
        tx.execute("DELETE FROM packs WHERE pack_id = ?1", [pack_id.0])?;
        tx.commit()?;
        Ok(())
    }

    /// Whether a segment in the destination names a pack (it is confirmed and present).
    pub fn confirms_pack(&self, pack_id: &PackId) -> Result<bool> {
        Ok(self.conn.query_row(
            "SELECT EXISTS (
                SELECT 1 FROM packs p WHERE p.pack_id = ?1 AND NOT p.missing
                    AND EXISTS (SELECT 1 FROM pack_segments s WHERE s.pack_id = p.pack_id))",
            [pack_id.0],
            |r| r.get(0),
        )?)
    }

    /// Marks a pack as damaged or absent (the periodic check): its chunks are not found
    /// there any more, and those with no other copy become *lost*.
    pub fn mark_pack_missing(&mut self, pack_id: &PackId, missing: bool) -> Result<()> {
        self.conn.execute(
            "UPDATE packs SET missing = ?2 WHERE pack_id = ?1",
            params![pack_id.0, i64::from(missing)],
        )?;
        Ok(())
    }

    /// Drops the packs no segment confirms (and their chunks).
    pub fn discard_unconfirmed(&mut self) -> Result<u64> {
        let tx = self.conn.transaction()?;
        tx.execute(
            "DELETE FROM chunks WHERE pack_id IN (SELECT pack_id FROM packs p
                WHERE NOT EXISTS (SELECT 1 FROM pack_segments s WHERE s.pack_id = p.pack_id))",
            [],
        )?;
        let n = tx.execute(
            "DELETE FROM packs WHERE NOT EXISTS
                (SELECT 1 FROM pack_segments s WHERE s.pack_id = packs.pack_id)",
            [],
        )?;
        tx.commit()?;
        Ok(n as u64)
    }

    /// Whether a pack of the epoch `key` is known (confirmed or not, present or missing): a
    /// segment of the destination names it, so `key.age` was sealed with it.
    pub fn has_key(&self, key: &KeyId) -> Result<bool> {
        Ok(self.conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM packs WHERE key_id = ?1)",
            [key.0],
            |r| r.get(0),
        )?)
    }

    /// Packs recorded but not confirmed yet.
    pub fn unconfirmed_packs(&self) -> Result<Vec<PackId>> {
        let mut stmt = self.conn.prepare(
            "SELECT pack_id FROM packs p WHERE NOT EXISTS
                (SELECT 1 FROM pack_segments s WHERE s.pack_id = p.pack_id) ORDER BY pack_id",
        )?;
        let ids = stmt
            .query_map([], |r| r.get::<_, Vec<u8>>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(ids.iter().filter_map(|b| PackId::from_slice(b)).collect())
    }

    /// Where a chunk can be read: a confirmed, present pack (the first by pack id).
    pub fn locate(&self, id: &ChunkId) -> Result<Option<ChunkLocation>> {
        let row = self
            .conn
            .query_row(
                &format!(
                    r#"SELECT c.pack_id, p.key_id, c."offset", c.stored_len, c.raw_len, c.flags,
                              p.stored_size
                       FROM chunks c JOIN packs p ON p.pack_id = c.pack_id
                       WHERE c.id = ?1 AND {LIVE_PACK} ORDER BY c.pack_id LIMIT 1"#
                ),
                [id.0],
                |r| {
                    Ok((
                        r.get::<_, Vec<u8>>(0)?,
                        r.get::<_, Vec<u8>>(1)?,
                        r.get::<_, u32>(2)?,
                        r.get::<_, u32>(3)?,
                        r.get::<_, u32>(4)?,
                        r.get::<_, u8>(5)?,
                        r.get::<_, i64>(6)?,
                    ))
                },
            )
            .optional()?;
        let Some((pack, key, offset, stored_len, raw_len, flags, pack_size)) = row else {
            return Ok(None);
        };
        let pack_id = PackId::from_slice(&pack)
            .ok_or_else(|| DedupError::corrupt("index cache", "bad pack id"))?;
        let key_id = KeyId::from_slice(&key)
            .ok_or_else(|| DedupError::corrupt("index cache", "bad key id"))?;
        Ok(Some(ChunkLocation {
            pack_id,
            key_id,
            offset,
            stored_len,
            raw_len,
            flags,
            pack_size: u64::try_from(pack_size).unwrap_or(0),
        }))
    }

    /// Whether a chunk can be reused by a write (it is in a confirmed, present pack).
    pub fn contains(&self, id: &ChunkId) -> Result<bool> {
        Ok(self.locate(id)?.is_some())
    }

    /// Whether a chunk is known but cannot be read anywhere (its packs are damaged or
    /// gone): a write must read again the files that use it (self-repair).
    pub fn is_lost(&self, id: &ChunkId) -> Result<bool> {
        let known: bool = self.conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM chunks WHERE id = ?1)",
            [id.0],
            |r| r.get(0),
        )?;
        Ok(known && !self.contains(id)?)
    }

    /// The SQL condition of a lost chunk `{col}`: no confirmed, present pack holds it and,
    /// unless `strict`, some pack the cache knows (even damaged) does. `strict` is for a
    /// cache that took in every segment of the destination: a chunk it does not know at all
    /// is lost too. Without every segment (encrypted ones left out while locked) only the
    /// chunks of known, damaged packs count, never the unknown ones.
    fn lost_condition(col: &str, strict: bool) -> String {
        let known = if strict {
            String::new()
        } else {
            format!("EXISTS (SELECT 1 FROM chunks k WHERE k.id = {col}) AND ")
        };
        format!(
            "{known}NOT EXISTS (SELECT 1 FROM chunks c JOIN packs p ON p.pack_id = c.pack_id
                WHERE c.id = {col} AND {LIVE_PACK})"
        )
    }

    /// The chunks some counted tree names that cannot be read anywhere (their packs are
    /// damaged or gone), by id. See [`Self::lost_condition`] for `strict`.
    pub fn lost_chunks(&self, strict: bool) -> Result<Vec<ChunkId>> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT r.id FROM refs r WHERE r.count > 0 AND {} ORDER BY r.id",
            Self::lost_condition("r.id", strict)
        ))?;
        let ids = stmt
            .query_map([], |r| r.get::<_, Vec<u8>>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(ids.iter().filter_map(|b| ChunkId::from_slice(b)).collect())
    }

    /// The counted trees that name lost chunks, with how many, by name.
    pub fn damaged_trees(&self, strict: bool) -> Result<Vec<(String, u64)>> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT t.name, COUNT(*) FROM tree_chunks tc JOIN trees t ON t.tree = tc.tree
             WHERE {} GROUP BY t.name ORDER BY t.name",
            Self::lost_condition("tc.id", strict)
        ))?;
        let rows = stmt
            .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, u64>(1)?)))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    /// How many lost chunks the counted tree `name` names (`None`: it is not counted).
    pub fn tree_lost(&self, name: &str, strict: bool) -> Result<Option<u64>> {
        let tree: Option<i64> = self
            .conn
            .query_row("SELECT tree FROM trees WHERE name = ?1", [name], |r| {
                r.get(0)
            })
            .optional()?;
        let Some(tree) = tree else {
            return Ok(None);
        };
        let n: u64 = self.conn.query_row(
            &format!(
                "SELECT COUNT(*) FROM tree_chunks tc WHERE tc.tree = ?1 AND {}",
                Self::lost_condition("tc.id", strict)
            ),
            [tree],
            |r| r.get(0),
        )?;
        Ok(Some(n))
    }

    /// Counts the references of a tree present in the destination (`name` is unique, e.g.
    /// its path; `owner` is its task). Each distinct id counts once per tree. Returns
    /// `false` (and changes nothing) if the tree was already counted.
    pub fn add_tree(
        &mut self,
        name: &str,
        owner: Option<&str>,
        ids: impl IntoIterator<Item = ChunkId>,
    ) -> Result<bool> {
        let distinct: BTreeSet<ChunkId> = ids.into_iter().collect();
        let tx = self.conn.transaction()?;
        let added = tx.execute(
            "INSERT OR IGNORE INTO trees (name, owner) VALUES (?1, ?2)",
            params![name, owner],
        )?;
        if added == 1 {
            let tree = tx.last_insert_rowid();
            let mut stmt = tx.prepare_cached(
                "INSERT INTO refs (id, count) VALUES (?1, 1)
                 ON CONFLICT (id) DO UPDATE SET count = count + 1",
            )?;
            let mut own =
                tx.prepare_cached("INSERT OR IGNORE INTO tree_chunks (tree, id) VALUES (?1, ?2)")?;
            for id in &distinct {
                stmt.execute([id.0])?;
                own.execute(params![tree, id.0])?;
            }
        }
        tx.commit()?;
        Ok(added == 1)
    }

    /// Uncounts a tree deleted from the destination, with the ids it named. Returns `false`
    /// (and changes nothing) if the tree was not counted.
    pub fn remove_tree(
        &mut self,
        name: &str,
        ids: impl IntoIterator<Item = ChunkId>,
    ) -> Result<bool> {
        let distinct: BTreeSet<ChunkId> = ids.into_iter().collect();
        let tx = self.conn.transaction()?;
        let removed = uncount_tree(&tx, name, Some(&distinct))?;
        tx.commit()?;
        Ok(removed)
    }

    /// Uncounts a tree deleted from the destination with the ids recorded when it was
    /// counted (no need to read it). Returns `false` if the tree was not counted.
    pub fn forget_tree(&mut self, name: &str) -> Result<bool> {
        let tx = self.conn.transaction()?;
        let removed = uncount_tree(&tx, name, None)?;
        tx.commit()?;
        Ok(removed)
    }

    /// Records the stored size of a counted tree (the space of the repository).
    pub fn set_tree_size(&mut self, name: &str, size: u64) -> Result<()> {
        self.conn.execute(
            "UPDATE trees SET size = ?2 WHERE name = ?1",
            params![name, size],
        )?;
        Ok(())
    }

    /// The counted trees: name, owner and stored size, by name.
    pub fn trees(&self) -> Result<Vec<CountedTree>> {
        let mut stmt = self
            .conn
            .prepare("SELECT name, owner, size FROM trees ORDER BY name")?;
        let rows = stmt
            .query_map([], |r| {
                Ok(CountedTree {
                    name: r.get(0)?,
                    owner: r.get(1)?,
                    size: r.get(2)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    /// The distinct chunks a counted tree names (empty if it is not counted).
    pub fn tree_chunks(&self, name: &str) -> Result<Vec<ChunkId>> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT c.id FROM tree_chunks c JOIN trees t ON t.tree = c.tree
             WHERE t.name = ?1 ORDER BY c.id",
        )?;
        let ids = stmt
            .query_map([name], |r| r.get::<_, Vec<u8>>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(ids.iter().filter_map(|b| ChunkId::from_slice(b)).collect())
    }

    /// Every chunk some counted tree names (alive, for the compaction).
    pub fn referenced(&self) -> Result<BTreeSet<ChunkId>> {
        let mut stmt = self.conn.prepare("SELECT id FROM refs WHERE count > 0")?;
        let ids = stmt
            .query_map([], |r| r.get::<_, Vec<u8>>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(ids.iter().filter_map(|b| ChunkId::from_slice(b)).collect())
    }

    /// Every pack the cache knows, with its table: confirmed or not, present or missing.
    pub fn packs(&self) -> Result<Vec<CachedPack>> {
        let mut stmt = self.conn.prepare(
            "SELECT p.pack_id, p.stored_size, p.key_id, p.missing,
                EXISTS (SELECT 1 FROM pack_segments s WHERE s.pack_id = p.pack_id)
             FROM packs p ORDER BY p.pack_id",
        )?;
        let rows = stmt
            .query_map([], |r| {
                Ok((
                    r.get::<_, Vec<u8>>(0)?,
                    r.get::<_, u64>(1)?,
                    r.get::<_, Vec<u8>>(2)?,
                    r.get::<_, bool>(3)?,
                    r.get::<_, bool>(4)?,
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let mut entries = self.conn.prepare_cached(
            r#"SELECT id, "offset", stored_len, raw_len, flags FROM chunks
               WHERE pack_id = ?1 ORDER BY "offset""#,
        )?;
        let mut out = Vec::with_capacity(rows.len());
        for (pack, stored_size, key, missing, confirmed) in rows {
            let pack_id = PackId::from_slice(&pack)
                .ok_or_else(|| DedupError::corrupt("index cache", "bad pack id"))?;
            let key_id = KeyId::from_slice(&key)
                .ok_or_else(|| DedupError::corrupt("index cache", "bad key id"))?;
            let table = entries
                .query_map([pack.as_slice()], |r| {
                    Ok((
                        r.get::<_, Vec<u8>>(0)?,
                        r.get::<_, u32>(1)?,
                        r.get::<_, u32>(2)?,
                        r.get::<_, u32>(3)?,
                        r.get::<_, u8>(4)?,
                    ))
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            let mut list = Vec::with_capacity(table.len());
            for (id, offset, stored_len, raw_len, flags) in table {
                let id = ChunkId::from_slice(&id)
                    .ok_or_else(|| DedupError::corrupt("index cache", "bad chunk id"))?;
                list.push(PackEntry {
                    id,
                    kind: crate::pack::KIND_FILE_DATA,
                    flags,
                    offset,
                    stored_len,
                    raw_len,
                });
            }
            out.push(CachedPack {
                pack_id,
                stored_size,
                key_id,
                confirmed,
                missing,
                entries: list,
            });
        }
        Ok(out)
    }

    /// A value of the cache's own metadata (e.g. when the last compaction ended).
    pub fn meta(&self, key: &str) -> Result<Option<String>> {
        Ok(self
            .conn
            .query_row("SELECT value FROM meta WHERE key = ?1", [key], |r| r.get(0))
            .optional()?)
    }

    /// Sets a value of the cache's own metadata.
    pub fn set_meta(&mut self, key: &str, value: &str) -> Result<()> {
        self.conn.execute(
            "INSERT INTO meta (key, value) VALUES (?1, ?2)
             ON CONFLICT (key) DO UPDATE SET value = excluded.value",
            params![key, value],
        )?;
        Ok(())
    }

    /// Whether a tree is counted.
    pub fn has_tree(&self, name: &str) -> Result<bool> {
        Ok(self.conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM trees WHERE name = ?1)",
            [name],
            |r| r.get(0),
        )?)
    }

    /// How many counted trees reference a chunk.
    pub fn refcount(&self, id: &ChunkId) -> Result<u64> {
        Ok(self
            .conn
            .query_row("SELECT count FROM refs WHERE id = ?1", [id.0], |r| r.get(0))
            .optional()?
            .unwrap_or(0))
    }

    /// Space according to the cache (confirmed, present packs only).
    pub fn stats(&self) -> Result<CacheStats> {
        let (packs, physical_bytes): (u64, u64) = self.conn.query_row(
            &format!(
                "SELECT COUNT(*), COALESCE(SUM(stored_size), 0) FROM packs p WHERE {LIVE_PACK}"
            ),
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        // One row per distinct chunk: its smallest copy, and whether something references it.
        let (chunks, referenced_bytes, all_bytes): (u64, u64, u64) = self.conn.query_row(
            &format!(
                "WITH live AS (
                    SELECT c.id, c.stored_len FROM chunks c JOIN packs p ON p.pack_id = c.pack_id
                    WHERE {LIVE_PACK})
                 SELECT
                    (SELECT COUNT(DISTINCT id) FROM live),
                    COALESCE((SELECT SUM(m) FROM (SELECT MIN(stored_len) AS m FROM live
                        WHERE id IN (SELECT id FROM refs) GROUP BY id)), 0),
                    COALESCE((SELECT SUM(stored_len) FROM live), 0)"
            ),
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )?;
        let trees: u64 = self
            .conn
            .query_row("SELECT COUNT(*) FROM trees", [], |r| r.get(0))?;
        Ok(CacheStats {
            packs,
            physical_bytes,
            chunks,
            referenced_bytes,
            garbage_bytes: all_bytes.saturating_sub(referenced_bytes),
            trees,
        })
    }

    /// How much of each confirmed, present pack is alive, by pack id. A chunk with copies
    /// in several packs counts as alive in each of them (the compaction keeps one).
    pub fn pack_usage(&self) -> Result<Vec<PackUsage>> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT p.pack_id, p.stored_size,
                COALESCE(SUM(c.stored_len), 0),
                COALESCE(SUM(CASE WHEN c.id IN (SELECT id FROM refs) THEN c.stored_len ELSE 0 END), 0)
             FROM packs p LEFT JOIN chunks c ON c.pack_id = p.pack_id
             WHERE {LIVE_PACK} GROUP BY p.pack_id ORDER BY p.pack_id"
        ))?;
        let rows = stmt
            .query_map([], |r| {
                Ok((
                    r.get::<_, Vec<u8>>(0)?,
                    r.get::<_, u64>(1)?,
                    r.get::<_, u64>(2)?,
                    r.get::<_, u64>(3)?,
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        rows.into_iter()
            .map(|(id, stored_size, blob_bytes, live_bytes)| {
                Ok(PackUsage {
                    pack_id: PackId::from_slice(&id)
                        .ok_or_else(|| DedupError::corrupt("index cache", "bad pack id"))?,
                    stored_size,
                    blob_bytes,
                    live_bytes,
                })
            })
            .collect()
    }
}

/// Removes a tree and decrements the references of its chunks (`ids`, or the ones recorded
/// for it).
fn uncount_tree(
    tx: &rusqlite::Transaction<'_>,
    name: &str,
    ids: Option<&BTreeSet<ChunkId>>,
) -> Result<bool> {
    let tree: Option<i64> = tx
        .query_row("SELECT tree FROM trees WHERE name = ?1", [name], |r| {
            r.get(0)
        })
        .optional()?;
    let Some(tree) = tree else {
        return Ok(false);
    };
    let ids: BTreeSet<ChunkId> = match ids {
        Some(ids) => ids.clone(),
        None => {
            let mut stmt = tx.prepare_cached("SELECT id FROM tree_chunks WHERE tree = ?1")?;
            let raw = stmt
                .query_map([tree], |r| r.get::<_, Vec<u8>>(0))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            raw.iter().filter_map(|b| ChunkId::from_slice(b)).collect()
        }
    };
    let mut dec = tx.prepare_cached("UPDATE refs SET count = count - 1 WHERE id = ?1")?;
    let mut del = tx.prepare_cached("DELETE FROM refs WHERE id = ?1 AND count <= 0")?;
    for id in &ids {
        dec.execute([id.0])?;
        del.execute([id.0])?;
    }
    tx.execute("DELETE FROM tree_chunks WHERE tree = ?1", [tree])?;
    tx.execute("DELETE FROM trees WHERE tree = ?1", [tree])?;
    Ok(true)
}

fn insert_pack(
    tx: &rusqlite::Transaction<'_>,
    pack_id: &PackId,
    stored_size: u64,
    key_id: &KeyId,
    entries: &[PackEntry],
) -> Result<()> {
    // A pack written again (the same chunks in the same order give the same pack: the
    // self-repair or a repair of a damaged one) is present again.
    tx.execute(
        "INSERT INTO packs (pack_id, stored_size, key_id) VALUES (?1, ?2, ?3)
         ON CONFLICT (pack_id) DO UPDATE SET stored_size = excluded.stored_size, missing = 0",
        params![pack_id.0, stored_size, key_id.0],
    )?;
    let mut stmt = tx.prepare_cached(
        r#"INSERT OR IGNORE INTO chunks (id, pack_id, "offset", stored_len, raw_len, flags)
           VALUES (?1, ?2, ?3, ?4, ?5, ?6)"#,
    )?;
    for e in entries {
        stmt.execute(params![
            e.id.0,
            pack_id.0,
            e.offset,
            e.stored_len,
            e.raw_len,
            e.flags
        ])?;
    }
    Ok(())
}
