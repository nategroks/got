//! The `AssetTree` abstraction and its prolly-tree backend.
//!
//! The backend is hidden behind [`AssetTree`] so it stays swappable (per
//! ADR-0003): today it is `got-prolly`; a different engine could be dropped in
//! without touching the model. Nodes are keyed by their stable `asset_id`
//! (never a path) and stored as CBOR values in the tree.

use got_core::{Digest, HashAlgo};
use got_prolly::{NodeStore, ProllyError, ProllyTree};
use got_store::Store;

use crate::asset::{AssetId, AssetNode};
use crate::error::{ModelError, Result};

/// A versioned map from stable `asset_id` to `AssetNode`, with a content-
/// addressed root, structural sharing, and change-proportional diff.
pub trait AssetTree {
    /// Insert or overwrite a node (keyed by its `asset_id`).
    fn upsert(&mut self, node: AssetNode);
    /// Remove a node by id; returns whether it was present.
    fn remove(&mut self, id: &AssetId) -> bool;
    /// Fetch a node by id.
    fn get(&self, id: &AssetId) -> Option<AssetNode>;
    /// Number of nodes.
    fn len(&self) -> usize;
    /// Whether the tree has no nodes.
    fn is_empty(&self) -> bool;
    /// All nodes, in `asset_id` order.
    fn nodes(&self) -> Vec<AssetNode>;
}

fn encode_node(n: &AssetNode) -> Vec<u8> {
    let mut b = Vec::new();
    ciborium::into_writer(n, &mut b).expect("AssetNode serialization is infallible");
    b
}

fn decode_node(b: &[u8]) -> Result<AssetNode> {
    ciborium::from_reader(b).map_err(|e| ModelError::Decode(format!("AssetNode: {e}")))
}

/// The prolly-tree-backed [`AssetTree`].
#[derive(Debug, Clone, Default)]
pub struct ProllyAssetTree {
    inner: ProllyTree,
}

impl ProllyAssetTree {
    /// An empty tree.
    pub fn new() -> Self {
        Self::default()
    }

    pub(crate) fn inner(&self) -> &ProllyTree {
        &self.inner
    }

    pub(crate) fn from_inner(inner: ProllyTree) -> Self {
        ProllyAssetTree { inner }
    }
}

impl AssetTree for ProllyAssetTree {
    fn upsert(&mut self, node: AssetNode) {
        self.inner
            .insert(node.asset_id.as_bytes().to_vec(), encode_node(&node));
    }
    fn remove(&mut self, id: &AssetId) -> bool {
        self.inner.remove(id.as_bytes()).is_some()
    }
    fn get(&self, id: &AssetId) -> Option<AssetNode> {
        self.inner
            .get(id.as_bytes())
            .and_then(|b| decode_node(b).ok())
    }
    fn len(&self) -> usize {
        self.inner.len()
    }
    fn is_empty(&self) -> bool {
        self.inner.is_empty()
    }
    fn nodes(&self) -> Vec<AssetNode> {
        self.inner
            .iter()
            .filter_map(|(_, v)| decode_node(v).ok())
            .collect()
    }
}

// ---------------------------------------------------------------------------
// got-store adapters for got-prolly's NodeStore.
//
// The identity hash is SHA-256 for both got-prolly (frozen format) and the
// got-store object store, so the digests line up: a node written under
// SHA-256(bytes) is fetched back at the same address.
// ---------------------------------------------------------------------------

/// Write adapter: buffers newly-produced nodes and flushes them into the store
/// in a single pack (so one tree commit writes one pack of only *new* nodes —
/// the structural-sharing property, measured as store growth).
pub(crate) struct StoreNodesWrite<'a> {
    store: &'a mut Store,
    buffer: std::collections::HashMap<Digest, Vec<u8>>,
    order: Vec<Digest>,
}

impl<'a> StoreNodesWrite<'a> {
    pub(crate) fn new(store: &'a mut Store) -> Self {
        StoreNodesWrite {
            store,
            buffer: std::collections::HashMap::new(),
            order: Vec::new(),
        }
    }
    /// Write all buffered new nodes to the store in one pack.
    pub(crate) fn flush(self) -> Result<()> {
        let objects: Vec<Vec<u8>> = self.order.iter().map(|h| self.buffer[h].clone()).collect();
        if !objects.is_empty() {
            self.store.put_objects(&objects)?;
        }
        Ok(())
    }
}

impl NodeStore for StoreNodesWrite<'_> {
    fn put(&mut self, bytes: &[u8]) -> std::result::Result<Digest, ProllyError> {
        let h = HashAlgo::Sha256.hash(bytes);
        let already_here = self.buffer.contains_key(&h);
        let in_store = self
            .store
            .has_object(&h)
            .map_err(|e| ProllyError::Backend(e.to_string()))?;
        if !already_here && !in_store {
            self.buffer.insert(h, bytes.to_vec());
            self.order.push(h);
        }
        Ok(h)
    }
    fn get(&self, hash: &Digest) -> std::result::Result<Vec<u8>, ProllyError> {
        if let Some(b) = self.buffer.get(hash) {
            return Ok(b.clone());
        }
        self.store
            .get_object(hash)
            .map_err(|e| ProllyError::Backend(e.to_string()))
    }
}

/// Read-only adapter for `load` / `diff`.
pub(crate) struct StoreNodesRead<'a> {
    store: &'a Store,
}

impl<'a> StoreNodesRead<'a> {
    pub(crate) fn new(store: &'a Store) -> Self {
        StoreNodesRead { store }
    }
}

impl NodeStore for StoreNodesRead<'_> {
    fn put(&mut self, _bytes: &[u8]) -> std::result::Result<Digest, ProllyError> {
        Err(ProllyError::Backend("read-only node store".into()))
    }
    fn get(&self, hash: &Digest) -> std::result::Result<Vec<u8>, ProllyError> {
        self.store
            .get_object(hash)
            .map_err(|e| ProllyError::Backend(e.to_string()))
    }
}

/// Commit a tree to the store, returning its root hash (one pack of new nodes).
pub(crate) fn commit_tree(store: &mut Store, tree: &ProllyAssetTree) -> Result<Digest> {
    let mut adapter = StoreNodesWrite::new(store);
    let root = tree.inner().commit(&mut adapter)?;
    adapter.flush()?;
    Ok(root)
}

/// Load a tree from the store by root hash.
pub(crate) fn load_tree(store: &Store, root: &Digest) -> Result<ProllyAssetTree> {
    let adapter = StoreNodesRead::new(store);
    let inner = ProllyTree::load(&adapter, root)?;
    Ok(ProllyAssetTree::from_inner(inner))
}
