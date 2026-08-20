//! Typed errors for the object model.

use got_core::HashError;
use thiserror::Error;

/// Failures from encoding, the chunk store, validation, or I6/I5 gates.
#[derive(Debug, Error)]
pub enum ModelError {
    /// CBOR encode/decode failed.
    #[error("codec: {0}")]
    Codec(String),
    /// A chunk was missing from the store.
    #[error("missing chunk {0}")]
    MissingChunk(got_core::Digest),
    /// The chunk store itself failed.
    #[error("store: {0}")]
    Store(String),
    /// Hash construction failed.
    #[error(transparent)]
    Hash(#[from] HashError),
    /// Baseline failed CIP-010 / field validation.
    #[error("baseline: {0}")]
    Baseline(String),
    /// I6: a harvest was attributed to a human.
    #[error("I6 author honesty: harvest cannot be authored by a human (got {0})")]
    AuthorHonesty(got_core::AuthorClass),
    /// I5: instance divergence is a fault, not a commit.
    #[error("I5 redundant-as-one: physical instances of {asset} diverged; no commit created")]
    InstanceDivergence {
        /// Logical asset whose instances disagree.
        asset: crate::id::AssetId,
    },
    /// Parse / lookup of an asset id failed.
    #[error("unknown asset {0}")]
    UnknownAsset(String),
    /// The tree has not been sealed (no root hash yet).
    #[error("asset tree is dirty; seal() before taking a root hash")]
    DirtyTree,
    /// SQLite projection failed.
    #[error("projection: {0}")]
    Projection(String),
    /// A bitemporal query did not name its time axis.
    #[error("I4 bitemporal: query must name transaction_time or effective_time")]
    UnnamedTimeAxis,
    /// I/O (file-backed chunk store).
    #[error("io: {0}")]
    Io(String),
}

impl From<ciborium::ser::Error<std::io::Error>> for ModelError {
    fn from(e: ciborium::ser::Error<std::io::Error>) -> Self {
        ModelError::Codec(e.to_string())
    }
}

impl From<ciborium::de::Error<std::io::Error>> for ModelError {
    fn from(e: ciborium::de::Error<std::io::Error>) -> Self {
        ModelError::Codec(e.to_string())
    }
}

impl From<std::io::Error> for ModelError {
    fn from(e: std::io::Error) -> Self {
        ModelError::Io(e.to_string())
    }
}

impl From<rusqlite::Error> for ModelError {
    fn from(e: rusqlite::Error) -> Self {
        ModelError::Projection(e.to_string())
    }
}
