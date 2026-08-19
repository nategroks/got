//! `got-prolly` — a content-defined B-tree (prolly tree), built in-house.
//!
//! Chosen over the `prollytree` crate after the M2 spike (see
//! `docs/adr/0003-prolly-tree.md`): that crate carries 100+ transitive
//! dependencies and its default balancing is insertion-order-dependent.
//!
//! ## Properties this type guarantees
//! * **History independence.** The tree structure — and therefore the root
//!   hash — is a pure function of the *set* of key/value pairs, never the order
//!   they were inserted. Node boundaries are content-defined (a hash of the
//!   key), evaluated over the canonical sorted key order.
//! * **Structural sharing.** Two versions that differ in a few entries share
//!   every unchanged node: a value edit rewrites only the leaf holding that key
//!   and its ancestors to the root (O(log n) nodes), leaving sibling subtrees
//!   byte-identical (hence deduplicated by a content-addressed store).
//! * **Diff proportional to change.** Diffing two roots prunes any subtree whose
//!   hash matches on both sides, so the work scales with the size of the change
//!   and the tree depth, not the tree.
//!
//! ## Storage-agnostic
//! Nodes are serialized and addressed by SHA-256 (`got_core::hash`) and read /
//! written through the [`NodeStore`] trait, so the same tree runs over an
//! in-memory map (tests/benches) or the M1 chunk store (production).

#![forbid(unsafe_code)]

use std::collections::{BTreeMap, HashMap};

use got_core::{Digest, HashAlgo};

/// Errors from tree operations.
#[derive(Debug, thiserror::Error)]
pub enum ProllyError {
    /// A node referenced by hash was not present in the store.
    #[error("missing tree node: {0}")]
    MissingNode(String),
    /// A stored node could not be decoded.
    #[error("corrupt tree node: {0}")]
    CorruptNode(String),
    /// The backing store reported an error.
    #[error("node store error: {0}")]
    Backend(String),
}

/// Convenience result alias.
pub type Result<T> = std::result::Result<T, ProllyError>;

/// A content-addressed store for tree nodes.
///
/// `put` must hash the bytes with the identity algorithm and store them under
/// that digest (idempotent: storing identical bytes twice is a no-op that
/// returns the same digest — this is what yields structural sharing).
pub trait NodeStore {
    /// Store `bytes`, returning their content address.
    fn put(&mut self, bytes: &[u8]) -> Result<Digest>;
    /// Fetch the bytes stored under `hash`.
    fn get(&self, hash: &Digest) -> Result<Vec<u8>>;
}

/// An in-memory [`NodeStore`] that also tracks how many *distinct* nodes it
/// holds — used by the structural-sharing test to measure growth between
/// versions.
#[derive(Debug, Default)]
pub struct MemNodeStore {
    map: HashMap<Digest, Vec<u8>>,
    puts: usize,
}

impl MemNodeStore {
    /// A fresh, empty store.
    pub fn new() -> Self {
        Self::default()
    }
    /// Number of distinct nodes stored (unique content addresses).
    pub fn distinct_nodes(&self) -> usize {
        self.map.len()
    }
    /// Total `put` calls (including ones that deduplicated).
    pub fn total_puts(&self) -> usize {
        self.puts
    }
}

impl NodeStore for MemNodeStore {
    fn put(&mut self, bytes: &[u8]) -> Result<Digest> {
        self.puts += 1;
        let h = HashAlgo::Sha256.hash(bytes);
        self.map.entry(h).or_insert_with(|| bytes.to_vec());
        Ok(h)
    }
    fn get(&self, hash: &Digest) -> Result<Vec<u8>> {
        self.map
            .get(hash)
            .cloned()
            .ok_or_else(|| ProllyError::MissingNode(hash.to_prefixed_hex()))
    }
}

// ---------------------------------------------------------------------------
// FROZEN ON-DISK FORMAT (see docs/adr/0003-prolly-tree.md)
// ---------------------------------------------------------------------------
//
// The split function and node encoding below determine **every root hash in
// every repository, forever** — exactly like the FastCDC cut-point parameters
// in the M1 store. They are a versioned on-disk format commitment: changing any
// of them is a repository-format migration, never a refactor. A golden
// root-hash test (`tests/properties.rs::frozen_format_golden_root`) pins the
// whole pipeline (boundary + encoding + hash) to a known answer so an accidental
// change fails CI.
//
// A repository records [`FORMAT_VERSION`] in its store config; bumping it is a
// deliberate, migration-bearing act.

/// Version of the frozen prolly tree format (split function + node encoding).
/// Recorded in the repository config; a change here is a format migration.
pub const FORMAT_VERSION: u32 = 1;

/// Boundary parameter: a node closes after a key whose SHA-256 has this many low
/// zero bits — average fan-out `2^BOUNDARY_BITS`. **Frozen.**
pub const BOUNDARY_BITS: u32 = 5; // average fan-out ~32

/// Hard cap on entries per node, bounding worst-case node size. **Frozen.**
pub const MAX_NODE: usize = 1 << (BOUNDARY_BITS + 4); // 512 entries

// The boundary decision depends only on the key's content (never its position),
// so an edit that leaves the key set unchanged cannot move any boundary;
// evaluated over sorted key order it is a pure function of the entry set (this
// is what delivers history independence). SHA-256 is the identity hash (I3).
fn is_boundary(key: &[u8]) -> bool {
    let d = HashAlgo::Sha256.hash(key);
    let raw = d.raw();
    let v = u32::from_le_bytes([raw[0], raw[1], raw[2], raw[3]]);
    (v & ((1 << BOUNDARY_BITS) - 1)) == 0
}

// ---------------------------------------------------------------------------
// Node model + serialization
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
enum Node {
    Leaf(Vec<(Vec<u8>, Vec<u8>)>),        // sorted by key
    Internal(u8, Vec<(Vec<u8>, Digest)>), // level, (first-key, child) sorted by key
}

const KIND_LEAF: u8 = 0;

fn put_u32(out: &mut Vec<u8>, v: u32) {
    out.extend_from_slice(&v.to_le_bytes());
}
fn get_u32(b: &[u8], i: &mut usize) -> Result<u32> {
    if *i + 4 > b.len() {
        return Err(ProllyError::CorruptNode("truncated u32".into()));
    }
    let v = u32::from_le_bytes([b[*i], b[*i + 1], b[*i + 2], b[*i + 3]]);
    *i += 4;
    Ok(v)
}
fn get_bytes<'a>(b: &'a [u8], i: &mut usize, n: usize) -> Result<&'a [u8]> {
    if *i + n > b.len() {
        return Err(ProllyError::CorruptNode("truncated field".into()));
    }
    let s = &b[*i..*i + n];
    *i += n;
    Ok(s)
}

fn serialize(node: &Node) -> Vec<u8> {
    let mut out = Vec::new();
    match node {
        Node::Leaf(entries) => {
            out.push(KIND_LEAF);
            put_u32(&mut out, entries.len() as u32);
            for (k, v) in entries {
                put_u32(&mut out, k.len() as u32);
                out.extend_from_slice(k);
                put_u32(&mut out, v.len() as u32);
                out.extend_from_slice(v);
            }
        }
        Node::Internal(level, entries) => {
            out.push(*level); // level >= 1 for internal
            put_u32(&mut out, entries.len() as u32);
            for (k, child) in entries {
                put_u32(&mut out, k.len() as u32);
                out.extend_from_slice(k);
                let tagged = child.to_tagged_bytes();
                out.push(tagged.len() as u8);
                out.extend_from_slice(&tagged);
            }
        }
    }
    out
}

fn deserialize(b: &[u8]) -> Result<Node> {
    let mut i = 0usize;
    let kind = *b
        .first()
        .ok_or_else(|| ProllyError::CorruptNode("empty".into()))?;
    i += 1;
    let count = get_u32(b, &mut i)? as usize;
    if kind == KIND_LEAF {
        let mut entries = Vec::with_capacity(count);
        for _ in 0..count {
            let kl = get_u32(b, &mut i)? as usize;
            let k = get_bytes(b, &mut i, kl)?.to_vec();
            let vl = get_u32(b, &mut i)? as usize;
            let v = get_bytes(b, &mut i, vl)?.to_vec();
            entries.push((k, v));
        }
        Ok(Node::Leaf(entries))
    } else {
        let mut entries = Vec::with_capacity(count);
        for _ in 0..count {
            let kl = get_u32(b, &mut i)? as usize;
            let k = get_bytes(b, &mut i, kl)?.to_vec();
            let hl = *get_bytes(b, &mut i, 1)?.first().unwrap() as usize;
            let tagged = get_bytes(b, &mut i, hl)?;
            let child = Digest::from_tagged_bytes(tagged)
                .map_err(|e| ProllyError::CorruptNode(e.to_string()))?;
            entries.push((k, child));
        }
        Ok(Node::Internal(kind, entries))
    }
}

fn load_node<S: NodeStore>(store: &S, hash: &Digest) -> Result<Node> {
    deserialize(&store.get(hash)?)
}

// ---------------------------------------------------------------------------
// The tree
// ---------------------------------------------------------------------------

/// A single difference between two tree versions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Change {
    /// A key present only in the second version.
    Added(Vec<u8>, Vec<u8>),
    /// A key present only in the first version.
    Removed(Vec<u8>, Vec<u8>),
    /// A key whose value differs between versions.
    Modified(Vec<u8>, Vec<u8>, Vec<u8>),
}

impl Change {
    /// The key this change concerns.
    pub fn key(&self) -> &[u8] {
        match self {
            Change::Added(k, _) | Change::Removed(k, _) | Change::Modified(k, _, _) => k,
        }
    }
}

/// Statistics from a diff, for the proportionality gate.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DiffStats {
    /// Number of interior/leaf nodes actually loaded and compared.
    pub nodes_visited: usize,
}

/// A content-defined B-tree mapping opaque byte keys to opaque byte values.
///
/// The authoritative state is an in-memory sorted map; [`ProllyTree::commit`]
/// materializes it into a [`NodeStore`] as content-addressed nodes and returns
/// the root hash (the tree's identity). Diffing works purely from stored roots.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ProllyTree {
    map: BTreeMap<Vec<u8>, Vec<u8>>,
}

impl ProllyTree {
    /// An empty tree.
    pub fn new() -> Self {
        Self::default()
    }

    /// Insert or overwrite `key`.
    pub fn insert(&mut self, key: Vec<u8>, value: Vec<u8>) {
        self.map.insert(key, value);
    }

    /// Remove `key`, returning the old value if present.
    pub fn remove(&mut self, key: &[u8]) -> Option<Vec<u8>> {
        self.map.remove(key)
    }

    /// Look up `key`.
    pub fn get(&self, key: &[u8]) -> Option<&Vec<u8>> {
        self.map.get(key)
    }

    /// Number of entries.
    pub fn len(&self) -> usize {
        self.map.len()
    }

    /// Whether the tree is empty.
    pub fn is_empty(&self) -> bool {
        self.map.is_empty()
    }

    /// Iterate entries in key order.
    pub fn iter(&self) -> impl Iterator<Item = (&Vec<u8>, &Vec<u8>)> {
        self.map.iter()
    }

    /// Materialize the tree into `store`, returning the root hash.
    ///
    /// Deterministic and content-addressed: identical entry sets always produce
    /// the identical root, and unchanged nodes deduplicate against prior
    /// versions in the store.
    pub fn commit<S: NodeStore>(&self, store: &mut S) -> Result<Digest> {
        // Level 0: chunk sorted entries into leaves.
        let mut level: Vec<(Vec<u8>, Digest)> = Vec::new();
        {
            let mut cur: Vec<(Vec<u8>, Vec<u8>)> = Vec::new();
            for (k, v) in &self.map {
                cur.push((k.clone(), v.clone()));
                if cur.len() >= MAX_NODE || is_boundary(k) {
                    level.push(flush_leaf(store, &mut cur)?);
                }
            }
            // Always emit a final (possibly empty) leaf so the empty tree has a
            // canonical root.
            if !cur.is_empty() || level.is_empty() {
                level.push(flush_leaf(store, &mut cur)?);
            }
        }

        // Build internal levels until a single root remains.
        let mut cur_level: u8 = 1;
        while level.len() > 1 {
            let mut next: Vec<(Vec<u8>, Digest)> = Vec::new();
            let mut cur: Vec<(Vec<u8>, Digest)> = Vec::new();
            let input_len = level.len();
            for (k, child) in level.into_iter() {
                let boundary = is_boundary(&k);
                cur.push((k, child));
                if cur.len() >= MAX_NODE || boundary {
                    next.push(flush_internal(store, cur_level, &mut cur)?);
                }
            }
            if !cur.is_empty() {
                next.push(flush_internal(store, cur_level, &mut cur)?);
            }
            // Guarantee progress even in the (astronomically unlikely) case that
            // every key was a boundary: collapse into a single root.
            if next.len() >= input_len {
                let mut all = next;
                let one = collapse_internal(store, cur_level, &mut all)?;
                return Ok(one.1);
            }
            level = next;
            cur_level += 1;
        }
        Ok(level.pop().expect("at least one node").1)
    }

    /// Load a tree back from a stored root (collects all entries).
    pub fn load<S: NodeStore>(store: &S, root: &Digest) -> Result<Self> {
        let mut map = BTreeMap::new();
        collect_into(store, root, &mut map)?;
        Ok(ProllyTree { map })
    }

    /// Diff two committed roots, returning changes in key order.
    pub fn diff<S: NodeStore>(store: &S, a: &Digest, b: &Digest) -> Result<Vec<Change>> {
        Ok(Self::diff_with_stats(store, a, b)?.0)
    }

    /// Like [`ProllyTree::diff`], but also reports how many nodes were visited
    /// (the proportionality gate compares this against the tree size).
    pub fn diff_with_stats<S: NodeStore>(
        store: &S,
        a: &Digest,
        b: &Digest,
    ) -> Result<(Vec<Change>, DiffStats)> {
        let mut out = Vec::new();
        let mut stats = DiffStats::default();
        diff_nodes(store, a, b, &mut out, &mut stats)?;
        Ok((out, stats))
    }
}

fn flush_leaf<S: NodeStore>(
    store: &mut S,
    cur: &mut Vec<(Vec<u8>, Vec<u8>)>,
) -> Result<(Vec<u8>, Digest)> {
    let first_key = cur.first().map(|(k, _)| k.clone()).unwrap_or_default();
    let node = Node::Leaf(std::mem::take(cur));
    let hash = store.put(&serialize(&node))?;
    Ok((first_key, hash))
}

fn flush_internal<S: NodeStore>(
    store: &mut S,
    level: u8,
    cur: &mut Vec<(Vec<u8>, Digest)>,
) -> Result<(Vec<u8>, Digest)> {
    let first_key = cur.first().map(|(k, _)| k.clone()).unwrap_or_default();
    let node = Node::Internal(level, std::mem::take(cur));
    let hash = store.put(&serialize(&node))?;
    Ok((first_key, hash))
}

fn collapse_internal<S: NodeStore>(
    store: &mut S,
    level: u8,
    all: &mut Vec<(Vec<u8>, Digest)>,
) -> Result<(Vec<u8>, Digest)> {
    flush_internal(store, level, all)
}

fn collect_into<S: NodeStore>(
    store: &S,
    hash: &Digest,
    out: &mut BTreeMap<Vec<u8>, Vec<u8>>,
) -> Result<()> {
    match load_node(store, hash)? {
        Node::Leaf(entries) => {
            for (k, v) in entries {
                out.insert(k, v);
            }
        }
        Node::Internal(_, entries) => {
            for (_, child) in entries {
                collect_into(store, &child, out)?;
            }
        }
    }
    Ok(())
}

fn collect_vec<S: NodeStore>(store: &S, hash: &Digest) -> Result<Vec<(Vec<u8>, Vec<u8>)>> {
    let mut map = BTreeMap::new();
    collect_into(store, hash, &mut map)?;
    Ok(map.into_iter().collect())
}

// Two internal nodes are "aligned" when their child boundaries (first keys)
// coincide exactly. Value edits never move boundaries (they are key-defined),
// so aligned is the norm; a key add/remove can shift one local boundary.
fn aligned(ca: &[(Vec<u8>, Digest)], cb: &[(Vec<u8>, Digest)]) -> bool {
    ca.len() == cb.len() && ca.iter().zip(cb).all(|(x, y)| x.0 == y.0)
}

fn diff_nodes<S: NodeStore>(
    store: &S,
    ah: &Digest,
    bh: &Digest,
    out: &mut Vec<Change>,
    stats: &mut DiffStats,
) -> Result<()> {
    if ah == bh {
        return Ok(()); // identical subtree — pruned unread (the source of O(change))
    }
    stats.nodes_visited += 1;
    let a = load_node(store, ah)?;
    let b = load_node(store, bh)?;
    match (a, b) {
        (Node::Leaf(ea), Node::Leaf(eb)) => merge_entries(&ea, &eb, out),
        (Node::Internal(la, ca), Node::Internal(lb, cb)) if la == lb && aligned(&ca, &cb) => {
            // Recurse only into children whose hashes differ; equal-hash children
            // are pruned without being read.
            for ((_, ha), (_, hb)) in ca.iter().zip(cb.iter()) {
                if ha != hb {
                    diff_nodes(store, ha, hb, out, stats)?;
                }
            }
        }
        // Height mismatch, or a local boundary shift from a key add/remove:
        // merge the two subtrees by content. Such shifts are local, so the node
        // that misaligns is small; correctness holds in every case.
        _ => {
            let ma = collect_vec(store, ah)?;
            let mb = collect_vec(store, bh)?;
            merge_entries(&ma, &mb, out);
        }
    }
    Ok(())
}

fn merge_entries(ea: &[(Vec<u8>, Vec<u8>)], eb: &[(Vec<u8>, Vec<u8>)], out: &mut Vec<Change>) {
    let (mut i, mut j) = (0, 0);
    while i < ea.len() && j < eb.len() {
        match ea[i].0.cmp(&eb[j].0) {
            std::cmp::Ordering::Less => {
                out.push(Change::Removed(ea[i].0.clone(), ea[i].1.clone()));
                i += 1;
            }
            std::cmp::Ordering::Greater => {
                out.push(Change::Added(eb[j].0.clone(), eb[j].1.clone()));
                j += 1;
            }
            std::cmp::Ordering::Equal => {
                if ea[i].1 != eb[j].1 {
                    out.push(Change::Modified(
                        ea[i].0.clone(),
                        ea[i].1.clone(),
                        eb[j].1.clone(),
                    ));
                }
                i += 1;
                j += 1;
            }
        }
    }
    for (k, v) in &ea[i..] {
        out.push(Change::Removed(k.clone(), v.clone()));
    }
    for (k, v) in &eb[j..] {
        out.push(Change::Added(k.clone(), v.clone()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tree_of(pairs: &[(&str, &str)]) -> ProllyTree {
        let mut t = ProllyTree::new();
        for (k, v) in pairs {
            t.insert(k.as_bytes().to_vec(), v.as_bytes().to_vec());
        }
        t
    }

    #[test]
    fn empty_tree_has_canonical_root() {
        let mut s = MemNodeStore::new();
        let a = ProllyTree::new().commit(&mut s).unwrap();
        let b = ProllyTree::new().commit(&mut s).unwrap();
        assert_eq!(a, b);
    }

    #[test]
    fn round_trip_entries() {
        let mut s = MemNodeStore::new();
        let t = tree_of(&[("a", "1"), ("b", "2"), ("c", "3")]);
        let root = t.commit(&mut s).unwrap();
        let back = ProllyTree::load(&s, &root).unwrap();
        assert_eq!(t, back);
    }

    #[test]
    fn diff_detects_all_change_kinds() {
        let mut s = MemNodeStore::new();
        let a = tree_of(&[("a", "1"), ("b", "2"), ("c", "3")])
            .commit(&mut s)
            .unwrap();
        let b = tree_of(&[("a", "1"), ("b", "20"), ("d", "4")])
            .commit(&mut s)
            .unwrap();
        let mut changes = ProllyTree::diff(&s, &a, &b).unwrap();
        changes.sort_by(|x, y| x.key().cmp(y.key()));
        assert_eq!(
            changes,
            vec![
                Change::Modified(b"b".to_vec(), b"2".to_vec(), b"20".to_vec()),
                Change::Removed(b"c".to_vec(), b"3".to_vec()),
                Change::Added(b"d".to_vec(), b"4".to_vec()),
            ]
        );
    }
}
