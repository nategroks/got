//! Bitemporal timestamps — prime directive **I4 (BITEMPORAL)**.
//!
//! Every record that is part of history carries two axes:
//! * `transaction_time` — when got recorded the fact;
//! * `effective_time` — when it applied on the plant (nullable until loaded).
//!
//! Both axes are [`Timestamp`]: milliseconds since the Unix epoch, UTC. No
//! `chrono` dependency; formatting is hand-rolled so the allowlist stays tight.

use std::fmt;

use serde::{Deserialize, Serialize};

/// Milliseconds since 1970-01-01T00:00:00.000Z.
///
/// Ordering is chronological. Equality is exact (no rounding).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct Timestamp(i64);

impl Timestamp {
    /// Unix epoch.
    pub const EPOCH: Timestamp = Timestamp(0);

    /// Construct from milliseconds since the Unix epoch.
    #[must_use]
    pub const fn from_millis(ms: i64) -> Self {
        Timestamp(ms)
    }

    /// Milliseconds since the Unix epoch.
    #[must_use]
    pub const fn as_millis(self) -> i64 {
        self.0
    }

    /// RFC 3339 UTC with millisecond precision: `YYYY-MM-DDTHH:MM:SS.sssZ`.
    #[must_use]
    pub fn format_rfc3339(self) -> String {
        let ms = self.0;
        let day_ms = ms.rem_euclid(86_400_000);
        let days = ms.div_euclid(86_400_000);
        let millis = (day_ms % 1000) as u32;
        let secs = (day_ms / 1000) as u32;
        let hour = secs / 3600;
        let min = (secs % 3600) / 60;
        let sec = secs % 60;
        let (year, month, day) = civil_from_days(days);
        format!("{year:04}-{month:02}-{day:02}T{hour:02}:{min:02}:{sec:02}.{millis:03}Z")
    }
}

impl fmt::Display for Timestamp {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.format_rfc3339())
    }
}

/// Convert days since Unix epoch to (year, month, day) using Howard Hinnant's
/// civil-from-days algorithm. `days` may be negative (pre-1970).
fn civil_from_days(days: i64) -> (i32, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 }.div_euclid(146_097);
    let doe = (z - era * 146_097) as u32;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    (y as i32, m, d)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn epoch_formats() {
        assert_eq!(
            Timestamp::from_millis(0).format_rfc3339(),
            "1970-01-01T00:00:00.000Z"
        );
    }

    #[test]
    fn known_monday_fixture() {
        // 2026-08-17T10:00:00.000Z
        let t = Timestamp::from_millis(1_786_960_800_000);
        assert_eq!(t.format_rfc3339(), "2026-08-17T10:00:00.000Z");
    }

    #[test]
    fn known_wednesday_fixture() {
        let t = Timestamp::from_millis(1_787_148_000_000);
        assert_eq!(t.format_rfc3339(), "2026-08-19T14:00:00.000Z");
    }

    #[test]
    fn ordering_matches_millis() {
        let a = Timestamp::from_millis(1);
        let b = Timestamp::from_millis(2);
        assert!(a < b);
    }
}
