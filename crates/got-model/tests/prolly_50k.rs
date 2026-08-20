//! 50k-node plant: history independence, structural sharing, diff proportionality.

use got_model::{
    codec, synthetic_parameter_count, synthetic_plant, AssetTree, ChunkStore, MemoryChunkStore,
    ProllyAssetTree, TreeDiff,
};

fn load(
    order: impl Iterator<Item = got_model::AssetNode>,
    store: MemoryChunkStore,
) -> ProllyAssetTree<MemoryChunkStore> {
    let mut tree = ProllyAssetTree::new(store);
    for node in order {
        let bytes = codec::to_cbor(&node).unwrap();
        tree.insert(node.asset_id.as_bytes(), &bytes).unwrap();
    }
    tree.seal().unwrap();
    tree
}

#[test]
fn synthetic_plant_has_at_least_50k_parameters() {
    assert!(synthetic_parameter_count() >= 50_000);
    let n_params = synthetic_plant()
        .into_iter()
        .filter(|n| n.level == got_model::AssetLevel::Parameter)
        .count();
    assert_eq!(n_params, synthetic_parameter_count());
}

#[test]
fn history_independence_on_50k_plant() {
    let plant = synthetic_plant();
    assert!(plant.len() >= 50_000);
    let store_a = MemoryChunkStore::new();
    let store_b = MemoryChunkStore::new();
    let t_fwd = load(plant.iter().cloned(), store_a);
    let t_rev = load(plant.into_iter().rev(), store_b);
    assert_eq!(
        t_fwd.root_hash().unwrap(),
        t_rev.root_hash().unwrap(),
        "permuted insert order must not change the root"
    );
}

#[test]
fn structural_sharing_on_adjacent_versions() {
    let plant = synthetic_plant();
    let store = MemoryChunkStore::new();
    let t1 = load(plant.iter().cloned(), store.clone());
    let chunks_v1 = store.len().unwrap();
    assert!(chunks_v1 > 0);

    let mut t2 = t1.clone();
    // Flip ten parameter payloads.
    let mut flipped = 0usize;
    for node in &plant {
        if node.level == got_model::AssetLevel::Parameter {
            let mut n = node.clone();
            n.payload = b"v1-changed".to_vec();
            t2.insert(n.asset_id.as_bytes(), &codec::to_cbor(&n).unwrap())
                .unwrap();
            flipped += 1;
            if flipped == 10 {
                break;
            }
        }
    }
    t2.seal().unwrap();
    let chunks_v2 = store.len().unwrap();
    let grown = chunks_v2 - chunks_v1;

    // Vast majority of nodes are shared: growth is a handful of path-copies,
    // not a second copy of the tree.
    assert!(
        grown * 20 < chunks_v1,
        "chunk-store growth {grown} vs v1 size {chunks_v1} (v2 {chunks_v2}); sharing regressed"
    );

    let diff: TreeDiff = t1.diff(&t2).unwrap();
    assert_eq!(diff.puts.len(), 10);
    assert!(diff.deletes.is_empty());
}

#[test]
fn diff_visits_o_change_not_o_tree() {
    let plant = synthetic_plant();
    let store = MemoryChunkStore::new();
    let t1 = load(plant.iter().cloned(), store.clone());
    let mut t2 = t1.clone();
    let mut flipped = 0usize;
    for node in &plant {
        if node.level == got_model::AssetLevel::Parameter {
            let mut n = node.clone();
            n.payload = b"delta".to_vec();
            t2.insert(n.asset_id.as_bytes(), &codec::to_cbor(&n).unwrap())
                .unwrap();
            flipped += 1;
            if flipped == 1 {
                break;
            }
        }
    }
    t2.seal().unwrap();
    let diff = t1.diff(&t2).unwrap();
    assert_eq!(diff.change_count(), 1);
    // A 1-key change must not visit the whole 50k-leaf tree. Height × fanout
    // is a few dozen nodes; 512 is a generous CI ceiling that still fails if
    // someone replaces diff with a full scan (which visits ~50k).
    assert!(
        diff.nodes_visited < 512,
        "diff visited {} nodes — looks O(tree)",
        diff.nodes_visited
    );
    assert!(
        diff.nodes_visited < plant.len() / 50,
        "visited {} of {} entries",
        diff.nodes_visited,
        plant.len()
    );
}
