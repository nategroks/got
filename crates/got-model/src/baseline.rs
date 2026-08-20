//! [`Baseline`] — a typed compliance tag on a commit.

use serde::{Deserialize, Serialize};

use got_core::{Digest, Timestamp};

use crate::error::ModelError;

/// Compliance regime a baseline is taken under.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Regime {
    /// NERC CIP-010: `review_due ≤ 30d`, `monitoring_interval ≤ 35d`.
    #[serde(rename = "CIP-010")]
    Cip010,
    /// IEC 61511 functional safety.
    #[serde(rename = "IEC-61511")]
    Iec61511,
    /// Site-internal baseline, no statutory windows.
    #[serde(rename = "internal")]
    Internal,
}

impl Regime {
    /// Stable label.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Regime::Cip010 => "CIP-010",
            Regime::Iec61511 => "IEC-61511",
            Regime::Internal => "internal",
        }
    }
}

impl std::fmt::Display for Regime {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// CIP-010 maximum review window, in days.
pub const CIP010_REVIEW_DUE_MAX_DAYS: u32 = 30;
/// CIP-010 maximum monitoring interval, in days.
pub const CIP010_MONITORING_INTERVAL_MAX_DAYS: u32 = 35;

/// A typed compliance tag pointing at a commit.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Baseline {
    /// Commit this baseline pins.
    pub commit: Digest,
    /// Regime.
    pub regime: Regime,
    /// Named approvers. At least one is required.
    pub approvers: Vec<String>,
    /// When the baseline becomes effective on the plant.
    pub effective_from: Timestamp,
    /// Days until the next review is due.
    pub review_due_days: u32,
    /// Days between configuration-monitoring runs.
    pub monitoring_interval_days: u32,
}

impl Baseline {
    /// Construct and validate.
    pub fn new(
        commit: Digest,
        regime: Regime,
        approvers: Vec<String>,
        effective_from: Timestamp,
        review_due_days: u32,
        monitoring_interval_days: u32,
    ) -> Result<Self, ModelError> {
        let b = Baseline {
            commit,
            regime,
            approvers,
            effective_from,
            review_due_days,
            monitoring_interval_days,
        };
        b.validate()?;
        Ok(b)
    }

    /// Enforce field rules. CIP-010 carries the statutory 30/35 day caps.
    pub fn validate(&self) -> Result<(), ModelError> {
        if self.approvers.is_empty() {
            return Err(ModelError::Baseline(
                "at least one approver is required".into(),
            ));
        }
        if self.review_due_days == 0 {
            return Err(ModelError::Baseline("review_due must be ≥ 1 day".into()));
        }
        if self.monitoring_interval_days == 0 {
            return Err(ModelError::Baseline(
                "monitoring_interval must be ≥ 1 day".into(),
            ));
        }
        if self.regime == Regime::Cip010 {
            if self.review_due_days > CIP010_REVIEW_DUE_MAX_DAYS {
                return Err(ModelError::Baseline(format!(
                    "CIP-010 review_due is {}d; must be ≤ {CIP010_REVIEW_DUE_MAX_DAYS}d",
                    self.review_due_days
                )));
            }
            if self.monitoring_interval_days > CIP010_MONITORING_INTERVAL_MAX_DAYS {
                return Err(ModelError::Baseline(format!(
                    "CIP-010 monitoring_interval is {}d; must be ≤ {CIP010_MONITORING_INTERVAL_MAX_DAYS}d",
                    self.monitoring_interval_days
                )));
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use got_core::HashAlgo;

    fn digest() -> Digest {
        HashAlgo::Sha256.hash(b"baseline-test")
    }

    #[test]
    fn cip010_caps() {
        let ok = Baseline::new(
            digest(),
            Regime::Cip010,
            vec!["alice".into()],
            Timestamp::EPOCH,
            30,
            35,
        );
        assert!(ok.is_ok());
        let bad_review = Baseline::new(
            digest(),
            Regime::Cip010,
            vec!["alice".into()],
            Timestamp::EPOCH,
            31,
            35,
        );
        assert!(bad_review.is_err());
        let bad_mon = Baseline::new(
            digest(),
            Regime::Cip010,
            vec!["alice".into()],
            Timestamp::EPOCH,
            30,
            36,
        );
        assert!(bad_mon.is_err());
    }

    #[test]
    fn approver_required() {
        let err = Baseline::new(digest(), Regime::Internal, vec![], Timestamp::EPOCH, 7, 7);
        assert!(err.is_err());
    }
}
