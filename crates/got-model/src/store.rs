//! Content-addressed chunk store used by the Prolly tree and the ledger.
//!
//! M1 will persist chunks in append-only packs. M2 hides that behind
//! [`ChunkStore`] so the tree backend is swappable. Two implementations ship
//! now: an in-memory store (tests, structural sharing) and a file-backed store
//! that uses the atomic write protocol from ADR-0002.

use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};

use got_core::{Digest, HashAlgo};

use crate::error::ModelError;

/// Content-addressed byte store. Implementations must be cheap to clone and
/// must share the underlying map so two trees can structurally share nodes.
pub trait ChunkStore: Clone {
    /// Store `data` under its SHA-256 identity hash. Storing the same bytes
    /// twice is dedup success, not an error.
    fn put(&self, data: &[u8]) -> Result<Digest, ModelError>;

    /// Fetch previously stored bytes.
    fn get(&self, digest: &Digest) -> Result<Option<Vec<u8>>, ModelError>;

    /// Number of distinct chunks currently held.
    fn len(&self) -> Result<usize, ModelError>;

    /// Whether the store is empty.
    fn is_empty(&self) -> Result<bool, ModelError> {
        Ok(self.len()? == 0)
    }
}

/// Shared in-memory chunk map. Cloning shares the same `Arc`.
#[derive(Clone, Default)]
pub struct MemoryChunkStore {
    inner: Arc<RwLock<HashMap<Digest, Vec<u8>>>>,
}

impl MemoryChunkStore {
    /// Empty store.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }
}

impl ChunkStore for MemoryChunkStore {
    fn put(&self, data: &[u8]) -> Result<Digest, ModelError> {
        let digest = HashAlgo::Sha256.hash(data);
        let mut map = self
            .inner
            .write()
            .map_err(|e| ModelError::Store(e.to_string()))?;
        map.entry(digest).or_insert_with(|| data.to_vec());
        Ok(digest)
    }

    fn get(&self, digest: &Digest) -> Result<Option<Vec<u8>>, ModelError> {
        let map = self
            .inner
            .read()
            .map_err(|e| ModelError::Store(e.to_string()))?;
        Ok(map.get(digest).cloned())
    }

    fn len(&self) -> Result<usize, ModelError> {
        let map = self
            .inner
            .read()
            .map_err(|e| ModelError::Store(e.to_string()))?;
        Ok(map.len())
    }
}

/// File-backed chunk store. Layout: `root/ab/cd/<rest>` where the hex is the
/// raw SHA-256 digest. Asset identity is never a path (ADR-0002).
#[derive(Clone, Debug)]
pub struct FileChunkStore {
    root: PathBuf,
}

impl FileChunkStore {
    /// Open (creating) a directory to hold chunks.
    pub fn open(root: impl Into<PathBuf>) -> Result<Self, ModelError> {
        let root = native_path(&root.into());
        fs::create_dir_all(&root)?;
        Ok(FileChunkStore { root })
    }

    fn path_for(&self, digest: &Digest) -> PathBuf {
        let hex = digest.to_hex();
        // fan-out: objects/ab/cd/<64-hex>
        let mut p = self.root.clone();
        p.push(&hex[0..2]);
        p.push(&hex[2..4]);
        p.push(&hex);
        p
    }
}

impl ChunkStore for FileChunkStore {
    fn put(&self, data: &[u8]) -> Result<Digest, ModelError> {
        let digest = HashAlgo::Sha256.hash(data);
        let path = self.path_for(&digest);
        if path.exists() {
            // EEXIST on a content-addressed name = dedup success (ADR-0002).
            return Ok(digest);
        }
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let tmp = path.with_extension("tmp");
        {
            let mut f = File::create(&tmp)?;
            f.write_all(data)?;
            f.sync_all()?;
        }
        match fs::rename(&tmp, &path) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                let _ = fs::remove_file(&tmp);
            }
            Err(e) => return Err(e.into()),
        }
        if let Some(parent) = path.parent() {
            sync_dir(parent)?;
        }
        Ok(digest)
    }

    fn get(&self, digest: &Digest) -> Result<Option<Vec<u8>>, ModelError> {
        let path = self.path_for(digest);
        match File::open(&path) {
            Ok(mut f) => {
                let mut buf = Vec::new();
                f.read_to_end(&mut buf)?;
                Ok(Some(buf))
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e.into()),
        }
    }

    fn len(&self) -> Result<usize, ModelError> {
        let mut n = 0usize;
        if !self.root.exists() {
            return Ok(0);
        }
        for l1 in fs::read_dir(&self.root)? {
            let l1 = l1?;
            if !l1.file_type()?.is_dir() {
                continue;
            }
            for l2 in fs::read_dir(l1.path())? {
                let l2 = l2?;
                if !l2.file_type()?.is_dir() {
                    continue;
                }
                for obj in fs::read_dir(l2.path())? {
                    let obj = obj?;
                    if obj.file_type()?.is_file()
                        && obj.path().extension().and_then(|e| e.to_str()) != Some("tmp")
                    {
                        n += 1;
                    }
                }
            }
        }
        Ok(n)
    }
}

/// Prefix Windows paths with `\\?\` so long paths work. No-op elsewhere.
pub fn native_path(p: &Path) -> PathBuf {
    #[cfg(windows)]
    {
        let s = p.to_string_lossy();
        if s.starts_with(r"\\?\") || s.starts_with(r"\\.\") {
            return p.to_path_buf();
        }
        if s.starts_with(r"\\") {
            // UNC → \\?\UNC\server\share\...
            let rest = s.trim_start_matches('\\');
            return PathBuf::from(format!(r"\\?\UNC\{rest}"));
        }
        PathBuf::from(format!(r"\\?\{s}"))
    }
    #[cfg(not(windows))]
    {
        p.to_path_buf()
    }
}

/// Reject Windows reserved device names in any *derived* path component.
pub fn is_reserved_device_name(name: &str) -> bool {
    let stem = name
        .split('.')
        .next()
        .unwrap_or(name)
        .trim_end_matches([' ', '.']);
    matches!(
        stem.to_ascii_uppercase().as_str(),
        "CON"
            | "PRN"
            | "AUX"
            | "NUL"
            | "COM1"
            | "COM2"
            | "COM3"
            | "COM4"
            | "COM5"
            | "COM6"
            | "COM7"
            | "COM8"
            | "COM9"
            | "LPT1"
            | "LPT2"
            | "LPT3"
            | "LPT4"
            | "LPT5"
            | "LPT6"
            | "LPT7"
            | "LPT8"
            | "LPT9"
    )
}

fn sync_dir(dir: &Path) -> Result<(), ModelError> {
    let f = File::open(dir)?;
    f.sync_all()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn memory_dedup() {
        let s = MemoryChunkStore::new();
        let a = s.put(b"same").unwrap();
        let b = s.put(b"same").unwrap();
        assert_eq!(a, b);
        assert_eq!(s.len().unwrap(), 1);
    }

    #[test]
    fn reserved_names() {
        assert!(is_reserved_device_name("NUL"));
        assert!(is_reserved_device_name("com1.txt"));
        assert!(!is_reserved_device_name("commit"));
        assert!(!is_reserved_device_name("aa"));
    }
}
