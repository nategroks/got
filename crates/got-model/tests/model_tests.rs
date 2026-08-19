//! M2 object-model acceptance tests: bitemporal queries (I4), I5 divergence
//! (fault, not a commit), and structural sharing measured via chunk-store
//! growth.

use got_core::{Digest, HashAlgo};
use got_model::{
    AssetId, AssetLevel, AssetNode, AssetTree, AuthorClass, CommitMeta, CommitOutcome, Model,
    PhysicalInstance, Timestamp,
};

fn id(n: u64) -> AssetId {
    let mut b = [0u8; 16];
    b[..8].copy_from_slice(&n.to_be_bytes());
    AssetId::new(b)
}

fn param(a: AssetId, name: &str, value: &[u8]) -> AssetNode {
    let mut n = AssetNode::new(a, AssetLevel::Parameter, name);
    n.value = value.to_vec();
    n
}

fn meta(day: i64, class: AuthorClass, msg: &str) -> CommitMeta {
    CommitMeta {
        author: "engineer".into(),
        author_class: class,
        transaction_time: Timestamp::from_days(day),
        work_order_ref: None,
        message: msg.into(),
    }
}

fn committed(o: CommitOutcome) -> Digest {
    match o {
        CommitOutcome::Committed { commit, .. } => commit,
        CommitOutcome::Fault { .. } => panic!("expected a commit, got a fault"),
    }
}

// ---------------------------------------------------------------------------
// I4 — bitemporal: recorded-time vs effective-time answer differently.
// ---------------------------------------------------------------------------

#[test]
fn bitemporal_recorded_vs_effective() {
    let dir = tempfile::tempdir().unwrap();
    let mut m = Model::init(dir.path()).unwrap();
    let a = id(1);

    // Sunday (day 0): baseline SP=1.0, recorded and effective the same day.
    let c0 = committed(
        m.commit_assets(
            vec![param(a, "SP", b"1.0")],
            meta(0, AuthorClass::Human, "baseline"),
        )
        .unwrap(),
    );
    m.mark_effective(
        &c0,
        Timestamp::from_days(0),
        Timestamp::from_days(0),
        "op",
        AuthorClass::Node,
    )
    .unwrap();

    // Monday (day 1): change SP=2.0, recorded — but not yet loaded on the plant.
    let c1 = committed(
        m.commit_assets(
            vec![param(a, "SP", b"2.0")],
            meta(1, AuthorClass::Human, "raise SP"),
        )
        .unwrap(),
    );
    // Loaded onto the plant Wednesday (day 3).
    m.mark_effective(
        &c1,
        Timestamp::from_days(3),
        Timestamp::from_days(3),
        "op",
        AuthorClass::Node,
    )
    .unwrap();

    // Tuesday (day 2), two axes:
    let recorded = m
        .state_as_recorded_at(Timestamp::from_days(2))
        .unwrap()
        .unwrap();
    let effective = m
        .state_effective_at(Timestamp::from_days(2))
        .unwrap()
        .unwrap();

    // As recorded: the Monday change is visible.
    assert_eq!(
        recorded.get(&a).unwrap().value,
        b"2.0",
        "recorded axis should see Monday's change"
    );
    // As effective on the plant: still the Sunday value (loaded only Wednesday).
    assert_eq!(
        effective.get(&a).unwrap().value,
        b"1.0",
        "effective axis must not see it yet"
    );
    assert_ne!(
        recorded.get(&a).unwrap().value,
        effective.get(&a).unwrap().value
    );

    // After Wednesday, both axes agree.
    let eff_thu = m
        .state_effective_at(Timestamp::from_days(4))
        .unwrap()
        .unwrap();
    assert_eq!(eff_thu.get(&a).unwrap().value, b"2.0");
}

// ---------------------------------------------------------------------------
// I5 — redundant instances diverge → FaultEvent, no commit.
// ---------------------------------------------------------------------------

#[test]
fn i5_divergence_is_a_fault_not_a_commit() {
    let dir = tempfile::tempdir().unwrap();
    let mut m = Model::init(dir.path()).unwrap();
    let a = id(7);

    let mut node = AssetNode::new(a, AssetLevel::Parameter, "C300-SP");
    node.physical_instances = vec![
        PhysicalInstance {
            instance_id: "primary".into(),
            value_hash: HashAlgo::Sha256.hash(b"1.0"),
        },
        PhysicalInstance {
            instance_id: "secondary".into(),
            value_hash: HashAlgo::Sha256.hash(b"1.1"),
        },
    ];

    let outcome = m
        .commit_assets(vec![node], meta(0, AuthorClass::Node, "harvest"))
        .unwrap();
    match outcome {
        CommitOutcome::Fault { faults } => {
            assert_eq!(faults.len(), 1);
            assert_eq!(faults[0].asset_id, a);
        }
        CommitOutcome::Committed { .. } => panic!("divergence must not create a commit"),
    }

    // No commit was created…
    assert!(
        m.head().unwrap().is_none(),
        "no HEAD should exist after a fault"
    );
    // …but a Fault event is on the ledger.
    let faults = m
        .raw_events()
        .unwrap()
        .into_iter()
        .filter(|e| matches!(e.kind, got_model::EventKind::Fault))
        .count();
    assert_eq!(faults, 1);

    // Agreeing instances commit normally as one.
    let mut ok = AssetNode::new(a, AssetLevel::Parameter, "C300-SP");
    ok.physical_instances = vec![
        PhysicalInstance {
            instance_id: "primary".into(),
            value_hash: HashAlgo::Sha256.hash(b"1.0"),
        },
        PhysicalInstance {
            instance_id: "secondary".into(),
            value_hash: HashAlgo::Sha256.hash(b"1.0"),
        },
    ];
    assert!(matches!(
        m.commit_assets(vec![ok], meta(1, AuthorClass::Node, "harvest"))
            .unwrap(),
        CommitOutcome::Committed { .. }
    ));
}

// ---------------------------------------------------------------------------
// Structural sharing at spec scale: two adjacent 50k-node versions share the
// vast majority of nodes — measured as chunk-store growth.
// ---------------------------------------------------------------------------

#[test]
fn adjacent_versions_share_nodes_via_chunk_store() {
    let dir = tempfile::tempdir().unwrap();
    let mut m = Model::init(dir.path()).unwrap();

    let n = 50_000u64;
    let nodes: Vec<AssetNode> = (0..n)
        .map(|i| param(id(i), "p", format!("sp={}", i % 100).as_bytes()))
        .collect();

    m.commit_assets(nodes, meta(0, AuthorClass::Node, "initial harvest"))
        .unwrap();
    let count0 = m.store().object_count().unwrap();
    assert!(
        count0 > 1000,
        "50k assets should store 1000+ tree-node objects, got {count0}"
    );

    // Change a single parameter and commit again.
    let changed = param(id(n / 2), "p", b"sp=CHANGED");
    m.commit_assets(
        vec![changed],
        meta(1, AuthorClass::Node, "one setpoint change"),
    )
    .unwrap();
    let count1 = m.store().object_count().unwrap();

    let grew = count1 - count0;
    let shared_pct = 100.0 * (1.0 - grew as f64 / count0 as f64);
    eprintln!("structural sharing: +{grew} objects on a 1-change commit ({shared_pct:.2}% shared)");
    // A one-parameter change rewrites only the path to the root (~tree depth)
    // plus the new commit + ledger block. Everything else is shared.
    assert!(grew < 40, "expected minimal growth, grew by {grew} objects");
    assert!(
        shared_pct > 97.0,
        "expected >97% sharing, got {shared_pct:.2}%"
    );
}

// ---------------------------------------------------------------------------
// AssetTree history independence: committing the same asset set in different
// orders yields the identical root.
// ---------------------------------------------------------------------------

#[test]
fn commit_order_does_not_affect_root() {
    let dir1 = tempfile::tempdir().unwrap();
    let dir2 = tempfile::tempdir().unwrap();
    let mut m1 = Model::init(dir1.path()).unwrap();
    let mut m2 = Model::init(dir2.path()).unwrap();

    let mut nodes: Vec<AssetNode> = (0..500u64)
        .map(|i| param(id(i), "p", format!("v={i}").as_bytes()))
        .collect();

    let r1 = match m1
        .commit_assets(nodes.clone(), meta(0, AuthorClass::Node, "a"))
        .unwrap()
    {
        CommitOutcome::Committed { root, .. } => root,
        _ => unreachable!(),
    };
    nodes.reverse();
    // Interleave a shuffle so it isn't merely reversed.
    nodes.sort_by_key(|nd| {
        let b = nd.asset_id.as_bytes();
        (b[7] as u32) ^ ((b[6] as u32) << 3)
    });
    let r2 = match m2
        .commit_assets(nodes, meta(0, AuthorClass::Node, "a"))
        .unwrap()
    {
        CommitOutcome::Committed { root, .. } => root,
        _ => unreachable!(),
    };
    assert_eq!(
        r1, r2,
        "asset-tree root must be independent of commit/insert order"
    );
}
