//! I4: "state as recorded at T" vs "state effective on plant at T".
//!
//! Fixture: a parameter change is recorded Monday and loaded Wednesday.
//! A Tuesday query on the two axes must disagree.

use got_model::{
    first_parameter_id, harvest_actor, EventKind, Repository, TimeAxis, MONDAY_RECORDED,
    TUESDAY_NOON, WEDNESDAY_LOADED,
};

#[test]
fn recorded_monday_loaded_wednesday() {
    let mut repo = Repository::memory().unwrap();

    // Sunday baseline: parameter payload v0.
    let mut node = got_model::AssetNode {
        asset_id: first_parameter_id(),
        level: got_model::AssetLevel::Parameter,
        name: "TIC-101.SP".into(),
        parent_id: None,
        physical_instances: Default::default(),
        payload: b"72.0".to_vec(),
    };
    repo.put_asset(&node).unwrap();
    repo.record(
        harvest_actor(),
        got_core::Timestamp::from_millis(MONDAY_RECORDED.as_millis() - 86_400_000),
        Some(got_core::Timestamp::from_millis(
            MONDAY_RECORDED.as_millis() - 86_400_000,
        )),
        None,
        "initial harvest".into(),
        true,
        EventKind::Harvest,
    )
    .unwrap();

    // Monday: change is recorded, not yet loaded.
    node.payload = b"80.0".to_vec();
    repo.put_asset(&node).unwrap();
    let monday = repo
        .record(
            harvest_actor(),
            MONDAY_RECORDED,
            None, // not loaded
            None,
            "SP 72 → 80, recorded, awaiting load".into(),
            true,
            EventKind::ChangeOrder,
        )
        .unwrap();
    assert!(monday.effective_time.is_none());

    // Wednesday: load onto the plant.
    repo.load_commit(monday.id, WEDNESDAY_LOADED, harvest_actor())
        .unwrap();

    let recorded_tue = TimeAxis::recorded(TUESDAY_NOON);
    let effective_tue = TimeAxis::effective(TUESDAY_NOON);
    let effective_thu = TimeAxis::effective(got_core::Timestamp::from_millis(
        WEDNESDAY_LOADED.as_millis() + 86_400_000,
    ));

    let rec = repo.asset_at(first_parameter_id(), recorded_tue).unwrap();
    let eff_tue = repo.asset_at(first_parameter_id(), effective_tue).unwrap();
    let eff_thu = repo.asset_at(first_parameter_id(), effective_thu).unwrap();

    // As recorded on Tuesday: got already has the Monday change.
    assert_eq!(rec.as_ref().unwrap().payload, b"80.0");
    // Effective on the plant on Tuesday: still the Sunday value (load is Wednesday).
    assert_eq!(eff_tue.as_ref().unwrap().payload, b"72.0");
    // Effective on Thursday: the Monday change has been loaded.
    assert_eq!(eff_thu.as_ref().unwrap().payload, b"80.0");

    // The two Tuesday answers are different — the I4 acceptance gate.
    assert_ne!(
        rec.as_ref().unwrap().payload,
        eff_tue.as_ref().unwrap().payload
    );

    let log_rec: Vec<_> = repo.log(recorded_tue);
    let log_eff: Vec<_> = repo.log(effective_tue);
    assert!(log_rec.len() > log_eff.len());
}
