//! The `Model`: the object-model layer over the M1 store.
//!
//! Ties together content-addressed commits, the append-only ledger, and the
//! prolly-backed asset tree, with durable `HEAD` / ledger refs. Bitemporal
//! queries (I4) are answered along an explicitly named time axis.

use std::path::Path;

use got_core::Digest;
use got_store::Store;
use serde::de::DeserializeOwned;
use serde::Serialize;

use crate::asset::{reconcile_instances, AssetId, AssetNode, FaultEvent};
use crate::baseline::Baseline;
use crate::commit::{Commit, CommitMeta};
use crate::error::{ModelError, Result};
use crate::ledger::{EventKind, LedgerBlock, LedgerEvent};
use crate::time::Timestamp;
use crate::tree::{self, AssetTree, ProllyAssetTree};

const HEAD: &[u8] = b"HEAD";
const LEDGER_HEAD: &[u8] = b"refs/ledger/head";

/// The object-model repository.
pub struct Model {
    store: Store,
}

/// Result of [`Model::commit_assets`].
#[derive(Debug, Clone)]
pub enum CommitOutcome {
    /// A commit was created.
    Committed {
        /// The new commit's id.
        commit: Digest,
        /// The asset-tree root it captured.
        root: Digest,
    },
    /// I5: redundant instances diverged — fault(s) recorded, **no commit**.
    Fault {
        /// The divergences detected.
        faults: Vec<FaultEvent>,
    },
}

fn to_cbor<T: Serialize>(v: &T) -> Result<Vec<u8>> {
    let mut b = Vec::new();
    ciborium::into_writer(v, &mut b).map_err(|e| ModelError::Encode(e.to_string()))?;
    Ok(b)
}
fn from_cbor<T: DeserializeOwned>(b: &[u8]) -> Result<T> {
    ciborium::from_reader(b).map_err(|e| ModelError::Decode(e.to_string()))
}

impl Model {
    /// Initialize a new repository.
    pub fn init(parent: &Path) -> Result<Model> {
        let store = Store::init(parent)?;
        let m = Model { store };
        m.check_format()?;
        Ok(m)
    }
    /// Open a repository rooted at `parent/.got`.
    pub fn open(parent: &Path) -> Result<Model> {
        let store = Store::open(parent)?;
        let m = Model { store };
        m.check_format()?;
        Ok(m)
    }
    /// Discover a repository by walking up from `start`.
    pub fn discover(start: &Path) -> Result<Model> {
        let store = Store::discover(start)?;
        let m = Model { store };
        m.check_format()?;
        Ok(m)
    }

    /// Borrow the underlying store.
    pub fn store(&self) -> &Store {
        &self.store
    }

    fn check_format(&self) -> Result<()> {
        let found = self.store.config().prolly_format_version;
        let expected = got_prolly::FORMAT_VERSION;
        if found != expected {
            return Err(ModelError::FormatMismatch { found, expected });
        }
        Ok(())
    }

    // --- commits ---------------------------------------------------------

    fn put_commit(&mut self, commit: &Commit) -> Result<Digest> {
        Ok(self.store.put_object(&to_cbor(commit)?)?)
    }

    /// Load a commit by id.
    pub fn load_commit(&self, id: &Digest) -> Result<Commit> {
        from_cbor(&self.store.get_object(id)?)
    }

    /// The current HEAD commit id, if any.
    pub fn head(&self) -> Result<Option<Digest>> {
        Ok(self.store.get_ref(HEAD)?)
    }

    /// Apply `nodes` on top of HEAD as a new commit.
    ///
    /// **I5:** if any node's redundant instances diverge, fault events are
    /// recorded and **no commit is created**.
    pub fn commit_assets(
        &mut self,
        nodes: Vec<AssetNode>,
        meta: CommitMeta,
    ) -> Result<CommitOutcome> {
        // I5 gate.
        let faults: Vec<FaultEvent> = nodes
            .iter()
            .filter_map(|n| reconcile_instances(n).err())
            .collect();
        if !faults.is_empty() {
            for f in &faults {
                let mut e = LedgerEvent::new(
                    EventKind::Fault,
                    meta.transaction_time,
                    meta.author.clone(),
                    meta.author_class,
                );
                e.subject = Some(f.asset_id);
                e.detail = f.detail.clone();
                self.append_event(e)?;
            }
            return Ok(CommitOutcome::Fault { faults });
        }

        // Load current tree (or empty), apply nodes, commit.
        let parent = self.store.get_ref(HEAD)?;
        let mut tree = match parent {
            Some(id) => {
                let c = self.load_commit(&id)?;
                tree::load_tree(&self.store, &c.root)?
            }
            None => ProllyAssetTree::new(),
        };
        for n in nodes {
            tree.upsert(n);
        }
        let root = tree::commit_tree(&mut self.store, &tree)?;

        let commit = Commit {
            parents: parent.into_iter().collect(),
            root,
            author_class: meta.author_class,
            author: meta.author.clone(),
            transaction_time: meta.transaction_time,
            effective_time: None,
            work_order_ref: meta.work_order_ref.clone(),
            signatures: Vec::new(),
            sis_dual_approval: None,
            historian_ref: None,
            message: meta.message.clone(),
        };
        let id = self.put_commit(&commit)?;
        self.store.set_ref(HEAD, &id)?;

        // Author-honest ledger event (I6): plant-sourced changes are harvests.
        let kind = match meta.author_class {
            crate::commit::AuthorClass::Human => EventKind::ChangeOrder,
            crate::commit::AuthorClass::Node | crate::commit::AuthorClass::Process => {
                EventKind::Harvest
            }
            _ => EventKind::ChangeOrder,
        };
        let mut e = LedgerEvent::new(kind, meta.transaction_time, meta.author, meta.author_class);
        e.commit = Some(id);
        e.detail = meta.message;
        self.append_event(e)?;

        Ok(CommitOutcome::Committed { commit: id, root })
    }

    /// Record that a commit became effective on the plant at `effective_time`
    /// (a deploy/load), as a durable ledger event — the commit object itself is
    /// never mutated.
    pub fn mark_effective(
        &mut self,
        commit: &Digest,
        effective_time: Timestamp,
        recorded_at: Timestamp,
        actor: impl Into<String>,
        actor_class: crate::commit::AuthorClass,
    ) -> Result<()> {
        let mut e = LedgerEvent::new(EventKind::CommitDeploy, recorded_at, actor, actor_class);
        e.commit = Some(*commit);
        e.effective_time = Some(effective_time);
        e.detail = "commit loaded onto plant".into();
        self.append_event(e)
    }

    /// The effective time recorded for a commit, if any (latest wins).
    pub fn effective_time_of(&self, commit: &Digest) -> Result<Option<Timestamp>> {
        let mut best: Option<(Timestamp, Timestamp)> = None; // (recorded_at, effective)
        for e in self.raw_events()? {
            if e.commit.as_ref() == Some(commit) {
                if let Some(eff) = e.effective_time {
                    if best.map(|(r, _)| e.transaction_time >= r).unwrap_or(true) {
                        best = Some((e.transaction_time, eff));
                    }
                }
            }
        }
        Ok(best.map(|(_, eff)| eff))
    }

    /// The commit chain from HEAD, newest first (linear via first parent).
    pub fn commit_chain(&self) -> Result<Vec<(Digest, Commit)>> {
        let mut out = Vec::new();
        let mut cur = self.store.get_ref(HEAD)?;
        while let Some(id) = cur {
            let c = self.load_commit(&id)?;
            cur = c.parents.first().copied();
            out.push((id, c));
        }
        Ok(out)
    }

    /// The log: commits newest-first, each with its `effective_time` resolved
    /// from the ledger.
    pub fn log(&self) -> Result<Vec<(Digest, Commit)>> {
        let mut chain = self.commit_chain()?;
        for (id, c) in &mut chain {
            c.effective_time = self.effective_time_of(id)?;
        }
        Ok(chain)
    }

    // --- bitemporal queries (I4) ----------------------------------------

    /// State **as got recorded it** at transaction-time `t`: the tree of the
    /// latest commit whose `transaction_time ≤ t`.
    pub fn state_as_recorded_at(&self, t: Timestamp) -> Result<Option<ProllyAssetTree>> {
        let best = self
            .commit_chain()?
            .into_iter()
            .filter(|(_, c)| c.transaction_time <= t)
            .max_by_key(|(_, c)| c.transaction_time);
        match best {
            Some((_, c)) => Ok(Some(tree::load_tree(&self.store, &c.root)?)),
            None => Ok(None),
        }
    }

    /// State **as it applied on the plant** at effective-time `t`: the tree of
    /// the commit with the greatest `effective_time ≤ t`.
    pub fn state_effective_at(&self, t: Timestamp) -> Result<Option<ProllyAssetTree>> {
        let mut best: Option<(Timestamp, Digest)> = None;
        for (id, c) in self.commit_chain()? {
            if let Some(eff) = self.effective_time_of(&id)? {
                if eff <= t && best.map(|(b, _)| eff > b).unwrap_or(true) {
                    best = Some((eff, c.root));
                }
            }
        }
        match best {
            Some((_, root)) => Ok(Some(tree::load_tree(&self.store, &root)?)),
            None => Ok(None),
        }
    }

    /// Show an asset as of HEAD.
    pub fn asset_show(&self, id: &AssetId) -> Result<Option<AssetNode>> {
        let Some(head) = self.store.get_ref(HEAD)? else {
            return Ok(None);
        };
        let c = self.load_commit(&head)?;
        let tree = tree::load_tree(&self.store, &c.root)?;
        Ok(tree.get(id))
    }

    // --- baselines -------------------------------------------------------

    /// Validate and record a baseline (as a ledger event + stored object).
    pub fn record_baseline(
        &mut self,
        baseline: &Baseline,
        actor: impl Into<String>,
        actor_class: crate::commit::AuthorClass,
        recorded_at: Timestamp,
    ) -> Result<Digest> {
        baseline.validate()?;
        let id = self.store.put_object(&to_cbor(baseline)?)?;
        let mut e = LedgerEvent::new(EventKind::Baseline, recorded_at, actor, actor_class);
        e.commit = Some(baseline.commit);
        e.effective_time = Some(baseline.effective_from);
        e.detail = "baseline recorded".into();
        self.append_event(e)?;
        Ok(id)
    }

    // --- ledger ----------------------------------------------------------

    fn append_event(&mut self, event: LedgerEvent) -> Result<()> {
        let prev = self.store.get_ref(LEDGER_HEAD)?;
        let block = LedgerBlock {
            prev,
            events: vec![event],
        };
        let id = self.store.put_object(&to_cbor(&block)?)?;
        self.store.set_ref(LEDGER_HEAD, &id)?;
        Ok(())
    }

    /// All ledger blocks, oldest-first.
    fn blocks_oldest_first(&self) -> Result<Vec<LedgerBlock>> {
        let mut blocks = Vec::new();
        let mut cur = self.store.get_ref(LEDGER_HEAD)?;
        while let Some(id) = cur {
            let block: LedgerBlock = from_cbor(&self.store.get_object(&id)?)?;
            cur = block.prev;
            blocks.push(block);
        }
        blocks.reverse(); // oldest-first
        Ok(blocks)
    }

    /// All events, oldest-first (tombstones included). Recomputed from the
    /// durable blocks — a pure projection.
    pub fn raw_events(&self) -> Result<Vec<LedgerEvent>> {
        Ok(self
            .blocks_oldest_first()?
            .into_iter()
            .flat_map(|b| b.events)
            .collect())
    }

    /// Live events, oldest-first: a tombstone event voids all earlier events
    /// referencing the same commit, and tombstones are themselves dropped.
    pub fn live_events(&self) -> Result<Vec<LedgerEvent>> {
        let all = self.raw_events()?;
        let voided: std::collections::HashSet<Digest> = all
            .iter()
            .filter(|e| e.tombstone)
            .filter_map(|e| e.commit)
            .collect();
        Ok(all
            .into_iter()
            .filter(|e| !e.tombstone)
            .filter(|e| e.commit.map(|c| !voided.contains(&c)).unwrap_or(true))
            .collect())
    }

    /// Geometrically compact the ledger: rebuild the chain so block sizes are
    /// distinct powers of two (the set bits of the live-event count), bounding
    /// the chain to O(log n) blocks. Superseded events are dropped. Returns the
    /// number of blocks after compaction.
    pub fn compact_ledger(&mut self) -> Result<usize> {
        let events = self.live_events()?; // oldest-first
        let n = events.len();
        if n == 0 {
            return Ok(0);
        }
        // Block sizes = set bits of n, largest first → oldest events in the
        // largest block.
        let mut prev: Option<Digest> = None;
        let mut cursor = 0usize;
        let mut blocks = 0usize;
        for bit in (0..usize::BITS).rev() {
            let sz = 1usize << bit;
            if n & sz != 0 {
                let chunk = events[cursor..cursor + sz].to_vec();
                cursor += sz;
                let block = LedgerBlock {
                    prev,
                    events: chunk,
                };
                prev = Some(self.store.put_object(&to_cbor(&block)?)?);
                blocks += 1;
            }
        }
        if let Some(head) = prev {
            self.store.set_ref(LEDGER_HEAD, &head)?;
        }
        Ok(blocks)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commit::AuthorClass;
    use got_core::HashAlgo;

    fn ev(i: u64) -> LedgerEvent {
        let mut e = LedgerEvent::new(
            EventKind::Harvest,
            Timestamp::from_days(i as i64),
            "op",
            AuthorClass::Node,
        );
        e.detail = format!("event {i}");
        e
    }

    #[test]
    fn ledger_projection_is_recomputable_and_compaction_is_geometric() {
        let dir = tempfile::tempdir().unwrap();
        let mut m = Model::init(dir.path()).unwrap();

        for i in 0..20 {
            m.append_event(ev(i)).unwrap();
        }
        // 20 appends → 20 single-event blocks in the chain.
        assert_eq!(m.blocks_oldest_first().unwrap().len(), 20);
        let before = m.raw_events().unwrap();
        assert_eq!(before.len(), 20);

        // Geometric compaction: 20 = 0b10100 → set bits {16, 4} → 2 blocks.
        let blocks = m.compact_ledger().unwrap();
        assert_eq!(blocks, 2);
        assert_eq!(m.blocks_oldest_first().unwrap().len(), 2);

        // The projection is identical after compaction — a pure function of the
        // durable blocks.
        let after = m.raw_events().unwrap();
        assert_eq!(
            before, after,
            "compaction must preserve the event projection"
        );
    }

    #[test]
    fn tombstones_void_earlier_events_for_a_commit() {
        let dir = tempfile::tempdir().unwrap();
        let mut m = Model::init(dir.path()).unwrap();
        let commit = HashAlgo::Sha256.hash(b"commit-x");

        let mut e1 = ev(1);
        e1.commit = Some(commit);
        m.append_event(e1).unwrap();

        let mut e2 = ev(2); // unrelated event, survives
        m.append_event(e2.clone()).unwrap();
        e2 = ev(3);
        m.append_event(e2).unwrap();

        // A tombstone referencing the commit voids e1.
        let mut tomb = ev(4);
        tomb.commit = Some(commit);
        tomb.tombstone = true;
        m.append_event(tomb).unwrap();

        let raw = m.raw_events().unwrap();
        assert_eq!(raw.len(), 4, "raw projection keeps everything");
        let live = m.live_events().unwrap();
        // e1 voided, tombstone dropped → 2 unrelated events remain.
        assert_eq!(live.len(), 2);
        assert!(live.iter().all(|e| e.commit != Some(commit)));
    }
}
