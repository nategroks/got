//! [`AssetTree`] — swappable backend for the plant asset graph.
//!
//! M2 ships [`crate::prolly::ProllyAssetTree`]. The `prollytree` crate was
//! evaluated and rejected (see `docs/adr/0003-prolly-tree.md`).

use got_core::Digest;

use crate::error::ModelError;

/// A sorted, content-addressed map of asset-id bytes → encoded [`crate::asset::AssetNode`].
///
/// History independence: the root hash is a function of the key/value set, not
/// of insert order. Diff walks identical subtrees in constant time.
pub trait AssetTree {
    /// Insert or replace `key`. Marks the tree dirty until [`AssetTree::seal`].
    fn insert(&mut self, key: &[u8], value: &[u8]) -> Result<(), ModelError>;

    /// Remove `key` if present.
    fn remove(&mut self, key: &[u8]) -> Result<Option<Vec<u8>>, ModelError>;

    /// Current value of `key` (from the in-memory map, including unsealed writes).
    fn get(&self, key: &[u8]) -> Option<Vec<u8>>;

    /// Number of live entries.
    fn len(&self) -> usize;

    /// Whether the map is empty.
    fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Rebuild the content-addressed tree from the sorted map and return the
    /// root hash. Idempotent if the tree is already sealed.
    fn seal(&mut self) -> Result<Digest, ModelError>;

    /// Root hash of the last [`AssetTree::seal`]. `None` if never sealed.
    fn root_hash(&self) -> Option<Digest>;

    /// Diff this sealed tree against `other`. Both must be sealed.
    fn diff(&self, other: &Self) -> Result<TreeDiff, ModelError>;
}

/// Result of comparing two sealed trees.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TreeDiff {
    /// Keys present in `other` (or changed) with their new values.
    pub puts: Vec<(Vec<u8>, Vec<u8>)>,
    /// Keys present only in `self`.
    pub deletes: Vec<Vec<u8>>,
    /// Prolly nodes visited. Used as the CI threshold for diff proportionality:
    /// a 1-key change must visit O(height × fanout) nodes, not O(tree).
    pub nodes_visited: usize,
}

impl TreeDiff {
    /// Number of changed keys (puts + deletes).
    #[must_use]
    pub fn change_count(&self) -> usize {
        self.puts.len() + self.deletes.len()
    }
}
