//! Property tests for the prolly tree (M2 bar a + diff correctness), plus a
//! fast diff-proportionality gate that runs in the normal test job (the heavy
//! ≥50k bench lives in `benches/`).

use std::collections::HashMap;

use got_prolly::{Change, MemNodeStore, ProllyTree};
use proptest::prelude::*;

fn commit(pairs: &[(Vec<u8>, Vec<u8>)]) -> (got_core::Digest, MemNodeStore) {
    let mut store = MemNodeStore::new();
    let mut t = ProllyTree::new();
    for (k, v) in pairs {
        t.insert(k.clone(), v.clone());
    }
    let root = t.commit(&mut store).unwrap();
    (root, store)
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(200))]

    /// History independence: the root hash depends only on the entry *set*,
    /// never the insertion order.
    #[test]
    fn permuted_inserts_yield_identical_root(
        map in proptest::collection::hash_map(
            proptest::collection::vec(any::<u8>(), 1..12),
            proptest::collection::vec(any::<u8>(), 0..8),
            0..300,
        ),
        seed in any::<u64>(),
    ) {
        let mut pairs: Vec<(Vec<u8>, Vec<u8>)> = map.into_iter().collect();
        let (root_sorted, _) = commit(&pairs);

        // Deterministically permute with a xorshift shuffle.
        let mut x = seed | 1;
        for i in (1..pairs.len()).rev() {
            x ^= x << 13; x ^= x >> 7; x ^= x << 17;
            let j = (x as usize) % (i + 1);
            pairs.swap(i, j);
        }
        let (root_permuted, _) = commit(&pairs);
        prop_assert_eq!(root_sorted, root_permuted);
    }

    /// Inserting then removing extra keys leaves the identical root — the tree
    /// is a pure function of its current contents, with no order/history scar.
    #[test]
    fn insert_then_remove_cancels(
        base in proptest::collection::hash_map(
            proptest::collection::vec(any::<u8>(), 1..10),
            proptest::collection::vec(any::<u8>(), 0..6),
            0..200,
        ),
        extra in proptest::collection::hash_map(
            proptest::collection::vec(any::<u8>(), 1..10),
            proptest::collection::vec(any::<u8>(), 0..6),
            0..50,
        ),
    ) {
        let base_pairs: Vec<_> = base.clone().into_iter().collect();
        let (root_base, _) = commit(&base_pairs);

        let mut store = MemNodeStore::new();
        let mut t = ProllyTree::new();
        for (k, v) in &base { t.insert(k.clone(), v.clone()); }
        for (k, v) in &extra {
            if !base.contains_key(k) { t.insert(k.clone(), v.clone()); }
        }
        for k in extra.keys() {
            if !base.contains_key(k) { t.remove(k); }
        }
        let root_after = t.commit(&mut store).unwrap();
        prop_assert_eq!(root_base, root_after);
    }

    /// Diff correctness: applying diff(a,b) to a reproduces b exactly.
    #[test]
    fn diff_is_a_correct_patch(
        a in proptest::collection::hash_map(
            proptest::collection::vec(any::<u8>(), 1..10),
            proptest::collection::vec(any::<u8>(), 0..6),
            0..200,
        ),
        edits in proptest::collection::vec(
            (proptest::collection::vec(any::<u8>(), 1..10),
             proptest::collection::vec(any::<u8>(), 0..6),
             any::<bool>()),
            0..80,
        ),
    ) {
        let mut b_map: HashMap<Vec<u8>, Vec<u8>> = a.clone();
        for (k, v, remove) in &edits {
            if *remove { b_map.remove(k); } else { b_map.insert(k.clone(), v.clone()); }
        }

        let mut store = MemNodeStore::new();
        let mut ta = ProllyTree::new();
        for (k, v) in &a { ta.insert(k.clone(), v.clone()); }
        let root_a = ta.commit(&mut store).unwrap();
        let mut tb = ProllyTree::new();
        for (k, v) in &b_map { tb.insert(k.clone(), v.clone()); }
        let root_b = tb.commit(&mut store).unwrap();

        let changes = ProllyTree::diff(&store, &root_a, &root_b).unwrap();

        // Apply changes to a's map and check it equals b's map.
        let mut patched = a.clone();
        for c in &changes {
            match c {
                Change::Added(k, v) => { patched.insert(k.clone(), v.clone()); }
                Change::Removed(k, _) => { patched.remove(k); }
                Change::Modified(k, _, v) => { patched.insert(k.clone(), v.clone()); }
            }
        }
        prop_assert_eq!(patched, b_map);
    }
}

/// FORMAT FREEZE: a fixed entry set must always produce this exact root hash.
///
/// This pins the entire on-disk pipeline — the content-defined split function,
/// the node byte encoding, and the identity hash — to a known answer. Any change
/// that would alter stored root hashes (hence every repository's identities)
/// fails here. Updating this constant is a deliberate format migration, not a
/// test fix. See `docs/adr/0003-prolly-tree.md` and `got_prolly::FORMAT_VERSION`.
#[test]
fn frozen_format_golden_root() {
    assert_eq!(got_prolly::FORMAT_VERSION, 1);
    let mut store = MemNodeStore::new();
    let mut t = ProllyTree::new();
    for i in 0..1000u32 {
        t.insert(
            format!("asset/{i:06}").into_bytes(),
            format!("v={}", i * 3 % 97).into_bytes(),
        );
    }
    let root = t.commit(&mut store).unwrap();
    assert_eq!(
        root.to_prefixed_hex(),
        "sha256:39dcd20e51e1f4aff53ff164fcdc41794f35f8b6bdea85f2e04b2cdaffef51fc",
        "prolly on-disk format changed — this is a repository-format migration, \
         not a test fix (see ADR-0003)"
    );
}

/// CI gate: a single-entry change on a mid-size tree must diff by visiting only
/// a sliver of the tree (fails if diff regresses to O(tree)).
#[test]
fn diff_stays_proportional_to_change() {
    let n = 5_000usize;
    let mut store = MemNodeStore::new();
    let mut base = ProllyTree::new();
    for i in 0..n {
        base.insert(
            format!(
                "sys00/clu00/nod{:02}/cee00/cm{:02}/p{:03}",
                i / 1000,
                (i / 64) % 16,
                i % 64
            )
            .into_bytes(),
            format!("sp={}", i % 100).into_bytes(),
        );
    }
    let root0 = base.commit(&mut store).unwrap();
    let total = store.distinct_nodes();

    let mut edited = base.clone();
    let key = b"sys00/clu00/nod02/cee00/cm00/p001".to_vec();
    edited.insert(key, b"sp=CHANGED".to_vec());
    let root1 = edited.commit(&mut store).unwrap();

    let (changes, stats) = ProllyTree::diff_with_stats(&store, &root0, &root1).unwrap();
    assert_eq!(changes.len(), 1);
    assert!(
        stats.nodes_visited * 20 < total,
        "1-change diff visited {} of {total} nodes — not proportional",
        stats.nodes_visited
    );
}
