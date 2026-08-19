//! `got-model` — the object model that the storage engine persists.
//!
//! M2 builds: the **asset graph** (`AssetNode`, keyed by a stable rename-safe
//! GUID, with redundant `physical_instances` reconciled by the I5 rule), the
//! **bitemporal** `Commit` (I4: `transaction_time` always, `effective_time`
//! resolved from the ledger), the append-only **ledger** (reftable-style
//! chained blocks, tombstones, geometric compaction; every event carries both
//! time axes and an author class, I6), and typed **Baselines** with compliance
//! validation.
//!
//! The asset graph is stored in a content-defined B-tree behind the
//! [`AssetTree`] trait (backend: `got-prolly`; see ADR-0003), whose nodes are
//! objects in the M1 chunk store — so adjacent versions share the vast majority
//! of nodes.

#![forbid(unsafe_code)]

pub mod asset;
pub mod baseline;
pub mod commit;
pub mod error;
pub mod ledger;
pub mod model;
pub mod time;
pub mod tree;

pub use asset::{
    reconcile_instances, AssetId, AssetLevel, AssetNode, FaultEvent, PhysicalInstance,
};
pub use baseline::{Baseline, BaselineError, Regime};
pub use commit::{AuthorClass, Commit, CommitMeta, HistorianRef, Signature, SisDualApproval};
pub use error::{ModelError, Result};
pub use ledger::{EventKind, LedgerBlock, LedgerEvent};
pub use model::{CommitOutcome, Model};
pub use time::Timestamp;
pub use tree::{AssetTree, ProllyAssetTree};

/// The milestone at which this crate gained real behavior.
pub const IMPLEMENTED_IN: got_core::Milestone = got_core::Milestone::M2;
