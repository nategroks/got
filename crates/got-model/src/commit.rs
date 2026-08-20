//! [`Commit`] — bitemporal record of a change to the asset graph (I4, I6).

use serde::{Deserialize, Serialize};

use got_core::{AuthorClass, Digest, HashAlgo, Timestamp};

use crate::codec::to_cbor;
use crate::error::ModelError;
use crate::id::Actor;

/// A content-addressed commit. The id is the SHA-256 of the canonical CBOR
/// body (everything except `id` itself).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Commit {
    /// Identity hash of this commit.
    pub id: Digest,
    /// Parent commit ids. Empty for the first record on a lineage.
    pub parents: Vec<Digest>,
    /// Root hash of the sealed asset tree.
    pub root: Digest,
    /// I6 author class. Harvests must not be `human`.
    pub author_class: AuthorClass,
    /// Who performed the action (name + class). Class must match `author_class`.
    pub actor: Actor,
    /// When got recorded this (always set).
    pub transaction_time: Timestamp,
    /// When it applied on the plant. `None` until a deploy/load sets it.
    pub effective_time: Option<Timestamp>,
    /// Optional work-order / MOC reference.
    pub work_order_ref: Option<String>,
    /// Detached signatures. Verification is wired in M5; M2 stores them only.
    pub signatures: Vec<Signature>,
    /// SIS dual-approval placeholder (IEC 61511). Fields only.
    pub sis_dual_approval: Option<SisDualApproval>,
    /// Historian / proof-test attestation. Reserved for v2; fields only.
    pub historian_ref: Option<HistorianRef>,
    /// Free-form message.
    pub message: String,
}

/// Ed25519 (or future) signature envelope. Bytes are stored, never verified here.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Signature {
    /// Algorithm name (`"ed25519"`).
    pub algorithm: String,
    /// Public key bytes.
    pub public_key: Vec<u8>,
    /// Signature bytes.
    pub bytes: Vec<u8>,
}

/// Two-person integrity for safety-instrumented changes. Placeholder: M5
/// will refuse a SIS commit-deploy without both approvers.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SisDualApproval {
    /// Whether dual approval is required for this change.
    pub required: bool,
    /// First approver (independent of the author).
    pub first_approver: Option<String>,
    /// Second approver.
    pub second_approver: Option<String>,
    /// When the second approval landed.
    pub approved_at: Option<Timestamp>,
}

/// Reserved pointer at a historian range / proof test. Build nothing now.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HistorianRef {
    /// Opaque tag (historian point name, proof-test id, …).
    pub tag: String,
    /// Inclusive start of the attested range.
    pub range_start: Option<Timestamp>,
    /// Inclusive end of the attested range.
    pub range_end: Option<Timestamp>,
}

/// Body hashed to produce [`Commit::id`]. Excludes the id itself.
#[derive(Serialize)]
struct CommitBody<'a> {
    parents: &'a [Digest],
    root: Digest,
    author_class: AuthorClass,
    actor: &'a Actor,
    transaction_time: Timestamp,
    effective_time: Option<Timestamp>,
    work_order_ref: Option<&'a str>,
    signatures: &'a [Signature],
    sis_dual_approval: Option<&'a SisDualApproval>,
    historian_ref: Option<&'a HistorianRef>,
    message: &'a str,
}

impl Commit {
    /// Build a commit, hashing the canonical body. Enforces I6 for harvests
    /// when `harvest` is true.
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        parents: Vec<Digest>,
        root: Digest,
        actor: Actor,
        transaction_time: Timestamp,
        effective_time: Option<Timestamp>,
        work_order_ref: Option<String>,
        message: String,
        harvest: bool,
    ) -> Result<Self, ModelError> {
        if harvest && !actor.class.allowed_for_harvest() {
            return Err(ModelError::AuthorHonesty(actor.class));
        }
        let mut commit = Commit {
            id: HashAlgo::Sha256.hash(&[]), // placeholder, overwritten below
            parents,
            root,
            author_class: actor.class,
            actor,
            transaction_time,
            effective_time,
            work_order_ref,
            signatures: Vec::new(),
            sis_dual_approval: None,
            historian_ref: None,
            message,
        };
        commit.id = commit.body_hash()?;
        Ok(commit)
    }

    fn body_hash(&self) -> Result<Digest, ModelError> {
        let body = CommitBody {
            parents: &self.parents,
            root: self.root,
            author_class: self.author_class,
            actor: &self.actor,
            transaction_time: self.transaction_time,
            effective_time: self.effective_time,
            work_order_ref: self.work_order_ref.as_deref(),
            signatures: &self.signatures,
            sis_dual_approval: self.sis_dual_approval.as_ref(),
            historian_ref: self.historian_ref.as_ref(),
            message: &self.message,
        };
        Ok(HashAlgo::Sha256.hash(&to_cbor(&body)?))
    }
}
