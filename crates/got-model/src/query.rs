//! Bitemporal queries. Every query names its time axis (I4).

use got_core::Timestamp;

use crate::asset::AssetNode;
use crate::commit::Commit;
use crate::error::ModelError;
use crate::id::AssetId;

/// Which time axis a query is evaluated against.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TimeAxis {
    /// "State as recorded at T" — filter on `transaction_time`.
    Recorded {
        /// Inclusive upper bound.
        at: Timestamp,
    },
    /// "State effective on the plant at T" — filter on `effective_time`.
    /// Commits with `effective_time = None` are not yet loaded and are excluded.
    Effective {
        /// Inclusive upper bound.
        at: Timestamp,
    },
}

impl TimeAxis {
    /// Construct a recorded-at query. Naming the axis is mandatory (I4).
    #[must_use]
    pub fn recorded(at: Timestamp) -> Self {
        TimeAxis::Recorded { at }
    }

    /// Construct an effective-on-plant query.
    #[must_use]
    pub fn effective(at: Timestamp) -> Self {
        TimeAxis::Effective { at }
    }
}

impl std::fmt::Display for TimeAxis {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            TimeAxis::Recorded { at } => write!(f, "recorded-at {at}"),
            TimeAxis::Effective { at } => write!(f, "effective-on {at}"),
        }
    }
}

/// Does `commit` contribute to the snapshot named by `axis`?
#[must_use]
pub fn commit_visible(commit: &Commit, axis: TimeAxis) -> bool {
    match axis {
        TimeAxis::Recorded { at } => commit.transaction_time <= at,
        TimeAxis::Effective { at } => commit.effective_time.is_some_and(|e| e <= at),
    }
}

/// Latest visible commit on `axis` (by the axis timestamp, then by id).
pub fn latest_commit(commits: &[Commit], axis: TimeAxis) -> Option<&Commit> {
    commits
        .iter()
        .filter(|c| commit_visible(c, axis))
        .max_by(|a, b| {
            let ta = match axis {
                TimeAxis::Recorded { .. } => a.transaction_time,
                TimeAxis::Effective { .. } => a.effective_time.unwrap_or(Timestamp::EPOCH),
            };
            let tb = match axis {
                TimeAxis::Recorded { .. } => b.transaction_time,
                TimeAxis::Effective { .. } => b.effective_time.unwrap_or(Timestamp::EPOCH),
            };
            ta.cmp(&tb).then_with(|| a.id.raw().cmp(b.id.raw()))
        })
}

/// Look up an asset in a snapshot of encoded nodes.
pub fn asset_in(nodes: &[(AssetId, AssetNode)], id: AssetId) -> Result<&AssetNode, ModelError> {
    nodes
        .iter()
        .find(|(k, _)| *k == id)
        .map(|(_, n)| n)
        .ok_or_else(|| ModelError::UnknownAsset(id.to_string()))
}
