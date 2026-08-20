//! [`AssetNode`] — a node in the plant asset graph.
//!
//! Hierarchy: system → cluster → node → CEE → CM / SCM → parameter.
//! Identity is [`crate::id::AssetId`], never a path. Redundant physical
//! instances version as one (I5).

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

use crate::id::{AssetId, InstanceId};

/// Typed level of an [`AssetNode`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AssetLevel {
    /// Plant / Experion system.
    System,
    /// Cluster of controllers.
    Cluster,
    /// Controller node (e.g. a C300 pair's logical node).
    Node,
    /// Control execution environment.
    Cee,
    /// Control module.
    Cm,
    /// Sequential control module.
    Scm,
    /// A single parameter (the leaf of the graph).
    Parameter,
}

impl AssetLevel {
    /// Stable lowercase label.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            AssetLevel::System => "system",
            AssetLevel::Cluster => "cluster",
            AssetLevel::Node => "node",
            AssetLevel::Cee => "cee",
            AssetLevel::Cm => "cm",
            AssetLevel::Scm => "scm",
            AssetLevel::Parameter => "parameter",
        }
    }

    /// Hierarchy rank, 0 = system.
    #[must_use]
    pub const fn rank(self) -> u8 {
        match self {
            AssetLevel::System => 0,
            AssetLevel::Cluster => 1,
            AssetLevel::Node => 2,
            AssetLevel::Cee => 3,
            AssetLevel::Cm => 4,
            AssetLevel::Scm => 4,
            AssetLevel::Parameter => 5,
        }
    }
}

impl std::fmt::Display for AssetLevel {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// A node in the plant asset graph. Stored as a value in the Prolly tree,
/// keyed by [`AssetNode::asset_id`] bytes.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AssetNode {
    /// Stable GUID. Survives renames; never derived from a path.
    pub asset_id: AssetId,
    /// Typed level in the plant hierarchy.
    pub level: AssetLevel,
    /// Display name. Not identity.
    pub name: String,
    /// Parent logical asset. `None` only for the system root.
    pub parent_id: Option<AssetId>,
    /// Redundant physical instances of this logical asset (I5). Empty for
    /// assets that are not redundant.
    pub physical_instances: BTreeSet<InstanceId>,
    /// Opaque payload (parameter value, blob hash, …). Compared byte-exact.
    pub payload: Vec<u8>,
}

impl AssetNode {
    /// Tree key: the raw 16-byte asset id. Sorted order is GUID order, not
    /// path order — by design (identity ≠ path).
    #[must_use]
    pub fn tree_key(&self) -> &[u8] {
        self.asset_id.as_bytes()
    }
}
