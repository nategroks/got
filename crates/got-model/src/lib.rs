//! `got-model` — the object model the storage engine persists.
//!
//! M2: Prolly-tree-backed asset graph, bitemporal commits, append-only ledger,
//! baselines, and I5 fault events.
//!
//! Invariants this crate encodes:
//! * **I4 BITEMPORAL** — every Commit and LedgerEvent carries both time axes.
//! * **I5 REDUNDANT-AS-ONE** — an AssetNode with redundant `physical_instances`
//!   versions as one; divergence is a fault event, not a commit.
//! * **I6 AUTHOR HONESTY** — harvested drift is authored by a process/node
//!   class, never a person.

#![forbid(unsafe_code)]

pub mod asset;
pub mod baseline;
pub mod codec;
pub mod commit;
pub mod error;
pub mod fault;
pub mod id;
pub mod ledger;
pub mod plant;
pub mod projection;
pub mod prolly;
pub mod query;
pub mod repo;
pub mod store;
pub mod tree;

pub use asset::{AssetLevel, AssetNode};
pub use baseline::{
    Baseline, Regime, CIP010_MONITORING_INTERVAL_MAX_DAYS, CIP010_REVIEW_DUE_MAX_DAYS,
};
pub use commit::{Commit, HistorianRef, Signature, SisDualApproval};
pub use error::ModelError;
pub use fault::{harvest_instances, FaultEvent, InstanceHarvest};
pub use id::{Actor, AssetId, InstanceId};
pub use ledger::{EventKind, Ledger, LedgerEvent};
pub use plant::{
    first_parameter_id, harvest_actor, human_actor, redundant_node_id, synthetic_parameter_count,
    synthetic_plant, MONDAY_RECORDED, TUESDAY_NOON, WEDNESDAY_LOADED,
};
pub use projection::SqliteProjection;
pub use prolly::{ProllyAssetTree, ProllyNode};
pub use query::{commit_visible, latest_commit, TimeAxis};
pub use repo::{format_asset, format_commit, Repository};
pub use store::{ChunkStore, FileChunkStore, MemoryChunkStore};
pub use tree::{AssetTree, TreeDiff};

/// The milestone at which this crate gained real behavior.
pub const IMPLEMENTED_IN: got_core::Milestone = got_core::Milestone::M2;
