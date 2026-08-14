//! Error taxonomy for the storage engine.

use std::path::PathBuf;

use got_core::HashError;

/// Errors returned by `got-store`.
#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    /// An underlying filesystem operation failed.
    #[error("io error at {path}: {source}")]
    Io {
        /// The path the failing operation targeted.
        path: PathBuf,
        /// The underlying error.
        source: std::io::Error,
    },

    /// An I/O error not tied to a single path.
    #[error("io error: {0}")]
    IoBare(#[from] std::io::Error),

    /// The target directory is not a got repository (no `.got`).
    #[error("no got repository found at or above {0}")]
    NotARepository(PathBuf),

    /// `init` was asked to create a repository where one already exists.
    #[error("a got repository already exists at {0}")]
    AlreadyExists(PathBuf),

    /// The on-disk config could not be read or is a version we don't understand.
    #[error("invalid store config: {0}")]
    Config(String),

    /// A pack file was malformed or truncated.
    #[error("corrupt pack {pack}: {reason}")]
    CorruptPack {
        /// The pack file at fault.
        pack: String,
        /// What was wrong.
        reason: String,
    },

    /// A referenced object was not present in the store.
    #[error("object not found: {0}")]
    NotFound(String),

    /// Post-materialize hash verification failed — the reconstructed bytes did
    /// not match the stored `byte_hash`. This is an I2 violation and always
    /// aborts before any output is exposed.
    #[error("fidelity check failed for {what}: expected {expected}, got {actual}")]
    FidelityMismatch {
        /// Which object was being materialized.
        what: String,
        /// The stored, expected identity.
        expected: String,
        /// The identity actually reconstructed.
        actual: String,
    },

    /// A derived output path escaped, or would escape, the staging directory.
    #[error("refusing to write outside the staging directory: {0}")]
    UnsafeOutputPath(String),

    /// A hash string or stored digest was malformed.
    #[error(transparent)]
    Hash(#[from] HashError),

    /// The SQLite cache reported an error.
    #[error("index error: {0}")]
    Index(#[from] rusqlite::Error),

    /// A CBOR (de)serialization error on a stored record.
    #[error("record encoding error: {0}")]
    Encoding(String),
}

/// Convenience result alias.
pub type Result<T> = std::result::Result<T, StoreError>;

impl StoreError {
    /// Attach a path to an [`std::io::Error`].
    pub(crate) fn io(path: impl Into<PathBuf>, source: std::io::Error) -> Self {
        StoreError::Io {
            path: path.into(),
            source,
        }
    }
}
