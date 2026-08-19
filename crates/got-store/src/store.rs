//! The `Store`: repository lifecycle plus ingest, materialize, and fsck.
//!
//! Durability model (see `CLAUDE.md` "Storage & durability doctrine"):
//! each ingest builds **one complete pack** in `quarantine/`, fsyncs it, and
//! atomically renames it into `packs/`. That rename is the commit barrier;
//! the manifest is updated via a `.lock`, and the SQLite index is updated
//! **last** as a pure cache. A crash can only leave a torn pack in
//! `quarantine/`, which the sweeper reclaims — no partial state is ever visible.

use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use got_core::fspath::{is_safe_component, long_path};
use got_core::{Digest, HashAlgo};
use rusqlite::Connection;

use crate::config::StoreConfig;
use crate::error::{Result, StoreError};
use crate::fsutil::{commit_lock, fsync_dir, open_lock};
use crate::pack::{scan_pack, BlobMeta, PackReader, PackWriter, ScannedRecord};
use crate::{chunker, index};

const DOT: &str = ".got";
const PACKS: &str = "packs";
const QUARANTINE: &str = "quarantine";
const INDEX_DB: &str = "index.sqlite";
const CONFIG: &str = "config";
const MANIFEST: &str = "MANIFEST";

/// An opened got repository.
pub struct Store {
    root: PathBuf, // absolute path to `.got`
    config: StoreConfig,
    conn: Connection,
}

/// Result of an [`Store::ingest`] call.
#[derive(Debug, Clone)]
pub struct IngestOutcome {
    /// Whole-content identity of the ingested data.
    pub byte_hash: Digest,
    /// The pack committed by this ingest, if any (None if fully deduplicated).
    pub pack_id: Option<String>,
    /// Bytes written to the new pack file (0 when deduplicated).
    pub new_pack_bytes: u64,
    /// Number of chunks newly stored.
    pub new_chunks: u64,
    /// Number of chunks that already existed (deduplicated).
    pub dedup_chunks: u64,
    /// Total logical length ingested.
    pub total_len: u64,
}

/// Result of [`Store::fsck`].
#[derive(Debug, Clone, Default)]
pub struct FsckReport {
    /// Packs scanned.
    pub packs: u64,
    /// Distinct chunk records seen.
    pub chunks: u64,
    /// Blob records seen.
    pub blobs: u64,
    /// Whether the index was rebuilt.
    pub rebuilt_index: bool,
}

impl Store {
    fn packs_dir(&self) -> PathBuf {
        self.root.join(PACKS)
    }
    fn quarantine_dir(&self) -> PathBuf {
        self.root.join(QUARANTINE)
    }
    fn index_path(&self) -> PathBuf {
        self.root.join(INDEX_DB)
    }
    fn manifest_path(&self) -> PathBuf {
        self.root.join(PACKS).join(MANIFEST)
    }

    /// The store's pinned configuration.
    pub fn config(&self) -> &StoreConfig {
        &self.config
    }

    /// Borrow the underlying index connection (for queries/snapshots in tests).
    pub fn index_conn(&self) -> &Connection {
        &self.conn
    }

    /// Initialize a new repository under `parent` (creating `parent/.got`).
    pub fn init(parent: &Path) -> Result<Store> {
        let parent = absolutize(parent)?;
        let root = parent.join(DOT);
        if root.exists() {
            return Err(StoreError::AlreadyExists(root));
        }
        for dir in [&root, &root.join(PACKS), &root.join(QUARANTINE)] {
            std::fs::create_dir_all(long_path(dir)).map_err(|e| StoreError::io(dir, e))?;
        }
        let config = StoreConfig::default();
        write_config(&root.join(CONFIG), &config)?;
        // Fresh, empty manifest.
        crate::fsutil::atomic_write(&root.join(PACKS).join(MANIFEST), b"")?;
        let conn = index::open(&root.join(INDEX_DB))?;
        Ok(Store { root, config, conn })
    }

    /// Open the repository rooted at `parent/.got`.
    pub fn open(parent: &Path) -> Result<Store> {
        let parent = absolutize(parent)?;
        let root = parent.join(DOT);
        if !root.is_dir() {
            return Err(StoreError::NotARepository(parent));
        }
        Self::open_dot(root)
    }

    /// Discover the repository by walking up from `start`.
    pub fn discover(start: &Path) -> Result<Store> {
        let start = absolutize(start)?;
        let mut cur: Option<&Path> = Some(&start);
        while let Some(dir) = cur {
            let candidate = dir.join(DOT);
            if candidate.is_dir() {
                return Self::open_dot(candidate);
            }
            cur = dir.parent();
        }
        Err(StoreError::NotARepository(start))
    }

    fn open_dot(root: PathBuf) -> Result<Store> {
        let config = read_config(&root.join(CONFIG))?;
        // Sweep any torn temp packs left by a crashed ingest (I2 durability).
        sweep_quarantine(&root.join(QUARANTINE))?;
        let conn = index::open(&root.join(INDEX_DB))?;
        Ok(Store { root, config, conn })
    }

    /// Ingest a file's bytes, deduplicating against existing chunks. `label` is
    /// stored as uninterpreted bytes (a tag).
    ///
    /// Streams the input — never buffers the whole file — so multi-GiB inputs
    /// ingest in bounded memory.
    pub fn ingest(&mut self, src: &Path, label: &[u8]) -> Result<IngestOutcome> {
        let algo = self.config.identity_algo()?;
        let meta_src = std::fs::metadata(long_path(src)).map_err(|e| StoreError::io(src, e))?;
        let mtime_nanos = system_time_to_nanos(meta_src.modified().ok());

        let file = std::fs::File::open(long_path(src)).map_err(|e| StoreError::io(src, e))?;

        // Build the pack in quarantine.
        let tmp = tempfile::Builder::new()
            .prefix("ingest-")
            .suffix(".gotpack")
            .tempfile_in(long_path(&self.quarantine_dir()))
            .map_err(|e| StoreError::io(self.quarantine_dir(), e))?;
        let handle = tmp
            .as_file()
            .try_clone()
            .map_err(|e| StoreError::io(tmp.path(), e))?;
        let mut pw = PackWriter::new(
            BufWriter::new(handle),
            algo,
            self.config.zstd_level,
            tmp.path().to_path_buf(),
        )?;

        let mut chunk_list: Vec<Digest> = Vec::new();
        let mut seen_new: std::collections::HashSet<Vec<u8>> = std::collections::HashSet::new();
        let mut content_hasher = algo.hasher();
        let mut total_len: u64 = 0;
        let mut new_chunks: u64 = 0;
        let mut dedup_chunks: u64 = 0;

        chunker::stream_chunks(file, &self.config, algo, |hash, bytes| {
            content_hasher.update(bytes);
            total_len += bytes.len() as u64;
            chunk_list.push(*hash);
            let key = hash.to_tagged_bytes();
            let already = seen_new.contains(&key) || index::chunk_exists(&self.conn, hash)?;
            if already {
                dedup_chunks += 1;
            } else {
                pw.write_chunk(hash, bytes)?;
                seen_new.insert(key);
                new_chunks += 1;
            }
            Ok(())
        })?;

        let byte_hash = content_hasher.finalize();
        let blob_meta = BlobMeta {
            byte_hash,
            total_len,
            mtime_nanos,
            chunks: chunk_list,
            label: label.to_vec(),
        };

        // Decide whether anything actually needs committing.
        let blob_existing = index::get_blob(&self.conn, &byte_hash)?;
        let tag_current = index::resolve_label(&self.conn, label)?;
        let nothing_new = new_chunks == 0
            && blob_existing
                .as_ref()
                .is_some_and(|b| b.mtime_nanos == mtime_nanos)
            && tag_current == Some(byte_hash);
        if nothing_new {
            // Drop temp pack; no state change.
            return Ok(IngestOutcome {
                byte_hash,
                pack_id: None,
                new_pack_bytes: 0,
                new_chunks: 0,
                dedup_chunks,
                total_len,
            });
        }

        pw.write_blob(&blob_meta)?;
        let (bufw, pack_hash, pack_len, locs) = pw.finish()?;
        drop(bufw); // flush already done in finish(); close cloned fd
                    // Single batched data fsync for the whole ingest transaction.
        tmp.as_file()
            .sync_all()
            .map_err(|e| StoreError::io(tmp.path(), e))?;

        let pack_id = format!("pack-{}.gotpack", pack_hash.to_hex());
        let dest = self.packs_dir().join(&pack_id);

        // Atomic rename into packs/. EEXIST = identical pack already committed
        // = dedup success.
        let (committed_bytes, deduped) = match tmp.persist_noclobber(long_path(&dest)) {
            Ok(_file) => {
                fsync_dir(&self.packs_dir())?;
                (pack_len, false)
            }
            Err(e) if e.error.kind() == std::io::ErrorKind::AlreadyExists => (0, true),
            Err(e) => return Err(StoreError::io(&dest, e.error)),
        };
        let _ = deduped;

        // Update the manifest (.lock + atomic rename).
        self.append_manifest(&pack_id)?;

        // Update the SQLite index LAST, in one transaction.
        let tx = self.conn.transaction()?;
        index::insert_pack(&tx, &pack_id, pack_len)?;
        for loc in &locs {
            index::insert_chunk(&tx, loc, &pack_id)?;
        }
        index::upsert_blob(&tx, &blob_meta)?;
        index::upsert_tag(&tx, label, &byte_hash)?;
        tx.commit()?;

        Ok(IngestOutcome {
            byte_hash,
            pack_id: Some(pack_id),
            new_pack_bytes: committed_bytes,
            new_chunks,
            dedup_chunks,
            total_len,
        })
    }

    /// Materialize a blob (by byte hash or label) into `out_dir`, verifying the
    /// reconstructed bytes against the stored `byte_hash` before publishing.
    /// Preserves the source mtime. Performs **no** content transformation (I2).
    pub fn materialize(&self, target: &str, out_dir: &Path) -> Result<PathBuf> {
        // Resolve target → (byte_hash, output filename).
        let (byte_hash, filename) = self.resolve_target(target)?;
        let blob = index::get_blob(&self.conn, &byte_hash)?
            .ok_or_else(|| StoreError::NotFound(byte_hash.to_prefixed_hex()))?;

        // Refuse anything that isn't a single safe component.
        if !is_safe_component(&filename) {
            return Err(StoreError::UnsafeOutputPath(filename));
        }
        std::fs::create_dir_all(long_path(out_dir)).map_err(|e| StoreError::io(out_dir, e))?;
        let staging = absolutize(out_dir)?;
        let final_path = staging.join(&filename);
        // Defense in depth: the resolved parent must be the staging dir itself.
        if final_path.parent() != Some(staging.as_path()) {
            return Err(StoreError::UnsafeOutputPath(
                final_path.display().to_string(),
            ));
        }

        let algo = byte_hash.algo();
        let tmp = tempfile::Builder::new()
            .prefix(".materialize-")
            .tempfile_in(long_path(&staging))
            .map_err(|e| StoreError::io(&staging, e))?;
        let handle = tmp
            .as_file()
            .try_clone()
            .map_err(|e| StoreError::io(tmp.path(), e))?;
        let mut out = BufWriter::new(handle);
        let mut verify = algo.hasher();
        let mut written: u64 = 0;

        // Cache open pack readers across chunks.
        let mut readers: std::collections::HashMap<String, PackReader> =
            std::collections::HashMap::new();
        for chunk_hash in &blob.chunks {
            let (pack_id, loc) =
                index::get_chunk_loc(&self.conn, chunk_hash)?.ok_or_else(|| {
                    StoreError::NotFound(format!("chunk {}", chunk_hash.to_prefixed_hex()))
                })?;
            let reader = match readers.get_mut(&pack_id) {
                Some(r) => r,
                None => {
                    let r = PackReader::open(&self.packs_dir().join(&pack_id))?;
                    readers.entry(pack_id.clone()).or_insert(r)
                }
            };
            let raw = reader.read_chunk(&loc)?;
            out.write_all(&raw)
                .map_err(|e| StoreError::io(tmp.path(), e))?;
            verify.update(&raw);
            written += raw.len() as u64;
        }
        out.flush().map_err(|e| StoreError::io(tmp.path(), e))?;
        drop(out);

        // Mandatory post-write fidelity verification (I2). Nothing is exposed
        // outside the staging temp until this passes.
        let got = verify.finalize();
        if got != byte_hash || written != blob.total_len {
            return Err(StoreError::FidelityMismatch {
                what: target.to_string(),
                expected: byte_hash.to_prefixed_hex(),
                actual: got.to_prefixed_hex(),
            });
        }

        // Preserve mtime, then atomically publish within the staging dir.
        if let Some(t) = nanos_to_system_time(blob.mtime_nanos) {
            let _ = tmp.as_file().set_modified(t);
        }
        tmp.as_file()
            .sync_all()
            .map_err(|e| StoreError::io(tmp.path(), e))?;
        if final_path.exists() {
            std::fs::remove_file(long_path(&final_path))
                .map_err(|e| StoreError::io(&final_path, e))?;
        }
        tmp.persist_noclobber(long_path(&final_path))
            .map_err(|e| StoreError::io(&final_path, e.error))?;
        fsync_dir(&staging)?;
        Ok(final_path)
    }

    /// Verify all packs and, when `rebuild_index` is set, reconstruct the
    /// entire SQLite index from packs alone.
    pub fn fsck(&mut self, rebuild_index: bool) -> Result<FsckReport> {
        sweep_quarantine(&self.quarantine_dir())?;

        let mut pack_files: Vec<PathBuf> = Vec::new();
        for entry in walkdir::WalkDir::new(long_path(&self.packs_dir()))
            .min_depth(1)
            .max_depth(1)
        {
            let entry = entry.map_err(|e| {
                StoreError::IoBare(
                    e.into_io_error()
                        .unwrap_or_else(|| std::io::Error::other("walkdir error")),
                )
            })?;
            let path = entry.path().to_path_buf();
            if path.extension().and_then(|s| s.to_str()) == Some("gotpack") {
                pack_files.push(path);
            }
        }
        pack_files.sort();

        let mut report = FsckReport::default();
        // (pack_id, byte_len, records)
        let mut scanned: Vec<(String, u64, Vec<ScannedRecord>)> = Vec::new();
        for path in &pack_files {
            let pack_id = path
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or_default()
                .to_string();
            let byte_len = std::fs::metadata(long_path(path))
                .map_err(|e| StoreError::io(path, e))?
                .len();
            let records = scan_pack(path, true)?; // verify chunk hashes
            report.packs += 1;
            for r in &records {
                match r {
                    ScannedRecord::Chunk(_) => report.chunks += 1,
                    ScannedRecord::Blob(_) => report.blobs += 1,
                }
            }
            scanned.push((pack_id, byte_len, records));
        }

        if rebuild_index {
            let fresh = index::open_fresh(&self.index_path())?;
            {
                let tx = fresh.unchecked_transaction()?;
                // packs first (FK), then chunks, then blobs, then tags.
                for (pack_id, byte_len, _) in &scanned {
                    index::insert_pack(&tx, pack_id, *byte_len)?;
                }
                for (pack_id, _, records) in &scanned {
                    for r in records {
                        if let ScannedRecord::Chunk(loc) = r {
                            index::insert_chunk(&tx, loc, pack_id)?;
                        }
                    }
                }
                for (_, _, records) in &scanned {
                    for r in records {
                        if let ScannedRecord::Blob(meta) = r {
                            index::upsert_blob(&tx, meta)?;
                            if !meta.label.is_empty() {
                                index::upsert_tag(&tx, &meta.label, &meta.byte_hash)?;
                            }
                        }
                    }
                }
                tx.commit()?;
            }
            self.conn = fresh;
            // Rewrite the manifest to match the packs actually on disk.
            let mut body = String::new();
            for (pack_id, _, _) in &scanned {
                body.push_str(pack_id);
                body.push('\n');
            }
            crate::fsutil::atomic_write(&self.manifest_path(), body.as_bytes())?;
            report.rebuilt_index = true;
        }

        Ok(report)
    }

    // -----------------------------------------------------------------------
    // Object store: content-addressed immutable objects (prolly tree nodes,
    // commits, ledger blocks). Objects are stored as single chunks in a pack —
    // durable and recoverable like any content, deduplicated by hash. Used by
    // the M2 model layer.
    // -----------------------------------------------------------------------

    /// Store a batch of objects in a single pack, returning each object's
    /// content address (in input order). Objects already present deduplicate;
    /// if none are new, no pack is written.
    pub fn put_objects(&mut self, objects: &[Vec<u8>]) -> Result<Vec<Digest>> {
        let algo = self.config.identity_algo()?;
        let hashes: Vec<Digest> = objects.iter().map(|o| algo.hash(o)).collect();

        let tmp = tempfile::Builder::new()
            .prefix("objects-")
            .suffix(".gotpack")
            .tempfile_in(long_path(&self.quarantine_dir()))
            .map_err(|e| StoreError::io(self.quarantine_dir(), e))?;
        let handle = tmp
            .as_file()
            .try_clone()
            .map_err(|e| StoreError::io(tmp.path(), e))?;
        let mut pw = PackWriter::new(
            BufWriter::new(handle),
            algo,
            self.config.zstd_level,
            tmp.path().to_path_buf(),
        )?;

        let mut seen: std::collections::HashSet<Vec<u8>> = std::collections::HashSet::new();
        let mut any_new = false;
        for (obj, h) in objects.iter().zip(&hashes) {
            let key = h.to_tagged_bytes();
            if seen.contains(&key) || index::chunk_exists(&self.conn, h)? {
                continue;
            }
            pw.write_chunk(h, obj)?;
            seen.insert(key);
            any_new = true;
        }
        if !any_new {
            return Ok(hashes); // fully deduplicated — no pack
        }

        let (bufw, pack_hash, pack_len, locs) = pw.finish()?;
        drop(bufw);
        tmp.as_file()
            .sync_all()
            .map_err(|e| StoreError::io(tmp.path(), e))?;

        let pack_id = format!("pack-{}.gotpack", pack_hash.to_hex());
        let dest = self.packs_dir().join(&pack_id);
        match tmp.persist_noclobber(long_path(&dest)) {
            Ok(_) => fsync_dir(&self.packs_dir())?,
            Err(e) if e.error.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(StoreError::io(&dest, e.error)),
        }
        self.append_manifest(&pack_id)?;

        let tx = self.conn.transaction()?;
        index::insert_pack(&tx, &pack_id, pack_len)?;
        for loc in &locs {
            index::insert_chunk(&tx, loc, &pack_id)?;
        }
        tx.commit()?;
        Ok(hashes)
    }

    /// Store a single object, returning its content address.
    pub fn put_object(&mut self, object: &[u8]) -> Result<Digest> {
        Ok(self.put_objects(&[object.to_vec()])?[0])
    }

    /// Fetch an object by its content address.
    pub fn get_object(&self, hash: &Digest) -> Result<Vec<u8>> {
        let (pack_id, loc) = index::get_chunk_loc(&self.conn, hash)?
            .ok_or_else(|| StoreError::NotFound(hash.to_prefixed_hex()))?;
        let mut reader = PackReader::open(&self.packs_dir().join(&pack_id))?;
        reader.read_chunk(&loc)
    }

    /// Whether an object with this address is stored.
    pub fn has_object(&self, hash: &Digest) -> Result<bool> {
        index::chunk_exists(&self.conn, hash)
    }

    /// Count of distinct stored objects/chunks (used by the structural-sharing
    /// test to measure store growth between versions).
    pub fn object_count(&self) -> Result<u64> {
        index::chunk_count(&self.conn)
    }

    // -----------------------------------------------------------------------
    // Refs: durable, mutable name → object pointers (HEAD, ledger head, …).
    // Names are uninterpreted bytes (reftable rule). Written with the atomic
    // protocol; authoritative durable state, not a recomputable cache. (Full
    // reftable geometric compaction is deferred to M4 lineage; M2 rewrites the
    // small ref set atomically.)
    // -----------------------------------------------------------------------

    fn refs_path(&self) -> PathBuf {
        self.root.join("refs")
    }

    fn read_refs(&self) -> Result<std::collections::BTreeMap<Vec<u8>, Vec<u8>>> {
        match std::fs::read(long_path(&self.refs_path())) {
            Ok(bytes) if !bytes.is_empty() => ciborium::from_reader(&bytes[..])
                .map_err(|e| StoreError::Encoding(format!("refs decode: {e}"))),
            Ok(_) => Ok(std::collections::BTreeMap::new()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                Ok(std::collections::BTreeMap::new())
            }
            Err(e) => Err(StoreError::io(self.refs_path(), e)),
        }
    }

    /// Set a ref to point at `target`.
    pub fn set_ref(&mut self, name: &[u8], target: &Digest) -> Result<()> {
        let mut refs = self.read_refs()?;
        refs.insert(name.to_vec(), target.to_tagged_bytes());
        let mut buf = Vec::new();
        ciborium::into_writer(&refs, &mut buf)
            .map_err(|e| StoreError::Encoding(format!("refs encode: {e}")))?;
        crate::fsutil::atomic_write(&self.refs_path(), &buf)
    }

    /// Resolve a ref.
    pub fn get_ref(&self, name: &[u8]) -> Result<Option<Digest>> {
        match self.read_refs()?.get(name) {
            Some(t) => Ok(Some(Digest::from_tagged_bytes(t)?)),
            None => Ok(None),
        }
    }

    /// List all refs.
    pub fn list_refs(&self) -> Result<Vec<(Vec<u8>, Digest)>> {
        self.read_refs()?
            .into_iter()
            .map(|(k, v)| Ok((k, Digest::from_tagged_bytes(&v)?)))
            .collect()
    }

    fn resolve_target(&self, target: &str) -> Result<(Digest, String)> {
        // 1) explicit "<algo>:<hex>"
        if let Ok(d) = Digest::from_prefixed_hex(target) {
            return Ok((d, hash_filename(&d)));
        }
        // 2) bare 64-hex → sha256
        if target.len() == 64 && target.bytes().all(|b| b.is_ascii_hexdigit()) {
            if let Ok(d) = Digest::from_prefixed_hex(&format!("sha256:{target}")) {
                return Ok((d, hash_filename(&d)));
            }
        }
        // 3) otherwise a label
        if let Some(d) = index::resolve_label(&self.conn, target.as_bytes())? {
            let name = if is_safe_component(target) {
                target.to_string()
            } else {
                hash_filename(&d)
            };
            return Ok((d, name));
        }
        Err(StoreError::NotFound(target.to_string()))
    }

    fn append_manifest(&self, pack_id: &str) -> Result<()> {
        let manifest = self.manifest_path();
        let mut current = std::fs::read_to_string(long_path(&manifest)).unwrap_or_default();
        if current.lines().any(|l| l == pack_id) {
            return Ok(()); // already recorded (dedup path)
        }
        if !current.is_empty() && !current.ends_with('\n') {
            current.push('\n');
        }
        current.push_str(pack_id);
        current.push('\n');

        let lock = manifest.with_extension("lock");
        // Best-effort clear of a stale lock (single-writer in M1).
        if lock.exists() {
            let _ = std::fs::remove_file(long_path(&lock));
        }
        let mut f = open_lock(&lock)?;
        f.write_all(current.as_bytes())
            .map_err(|e| StoreError::io(&lock, e))?;
        commit_lock(f, &lock, &manifest)?;
        Ok(())
    }
}

fn hash_filename(d: &Digest) -> String {
    // ':' is illegal in Windows filenames — use '-'.
    format!("{}-{}", d.algo(), d.to_hex())
}

fn absolutize(p: &Path) -> Result<PathBuf> {
    if p.is_absolute() {
        Ok(normalize(p))
    } else {
        let cwd = std::env::current_dir().map_err(StoreError::IoBare)?;
        Ok(normalize(&cwd.join(p)))
    }
}

/// Lexically normalize a path (resolve `.`/`..`) without touching the FS, so we
/// can reason about containment without requiring the path to exist.
fn normalize(p: &Path) -> PathBuf {
    use std::path::Component;
    let mut out = PathBuf::new();
    for comp in p.components() {
        match comp {
            Component::ParentDir => {
                out.pop();
            }
            Component::CurDir => {}
            other => out.push(other.as_os_str()),
        }
    }
    out
}

fn sweep_quarantine(dir: &Path) -> Result<()> {
    if !dir.is_dir() {
        return Ok(());
    }
    for entry in std::fs::read_dir(long_path(dir)).map_err(|e| StoreError::io(dir, e))? {
        let entry = entry.map_err(|e| StoreError::io(dir, e))?;
        let path = entry.path();
        if path.is_file() {
            // Torn/abandoned ingest temp — reclaim it.
            let _ = std::fs::remove_file(long_path(&path));
        }
    }
    Ok(())
}

fn write_config(path: &Path, cfg: &StoreConfig) -> Result<()> {
    let mut bytes = Vec::new();
    ciborium::into_writer(cfg, &mut bytes)
        .map_err(|e| StoreError::Config(format!("encode: {e}")))?;
    crate::fsutil::atomic_write(path, &bytes)
}

fn read_config(path: &Path) -> Result<StoreConfig> {
    let bytes = std::fs::read(long_path(path)).map_err(|e| StoreError::io(path, e))?;
    let cfg: StoreConfig = ciborium::from_reader(&bytes[..])
        .map_err(|e| StoreError::Config(format!("decode: {e}")))?;
    if cfg.format_version != crate::config::CONFIG_FORMAT_VERSION {
        return Err(StoreError::Config(format!(
            "unsupported config format version {}",
            cfg.format_version
        )));
    }
    // Validate the pinned algorithm resolves.
    let _ = HashAlgo::from_algorithm_id(cfg.identity_algo_id)
        .map_err(|e| StoreError::Config(e.to_string()))?;
    Ok(cfg)
}

fn system_time_to_nanos(t: Option<SystemTime>) -> i64 {
    match t.and_then(|t| t.duration_since(UNIX_EPOCH).ok()) {
        Some(d) => i64::try_from(d.as_nanos()).unwrap_or(i64::MAX),
        None => 0,
    }
}

fn nanos_to_system_time(nanos: i64) -> Option<SystemTime> {
    if nanos < 0 {
        return None;
    }
    UNIX_EPOCH.checked_add(Duration::from_nanos(nanos as u64))
}
