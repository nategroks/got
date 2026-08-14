//! `got-store` — the storage engine: append-only chunk packs plus a
//! **recomputable** SQLite index/cache.
//!
//! Doctrine this crate must uphold (see `CLAUDE.md` "Storage & durability"):
//! * SQLite is a cache, never a source of truth — deleting it must never lose
//!   data; a full rebuild from packs is a supported, tested operation.
//! * Atomic write protocol for every mutable file: write temp → fsync data →
//!   atomic rename/link → fsync directory. Batch fsync once per ingest
//!   transaction, not per chunk.
//! * Quarantine-then-migrate for all newly harvested chunks.
//! * Reftable-style binary block store for refs/lineage/ledger; names are
//!   uninterpreted bytes, never filesystem paths.
//! * Byte-exact fidelity (I2): restore always sources stored raw bytes,
//!   hash-verified. Semantic models are never a restore source.
//!
//! **Status: M0 scaffold — no storage code yet.** Building starts in M1.

#![forbid(unsafe_code)]

/// The milestone at which this crate gains real behavior.
pub const IMPLEMENTED_IN: got_core::Milestone = got_core::Milestone::M1;
