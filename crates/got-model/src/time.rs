//! Bitemporal timestamps (I4).
//!
//! got records two independent time axes on every `Commit` and `LedgerEvent`:
//! **transaction_time** (when got recorded the fact) and **effective_time**
//! (when it applied on the plant). Every query must name its axis; this module
//! provides the shared [`Timestamp`] type and a dependency-free UTC formatter
//! for human-facing output.

use serde::{Deserialize, Serialize};

/// A point in time as nanoseconds since the Unix epoch (UTC).
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct Timestamp(i64);

/// Nanoseconds per second.
const NANOS_PER_SEC: i64 = 1_000_000_000;
/// Seconds per day.
const SECS_PER_DAY: i64 = 86_400;
/// Nanoseconds per day (for `review_due` / `monitoring_interval` math).
pub const NANOS_PER_DAY: i64 = SECS_PER_DAY * NANOS_PER_SEC;

impl Timestamp {
    /// From raw nanoseconds since the epoch.
    pub const fn from_nanos(n: i64) -> Self {
        Timestamp(n)
    }
    /// From whole seconds since the epoch.
    pub const fn from_secs(s: i64) -> Self {
        Timestamp(s * NANOS_PER_SEC)
    }
    /// From whole days since the epoch (handy in tests: "Monday", "Wednesday").
    pub const fn from_days(d: i64) -> Self {
        Timestamp(d * NANOS_PER_DAY)
    }
    /// Raw nanoseconds since the epoch.
    pub const fn nanos(self) -> i64 {
        self.0
    }
}

impl core::fmt::Display for Timestamp {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(&format_utc(self.0))
    }
}

impl core::fmt::Debug for Timestamp {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "Timestamp({} = {})", self.0, format_utc(self.0))
    }
}

/// Convert epoch-days to a civil (year, month, day) — Howard Hinnant's
/// algorithm, no external crate.
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097; // [0, 146096]
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365; // [0, 399]
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100); // [0, 365]
    let mp = (5 * doy + 2) / 153; // [0, 11]
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32; // [1, 31]
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32; // [1, 12]
    (if m <= 2 { y + 1 } else { y }, m, d)
}

/// Format epoch nanoseconds as `YYYY-MM-DDTHH:MM:SSZ` (UTC).
pub fn format_utc(nanos: i64) -> String {
    let secs = nanos.div_euclid(NANOS_PER_SEC);
    let days = secs.div_euclid(SECS_PER_DAY);
    let tod = secs.rem_euclid(SECS_PER_DAY);
    let (y, m, d) = civil_from_days(days);
    let (h, min, s) = (tod / 3600, (tod % 3600) / 60, tod % 60);
    format!("{y:04}-{m:02}-{d:02}T{h:02}:{min:02}:{s:02}Z")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_dates() {
        assert_eq!(format_utc(0), "1970-01-01T00:00:00Z");
        // 1600000000 s = 2020-09-13T12:26:40Z
        assert_eq!(
            format_utc(1_600_000_000 * NANOS_PER_SEC),
            "2020-09-13T12:26:40Z"
        );
    }

    #[test]
    fn day_helpers_order() {
        assert!(Timestamp::from_days(1) < Timestamp::from_days(3));
        assert_eq!(Timestamp::from_days(1).nanos(), NANOS_PER_DAY);
    }
}
