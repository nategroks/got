//! Error taxonomy for the object model.

/// Errors from model operations.
#[derive(Debug, thiserror::Error)]
pub enum ModelError {
    /// The storage engine reported an error.
    #[error(transparent)]
    Store(#[from] got_store::StoreError),
    /// The asset-tree backend reported an error.
    #[error("tree: {0}")]
    Tree(#[from] got_prolly::ProllyError),
    /// A stored object failed to decode.
    #[error("decode: {0}")]
    Decode(String),
    /// An object failed to encode.
    #[error("encode: {0}")]
    Encode(String),
    /// A baseline failed validation.
    #[error(transparent)]
    Baseline(#[from] crate::baseline::BaselineError),
    /// A referenced object or ref was not found.
    #[error("not found: {0}")]
    NotFound(String),
    /// The repository's prolly format version is not one this build implements.
    #[error(
        "prolly format mismatch: repository is version {found}, this build implements {expected} \
         (repository-format migration required — see ADR-0003)"
    )]
    FormatMismatch {
        /// Version recorded in the repository.
        found: u32,
        /// Version this build implements.
        expected: u32,
    },
}

/// Convenience result alias.
pub type Result<T> = std::result::Result<T, ModelError>;
