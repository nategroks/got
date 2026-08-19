//! Versioned store configuration.
//!
//! The config pins the parameters that must stay **reproducible forever** —
//! most importantly the FastCDC cut-point parameters (min/avg/max) and the
//! identity hash algorithm. Cut points are a pure function of content *and*
//! these parameters, so changing them would silently change chunk boundaries
//! and destroy dedup against existing packs. They are therefore written once at
//! `init` and read from disk on every open (never hard-coded at a call site).

use serde::{Deserialize, Serialize};

/// Current on-disk config format version.
pub const CONFIG_FORMAT_VERSION: u32 = 1;

/// Default FastCDC minimum chunk size (16 KiB).
pub const DEFAULT_MIN: u32 = 16 * 1024;
/// Default FastCDC average (target) chunk size (64 KiB).
pub const DEFAULT_AVG: u32 = 64 * 1024;
/// Default FastCDC maximum chunk size (256 KiB).
pub const DEFAULT_MAX: u32 = 256 * 1024;

/// Persisted, versioned store configuration.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoreConfig {
    /// On-disk format version, for forward-compatible migration.
    pub format_version: u32,
    /// Identity hash algorithm id byte (see `got_core::HashAlgo`). Pinned so a
    /// repository's content identity never silently changes algorithm.
    pub identity_algo_id: u8,
    /// FastCDC minimum chunk size in bytes.
    pub fastcdc_min: u32,
    /// FastCDC average (target) chunk size in bytes.
    pub fastcdc_avg: u32,
    /// FastCDC maximum chunk size in bytes.
    pub fastcdc_max: u32,
    /// zstd compression level applied to pack payloads.
    pub zstd_level: i32,
    /// Pinned prolly-tree on-disk format version (see `got-prolly`
    /// `FORMAT_VERSION` and ADR-0003). The asset-graph tree's node-split
    /// function and encoding are frozen; the model layer refuses a repo whose
    /// version it does not implement. `serde(default)` keeps older configs
    /// (written before this field) loadable — they default to version 1.
    #[serde(default = "default_prolly_format_version")]
    pub prolly_format_version: u32,
}

fn default_prolly_format_version() -> u32 {
    1
}

impl Default for StoreConfig {
    fn default() -> Self {
        StoreConfig {
            format_version: CONFIG_FORMAT_VERSION,
            identity_algo_id: got_core::HashAlgo::Sha256.algorithm_id(),
            fastcdc_min: DEFAULT_MIN,
            fastcdc_avg: DEFAULT_AVG,
            fastcdc_max: DEFAULT_MAX,
            zstd_level: 3,
            prolly_format_version: default_prolly_format_version(),
        }
    }
}

impl StoreConfig {
    /// The identity hash algorithm, resolved from the pinned id byte.
    pub fn identity_algo(&self) -> crate::Result<got_core::HashAlgo> {
        Ok(got_core::HashAlgo::from_algorithm_id(
            self.identity_algo_id,
        )?)
    }
}
