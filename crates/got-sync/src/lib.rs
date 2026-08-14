//! `got-sync` — one-way, air-gapped `bundle` / `apply-bundle` synchronization.
//!
//! A bundle is a self-contained chunk-index-diff: the minimal set of chunks and
//! records needed to carry one repository's state across an air gap to another,
//! applied in a single direction. No network calls, no telemetry — the transport
//! is a file on removable media.
//!
//! Doctrine:
//! * Apply stages incoming chunks in a quarantine dir, verifies every hash
//!   against its algorithm-tagged identity, then migrates atomically (I2).
//! * Sync never invents authorship; provenance rides along in the ledger (I6).
//!
//! **Status: M0 scaffold — bundle sync lands in M4.**

#![forbid(unsafe_code)]

/// The milestone at which this crate gains real behavior.
pub const IMPLEMENTED_IN: got_core::Milestone = got_core::Milestone::M4;
