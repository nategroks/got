//! `got-format` — versioned format drivers for DCS artifacts.
//!
//! A FormatDriver is itself a versioned artifact exposing five operations
//! (see `CLAUDE.md` "Object model"): `identify`, `semantic_model`, `diff`,
//! `merge_policy`, `fidelity_check`.
//!
//! Non-negotiable boundaries this crate enforces:
//! * **I2 BYTE-EXACT FIDELITY** — a driver may *derive* a SemanticModel but its
//!   output is a cache, never a restore source. No content conversion, ever
//!   (no CRLF handling, no encoding normalization; git's `convert.c` is our
//!   explicit anti-pattern).
//! * **I3 DUAL-HASH** — a driver contributes the `semantic_hash`; the
//!   `byte_hash` is computed independently and the two are never conflated.
//! * A `fidelity_check` reports full / partial / opaque; a partial harvest must
//!   never masquerade as byte-exact.
//!
//! **Status: M0 scaffold — drivers land in M3.**

#![forbid(unsafe_code)]

/// The milestone at which this crate gains real behavior.
pub const IMPLEMENTED_IN: got_core::Milestone = got_core::Milestone::M3;
