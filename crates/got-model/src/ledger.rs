//! Append-only ledger: reftable-style binary blocks, tombstones, geometric
//! compaction. Every event carries both time axes and an actor (I4).
//!
//! Packs (here: CBOR blocks in the chunk store) are truth. The SQLite
//! projection in [`crate::projection`] is a recomputable cache.

use serde::{Deserialize, Serialize};

use got_core::{Digest, HashAlgo, Timestamp};

use crate::codec::{from_cbor, to_cbor};
use crate::commit::Commit;
use crate::error::ModelError;
use crate::fault::FaultEvent;
use crate::id::{Actor, AssetId};
use crate::store::ChunkStore;

/// Kind of a [`LedgerEvent`]. Matches CLAUDE.md plus `fault` for I5.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum EventKind {
    /// Read-only capture from plant or exports.
    Harvest,
    /// Live-vs-baseline disagreement.
    DriftDetected,
    /// Signed human MOC.
    ChangeOrder,
    /// An approval landed.
    Approve,
    /// Phase 1 of two-phase deploy (M5).
    StageDeploy,
    /// Phase 2 of two-phase deploy (M5).
    CommitDeploy,
    /// Three-way decision.
    Reconcile,
    /// A baseline was recorded.
    Baseline,
    /// v2 reservation: historian / proof-test attestation.
    ProofTestAttest,
    /// I5 instance divergence. Not a commit.
    Fault,
    /// Compaction tombstone: the named key is no longer live in the projection.
    Tombstone,
}

impl EventKind {
    /// Stable kebab-case label.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            EventKind::Harvest => "harvest",
            EventKind::DriftDetected => "drift-detected",
            EventKind::ChangeOrder => "change-order",
            EventKind::Approve => "approve",
            EventKind::StageDeploy => "stage-deploy",
            EventKind::CommitDeploy => "commit-deploy",
            EventKind::Reconcile => "reconcile",
            EventKind::Baseline => "baseline",
            EventKind::ProofTestAttest => "proof-test-attest",
            EventKind::Fault => "fault",
            EventKind::Tombstone => "tombstone",
        }
    }
}

impl std::fmt::Display for EventKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// One append-only event. Both time axes and an actor are mandatory (I4).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LedgerEvent {
    /// Identity hash of the event body.
    pub id: Digest,
    /// Kind.
    pub kind: EventKind,
    /// When got recorded it.
    pub transaction_time: Timestamp,
    /// When it applied on the plant (`None` until loaded).
    pub effective_time: Option<Timestamp>,
    /// Who/what produced it.
    pub actor: Actor,
    /// Optional logical asset this event is about.
    pub asset_id: Option<AssetId>,
    /// Optional commit this event produced or refers to.
    pub commit_id: Option<Digest>,
    /// Optional fault this event produced.
    pub fault_id: Option<Digest>,
    /// Free-form detail.
    pub detail: String,
}

#[derive(Serialize)]
struct EventBody<'a> {
    kind: EventKind,
    transaction_time: Timestamp,
    effective_time: Option<Timestamp>,
    actor: &'a Actor,
    asset_id: Option<AssetId>,
    commit_id: Option<Digest>,
    fault_id: Option<Digest>,
    detail: &'a str,
}

impl LedgerEvent {
    /// Construct, hashing the canonical body.
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        kind: EventKind,
        transaction_time: Timestamp,
        effective_time: Option<Timestamp>,
        actor: Actor,
        asset_id: Option<AssetId>,
        commit_id: Option<Digest>,
        fault_id: Option<Digest>,
        detail: String,
    ) -> Result<Self, ModelError> {
        let body = EventBody {
            kind,
            transaction_time,
            effective_time,
            actor: &actor,
            asset_id,
            commit_id,
            fault_id,
            detail: &detail,
        };
        let id = HashAlgo::Sha256.hash(&to_cbor(&body)?);
        Ok(LedgerEvent {
            id,
            kind,
            transaction_time,
            effective_time,
            actor,
            asset_id,
            commit_id,
            fault_id,
            detail,
        })
    }

    /// Convenience: a commit was recorded.
    pub fn from_commit(commit: &Commit, kind: EventKind) -> Result<Self, ModelError> {
        Self::new(
            kind,
            commit.transaction_time,
            commit.effective_time,
            commit.actor.clone(),
            None,
            Some(commit.id),
            None,
            commit.message.clone(),
        )
    }

    /// Convenience: an I5 fault was raised (no commit).
    pub fn from_fault(fault: &FaultEvent) -> Result<Self, ModelError> {
        Self::new(
            EventKind::Fault,
            fault.transaction_time,
            fault.effective_time,
            fault.actor.clone(),
            Some(fault.asset_id),
            None,
            Some(fault.id),
            format!(
                "I5 divergence across {} instance(s)",
                fault.instance_hashes.len()
            ),
        )
    }
}

/// On-disk (chunk-store) block. Level is the geometric size class: a level-k
/// block is the compaction of two level-(k-1) blocks, so size grows as 2^k.
#[derive(Clone, Debug, Serialize, Deserialize)]
struct LedgerBlock {
    level: u32,
    /// Events in this block, sorted by (transaction_time, id).
    events: Vec<LedgerEvent>,
    /// Tombstone keys (event ids) suppressed by compaction.
    tombstones: Vec<Digest>,
}

/// Append-only log stored as content-addressed blocks.
pub struct Ledger<S: ChunkStore> {
    store: S,
    /// Heads of uncompacted blocks, grouped by geometric level.
    heads: Vec<Vec<Digest>>,
    /// Live events in append order (projection of the blocks). Rebuilt from
    /// blocks; never the source of truth.
    live: Vec<LedgerEvent>,
}

impl<S: ChunkStore> Ledger<S> {
    /// Empty ledger on `store`.
    pub fn new(store: S) -> Self {
        Ledger {
            store,
            heads: Vec::new(),
            live: Vec::new(),
        }
    }

    /// Append an event, then geometrically compact.
    pub fn append(&mut self, event: LedgerEvent) -> Result<(), ModelError> {
        let block = LedgerBlock {
            level: 0,
            events: vec![event.clone()],
            tombstones: Vec::new(),
        };
        let digest = self.store.put(&to_cbor(&block)?)?;
        self.push_head(0, digest);
        self.live.push(event);
        self.compact()?;
        Ok(())
    }

    fn push_head(&mut self, level: usize, digest: Digest) {
        while self.heads.len() <= level {
            self.heads.push(Vec::new());
        }
        self.heads[level].push(digest);
    }

    /// When two blocks exist at the same level, merge them into level+1.
    /// Tombstones in either input suppress matching event ids in the output.
    fn compact(&mut self) -> Result<(), ModelError> {
        let mut level = 0usize;
        while level < self.heads.len() {
            while self.heads[level].len() >= 2 {
                let b = self.heads[level].pop().expect("len >= 2");
                let a = self.heads[level].pop().expect("len >= 2");
                let merged = self.merge_blocks(&a, &b)?;
                let digest = self.store.put(&to_cbor(&merged)?)?;
                self.push_head(level + 1, digest);
            }
            level += 1;
        }
        Ok(())
    }

    fn load_block(&self, digest: &Digest) -> Result<LedgerBlock, ModelError> {
        let bytes = self
            .store
            .get(digest)?
            .ok_or(ModelError::MissingChunk(*digest))?;
        from_cbor(&bytes)
    }

    fn merge_blocks(&self, a: &Digest, b: &Digest) -> Result<LedgerBlock, ModelError> {
        let ba = self.load_block(a)?;
        let bb = self.load_block(b)?;
        let mut tombstones = ba.tombstones;
        tombstones.extend(bb.tombstones);
        tombstones.sort();
        tombstones.dedup();
        let suppressed: std::collections::BTreeSet<Digest> = tombstones.iter().copied().collect();
        let mut events = ba.events;
        events.extend(bb.events);
        events.retain(|e| !suppressed.contains(&e.id));
        events.sort_by(|x, y| {
            x.transaction_time
                .cmp(&y.transaction_time)
                .then_with(|| x.id.raw().cmp(y.id.raw()))
        });
        Ok(LedgerBlock {
            level: ba.level.max(bb.level) + 1,
            events,
            tombstones,
        })
    }

    /// Append a tombstone for `event_id` and compact. History blocks still
    /// hold the original event; the live projection drops it.
    pub fn tombstone(
        &mut self,
        event_id: Digest,
        actor: Actor,
        at: Timestamp,
    ) -> Result<(), ModelError> {
        let marker = LedgerEvent::new(
            EventKind::Tombstone,
            at,
            None,
            actor,
            None,
            None,
            None,
            event_id.to_prefixed_hex(),
        )?;
        let block = LedgerBlock {
            level: 0,
            events: vec![marker.clone()],
            tombstones: vec![event_id],
        };
        let digest = self.store.put(&to_cbor(&block)?)?;
        self.push_head(0, digest);
        self.live.retain(|e| e.id != event_id);
        self.live.push(marker);
        self.compact()?;
        Ok(())
    }

    /// Live events in append order. Recomputable from blocks.
    pub fn events(&self) -> &[LedgerEvent] {
        &self.live
    }

    /// Rebuild the live vector from blocks (doctrine: projection is a cache).
    pub fn recompute_live(&mut self) -> Result<(), ModelError> {
        let mut events = Vec::new();
        let mut tombs = std::collections::BTreeSet::new();
        for level in &self.heads {
            for digest in level {
                let block = self.load_block(digest)?;
                tombs.extend(block.tombstones);
                events.extend(block.events);
            }
        }
        events.retain(|e| !tombs.contains(&e.id) && e.kind != EventKind::Tombstone);
        events.sort_by(|a, b| {
            a.transaction_time
                .cmp(&b.transaction_time)
                .then_with(|| a.id.raw().cmp(b.id.raw()))
        });
        self.live = events;
        Ok(())
    }

    /// Number of uncompacted block heads across all levels.
    pub fn block_heads(&self) -> usize {
        self.heads.iter().map(Vec::len).sum()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::id::Actor;
    use crate::store::MemoryChunkStore;
    use got_core::AuthorClass;

    fn ev(n: u8) -> LedgerEvent {
        LedgerEvent::new(
            EventKind::Harvest,
            Timestamp::from_millis(i64::from(n) * 1000),
            None,
            Actor::new("proc", AuthorClass::Process),
            None,
            None,
            None,
            format!("e{n}"),
        )
        .unwrap()
    }

    #[test]
    fn geometric_compaction_reduces_heads() {
        let mut log = Ledger::new(MemoryChunkStore::new());
        for n in 0..8 {
            log.append(ev(n)).unwrap();
        }
        // 8 level-0 appends compact into a single level-3 block.
        assert_eq!(log.events().len(), 8);
        assert!(
            log.block_heads() <= 4,
            "heads after compaction: {}",
            log.block_heads()
        );
        log.recompute_live().unwrap();
        assert_eq!(log.events().len(), 8);
    }
}
