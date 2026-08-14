//! Low-level durable-filesystem helpers implementing the atomic-write protocol
//! from `CLAUDE.md` ("Storage & durability doctrine").
//!
//! The rules encoded here:
//! * write temp → fsync data → atomic rename → fsync directory;
//! * `EEXIST` on a content-addressed name is **dedup success**, not an error;
//! * directory fsync is a no-op on Windows (opening a directory as a file and
//!   calling `sync_all` is not supported there); NTFS durability of the rename
//!   is relied on instead.

use std::fs::{File, OpenOptions};
use std::io::{self, Write};
use std::path::Path;

use got_core::fspath::long_path;
use got_core::{Digest, HashAlgo, Hasher};

use crate::error::{Result, StoreError};

/// fsync a directory so a rename into it is durable. Effective on Unix; a
/// no-op on Windows (directory handles do not support `sync_all`).
pub fn fsync_dir(dir: &Path) -> Result<()> {
    #[cfg(unix)]
    {
        let f = File::open(long_path(dir)).map_err(|e| StoreError::io(dir, e))?;
        f.sync_all().map_err(|e| StoreError::io(dir, e))?;
    }
    #[cfg(not(unix))]
    {
        let _ = dir;
    }
    Ok(())
}

/// Atomically publish `contents` to `dest` via a temp file in the same
/// directory: write → fsync → rename → fsync dir. Used for small mutable files
/// (config, manifest). Overwrites `dest` if present (last-writer-wins for
/// non-content-addressed files like the manifest).
pub fn atomic_write(dest: &Path, contents: &[u8]) -> Result<()> {
    let dir = dest
        .parent()
        .ok_or_else(|| StoreError::io(dest, io::Error::other("destination has no parent")))?;
    let mut tmp = tempfile::Builder::new()
        .prefix(".tmp-")
        .tempfile_in(long_path(dir))
        .map_err(|e| StoreError::io(dir, e))?;
    tmp.write_all(contents)
        .map_err(|e| StoreError::io(tmp.path(), e))?;
    tmp.as_file()
        .sync_all()
        .map_err(|e| StoreError::io(tmp.path(), e))?;
    tmp.persist(long_path(dest))
        .map_err(|e| StoreError::io(dest, e.error))?;
    fsync_dir(dir)?;
    Ok(())
}

/// Acquire an exclusive `.lock` sidecar (`O_CREAT | O_EXCL`), returning the open
/// file. Fails if the lock already exists. Callers write the new manifest into
/// the lock, fsync, then [`commit_lock`] to atomically rename it into place.
pub fn open_lock(lock_path: &Path) -> Result<File> {
    OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(long_path(lock_path))
        .map_err(|e| StoreError::io(lock_path, e))
}

/// Finish a `.lock`-mediated update: fsync the lock file, atomically rename it
/// onto `dest`, and fsync the directory.
pub fn commit_lock(mut lock_file: File, lock_path: &Path, dest: &Path) -> Result<()> {
    lock_file
        .flush()
        .map_err(|e| StoreError::io(lock_path, e))?;
    lock_file
        .sync_all()
        .map_err(|e| StoreError::io(lock_path, e))?;
    drop(lock_file);
    std::fs::rename(long_path(lock_path), long_path(dest)).map_err(|e| StoreError::io(dest, e))?;
    if let Some(dir) = dest.parent() {
        fsync_dir(dir)?;
    }
    Ok(())
}

/// A `Write` adapter that hashes and counts every byte written through it.
///
/// Used by the pack writer to obtain, in a single streaming pass: the pack's
/// content hash (which names the pack file) and the running byte offset (which
/// locates each chunk payload) — never buffering the whole pack in memory.
pub struct HashingWriter<W: Write> {
    inner: W,
    hasher: Hasher,
    count: u64,
}

impl<W: Write> HashingWriter<W> {
    /// Wrap `inner`, hashing with `algo`.
    pub fn new(inner: W, algo: HashAlgo) -> Self {
        HashingWriter {
            inner,
            hasher: algo.hasher(),
            count: 0,
        }
    }

    /// Bytes written so far (the current absolute offset in the output).
    pub fn count(&self) -> u64 {
        self.count
    }

    /// Consume the writer, returning the digest over everything written.
    pub fn finalize(self) -> (W, Digest) {
        (self.inner, self.hasher.finalize())
    }
}

impl<W: Write> Write for HashingWriter<W> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let n = self.inner.write(buf)?;
        self.hasher.update(&buf[..n]);
        self.count += n as u64;
        Ok(n)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}
