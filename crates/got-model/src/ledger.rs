//! The bitemporal, append-only ledger.
//!
//! Events are grouped into content-addressed **blocks** chained by a `prev`
//! pointer (reftable-style binary blocks). The chain head is a durable ref
//! (`LEDGER_HEAD`); blocks live in the object store. Every event carries both
//! time axes (I4) and an actor with its author class (I6). Tombstone events
//! supersede earlier ones; [`crate::Model::compact_ledger`] merges the chain
//! geometrically, dropping superseded events.
//!
//! The projection (walking the chain to a flat event list) is a pure function
//! of the durable blocks — recomputable, same doctrine as the SQLite index.

use got_core::Digest;
use serde::{Deserialize, Serialize};

use crate::asset::AssetId;
use crate::commit::AuthorClass;
use crate::time::Timestamp;

/// The kind of a ledger event (append-only audit trail).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum EventKind {
    /// Read-only capture from a plant/export.
    Harvest,
    /// Live-vs-baseline drift observed.
    DriftDetected,
    /// A signed human management-of-change commit.
    ChangeOrder,
    /// An approval was granted.
    Approve,
    /// A deploy was staged (phase 1).
    StageDeploy,
    /// A deploy was committed / loaded onto the plant (phase 2) — sets a
    /// commit's effective time.
    CommitDeploy,
    /// A three-way reconcile decision.
    Reconcile,
    /// A baseline was recorded.
    Baseline,
    /// A proof-test attestation (v2).
    ProofTestAttest,
    /// Redundant instances diverged (I5) — a fault, not a commit.
    Fault,
}

/// A single append-only ledger event.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LedgerEvent {
    /// What happened.
    pub kind: EventKind,
    /// When got recorded it (I4).
    pub transaction_time: Timestamp,
    /// When it applied on the plant, if known (I4).
    pub effective_time: Option<Timestamp>,
    /// Who/what did it.
    pub actor: String,
    /// The actor's class (I6).
    pub actor_class: AuthorClass,
    /// The asset concerned, if any.
    pub subject: Option<AssetId>,
    /// A related commit, if any.
    pub commit: Option<Digest>,
    /// Free-text detail.
    pub detail: String,
    /// Whether this event supersedes an earlier one (tombstone).
    pub tombstone: bool,
}

impl LedgerEvent {
    /// A convenience constructor with the optional fields defaulted.
    pub fn new(
        kind: EventKind,
        transaction_time: Timestamp,
        actor: impl Into<String>,
        actor_class: AuthorClass,
    ) -> Self {
        LedgerEvent {
            kind,
            transaction_time,
            effective_time: None,
            actor: actor.into(),
            actor_class,
            subject: None,
            commit: None,
            detail: String::new(),
            tombstone: false,
        }
    }
}

/// A chained block of events (reftable-style binary block).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LedgerBlock {
    /// Prior block in the chain (None at the tail/oldest).
    pub prev: Option<Digest>,
    /// Events in this block, in append order.
    pub events: Vec<LedgerEvent>,
}
