//! DIY Prolly tree: content-defined B-tree over sorted keys, nodes stored as
//! SHA-256-addressed chunks.
//!
//! Split rule (Noms / Dolt / IPLD): after appending an entry, close the node
//! when the identity hash of that entry's key has `SPLIT_BITS` trailing zeros.
//! Split points depend only on keys, so a given set always produces the same
//! tree (history independence). Average fanout is 2^SPLIT_BITS (= 32).

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use got_core::{Digest, HashAlgo};

use crate::codec::{from_cbor, to_cbor};
use crate::error::ModelError;
use crate::store::ChunkStore;
use crate::tree::{AssetTree, TreeDiff};

/// `P(split after this key) = 2^{-SPLIT_BITS}`. 5 → average 32 entries / node.
const SPLIT_BITS: u32 = 5;

type Kv = (Vec<u8>, Vec<u8>);

/// A stored node. Leaves hold user key/values; internals hold (first-key, child).
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub enum ProllyNode {
    /// Sorted key/value pairs.
    Leaf {
        /// Entries in key order.
        entries: Vec<Kv>,
    },
    /// Children, each described by its first key and content hash.
    Internal {
        /// `(first_key, child_hash)` in first-key order.
        children: Vec<(Vec<u8>, Digest)>,
    },
}

/// Content-defined Prolly tree backed by a [`ChunkStore`].
#[derive(Clone)]
pub struct ProllyAssetTree<S: ChunkStore> {
    store: S,
    entries: BTreeMap<Vec<u8>, Vec<u8>>,
    root: Option<Digest>,
    dirty: bool,
}

impl<S: ChunkStore> ProllyAssetTree<S> {
    /// Empty tree on `store`.
    pub fn new(store: S) -> Self {
        ProllyAssetTree {
            store,
            entries: BTreeMap::new(),
            root: None,
            dirty: true,
        }
    }

    /// Shared chunk store (for structural-sharing measurements).
    pub fn store(&self) -> &S {
        &self.store
    }

    /// Iterate live key/value pairs in order.
    pub fn iter(&self) -> impl Iterator<Item = (&[u8], &[u8])> {
        self.entries
            .iter()
            .map(|(k, v)| (k.as_slice(), v.as_slice()))
    }

    /// Load a node from the store.
    pub fn load_node(&self, digest: &Digest) -> Result<ProllyNode, ModelError> {
        let bytes = self
            .store
            .get(digest)?
            .ok_or(ModelError::MissingChunk(*digest))?;
        from_cbor(&bytes)
    }

    fn persist_node(&self, node: &ProllyNode) -> Result<Digest, ModelError> {
        let bytes = to_cbor(node)?;
        self.store.put(&bytes)
    }

    /// Content-defined split: true when the low `SPLIT_BITS` of SHA-256(key)
    /// are all zero. Independent of insert order.
    pub fn should_split(key: &[u8]) -> bool {
        let digest = HashAlgo::Sha256.hash(key);
        let raw = digest.raw();
        let n = u32::from_be_bytes([raw[28], raw[29], raw[30], raw[31]]);
        n & ((1 << SPLIT_BITS) - 1) == 0
    }

    fn chunk_pairs(pairs: Vec<Kv>) -> Vec<Vec<Kv>> {
        let mut nodes = Vec::new();
        let mut current = Vec::new();
        for (key, value) in pairs {
            let split = Self::should_split(&key);
            current.push((key, value));
            if split {
                nodes.push(std::mem::take(&mut current));
            }
        }
        if !current.is_empty() {
            nodes.push(current);
        }
        nodes
    }

    fn rebuild(&mut self) -> Result<Digest, ModelError> {
        let pairs: Vec<Kv> = self
            .entries
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        let leaf_groups = if pairs.is_empty() {
            vec![Vec::new()]
        } else {
            Self::chunk_pairs(pairs)
        };
        let mut level: Vec<(Vec<u8>, Digest)> = Vec::with_capacity(leaf_groups.len());
        for entries in leaf_groups {
            let first = entries.first().map(|(k, _)| k.clone()).unwrap_or_default();
            let digest = self.persist_node(&ProllyNode::Leaf { entries })?;
            level.push((first, digest));
        }
        while level.len() > 1 {
            let n = level.len();
            let grouped = Self::chunk_pairs(
                level
                    .iter()
                    .map(|(k, d)| (k.clone(), d.to_tagged_bytes()))
                    .collect(),
            );
            // If every key triggered a split, CDC emits N singleton groups and
            // the next iteration would loop forever. Wrap the whole level in
            // one internal node (the root of this level) so height always
            // shrinks.
            let grouped = if grouped.len() >= n {
                vec![level
                    .iter()
                    .map(|(k, d)| (k.clone(), d.to_tagged_bytes()))
                    .collect::<Vec<_>>()]
            } else {
                grouped
            };
            let mut next = Vec::with_capacity(grouped.len());
            for group in grouped {
                let first = group.first().map(|(k, _)| k.clone()).unwrap_or_default();
                let children: Result<Vec<(Vec<u8>, Digest)>, ModelError> = group
                    .into_iter()
                    .map(|(k, tagged)| {
                        let digest = Digest::from_tagged_bytes(&tagged)?;
                        Ok((k, digest))
                    })
                    .collect();
                let digest = self.persist_node(&ProllyNode::Internal {
                    children: children?,
                })?;
                next.push((first, digest));
            }
            level = next;
        }
        let root = level
            .pop()
            .map(|(_, d)| d)
            .expect("at least one node is always produced");
        self.root = Some(root);
        self.dirty = false;
        Ok(root)
    }

    fn diff_nodes(
        &self,
        a_hash: &Digest,
        other: &Self,
        b_hash: &Digest,
        out: &mut TreeDiff,
    ) -> Result<(), ModelError> {
        if a_hash == b_hash {
            return Ok(());
        }
        out.nodes_visited += 1;
        let a = self.load_node(a_hash)?;
        let b = other.load_node(b_hash)?;
        match (&a, &b) {
            (ProllyNode::Leaf { entries: ea }, ProllyNode::Leaf { entries: eb }) => {
                merge_join_leaves(ea, eb, out);
            }
            (ProllyNode::Internal { children: ca }, ProllyNode::Internal { children: cb }) => {
                self.diff_internals(ca, other, cb, out)?;
            }
            (ProllyNode::Leaf { entries: ea }, ProllyNode::Internal { .. }) => {
                let eb = other.collect_entries(b_hash)?;
                merge_join_leaves(ea, &eb, out);
            }
            (ProllyNode::Internal { .. }, ProllyNode::Leaf { entries: eb }) => {
                let ea = self.collect_entries(a_hash)?;
                merge_join_leaves(&ea, eb, out);
            }
        }
        Ok(())
    }

    fn diff_internals(
        &self,
        ca: &[(Vec<u8>, Digest)],
        other: &Self,
        cb: &[(Vec<u8>, Digest)],
        out: &mut TreeDiff,
    ) -> Result<(), ModelError> {
        let mut i = 0usize;
        let mut j = 0usize;
        while i < ca.len() || j < cb.len() {
            if i < ca.len() && j < cb.len() && ca[i].0 == cb[j].0 {
                self.diff_nodes(&ca[i].1, other, &cb[j].1, out)?;
                i += 1;
                j += 1;
            } else if j == cb.len() || (i < ca.len() && ca[i].0 < cb[j].0) {
                let entries = self.collect_entries(&ca[i].1)?;
                for (k, _) in entries {
                    out.deletes.push(k);
                }
                out.nodes_visited += 1;
                i += 1;
            } else {
                let entries = other.collect_entries(&cb[j].1)?;
                for (k, v) in entries {
                    out.puts.push((k, v));
                }
                out.nodes_visited += 1;
                j += 1;
            }
        }
        Ok(())
    }

    fn collect_entries(&self, hash: &Digest) -> Result<Vec<Kv>, ModelError> {
        match self.load_node(hash)? {
            ProllyNode::Leaf { entries } => Ok(entries),
            ProllyNode::Internal { children } => {
                let mut out = Vec::new();
                for (_, child) in children {
                    out.extend(self.collect_entries(&child)?);
                }
                Ok(out)
            }
        }
    }
}

fn merge_join_leaves(ea: &[Kv], eb: &[Kv], out: &mut TreeDiff) {
    let mut i = 0usize;
    let mut j = 0usize;
    while i < ea.len() || j < eb.len() {
        if i < ea.len() && j < eb.len() && ea[i].0 == eb[j].0 {
            if ea[i].1 != eb[j].1 {
                out.puts.push((eb[j].0.clone(), eb[j].1.clone()));
            }
            i += 1;
            j += 1;
        } else if j == eb.len() || (i < ea.len() && ea[i].0 < eb[j].0) {
            out.deletes.push(ea[i].0.clone());
            i += 1;
        } else {
            out.puts.push((eb[j].0.clone(), eb[j].1.clone()));
            j += 1;
        }
    }
}

impl<S: ChunkStore> AssetTree for ProllyAssetTree<S> {
    fn insert(&mut self, key: &[u8], value: &[u8]) -> Result<(), ModelError> {
        self.entries.insert(key.to_vec(), value.to_vec());
        self.dirty = true;
        Ok(())
    }

    fn remove(&mut self, key: &[u8]) -> Result<Option<Vec<u8>>, ModelError> {
        let prev = self.entries.remove(key);
        if prev.is_some() {
            self.dirty = true;
        }
        Ok(prev)
    }

    fn get(&self, key: &[u8]) -> Option<Vec<u8>> {
        self.entries.get(key).cloned()
    }

    fn len(&self) -> usize {
        self.entries.len()
    }

    fn seal(&mut self) -> Result<Digest, ModelError> {
        if !self.dirty {
            if let Some(root) = self.root {
                return Ok(root);
            }
        }
        self.rebuild()
    }

    fn root_hash(&self) -> Option<Digest> {
        if self.dirty {
            None
        } else {
            self.root
        }
    }

    fn diff(&self, other: &Self) -> Result<TreeDiff, ModelError> {
        let a = self.root.ok_or(ModelError::DirtyTree)?;
        let b = other.root.ok_or(ModelError::DirtyTree)?;
        if self.dirty || other.dirty {
            return Err(ModelError::DirtyTree);
        }
        let mut out = TreeDiff::default();
        self.diff_nodes(&a, other, &b, &mut out)?;
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::MemoryChunkStore;

    #[test]
    fn empty_root_is_stable() {
        let mut a = ProllyAssetTree::new(MemoryChunkStore::new());
        let mut b = ProllyAssetTree::new(MemoryChunkStore::new());
        assert_eq!(a.seal().unwrap(), b.seal().unwrap());
    }

    #[test]
    fn insert_order_does_not_change_root() {
        let keys: Vec<Vec<u8>> = (0u8..40).map(|i| vec![i]).collect();
        let mut t1 = ProllyAssetTree::new(MemoryChunkStore::new());
        for k in &keys {
            t1.insert(k, b"v").unwrap();
        }
        let mut t2 = ProllyAssetTree::new(MemoryChunkStore::new());
        for k in keys.iter().rev() {
            t2.insert(k, b"v").unwrap();
        }
        assert_eq!(t1.seal().unwrap(), t2.seal().unwrap());
    }

    #[test]
    fn diff_of_one_put() {
        let store = MemoryChunkStore::new();
        let mut t1 = ProllyAssetTree::new(store.clone());
        for i in 0u8..30 {
            t1.insert(&[i], &[i]).unwrap();
        }
        t1.seal().unwrap();
        let mut t2 = t1.clone();
        t2.insert(&[200], &[200]).unwrap();
        t2.seal().unwrap();
        let d = t1.diff(&t2).unwrap();
        assert_eq!(d.puts.len(), 1);
        assert!(d.deletes.is_empty());
        assert!(d.nodes_visited < 20, "visited {}", d.nodes_visited);
    }
}
