//! I5: two physical instances diverge → FaultEvent emitted, no commit created.

use std::collections::BTreeMap;

use got_model::{
    harvest_actor, harvest_instances, redundant_node_id, AssetLevel, AssetNode, EventKind,
    InstanceHarvest, InstanceId, Repository, MONDAY_RECORDED,
};

#[test]
fn divergence_is_a_fault_not_a_commit() {
    let mut repo = Repository::memory().unwrap();
    let id = redundant_node_id();
    let node = AssetNode {
        asset_id: id,
        level: AssetLevel::Node,
        name: "C300-01".into(),
        parent_id: None,
        physical_instances: [InstanceId::new("primary"), InstanceId::new("secondary")]
            .into_iter()
            .collect(),
        payload: b"agreed".to_vec(),
    };
    repo.put_asset(&node).unwrap();
    let before = repo
        .record(
            harvest_actor(),
            MONDAY_RECORDED,
            Some(MONDAY_RECORDED),
            None,
            "paired C300 harvested".into(),
            true,
            EventKind::Harvest,
        )
        .unwrap();

    let mut readings = BTreeMap::new();
    readings.insert(InstanceId::new("primary"), b"cfg-A".to_vec());
    readings.insert(InstanceId::new("secondary"), b"cfg-B".to_vec());

    let fault = repo
        .harvest_redundant(
            id,
            &readings,
            MONDAY_RECORDED,
            Some(MONDAY_RECORDED),
            harvest_actor(),
        )
        .unwrap();

    assert!(fault.is_some(), "divergence must raise a FaultEvent");
    let fault = fault.unwrap();
    assert_eq!(fault.asset_id, id);
    assert_eq!(fault.instance_hashes.len(), 2);

    // No new commit.
    assert_eq!(repo.commits().len(), 1);
    assert_eq!(repo.head(), Some(before.id));
    assert_eq!(repo.faults().len(), 1);
    assert!(repo
        .events()
        .iter()
        .any(|e| e.kind == EventKind::Fault && e.commit_id.is_none()));

    // Direct helper agrees.
    match harvest_instances(id, &readings, MONDAY_RECORDED, None, harvest_actor()).unwrap() {
        InstanceHarvest::Diverged { .. } => {}
        InstanceHarvest::Consistent { .. } => panic!("expected divergence"),
    }
}

#[test]
fn agreeing_instances_are_not_a_fault() {
    let mut readings = BTreeMap::new();
    readings.insert(InstanceId::new("primary"), b"cfg-A".to_vec());
    readings.insert(InstanceId::new("secondary"), b"cfg-A".to_vec());
    match harvest_instances(
        redundant_node_id(),
        &readings,
        MONDAY_RECORDED,
        None,
        harvest_actor(),
    )
    .unwrap()
    {
        InstanceHarvest::Consistent { payload } => assert_eq!(payload, b"cfg-A"),
        InstanceHarvest::Diverged { .. } => panic!("agreed instances must not fault"),
    }
}

#[test]
fn human_cannot_author_a_harvest() {
    use got_model::human_actor;
    let mut readings = BTreeMap::new();
    readings.insert(InstanceId::new("primary"), b"x".to_vec());
    let err = harvest_instances(
        redundant_node_id(),
        &readings,
        MONDAY_RECORDED,
        None,
        human_actor(),
    );
    assert!(err.is_err());
}
