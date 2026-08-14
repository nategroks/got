//! `got-store` — the storage engine: append-only chunk packs plus a
//! **recomputable** SQLite index/cache.
//!
//! See `CLAUDE.md` ("Storage & durability doctrine") for the rules this crate
//! upholds. The public surface is the [`Store`] type plus its configuration and
//! error taxonomy; the pack format, chunker, and index are public so tests (and
//! later `fsck` tooling) can reach them, but the intended entry point is
//! [`Store`].
//!
//! Byte-exact fidelity (I2): `materialize` always sources stored raw bytes and
//! verifies them against the stored `byte_hash` before exposing output. No
//! content transformation happens anywhere in this crate.

#![forbid(unsafe_code)]

pub mod chunker;
pub mod config;
pub mod error;
mod fsutil;
pub mod index;
pub mod pack;
mod store;

pub use config::StoreConfig;
pub use error::{Result, StoreError};
pub use store::{FsckReport, IngestOutcome, Store};

/// The milestone at which this crate gained real behavior.
pub const IMPLEMENTED_IN: got_core::Milestone = got_core::Milestone::M1;
