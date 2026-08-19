//! Typed compliance baselines and their validation.

use got_core::Digest;
use serde::{Deserialize, Serialize};

use crate::time::{Timestamp, NANOS_PER_DAY};

/// Compliance regime a baseline is tagged under.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Regime {
    /// NERC CIP-010 — carries review/monitoring deadlines.
    Cip010,
    /// IEC-61511 (SIS lifecycle).
    Iec61511,
    /// An internal, org-defined baseline.
    Internal,
}

/// CIP-010 review-due bound: 30 days.
pub const CIP010_MAX_REVIEW_DAYS: i64 = 30;
/// CIP-010 monitoring-interval bound: 35 days.
pub const CIP010_MAX_MONITORING_DAYS: u32 = 35;

/// A typed compliance tag pinning a commit as an approved baseline.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Baseline {
    /// The commit this baseline pins.
    pub commit: Digest,
    /// Compliance regime.
    pub regime: Regime,
    /// Approver identities (must be non-empty).
    pub approvers: Vec<String>,
    /// When the baseline takes effect.
    pub effective_from: Timestamp,
    /// Deadline by which the baseline must be reviewed.
    pub review_due: Timestamp,
    /// Drift-monitoring interval, in days.
    pub monitoring_interval_days: u32,
}

/// Why a baseline failed validation.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum BaselineError {
    /// No approvers were listed.
    #[error("baseline has no approvers")]
    NoApprovers,
    /// `review_due` is not after `effective_from`.
    #[error("review_due must be after effective_from")]
    ReviewNotInFuture,
    /// CIP-010: review window exceeds 30 days.
    #[error("CIP-010 review_due is {days} days out (max {CIP010_MAX_REVIEW_DAYS})")]
    ReviewTooFar {
        /// The offending window in days.
        days: i64,
    },
    /// CIP-010: monitoring interval exceeds 35 days.
    #[error("CIP-010 monitoring_interval is {days} days (max {CIP010_MAX_MONITORING_DAYS})")]
    MonitoringTooLong {
        /// The offending interval in days.
        days: u32,
    },
}

impl Baseline {
    /// Validate the baseline against its regime's rules.
    ///
    /// NERC CIP-010 requires `review_due ≤ effective_from + 30 days` and
    /// `monitoring_interval ≤ 35 days`.
    pub fn validate(&self) -> Result<(), BaselineError> {
        if self.approvers.is_empty() {
            return Err(BaselineError::NoApprovers);
        }
        if self.review_due <= self.effective_from {
            return Err(BaselineError::ReviewNotInFuture);
        }
        if self.regime == Regime::Cip010 {
            let window_nanos = self.review_due.nanos() - self.effective_from.nanos();
            let window_days = window_nanos / NANOS_PER_DAY;
            if window_days > CIP010_MAX_REVIEW_DAYS {
                return Err(BaselineError::ReviewTooFar { days: window_days });
            }
            if self.monitoring_interval_days > CIP010_MAX_MONITORING_DAYS {
                return Err(BaselineError::MonitoringTooLong {
                    days: self.monitoring_interval_days,
                });
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use got_core::HashAlgo;

    fn base(regime: Regime, review_days: i64, monitoring: u32) -> Baseline {
        Baseline {
            commit: HashAlgo::Sha256.hash(b"c"),
            regime,
            approvers: vec!["alice".into()],
            effective_from: Timestamp::from_days(100),
            review_due: Timestamp::from_days(100 + review_days),
            monitoring_interval_days: monitoring,
        }
    }

    #[test]
    fn cip010_within_bounds_ok() {
        assert!(base(Regime::Cip010, 30, 35).validate().is_ok());
    }

    #[test]
    fn cip010_review_too_far_rejected() {
        assert_eq!(
            base(Regime::Cip010, 31, 35).validate(),
            Err(BaselineError::ReviewTooFar { days: 31 })
        );
    }

    #[test]
    fn cip010_monitoring_too_long_rejected() {
        assert_eq!(
            base(Regime::Cip010, 30, 36).validate(),
            Err(BaselineError::MonitoringTooLong { days: 36 })
        );
    }

    #[test]
    fn internal_regime_skips_cip_bounds() {
        assert!(base(Regime::Internal, 90, 90).validate().is_ok());
    }

    #[test]
    fn no_approvers_rejected() {
        let mut b = base(Regime::Internal, 30, 35);
        b.approvers.clear();
        assert_eq!(b.validate(), Err(BaselineError::NoApprovers));
    }
}
