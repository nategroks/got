//! `got-model` — the object model that the storage engine persists.
//!
//! Records defined here across M1–M5 (see `CLAUDE.md` "Object model"):
//! Chunk · Blob · SemanticModel (derived, never restorable) · AssetNode
//! (Prolly-tree-backed asset graph with stable GUID `asset_id`) · Commit
//! (bitemporal: `transaction_time` + `effective_time`; `author_class`) ·
//! Baseline (typed compliance tag) · LedgerEvent (append-only) · FormatDriver
//! (versioned artifact) · FidelityRecord (full/partial/opaque).
//!
//! Invariants this crate encodes:
//! * **I4 BITEMPORAL** — every Commit and LedgerEvent carries both time axes.
//! * **I5 REDUNDANT-AS-ONE** — an AssetNode with redundant `physical_instances`
//!   versions as one; divergence is a fault event, not a commit.
//! * **I6 AUTHOR HONESTY** — harvested drift is authored by a process/node
//!   class, never a person.
//!
//! **Status: M0 scaffold — types land in M2.**

#![forbid(unsafe_code)]

/// The milestone at which this crate gains real behavior.
pub const IMPLEMENTED_IN: got_core::Milestone = got_core::Milestone::M2;
