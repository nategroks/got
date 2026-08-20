//! Diff-proportionality bench. Fails (nonzero exit) if a 1-key diff regresses
//! to O(tree). Run with `cargo bench -p got-model`.

use std::time::Instant;

use got_model::{codec, synthetic_plant, AssetTree, ChunkStore, MemoryChunkStore, ProllyAssetTree};

fn main() {
    let plant = synthetic_plant();
    let n = plant.len();
    eprintln!("plant nodes: {n} (params ≥ 50 000)");

    let store = MemoryChunkStore::new();
    let mut t1 = ProllyAssetTree::new(store.clone());
    let t_build = Instant::now();
    for node in &plant {
        t1.insert(node.asset_id.as_bytes(), &codec::to_cbor(node).unwrap())
            .unwrap();
    }
    t1.seal().unwrap();
    eprintln!("build+seal: {:?}", t_build.elapsed());
    let chunks_v1 = store.len().unwrap();

    // 1-key change
    let mut t2 = t1.clone();
    let mut target = plant
        .iter()
        .find(|n| n.level == got_model::AssetLevel::Parameter)
        .cloned()
        .expect("parameter");
    target.payload = b"bench-1".to_vec();
    t2.insert(
        target.asset_id.as_bytes(),
        &codec::to_cbor(&target).unwrap(),
    )
    .unwrap();
    t2.seal().unwrap();

    let t_diff1 = Instant::now();
    let d1 = t1.diff(&t2).unwrap();
    let dt1 = t_diff1.elapsed();

    // 100-key change
    let mut t3 = t1.clone();
    let mut flipped = 0usize;
    for node in &plant {
        if node.level == got_model::AssetLevel::Parameter {
            let mut n = node.clone();
            n.payload = b"bench-100".to_vec();
            t3.insert(n.asset_id.as_bytes(), &codec::to_cbor(&n).unwrap())
                .unwrap();
            flipped += 1;
            if flipped == 100 {
                break;
            }
        }
    }
    t3.seal().unwrap();
    let t_diff100 = Instant::now();
    let d100 = t1.diff(&t3).unwrap();
    let dt100 = t_diff100.elapsed();

    // Naive O(n) scan of both maps, for comparison.
    let t_scan = Instant::now();
    let mut naive = 0usize;
    for node in &plant {
        let a = t1.get(node.asset_id.as_bytes());
        let b = t3.get(node.asset_id.as_bytes());
        if a != b {
            naive += 1;
        }
    }
    let dt_scan = t_scan.elapsed();

    let grown = store.len().unwrap() - chunks_v1;

    eprintln!(
        "diff 1-key:    {dt1:?}  visited={}  changes={}",
        d1.nodes_visited,
        d1.change_count()
    );
    eprintln!(
        "diff 100-key:  {dt100:?}  visited={}  changes={}",
        d100.nodes_visited,
        d100.change_count()
    );
    eprintln!("naive 100-key scan: {dt_scan:?}  mismatches={naive}");
    eprintln!("chunk growth after 1+100 edits (shared store): {grown} (v1 nodes {chunks_v1})");

    // Threshold: a 1-key diff must visit far fewer nodes than the tree.
    const MAX_VISITED_1: usize = 512;
    if d1.nodes_visited >= MAX_VISITED_1 {
        eprintln!(
            "FAIL: 1-key diff visited {} nodes (ceiling {MAX_VISITED_1}) — O(tree) regression",
            d1.nodes_visited
        );
        std::process::exit(1);
    }
    if d1.change_count() != 1 || d100.change_count() != 100 {
        eprintln!(
            "FAIL: unexpected change counts {} / {}",
            d1.change_count(),
            d100.change_count()
        );
        std::process::exit(1);
    }
    eprintln!("PASS: diff is proportional to the change, not the tree");
}
