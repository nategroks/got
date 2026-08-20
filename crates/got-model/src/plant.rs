//! Synthetic plant graphs and the Monday-recorded / Wednesday-loaded fixture.

use got_core::{AuthorClass, Timestamp};

use crate::asset::{AssetLevel, AssetNode};
use crate::id::{Actor, AssetId, InstanceId};

/// Monday 2026-08-17T10:00:00.000Z — the change is *recorded*.
pub const MONDAY_RECORDED: Timestamp = Timestamp::from_millis(1_786_960_800_000);
/// Tuesday 2026-08-18T12:00:00.000Z — in between record and load.
pub const TUESDAY_NOON: Timestamp = Timestamp::from_millis(1_787_054_400_000);
/// Wednesday 2026-08-19T14:00:00.000Z — the change is *loaded* onto the plant.
pub const WEDNESDAY_LOADED: Timestamp = Timestamp::from_millis(1_787_148_000_000);

/// Shape of the ≥50 000-parameter synthetic plant:
/// 1 system × 5 clusters × 10 nodes × 4 CEE × 5 CM × 50 parameters = 50 000 params.
pub const SYNTH_CLUSTERS: u16 = 5;
pub const SYNTH_NODES_PER_CLUSTER: u16 = 10;
pub const SYNTH_CEE_PER_NODE: u16 = 4;
pub const SYNTH_CM_PER_CEE: u16 = 5;
pub const SYNTH_PARAMS_PER_CM: u16 = 50;

/// Build the synthetic plant. Parameter count is `clusters * nodes * cee * cm * params`.
pub fn synthetic_plant() -> Vec<AssetNode> {
    let mut out = Vec::with_capacity(52_000);
    let system = AssetNode {
        asset_id: AssetId::from_parts(AssetLevel::System.rank(), 0, 0, 0, 0, 0),
        level: AssetLevel::System,
        name: "plant-0".into(),
        parent_id: None,
        physical_instances: Default::default(),
        payload: b"experion".to_vec(),
    };
    out.push(system.clone());
    for c in 0..SYNTH_CLUSTERS {
        let cluster = AssetNode {
            asset_id: AssetId::from_parts(AssetLevel::Cluster.rank(), c, 0, 0, 0, 0),
            level: AssetLevel::Cluster,
            name: format!("cluster-{c}"),
            parent_id: Some(system.asset_id),
            physical_instances: Default::default(),
            payload: vec![],
        };
        out.push(cluster.clone());
        for n in 0..SYNTH_NODES_PER_CLUSTER {
            let node = AssetNode {
                asset_id: AssetId::from_parts(AssetLevel::Node.rank(), c, n, 0, 0, 0),
                level: AssetLevel::Node,
                name: format!("node-{c}-{n}"),
                parent_id: Some(cluster.asset_id),
                physical_instances: [InstanceId::new("primary"), InstanceId::new("secondary")]
                    .into_iter()
                    .collect(),
                payload: vec![],
            };
            out.push(node.clone());
            for e in 0..SYNTH_CEE_PER_NODE {
                let cee = AssetNode {
                    asset_id: AssetId::from_parts(AssetLevel::Cee.rank(), c, n, e, 0, 0),
                    level: AssetLevel::Cee,
                    name: format!("cee-{c}-{n}-{e}"),
                    parent_id: Some(node.asset_id),
                    physical_instances: Default::default(),
                    payload: vec![],
                };
                out.push(cee.clone());
                for m in 0..SYNTH_CM_PER_CEE {
                    let cm = AssetNode {
                        asset_id: AssetId::from_parts(AssetLevel::Cm.rank(), c, n, e, m, 0),
                        level: AssetLevel::Cm,
                        name: format!("cm-{c}-{n}-{e}-{m}"),
                        parent_id: Some(cee.asset_id),
                        physical_instances: Default::default(),
                        payload: vec![],
                    };
                    out.push(cm.clone());
                    for p in 0..SYNTH_PARAMS_PER_CM {
                        out.push(AssetNode {
                            asset_id: AssetId::from_parts(
                                AssetLevel::Parameter.rank(),
                                c,
                                n,
                                e,
                                m,
                                p,
                            ),
                            level: AssetLevel::Parameter,
                            name: format!("p-{c}-{n}-{e}-{m}-{p}"),
                            parent_id: Some(cm.asset_id),
                            physical_instances: Default::default(),
                            payload: format!("v0-{p}").into_bytes(),
                        });
                    }
                }
            }
        }
    }
    out
}

/// Count of parameter-level nodes in [`synthetic_plant`].
#[must_use]
pub fn synthetic_parameter_count() -> usize {
    SYNTH_CLUSTERS as usize
        * SYNTH_NODES_PER_CLUSTER as usize
        * SYNTH_CEE_PER_NODE as usize
        * SYNTH_CM_PER_CEE as usize
        * SYNTH_PARAMS_PER_CM as usize
}

/// The C300-style redundant node used by the I5 fixture (cluster 0, node 0).
#[must_use]
pub fn redundant_node_id() -> AssetId {
    AssetId::from_parts(AssetLevel::Node.rank(), 0, 0, 0, 0, 0)
}

/// First parameter of the plant (cluster 0, node 0, cee 0, cm 0, p 0).
#[must_use]
pub fn first_parameter_id() -> AssetId {
    AssetId::from_parts(AssetLevel::Parameter.rank(), 0, 0, 0, 0, 0)
}

/// Harvest actor (I6-legal).
#[must_use]
pub fn harvest_actor() -> Actor {
    Actor::new("cee-harvest", AuthorClass::Process)
}

/// Human change-order actor.
#[must_use]
pub fn human_actor() -> Actor {
    Actor::new("jsmith", AuthorClass::Human)
}
