//! The asset graph node model and the I5 redundant-as-one rule.

use got_core::Digest;
use serde::{Deserialize, Serialize};

/// A stable GUID identifying a logical asset for its whole life.
///
/// **I5 / rename-safety:** the identity is this GUID, *never* derived from a
/// name or path. Renaming an asset or moving it in the hierarchy keeps the same
/// `asset_id`; only the `name`/`parent` fields change.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct AssetId([u8; 16]);

impl AssetId {
    /// Construct from 16 raw bytes (assigned by the harvester, opaque here).
    pub const fn new(bytes: [u8; 16]) -> Self {
        AssetId(bytes)
    }
    /// The raw 16 bytes — also the tree key (never a filesystem path).
    pub fn as_bytes(&self) -> &[u8] {
        &self.0
    }
    /// Lowercase hex.
    pub fn to_hex(&self) -> String {
        self.0.iter().map(|b| format!("{b:02x}")).collect()
    }
    /// Parse from 32 hex chars.
    pub fn from_hex(s: &str) -> Option<Self> {
        if s.len() != 32 {
            return None;
        }
        let mut out = [0u8; 16];
        for (i, b) in out.iter_mut().enumerate() {
            *b = u8::from_str_radix(s.get(i * 2..i * 2 + 2)?, 16).ok()?;
        }
        Some(AssetId(out))
    }
}

impl core::fmt::Display for AssetId {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(&self.to_hex())
    }
}

impl core::fmt::Debug for AssetId {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "AssetId({})", self.to_hex())
    }
}

/// Level of a node in the plant asset hierarchy.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AssetLevel {
    /// Top-level system.
    System,
    /// A cluster within a system.
    Cluster,
    /// A physical/logical node (e.g. a controller).
    Node,
    /// Control Execution Environment.
    Cee,
    /// Control Module.
    Cm,
    /// Sequential Control Module.
    Scm,
    /// A single parameter (leaf).
    Parameter,
}

/// One physical realization of a logically-single asset — e.g. the primary and
/// secondary of a redundant C300 pair. Each carries the identity of the content
/// observed on that instance.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PhysicalInstance {
    /// Instance label (e.g. "primary", "secondary").
    pub instance_id: String,
    /// Identity (byte or semantic hash) observed on this instance.
    pub value_hash: Digest,
}

/// A node in the plant asset graph.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AssetNode {
    /// Stable identity (survives renames; never path-derived).
    pub asset_id: AssetId,
    /// Where this node sits in the hierarchy.
    pub level: AssetLevel,
    /// Human-facing name (mutable; not identity).
    pub name: String,
    /// Parent asset, if any (mutable; a move re-parents without changing id).
    pub parent: Option<AssetId>,
    /// Redundant physical instances of this one logical asset (I5).
    pub physical_instances: Vec<PhysicalInstance>,
    /// The logical value/content for leaf parameters (opaque bytes).
    pub value: Vec<u8>,
}

impl AssetNode {
    /// A minimal node with no instances and an empty value.
    pub fn new(asset_id: AssetId, level: AssetLevel, name: impl Into<String>) -> Self {
        AssetNode {
            asset_id,
            level,
            name: name.into(),
            parent: None,
            physical_instances: Vec::new(),
            value: Vec::new(),
        }
    }
}

/// A divergence between the redundant instances of one logical asset.
///
/// **I5:** this is a fault event, **not** a commit. got never silently versions
/// diverging instances as a change — it surfaces the divergence for a human.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FaultEvent {
    /// The asset whose instances disagree.
    pub asset_id: AssetId,
    /// The disagreeing instances and their observed identities.
    pub instances: Vec<PhysicalInstance>,
    /// Human-readable description.
    pub detail: String,
}

/// Reconcile a node's redundant instances (I5).
///
/// * No instances → `Ok(None)` (nothing to reconcile).
/// * All instances agree → `Ok(Some(hash))` — the asset versions as **one**.
/// * Instances diverge → `Err(FaultEvent)` — the caller must record the fault
///   and must **not** create a commit.
pub fn reconcile_instances(node: &AssetNode) -> Result<Option<Digest>, FaultEvent> {
    let mut iter = node.physical_instances.iter();
    let Some(first) = iter.next() else {
        return Ok(None);
    };
    if iter.all(|p| p.value_hash == first.value_hash) {
        Ok(Some(first.value_hash))
    } else {
        Err(FaultEvent {
            asset_id: node.asset_id,
            instances: node.physical_instances.clone(),
            detail: "redundant physical instances diverge (I5): fault, not a commit".to_string(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use got_core::HashAlgo;

    fn inst(id: &str, v: &[u8]) -> PhysicalInstance {
        PhysicalInstance {
            instance_id: id.into(),
            value_hash: HashAlgo::Sha256.hash(v),
        }
    }

    #[test]
    fn asset_id_hex_round_trip() {
        let id = AssetId::new([1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16]);
        assert_eq!(AssetId::from_hex(&id.to_hex()), Some(id));
        assert_eq!(AssetId::from_hex("nope"), None);
    }

    #[test]
    fn agreeing_instances_version_as_one() {
        let mut n = AssetNode::new(AssetId::new([0; 16]), AssetLevel::Parameter, "SP");
        n.physical_instances = vec![inst("primary", b"1.0"), inst("secondary", b"1.0")];
        assert_eq!(
            reconcile_instances(&n).unwrap(),
            Some(HashAlgo::Sha256.hash(b"1.0"))
        );
    }

    #[test]
    fn diverging_instances_are_a_fault() {
        let mut n = AssetNode::new(AssetId::new([0; 16]), AssetLevel::Parameter, "SP");
        n.physical_instances = vec![inst("primary", b"1.0"), inst("secondary", b"1.1")];
        let fault = reconcile_instances(&n).unwrap_err();
        assert_eq!(fault.asset_id, n.asset_id);
        assert_eq!(fault.instances.len(), 2);
    }
}
