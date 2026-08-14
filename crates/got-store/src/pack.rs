//! Append-only pack file format.
//!
//! A pack is a self-describing sequence of records that carries **all** the
//! truth of the store — enough that `fsck --rebuild-index` can reconstruct the
//! entire SQLite cache by scanning packs alone (see `CLAUDE.md`: "Packs are
//! truth; SQLite is a recomputable cache").
//!
//! ```text
//! ┌────────────────────────────┐
//! │ magic "GOTPACK\0" (8)       │
//! │ format_version u32-le       │
//! ├────────────────────────────┤
//! │ record*                     │   type u8 = 1 (chunk) | 2 (blob)
//! └────────────────────────────┘
//!
//! chunk record: type=1 | hash(tagged, u8-len-prefixed) | raw_len u32
//!               | compression u8 (0=raw,1=zstd) | stored_len u32 | payload…
//! blob  record: type=2 | byte_hash(tagged) | total_len u64 | mtime_nanos i64
//!               | chunk_count u32 | chunk_hash(tagged)* | label_len u32 | label…
//! ```
//!
//! A committed pack is always internally complete: it is written in full to a
//! quarantine temp file, fsynced, then atomically renamed into `packs/`. A torn
//! write can only ever exist in quarantine, where it is swept — so a sequential
//! parse to EOF of a *committed* pack never sees a partial trailing record.

use std::io::{BufReader, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use got_core::fspath::long_path;
use got_core::{Digest, HashAlgo};

use crate::error::{Result, StoreError};
use crate::fsutil::HashingWriter;

const MAGIC: &[u8; 8] = b"GOTPACK\0";
const FORMAT_VERSION: u32 = 1;
const HEADER_LEN: u64 = 8 + 4;

const REC_CHUNK: u8 = 1;
const REC_BLOB: u8 = 2;

/// No compression flag for a chunk payload.
pub const COMPRESSION_NONE: u8 = 0;
/// zstd compression flag for a chunk payload.
pub const COMPRESSION_ZSTD: u8 = 1;

/// Where a chunk's payload lives inside a pack, and how to decode it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChunkLoc {
    /// Identity hash of the (uncompressed) chunk.
    pub hash: Digest,
    /// Absolute byte offset of the payload within the pack file.
    pub payload_offset: u64,
    /// Number of stored (possibly compressed) payload bytes.
    pub stored_len: u32,
    /// Number of raw (uncompressed) bytes.
    pub raw_len: u32,
    /// Compression flag ([`COMPRESSION_NONE`] or [`COMPRESSION_ZSTD`]).
    pub compression: u8,
}

/// Metadata for a blob: an ordered chunk list plus a whole-content identity.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlobMeta {
    /// SHA-256 over the entire logical content.
    pub byte_hash: Digest,
    /// Total logical length in bytes.
    pub total_len: u64,
    /// Source modification time, nanoseconds since the Unix epoch.
    pub mtime_nanos: i64,
    /// Ordered list of chunk identity hashes.
    pub chunks: Vec<Digest>,
    /// Uninterpreted label bytes (reftable rule: never a filesystem path).
    pub label: Vec<u8>,
}

/// A record recovered by [`scan_pack`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ScannedRecord {
    /// A chunk and where its payload sits.
    Chunk(ChunkLoc),
    /// A blob and its ordered chunk list.
    Blob(BlobMeta),
}

fn write_all<W: Write>(w: &mut W, buf: &[u8], path: &Path) -> Result<()> {
    w.write_all(buf).map_err(|e| StoreError::io(path, e))
}

fn write_tagged<W: Write>(w: &mut W, d: &Digest, path: &Path) -> Result<()> {
    let tagged = d.to_tagged_bytes();
    debug_assert!(tagged.len() <= u8::MAX as usize);
    write_all(w, &[tagged.len() as u8], path)?;
    write_all(w, &tagged, path)
}

/// Streaming writer for a single pack. Tracks payload offsets and the pack's
/// own content hash in one pass (via [`HashingWriter`]).
pub struct PackWriter<W: Write> {
    w: HashingWriter<W>,
    zstd_level: i32,
    tmp_path: PathBuf,
    locs: Vec<ChunkLoc>,
}

impl<W: Write> PackWriter<W> {
    /// Start a pack, writing the header. `tmp_path` is only used for error
    /// messages. Pack bytes are hashed with `algo` (the pack's name).
    pub fn new(inner: W, algo: HashAlgo, zstd_level: i32, tmp_path: PathBuf) -> Result<Self> {
        let mut w = HashingWriter::new(inner, algo);
        write_all(&mut w, MAGIC, &tmp_path)?;
        write_all(&mut w, &FORMAT_VERSION.to_le_bytes(), &tmp_path)?;
        Ok(PackWriter {
            w,
            zstd_level,
            tmp_path,
            locs: Vec::new(),
        })
    }

    /// Append a chunk record, compressing the payload when that shrinks it.
    /// Records the payload offset for the index.
    pub fn write_chunk(&mut self, hash: &Digest, raw: &[u8]) -> Result<()> {
        let raw_len = u32::try_from(raw.len())
            .map_err(|_| StoreError::Encoding("chunk exceeds u32 length".into()))?;

        let compressed = zstd::bulk::compress(raw, self.zstd_level)
            .map_err(|e| StoreError::Encoding(format!("zstd: {e}")))?;
        let (compression, payload): (u8, &[u8]) = if compressed.len() < raw.len() {
            (COMPRESSION_ZSTD, &compressed)
        } else {
            (COMPRESSION_NONE, raw)
        };
        let stored_len = payload.len() as u32; // <= raw_len when compressed, else == raw_len

        let p = self.tmp_path.clone();
        write_all(&mut self.w, &[REC_CHUNK], &p)?;
        write_tagged(&mut self.w, hash, &p)?;
        write_all(&mut self.w, &raw_len.to_le_bytes(), &p)?;
        write_all(&mut self.w, &[compression], &p)?;
        write_all(&mut self.w, &stored_len.to_le_bytes(), &p)?;
        let payload_offset = self.w.count();
        write_all(&mut self.w, payload, &p)?;

        self.locs.push(ChunkLoc {
            hash: *hash,
            payload_offset,
            stored_len,
            raw_len,
            compression,
        });
        Ok(())
    }

    /// Append the blob record that ties the ordered chunk list to a whole-
    /// content identity.
    pub fn write_blob(&mut self, meta: &BlobMeta) -> Result<()> {
        let p = self.tmp_path.clone();
        write_all(&mut self.w, &[REC_BLOB], &p)?;
        write_tagged(&mut self.w, &meta.byte_hash, &p)?;
        write_all(&mut self.w, &meta.total_len.to_le_bytes(), &p)?;
        write_all(&mut self.w, &meta.mtime_nanos.to_le_bytes(), &p)?;
        let count = u32::try_from(meta.chunks.len())
            .map_err(|_| StoreError::Encoding("too many chunks in blob".into()))?;
        write_all(&mut self.w, &count.to_le_bytes(), &p)?;
        for c in &meta.chunks {
            write_tagged(&mut self.w, c, &p)?;
        }
        let label_len = u32::try_from(meta.label.len())
            .map_err(|_| StoreError::Encoding("label too long".into()))?;
        write_all(&mut self.w, &label_len.to_le_bytes(), &p)?;
        write_all(&mut self.w, &meta.label, &p)?;
        Ok(())
    }

    /// Finish the pack: flush, and return the inner writer, the pack's content
    /// hash (its name), the total length, and the recorded chunk locations.
    pub fn finish(mut self) -> Result<(W, Digest, u64, Vec<ChunkLoc>)> {
        self.w
            .flush()
            .map_err(|e| StoreError::io(&self.tmp_path, e))?;
        let len = self.w.count();
        let (inner, hash) = self.w.finalize();
        Ok((inner, hash, len, self.locs))
    }
}

/// Read a single chunk's raw bytes from a pack, decompressing as needed.
pub struct PackReader {
    file: std::fs::File,
    path: PathBuf,
}

impl PackReader {
    /// Open a pack for random-access reads.
    pub fn open(path: &Path) -> Result<Self> {
        let file = std::fs::File::open(long_path(path)).map_err(|e| StoreError::io(path, e))?;
        Ok(PackReader {
            file,
            path: path.to_path_buf(),
        })
    }

    /// Read and decode the chunk at `loc`, returning raw (uncompressed) bytes.
    pub fn read_chunk(&mut self, loc: &ChunkLoc) -> Result<Vec<u8>> {
        self.file
            .seek(SeekFrom::Start(loc.payload_offset))
            .map_err(|e| StoreError::io(&self.path, e))?;
        let mut stored = vec![0u8; loc.stored_len as usize];
        self.file
            .read_exact(&mut stored)
            .map_err(|e| StoreError::io(&self.path, e))?;
        match loc.compression {
            COMPRESSION_NONE => Ok(stored),
            COMPRESSION_ZSTD => {
                let raw = zstd::bulk::decompress(&stored, loc.raw_len as usize)
                    .map_err(|e| StoreError::Encoding(format!("zstd decompress: {e}")))?;
                Ok(raw)
            }
            other => Err(StoreError::CorruptPack {
                pack: self.path.display().to_string(),
                reason: format!("unknown compression flag {other}"),
            }),
        }
    }
}

struct CountingReader<R: Read> {
    inner: R,
    count: u64,
}
impl<R: Read> Read for CountingReader<R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = self.inner.read(buf)?;
        self.count += n as u64;
        Ok(n)
    }
}

fn corrupt(path: &Path, reason: impl Into<String>) -> StoreError {
    StoreError::CorruptPack {
        pack: path.display().to_string(),
        reason: reason.into(),
    }
}

fn read_exact_c<R: Read>(r: &mut CountingReader<R>, buf: &mut [u8], path: &Path) -> Result<()> {
    r.read_exact(buf).map_err(|e| StoreError::io(path, e))
}

fn read_tagged<R: Read>(r: &mut CountingReader<R>, path: &Path) -> Result<Digest> {
    let mut len = [0u8; 1];
    read_exact_c(r, &mut len, path)?;
    let mut tagged = vec![0u8; len[0] as usize];
    read_exact_c(r, &mut tagged, path)?;
    Digest::from_tagged_bytes(&tagged).map_err(StoreError::from)
}

/// Sequentially parse every record in a pack, recovering chunk locations and
/// blob metadata. When `verify_chunks` is set, each chunk payload is decoded
/// and re-hashed against its recorded identity (a full integrity pass).
pub fn scan_pack(path: &Path, verify_chunks: bool) -> Result<Vec<ScannedRecord>> {
    let file = std::fs::File::open(long_path(path)).map_err(|e| StoreError::io(path, e))?;
    let mut r = CountingReader {
        inner: BufReader::new(file),
        count: 0,
    };

    let mut header = [0u8; HEADER_LEN as usize];
    read_exact_c(&mut r, &mut header, path)?;
    if &header[..8] != MAGIC {
        return Err(corrupt(path, "bad magic"));
    }
    let version = u32::from_le_bytes([header[8], header[9], header[10], header[11]]);
    if version != FORMAT_VERSION {
        return Err(corrupt(
            path,
            format!("unsupported format version {version}"),
        ));
    }

    let mut out = Vec::new();
    loop {
        let mut ty = [0u8; 1];
        match r.read(&mut ty) {
            Ok(0) => break, // clean EOF
            Ok(_) => {}
            Err(e) => return Err(StoreError::io(path, e)),
        }
        match ty[0] {
            REC_CHUNK => {
                let hash = read_tagged(&mut r, path)?;
                let mut u32buf = [0u8; 4];
                read_exact_c(&mut r, &mut u32buf, path)?;
                let raw_len = u32::from_le_bytes(u32buf);
                let mut cflag = [0u8; 1];
                read_exact_c(&mut r, &mut cflag, path)?;
                read_exact_c(&mut r, &mut u32buf, path)?;
                let stored_len = u32::from_le_bytes(u32buf);
                let payload_offset = r.count;
                let mut payload = vec![0u8; stored_len as usize];
                read_exact_c(&mut r, &mut payload, path)?;

                if verify_chunks {
                    let raw = match cflag[0] {
                        COMPRESSION_NONE => payload,
                        COMPRESSION_ZSTD => zstd::bulk::decompress(&payload, raw_len as usize)
                            .map_err(|e| corrupt(path, format!("zstd: {e}")))?,
                        other => return Err(corrupt(path, format!("bad compression {other}"))),
                    };
                    if raw.len() != raw_len as usize {
                        return Err(corrupt(path, "raw length mismatch"));
                    }
                    let got = hash.algo().hash(&raw);
                    if got != hash {
                        return Err(corrupt(
                            path,
                            format!("chunk hash mismatch: stored {hash}, computed {got}"),
                        ));
                    }
                }

                out.push(ScannedRecord::Chunk(ChunkLoc {
                    hash,
                    payload_offset,
                    stored_len,
                    raw_len,
                    compression: cflag[0],
                }));
            }
            REC_BLOB => {
                let byte_hash = read_tagged(&mut r, path)?;
                let mut u64buf = [0u8; 8];
                read_exact_c(&mut r, &mut u64buf, path)?;
                let total_len = u64::from_le_bytes(u64buf);
                let mut i64buf = [0u8; 8];
                read_exact_c(&mut r, &mut i64buf, path)?;
                let mtime_nanos = i64::from_le_bytes(i64buf);
                let mut u32buf = [0u8; 4];
                read_exact_c(&mut r, &mut u32buf, path)?;
                let chunk_count = u32::from_le_bytes(u32buf);
                let mut chunks = Vec::with_capacity(chunk_count as usize);
                for _ in 0..chunk_count {
                    chunks.push(read_tagged(&mut r, path)?);
                }
                read_exact_c(&mut r, &mut u32buf, path)?;
                let label_len = u32::from_le_bytes(u32buf);
                let mut label = vec![0u8; label_len as usize];
                read_exact_c(&mut r, &mut label, path)?;
                out.push(ScannedRecord::Blob(BlobMeta {
                    byte_hash,
                    total_len,
                    mtime_nanos,
                    chunks,
                    label,
                }));
            }
            other => return Err(corrupt(path, format!("unknown record type {other}"))),
        }
    }
    Ok(out)
}

/// The fixed pack header length (magic + version), exposed for tests.
pub const fn header_len() -> u64 {
    HEADER_LEN
}
