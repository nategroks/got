//! I5 — redundant physical instances version as one. Divergence is a
//! [`FaultEvent`], never a [`crate::commit::Commit`].

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use got_core::{Digest, HashAlgo, Timestamp};

use crate::codec::to_cbor;
use crate::error::ModelError;
use crate::id::{Actor, AssetId, InstanceId};

/// Outcome of comparing physical-instance readings of one logical asset.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum InstanceHarvest {
    /// All instances agree (or only one reading was supplied). Safe to record.
    Consistent {
        /// The agreed payload.
        payload: Vec<u8>,
    },
    /// Instances disagree. A fault is raised; the caller must not create a commit.
    Diverged {
        /// The fault to append to the ledger.
        fault: FaultEvent,
    },
}

/// A fault, not a commit. Raised when redundant instances of one logical asset
/// disagree.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FaultEvent {
    /// Identity of this fault (hash of the body).
    pub id: Digest,
    /// Logical asset whose instances diverged.
    pub asset_id: AssetId,
    /// Per-instance payload hashes that disagreed.
    pub instance_hashes: BTreeMap<InstanceId, Digest>,
    /// When got observed the divergence.
    pub transaction_time: Timestamp,
    /// Plant time of the readings, if known.
    pub effective_time: Option<Timestamp>,
    /// Who observed it (a process or node, never a silent human).
    pub actor: Actor,
}

impl FaultEvent {
    fn body_hash(body: &FaultBody<'_>) -> Result<Digest, ModelError> {
        Ok(HashAlgo::Sha256.hash(&to_cbor(body)?))
    }
}

#[derive(Serialize)]
struct FaultBody<'a> {
    asset_id: AssetId,
    instance_hashes: &'a BTreeMap<InstanceId, Digest>,
    transaction_time: Timestamp,
    effective_time: Option<Timestamp>,
    actor: &'a Actor,
}

/// Compare readings of one logical asset's physical instances (I5).
///
/// If every instance produced the same bytes, returns [`InstanceHarvest::Consistent`].
/// If they differ, returns [`InstanceHarvest::Diverged`] and **must not** be
/// followed by a commit.
pub fn harvest_instances(
    asset_id: AssetId,
    readings: &BTreeMap<InstanceId, Vec<u8>>,
    transaction_time: Timestamp,
    effective_time: Option<Timestamp>,
    actor: Actor,
) -> Result<InstanceHarvest, ModelError> {
    if !actor.class.allowed_for_harvest() {
        return Err(ModelError::AuthorHonesty(actor.class));
    }
    if readings.is_empty() {
        return Ok(InstanceHarvest::Consistent {
            payload: Vec::new(),
        });
    }
    let mut hashes: BTreeMap<InstanceId, Digest> = BTreeMap::new();
    let mut unique: BTreeMap<Digest, &Vec<u8>> = BTreeMap::new();
    for (id, bytes) in readings {
        let h = HashAlgo::Sha256.hash(bytes);
        hashes.insert(id.clone(), h);
        unique.entry(h).or_insert(bytes);
    }
    if unique.len() <= 1 {
        let payload = readings.values().next().cloned().unwrap_or_default();
        return Ok(InstanceHarvest::Consistent { payload });
    }
    let body = FaultBody {
        asset_id,
        instance_hashes: &hashes,
        transaction_time,
        effective_time,
        actor: &actor,
    };
    let id = FaultEvent::body_hash(&body)?;
    Ok(InstanceHarvest::Diverged {
        fault: FaultEvent {
            id,
            asset_id,
            instance_hashes: hashes,
            transaction_time,
            effective_time,
            actor,
        },
    })
}
