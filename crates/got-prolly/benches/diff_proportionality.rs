//! Diff-proportionality benchmark and **CI gate** (M2 bar b).
//!
//! Builds a ≥50,000-entry asset-shaped tree, then diffs versions that differ by
//! 1 / 100 / 1000 entries. It asserts that a small-change diff visits only a
//! tiny fraction of the tree — failing (non-zero exit) if diff ever regresses to
//! O(tree). No criterion dependency: a plain `fn main` timed with `Instant`.
//!
//! Run: `cargo bench -p got-prolly` (or `cargo run --release --bench
//! diff_proportionality`).

use std::time::Instant;

use got_prolly::{MemNodeStore, ProllyTree};

const N: usize = 50_000;

/// Build the synthetic plant asset graph, flattened to sorted path keys shaped
/// like system→cluster→node→CEE→CM→parameter.
fn build_entries() -> Vec<(Vec<u8>, Vec<u8>)> {
    let mut out = Vec::with_capacity(N);
    let mut i = 0u64;
    'outer: for sys in 0..4 {
        for clu in 0..4 {
            for nod in 0..8 {
                for cee in 0..4 {
                    for cm in 0..16 {
                        for p in 0..64 {
                            let key = format!(
                                "sys{sys:02}/clu{clu:02}/nod{nod:02}/cee{cee:02}/cm{cm:02}/p{p:03}"
                            );
                            let val = format!("setpoint={}", i * 7 % 1000);
                            out.push((key.into_bytes(), val.into_bytes()));
                            i += 1;
                            if out.len() >= N {
                                break 'outer;
                            }
                        }
                    }
                }
            }
        }
    }
    out
}

fn main() {
    let entries = build_entries();
    assert!(
        entries.len() >= 50_000,
        "need ≥50k nodes, got {}",
        entries.len()
    );

    let mut store = MemNodeStore::new();
    let mut base = ProllyTree::new();
    for (k, v) in &entries {
        base.insert(k.clone(), v.clone());
    }
    let t0 = Instant::now();
    let root0 = base.commit(&mut store).unwrap();
    let build_ms = t0.elapsed().as_secs_f64() * 1e3;
    let total_nodes = store.distinct_nodes();

    // Structural sharing: a single value edit should add only ~depth new nodes.
    let mut one = base.clone();
    one.insert(entries[N / 2].0.clone(), b"setpoint=CHANGED".to_vec());
    let before = store.distinct_nodes();
    let root1 = one.commit(&mut store).unwrap();
    let new_nodes = store.distinct_nodes() - before;
    let shared_pct = 100.0 * (1.0 - new_nodes as f64 / total_nodes as f64);

    println!("built {N} entries → {total_nodes} distinct nodes in {build_ms:.1} ms");
    println!("1-value edit added {new_nodes} nodes ({shared_pct:.2}% shared)");
    println!();
    println!(
        "{:>10} | {:>14} | {:>12}",
        "changes", "nodes_visited", "diff_time_us"
    );
    println!("{:-<10}-+-{:-<14}-+-{:-<12}", "", "", "");

    let mut prev_visited = 0usize;
    for &changes in &[1usize, 100, 1000] {
        let mut edited = base.clone();
        for c in 0..changes {
            let idx = (c * (N / changes.max(1))) % N;
            edited.insert(
                entries[idx].0.clone(),
                format!("setpoint=E{c}").into_bytes(),
            );
        }
        let rootk = edited.commit(&mut store).unwrap();

        // Time the diff over several iterations for a stable reading.
        let iters = 50;
        let t = Instant::now();
        let mut visited = 0;
        let mut diff_len = 0;
        for _ in 0..iters {
            let (changes_vec, stats) = ProllyTree::diff_with_stats(&store, &root0, &rootk).unwrap();
            visited = stats.nodes_visited;
            diff_len = changes_vec.len();
        }
        let us = t.elapsed().as_secs_f64() * 1e6 / iters as f64;
        println!("{changes:>10} | {visited:>14} | {us:>12.1}");
        assert_eq!(
            diff_len, changes,
            "diff must report exactly {changes} changes"
        );

        // GATE: work is O(change), not O(tree). Each change touches its leaf
        // plus at most `depth` ancestors; ancestors are shared across nearby
        // changes, so visits stay within a small constant per change. If diff
        // regressed to a full O(tree) walk, a 1-change diff would blow this
        // bound (it would visit ~`total_nodes`).
        let depth_slack = 8;
        assert!(
            visited <= changes * depth_slack + depth_slack,
            "diff visited {visited} nodes for {changes} changes (bound {}) — \
             not proportional to change",
            changes * depth_slack + depth_slack
        );
        assert!(
            visited >= prev_visited,
            "visits should grow with change size"
        );
        prev_visited = visited;
    }

    // A single-change diff must be minuscule relative to the tree.
    let (_, one_stats) = ProllyTree::diff_with_stats(&store, &root0, &root1).unwrap();
    assert!(
        one_stats.nodes_visited * 50 < total_nodes,
        "1-change diff visited {} of {total_nodes} nodes — not proportional",
        one_stats.nodes_visited
    );
    println!();
    println!(
        "GATE PASSED: 1-change diff visits {} of {} nodes ({:.3}%)",
        one_stats.nodes_visited,
        total_nodes,
        100.0 * one_stats.nodes_visited as f64 / total_nodes as f64
    );
    assert!(
        new_nodes * 20 < total_nodes,
        "structural sharing insufficient"
    );
}
