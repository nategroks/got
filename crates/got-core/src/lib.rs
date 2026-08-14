//! `got-core` — shared types and the algorithm-tagged hash abstraction.
//!
//! got is a bitemporal, reconciliation-centric configuration ledger for live
//! distributed control systems. This crate is the foundation every other crate
//! builds on: it owns the vocabulary of *identity* (hashes), *time*
//! (bitemporal stamps), and *authorship* (author classes) that the prime
//! directives in `CLAUDE.md` are written in terms of.
//!
//! Nothing here touches the filesystem, the network, or a plant. It is pure,
//! deterministic, and safe to depend on from anywhere.
//!
//! ## What lives here in M0
//! * [`hash`] — [`HashAlgo`], [`Digest`], and the algorithm-id-tagged wire
//!   form that satisfies prime directive **I3 (DUAL-HASH)** and the hash
//!   abstraction storage doctrine.
//!
//! Later milestones grow this crate with the shared bitemporal stamp and
//! author-class types; those are sketched below but intentionally not built
//! yet (M0 is scaffold only).

#![forbid(unsafe_code)]
#![warn(missing_docs)]

pub mod fspath;
pub mod hash;

pub use hash::{Digest, HashAlgo, HashError, Hasher, MAX_DIGEST_LEN};

/// The milestone an unbuilt feature is scheduled for. Used by CLI stubs so a
/// user always learns *when* a verb becomes real, not merely that it is
/// missing. Kept here so every crate names milestones the same way.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Milestone {
    /// M0 — scaffold + CI (this milestone).
    M0,
    /// M1 — chunk store + ingest/materialize.
    M1,
    /// M2 — object model + Prolly-tree asset graph.
    M2,
    /// M3 — format drivers + dual-hash + semantic diff.
    M3,
    /// M4 — verbs (harvest/drift/ledger/baseline/lock) + bundle sync.
    M4,
    /// M5 — deploy gating + signatures.
    M5,
}

impl Milestone {
    /// Short label such as `"M4"`.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Milestone::M0 => "M0",
            Milestone::M1 => "M1",
            Milestone::M2 => "M2",
            Milestone::M3 => "M3",
            Milestone::M4 => "M4",
            Milestone::M5 => "M5",
        }
    }
}

impl core::fmt::Display for Milestone {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(self.label())
    }
}
