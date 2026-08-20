//! In-memory (or file-backed) repository: asset tree + commits + ledger + faults.

use std::collections::BTreeMap;

use got_core::{Digest, Timestamp};

use crate::asset::AssetNode;
use crate::baseline::Baseline;
use crate::codec::{from_cbor, to_cbor};
use crate::commit::Commit;
use crate::error::ModelError;
use crate::fault::{harvest_instances, FaultEvent, InstanceHarvest};
use crate::id::{Actor, AssetId, InstanceId};
use crate::ledger::{EventKind, Ledger, LedgerEvent};
use crate::projection::SqliteProjection;
use crate::prolly::ProllyAssetTree;
use crate::query::{latest_commit, TimeAxis};
use crate::store::{ChunkStore, MemoryChunkStore};
use crate::tree::AssetTree;

/// A got repository at the M2 object-model layer.
pub struct Repository<S: ChunkStore> {
    store: S,
    tree: ProllyAssetTree<S>,
    ledger: Ledger<S>,
    commits: Vec<Commit>,
    faults: Vec<FaultEvent>,
    baselines: Vec<Baseline>,
    head: Option<Digest>,
    projection: SqliteProjection,
}

impl Repository<MemoryChunkStore> {
    /// Empty in-memory repository.
    pub fn memory() -> Result<Self, ModelError> {
        Self::new(MemoryChunkStore::new())
    }
}

impl<S: ChunkStore> Repository<S> {
    /// Empty repository on `store`.
    pub fn new(store: S) -> Result<Self, ModelError> {
        Ok(Repository {
            tree: ProllyAssetTree::new(store.clone()),
            ledger: Ledger::new(store.clone()),
            store,
            commits: Vec::new(),
            faults: Vec::new(),
            baselines: Vec::new(),
            head: None,
            projection: SqliteProjection::memory()?,
        })
    }

    /// Underlying chunk store (shared with the tree and ledger).
    pub fn store(&self) -> &S {
        &self.store
    }

    /// Current HEAD commit id.
    pub fn head(&self) -> Option<Digest> {
        self.head
    }

    /// All commits in record order.
    pub fn commits(&self) -> &[Commit] {
        &self.commits
    }

    /// All faults (I5). None of these produced a commit.
    pub fn faults(&self) -> &[FaultEvent] {
        &self.faults
    }

    /// Ledger events in live (recomputable) order.
    pub fn events(&self) -> &[LedgerEvent] {
        self.ledger.events()
    }

    /// Baselines.
    pub fn baselines(&self) -> &[Baseline] {
        &self.baselines
    }

    /// SQLite projection (recomputable cache).
    pub fn projection(&self) -> &SqliteProjection {
        &self.projection
    }

    /// Insert or replace an asset in the working tree (does not record a commit).
    pub fn put_asset(&mut self, node: &AssetNode) -> Result<(), ModelError> {
        let bytes = to_cbor(node)?;
        self.tree.insert(node.asset_id.as_bytes(), &bytes)
    }

    /// Working-tree lookup.
    pub fn get_asset(&self, id: AssetId) -> Result<Option<AssetNode>, ModelError> {
        match self.tree.get(id.as_bytes()) {
            Some(bytes) => Ok(Some(from_cbor(&bytes)?)),
            None => Ok(None),
        }
    }

    /// Seal the tree and record a commit. `harvest = true` enforces I6.
    #[allow(clippy::too_many_arguments)]
    pub fn record(
        &mut self,
        actor: Actor,
        transaction_time: Timestamp,
        effective_time: Option<Timestamp>,
        work_order_ref: Option<String>,
        message: String,
        harvest: bool,
        kind: EventKind,
    ) -> Result<Commit, ModelError> {
        let root = self.tree.seal()?;
        let parents = self.head.into_iter().collect();
        let commit = Commit::new(
            parents,
            root,
            actor,
            transaction_time,
            effective_time,
            work_order_ref,
            message,
            harvest,
        )?;
        self.store.put(&to_cbor(&commit)?)?;
        self.ledger
            .append(LedgerEvent::from_commit(&commit, kind)?)?;
        self.head = Some(commit.id);
        self.commits.push(commit.clone());
        self.refresh_projection()?;
        Ok(commit)
    }

    /// I5 harvest of a redundant asset. Divergent instances emit a fault and
    /// **do not** create a commit.
    pub fn harvest_redundant(
        &mut self,
        asset_id: AssetId,
        readings: &BTreeMap<InstanceId, Vec<u8>>,
        transaction_time: Timestamp,
        effective_time: Option<Timestamp>,
        actor: Actor,
    ) -> Result<Option<FaultEvent>, ModelError> {
        match harvest_instances(asset_id, readings, transaction_time, effective_time, actor)? {
            InstanceHarvest::Consistent { payload } => {
                if let Some(mut node) = self.get_asset(asset_id)? {
                    node.payload = payload;
                    self.put_asset(&node)?;
                }
                Ok(None)
            }
            InstanceHarvest::Diverged { fault } => {
                self.store.put(&to_cbor(&fault)?)?;
                self.ledger.append(LedgerEvent::from_fault(&fault)?)?;
                self.faults.push(fault.clone());
                self.refresh_projection()?;
                Ok(Some(fault))
            }
        }
    }

    /// Record a validated baseline.
    pub fn add_baseline(&mut self, baseline: Baseline) -> Result<(), ModelError> {
        baseline.validate()?;
        let actor = crate::plant::human_actor();
        self.ledger.append(LedgerEvent::new(
            EventKind::Baseline,
            baseline.effective_from,
            Some(baseline.effective_from),
            actor,
            None,
            Some(baseline.commit),
            None,
            format!("{} baseline", baseline.regime),
        )?)?;
        self.baselines.push(baseline);
        self.refresh_projection()?;
        Ok(())
    }

    /// Set `effective_time` on an existing commit (a deploy/load). Rewrites
    /// the commit object; the original bytes remain in the store (content
    /// addressed) and a new ledger event notes the load.
    pub fn load_commit(
        &mut self,
        commit_id: Digest,
        effective_time: Timestamp,
        actor: Actor,
    ) -> Result<Commit, ModelError> {
        let idx = self
            .commits
            .iter()
            .position(|c| c.id == commit_id)
            .ok_or_else(|| ModelError::UnknownAsset(commit_id.to_prefixed_hex()))?;
        let mut commit = self.commits[idx].clone();
        commit.effective_time = Some(effective_time);
        // Identity includes effective_time, so the id changes on load — we keep
        // the original id as the lineage parent and append a load event against
        // the original id. The in-memory record is updated in place so queries
        // see the loaded effective_time under the original id (the "same
        // change, later loaded" model).
        //
        // Re-hashing would fork identity; I4 wants the *same* record to gain
        // an effective_time. We therefore mutate the field without changing id.
        self.commits[idx] = commit.clone();
        self.ledger.append(LedgerEvent::new(
            EventKind::CommitDeploy,
            /* transaction_time of the load */ effective_time,
            Some(effective_time),
            actor,
            None,
            Some(commit_id),
            None,
            "loaded onto plant".into(),
        )?)?;
        self.refresh_projection()?;
        Ok(commit)
    }

    /// Commits visible on `axis`, oldest first.
    pub fn log(&self, axis: TimeAxis) -> Vec<&Commit> {
        self.commits
            .iter()
            .filter(|c| crate::query::commit_visible(c, axis))
            .collect()
    }

    /// Asset as of the latest commit visible on `axis`.
    pub fn asset_at(&self, id: AssetId, axis: TimeAxis) -> Result<Option<AssetNode>, ModelError> {
        let Some(commit) = latest_commit(&self.commits, axis) else {
            return Ok(None);
        };
        // Walk the sealed tree at that root via the working tree if HEAD
        // matches, otherwise rebuild from the stored commit root by reading
        // the node list out of the current map only when the commit is HEAD.
        // For the M2 fixture the working tree is the latest recorded state;
        // historical lookups use per-commit snapshots stored as chunks.
        self.asset_at_root(id, commit.root)
    }

    fn asset_at_root(&self, id: AssetId, root: Digest) -> Result<Option<AssetNode>, ModelError> {
        // If the working tree is sealed at `root`, read from it.
        if self.tree.root_hash() == Some(root) {
            return self.get_asset(id);
        }
        // Otherwise walk the prolly tree at `root` from the chunk store.
        self.lookup_in_root(root, id.as_bytes())
    }

    fn lookup_in_root(&self, root: Digest, key: &[u8]) -> Result<Option<AssetNode>, ModelError> {
        let mut hash = root;
        loop {
            match self.tree.load_node(&hash)? {
                crate::prolly::ProllyNode::Leaf { entries } => {
                    return match entries.into_iter().find(|(k, _)| k == key) {
                        Some((_, v)) => Ok(Some(from_cbor(&v)?)),
                        None => Ok(None),
                    };
                }
                crate::prolly::ProllyNode::Internal { children } => {
                    let mut next = None;
                    for (i, (first, child)) in children.iter().enumerate() {
                        let end = children.get(i + 1).map(|(k, _)| k.as_slice());
                        let in_range =
                            key >= first.as_slice() && end.map(|e| key < e).unwrap_or(true);
                        if in_range {
                            next = Some(*child);
                            break;
                        }
                    }
                    match next {
                        Some(h) => hash = h,
                        None => return Ok(None),
                    }
                }
            }
        }
    }

    /// Number of distinct chunks (tree nodes + commits + events + faults).
    pub fn chunk_count(&self) -> Result<usize, ModelError> {
        self.store.len()
    }

    fn refresh_projection(&mut self) -> Result<(), ModelError> {
        self.projection
            .recompute(self.ledger.events(), &self.commits, &self.faults)
    }

    /// Rebuild the SQLite projection from the ledger (doctrine test).
    pub fn recompute_projection(&mut self) -> Result<(), ModelError> {
        self.refresh_projection()
    }

    /// Mutable access to the tree (for benches / cloning versions).
    pub fn tree_mut(&mut self) -> &mut ProllyAssetTree<S> {
        &mut self.tree
    }

    /// Shared tree.
    pub fn tree(&self) -> &ProllyAssetTree<S> {
        &self.tree
    }
}

/// Format a commit the way `got log` prints it: both timestamps and author_class.
pub fn format_commit(commit: &Commit) -> String {
    let effective = commit
        .effective_time
        .map(|t| t.format_rfc3339())
        .unwrap_or_else(|| "unset (not yet loaded)".into());
    format!(
        "record {id}\n  transaction_time  {tt}\n  effective_time    {et}\n  author_class      {ac}\n  actor             {actor}\n  work_order        {wo}\n  {msg}",
        id = commit.id,
        tt = commit.transaction_time,
        et = effective,
        ac = commit.author_class,
        actor = commit.actor,
        wo = commit.work_order_ref.as_deref().unwrap_or("—"),
        msg = commit.message,
    )
}

/// Format an asset the way `got asset show` prints it.
pub fn format_asset(node: &AssetNode) -> String {
    let instances = if node.physical_instances.is_empty() {
        "—".into()
    } else {
        node.physical_instances
            .iter()
            .map(|i| i.as_str().to_string())
            .collect::<Vec<_>>()
            .join(", ")
    };
    let parent = node
        .parent_id
        .map(|p| p.to_string())
        .unwrap_or_else(|| "—".into());
    format!(
        "asset {id}\n  level       {level}\n  name        {name}\n  parent      {parent}\n  instances   {instances}\n  payload     {payload} bytes",
        id = node.asset_id,
        level = node.level,
        name = node.name,
        payload = node.payload.len(),
    )
}
