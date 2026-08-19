//! The bitemporal `Commit` and its authorship (I4, I6).

use got_core::Digest;
use serde::{Deserialize, Serialize};

use crate::time::Timestamp;

/// Who or what authored a change (I6). Drift harvested from the plant is
/// **never** silently attributed to a person — it is `Process` or `Node`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum AuthorClass {
    /// A human engineer.
    Human,
    /// An automated process (e.g. an importer job).
    Process,
    /// A plant node reporting its own state (harvested drift).
    Node,
    /// An auto-tuner adjusting parameters.
    AutoTuner,
    /// A bulk importer.
    Importer,
}

impl AuthorClass {
    /// Stable lowercase label for display.
    pub fn label(self) -> &'static str {
        match self {
            AuthorClass::Human => "human",
            AuthorClass::Process => "process",
            AuthorClass::Node => "node",
            AuthorClass::AutoTuner => "auto-tuner",
            AuthorClass::Importer => "importer",
        }
    }
}

/// A cryptographic signature over a commit. **Verification is wired in M5**;
/// M2 only reserves the shape.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Signature {
    /// Signer identity.
    pub signer: String,
    /// Algorithm identifier (e.g. "ed25519").
    pub algo: String,
    /// Raw signature bytes.
    pub sig: Vec<u8>,
}

/// Two-person integrity approval for SIS (safety-instrumented systems).
/// Placeholder for M5 gating.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SisDualApproval {
    /// First approver.
    pub approver_a: String,
    /// Second approver (must differ from the first).
    pub approver_b: String,
}

/// Reserved link to a historian time range (attest, v2). Fields only.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HistorianRef {
    /// Opaque historian range reference.
    pub range: String,
}

/// A bitemporal commit (I4).
///
/// Stored content-addressed; its object hash is its identity. `effective_time`
/// and `signatures` are **annotations** resolved from the ledger / added later
/// (M5) — at creation they are `None`/empty and are never mutated in place, so
/// a commit's identity is stable.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Commit {
    /// Parent commit ids (empty for the first commit).
    pub parents: Vec<Digest>,
    /// Root hash of the asset-graph tree this commit captures.
    pub root: Digest,
    /// Who/what authored it (I6).
    pub author_class: AuthorClass,
    /// Author identity string.
    pub author: String,
    /// When got recorded this commit (always present).
    pub transaction_time: Timestamp,
    /// When it applied on the plant — `None` until a deploy/load sets it, which
    /// is recorded durably as a ledger event (never by mutating this object).
    pub effective_time: Option<Timestamp>,
    /// Optional management-of-change work-order reference.
    pub work_order_ref: Option<String>,
    /// Signatures (verification in M5).
    pub signatures: Vec<Signature>,
    /// Optional SIS dual approval (gating in M5).
    pub sis_dual_approval: Option<SisDualApproval>,
    /// Reserved historian link (v2).
    pub historian_ref: Option<HistorianRef>,
    /// Human-readable message.
    pub message: String,
}

/// Metadata supplied when creating a commit.
#[derive(Clone, Debug)]
pub struct CommitMeta {
    /// Author identity.
    pub author: String,
    /// Author class (I6).
    pub author_class: AuthorClass,
    /// Transaction time (when recorded).
    pub transaction_time: Timestamp,
    /// Optional work-order reference.
    pub work_order_ref: Option<String>,
    /// Commit message.
    pub message: String,
}
