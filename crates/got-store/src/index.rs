//! The SQLite index — a **recomputable cache** over the packs.
//!
//! Deleting this database must never lose data: every row here is derivable by
//! scanning packs (`fsck --rebuild-index`). The tables are `packs`, `chunks`,
//! `blobs`, and `tags` (the last maps uninterpreted label bytes to a blob,
//! per the reftable rule — labels are never filesystem paths).
//!
//! Journal mode is chosen by storage locality (see `CLAUDE.md`): local disk
//! gets WAL + `synchronous=NORMAL`; UNC/network paths get the conservative
//! DELETE + `synchronous=FULL`.

use std::path::Path;

use got_core::fspath::{is_network_path, long_path};
use got_core::Digest;
use rusqlite::{params, Connection, OptionalExtension};

use crate::error::Result;
use crate::pack::{BlobMeta, ChunkLoc};

/// Open (creating if needed) the index at `path`, applying locality-aware
/// pragmas and ensuring the schema exists.
pub fn open(path: &Path) -> Result<Connection> {
    let network = is_network_path(path);
    let conn = Connection::open(long_path(path))?;
    apply_pragmas(&conn, network)?;
    init_schema(&conn)?;
    Ok(conn)
}

/// Open a fresh, empty index, discarding any existing file first. Used by
/// `fsck --rebuild-index`.
pub fn open_fresh(path: &Path) -> Result<Connection> {
    for suffix in ["", "-wal", "-shm", "-journal"] {
        let p = path.with_file_name(format!(
            "{}{suffix}",
            path.file_name().unwrap_or_default().to_string_lossy()
        ));
        if p.exists() {
            std::fs::remove_file(long_path(&p)).map_err(|e| crate::error::StoreError::io(&p, e))?;
        }
    }
    open(path)
}

fn apply_pragmas(conn: &Connection, network: bool) -> Result<()> {
    let (journal, sync) = if network {
        ("DELETE", "FULL")
    } else {
        ("WAL", "NORMAL")
    };
    conn.execute_batch(&format!(
        "PRAGMA journal_mode = {journal};
         PRAGMA synchronous = {sync};
         PRAGMA busy_timeout = 5000;
         PRAGMA foreign_keys = ON;"
    ))?;
    Ok(())
}

fn init_schema(conn: &Connection) -> Result<()> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS packs (
            pack_id  TEXT PRIMARY KEY,
            byte_len INTEGER NOT NULL
         );
         CREATE TABLE IF NOT EXISTS chunks (
            chunk_hash     BLOB PRIMARY KEY,
            pack_id        TEXT NOT NULL REFERENCES packs(pack_id),
            payload_offset INTEGER NOT NULL,
            stored_len     INTEGER NOT NULL,
            raw_len        INTEGER NOT NULL,
            compression    INTEGER NOT NULL
         );
         CREATE TABLE IF NOT EXISTS blobs (
            byte_hash   BLOB PRIMARY KEY,
            total_len   INTEGER NOT NULL,
            mtime_nanos INTEGER NOT NULL,
            chunk_list  BLOB NOT NULL
         );
         CREATE TABLE IF NOT EXISTS tags (
            label     BLOB PRIMARY KEY,
            byte_hash BLOB NOT NULL REFERENCES blobs(byte_hash)
         );",
    )?;
    Ok(())
}

fn encode_chunk_list(chunks: &[Digest]) -> Vec<u8> {
    let mut out = Vec::with_capacity(chunks.len() * 34);
    for c in chunks {
        let tagged = c.to_tagged_bytes();
        out.push(tagged.len() as u8);
        out.extend_from_slice(&tagged);
    }
    out
}

fn decode_chunk_list(bytes: &[u8]) -> Result<Vec<Digest>> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        let len = bytes[i] as usize;
        i += 1;
        if i + len > bytes.len() {
            return Err(crate::error::StoreError::Encoding(
                "truncated chunk_list".into(),
            ));
        }
        out.push(Digest::from_tagged_bytes(&bytes[i..i + len])?);
        i += len;
    }
    Ok(out)
}

/// Count of distinct stored chunks/objects.
pub fn chunk_count(conn: &Connection) -> Result<u64> {
    let n: i64 = conn.query_row("SELECT COUNT(*) FROM chunks", [], |r| r.get(0))?;
    Ok(n as u64)
}

/// Whether a chunk with this identity is already stored.
pub fn chunk_exists(conn: &Connection, hash: &Digest) -> Result<bool> {
    let found: Option<i64> = conn
        .query_row(
            "SELECT 1 FROM chunks WHERE chunk_hash = ?1",
            params![hash.to_tagged_bytes()],
            |r| r.get(0),
        )
        .optional()?;
    Ok(found.is_some())
}

/// Insert a pack row.
pub fn insert_pack(conn: &Connection, pack_id: &str, byte_len: u64) -> Result<()> {
    conn.execute(
        "INSERT OR IGNORE INTO packs(pack_id, byte_len) VALUES (?1, ?2)",
        params![pack_id, byte_len as i64],
    )?;
    Ok(())
}

/// Insert a chunk location (no-op if the chunk is already indexed).
pub fn insert_chunk(conn: &Connection, loc: &ChunkLoc, pack_id: &str) -> Result<()> {
    conn.execute(
        "INSERT OR IGNORE INTO chunks
            (chunk_hash, pack_id, payload_offset, stored_len, raw_len, compression)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        params![
            loc.hash.to_tagged_bytes(),
            pack_id,
            loc.payload_offset as i64,
            loc.stored_len as i64,
            loc.raw_len as i64,
            loc.compression as i64,
        ],
    )?;
    Ok(())
}

/// Insert or replace a blob row.
pub fn upsert_blob(conn: &Connection, meta: &BlobMeta) -> Result<()> {
    conn.execute(
        "INSERT OR REPLACE INTO blobs(byte_hash, total_len, mtime_nanos, chunk_list)
         VALUES (?1, ?2, ?3, ?4)",
        params![
            meta.byte_hash.to_tagged_bytes(),
            meta.total_len as i64,
            meta.mtime_nanos,
            encode_chunk_list(&meta.chunks),
        ],
    )?;
    Ok(())
}

/// Map a label to a blob (last write wins).
pub fn upsert_tag(conn: &Connection, label: &[u8], byte_hash: &Digest) -> Result<()> {
    conn.execute(
        "INSERT OR REPLACE INTO tags(label, byte_hash) VALUES (?1, ?2)",
        params![label, byte_hash.to_tagged_bytes()],
    )?;
    Ok(())
}

/// A blob's stored metadata (chunk list resolved).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlobRow {
    /// Whole-content identity.
    pub byte_hash: Digest,
    /// Total logical length.
    pub total_len: u64,
    /// Source mtime, nanos since epoch.
    pub mtime_nanos: i64,
    /// Ordered chunk identities.
    pub chunks: Vec<Digest>,
}

/// Fetch a blob by its byte hash.
pub fn get_blob(conn: &Connection, byte_hash: &Digest) -> Result<Option<BlobRow>> {
    let row = conn
        .query_row(
            "SELECT total_len, mtime_nanos, chunk_list FROM blobs WHERE byte_hash = ?1",
            params![byte_hash.to_tagged_bytes()],
            |r| {
                let total_len: i64 = r.get(0)?;
                let mtime_nanos: i64 = r.get(1)?;
                let chunk_list: Vec<u8> = r.get(2)?;
                Ok((total_len, mtime_nanos, chunk_list))
            },
        )
        .optional()?;
    match row {
        None => Ok(None),
        Some((total_len, mtime_nanos, chunk_list)) => Ok(Some(BlobRow {
            byte_hash: *byte_hash,
            total_len: total_len as u64,
            mtime_nanos,
            chunks: decode_chunk_list(&chunk_list)?,
        })),
    }
}

/// Resolve a label to its blob's byte hash.
pub fn resolve_label(conn: &Connection, label: &[u8]) -> Result<Option<Digest>> {
    let row: Option<Vec<u8>> = conn
        .query_row(
            "SELECT byte_hash FROM tags WHERE label = ?1",
            params![label],
            |r| r.get(0),
        )
        .optional()?;
    match row {
        None => Ok(None),
        Some(tagged) => Ok(Some(Digest::from_tagged_bytes(&tagged)?)),
    }
}

/// Look up where a chunk lives.
pub fn get_chunk_loc(conn: &Connection, hash: &Digest) -> Result<Option<(String, ChunkLoc)>> {
    let row = conn
        .query_row(
            "SELECT pack_id, payload_offset, stored_len, raw_len, compression
             FROM chunks WHERE chunk_hash = ?1",
            params![hash.to_tagged_bytes()],
            |r| {
                let pack_id: String = r.get(0)?;
                let payload_offset: i64 = r.get(1)?;
                let stored_len: i64 = r.get(2)?;
                let raw_len: i64 = r.get(3)?;
                let compression: i64 = r.get(4)?;
                Ok((pack_id, payload_offset, stored_len, raw_len, compression))
            },
        )
        .optional()?;
    match row {
        None => Ok(None),
        Some((pack_id, payload_offset, stored_len, raw_len, compression)) => Ok(Some((
            pack_id,
            ChunkLoc {
                hash: *hash,
                payload_offset: payload_offset as u64,
                stored_len: stored_len as u32,
                raw_len: raw_len as u32,
                compression: compression as u8,
            },
        ))),
    }
}

/// A canonical, sorted snapshot of the whole index — used by the rebuild test
/// to assert that reconstruction from packs yields identical query results.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IndexSnapshot {
    /// `(pack_id, byte_len)` sorted by pack_id.
    pub packs: Vec<(String, i64)>,
    /// `(chunk_hash_hex, pack_id, payload_offset, stored_len, raw_len, compression)`.
    pub chunks: Vec<(String, String, i64, i64, i64, i64)>,
    /// `(byte_hash_hex, total_len, mtime_nanos, chunk_count)`.
    pub blobs: Vec<(String, i64, i64, i64)>,
    /// `(label_hex, byte_hash_hex)`.
    pub tags: Vec<(String, String)>,
}

/// Capture a deterministic snapshot of the index for equality comparison.
pub fn snapshot(conn: &Connection) -> Result<IndexSnapshot> {
    let hexify = |b: Vec<u8>| b.iter().map(|x| format!("{x:02x}")).collect::<String>();

    let mut packs = Vec::new();
    {
        let mut stmt = conn.prepare("SELECT pack_id, byte_len FROM packs ORDER BY pack_id")?;
        let rows = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))?;
        for row in rows {
            packs.push(row?);
        }
    }
    let mut chunks = Vec::new();
    {
        let mut stmt = conn.prepare(
            "SELECT chunk_hash, pack_id, payload_offset, stored_len, raw_len, compression
             FROM chunks ORDER BY chunk_hash",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok((
                hexify(r.get::<_, Vec<u8>>(0)?),
                r.get::<_, String>(1)?,
                r.get::<_, i64>(2)?,
                r.get::<_, i64>(3)?,
                r.get::<_, i64>(4)?,
                r.get::<_, i64>(5)?,
            ))
        })?;
        for row in rows {
            chunks.push(row?);
        }
    }
    let mut blobs = Vec::new();
    {
        let mut stmt = conn.prepare(
            "SELECT byte_hash, total_len, mtime_nanos, length(chunk_list)
             FROM blobs ORDER BY byte_hash",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok((
                hexify(r.get::<_, Vec<u8>>(0)?),
                r.get::<_, i64>(1)?,
                r.get::<_, i64>(2)?,
                r.get::<_, i64>(3)?,
            ))
        })?;
        for row in rows {
            blobs.push(row?);
        }
    }
    let mut tags = Vec::new();
    {
        let mut stmt = conn.prepare("SELECT label, byte_hash FROM tags ORDER BY label")?;
        let rows = stmt.query_map([], |r| {
            Ok((
                hexify(r.get::<_, Vec<u8>>(0)?),
                hexify(r.get::<_, Vec<u8>>(1)?),
            ))
        })?;
        for row in rows {
            tags.push(row?);
        }
    }
    Ok(IndexSnapshot {
        packs,
        chunks,
        blobs,
        tags,
    })
}
