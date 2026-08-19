# ADR 0003 — Asset-graph tree backend (prolly tree)

- Status: Accepted
- Date: 2026-08-18
- Milestone: M2 (spike + decision)

## Context

The plant asset graph (system → cluster → node → CEE → CM → parameter) must be
versioned as a content-addressed tree with three properties:

- **(a) History independence** — the same set of assets must produce the same
  root hash regardless of the order they were harvested/inserted. Without this,
  two engineers who capture the same plant in different orders get different
  identities, and dedup/diff break.
- **(b) Diff proportional to change** — diffing two versions of a 50k+ node graph
  must cost O(change), not O(tree); drift review happens constantly.
- Structural sharing so adjacent versions share the vast majority of nodes
  (storage and bundle-sync efficiency).

CLAUDE.md marks the `prollytree` crate **SPIKE-ONLY in M2**, never a production
dependency without maintainer sign-off, with a DIY fallback expected.

## Spike: the `prollytree` crate (v0.4.0)

Evaluated by adding it to a throwaway project and inspecting deps + API.

**Blocking findings:**

1. **Dependency surface.** Default features pull **363** transitive crates
   (a full SQL engine, a `gix` git layer, rocksdb, python bindings). Even
   `--no-default-features` still resolves **116** crates (windows-*,
   wasm-bindgen, zmij, …). got today builds on ~30 tightly-reviewed crates and
   is **air-gap native, `#![forbid(unsafe_code)]`, single static binary,
   compliance-defensible**. 116+ unaudited transitive deps is exactly the
   surface the maintainer gate exists to reject.
2. **Fails bar (a) on defaults.** The default balancing feature is
   `prolly_balance_max_nodes` — a size-balanced B-tree whose structure depends
   on **insertion order**. Content-defined (history-independent) boundaries are
   behind the non-default `prolly_balance_rolling_hash` feature. History
   independence is not the out-of-the-box behavior.
3. **No integration saved.** The API is generic over a `NodeStorage` trait, so
   we would write the M1-chunk-store adapter regardless — the crate saves none
   of the storage-integration work that is the actual effort.
4. **`unsafe`.** The crate and its transitive deps contain `unsafe`, which
   cannot live under got's `#![forbid(unsafe_code)]` policy without wrapping the
   whole thing in a carve-out crate — more surface, not less.

### GO / NO-GO: **NO-GO.**

Any one of (1) the dependency surface or (2) default order-dependence is
disqualifying on its own. We implement `got-prolly` ourselves.

## Decision: build `got-prolly` (DIY content-defined B-tree)

A Noms/Dolt-style prolly tree (IPLD prolly-tree spec as reference), in
`crates/got-prolly`, depending only on `got-core`:

- Sorted byte-key → byte-value map. **Node boundaries are content-defined**: a
  boundary is placed after a key whose SHA-256 has N low zero bits (avg fan-out
  2^N; N=5). The decision depends only on key content, evaluated over canonical
  sorted order — so the node set is a pure function of the entry set (bar a),
  and value edits never move a boundary (perfect sharing on setpoint changes).
- Nodes are serialized and addressed by SHA-256, read/written through a
  `NodeStore` trait — an in-memory store for tests, and the **M1 chunk store**
  in production (nodes are just blobs; structural sharing = chunk dedup).
- Diff walks two roots and prunes any subtree whose hash matches on both sides
  (bar b). A local boundary shift (from a key add/remove) falls back to a
  content merge of just the small misaligned node — correctness in all cases,
  O(change) for the common value-edit case.
- The backend sits behind an `AssetTree` trait in `got-model`, so it remains
  swappable (the spike's rejected crate could be dropped in later behind the
  same trait, if its dep story ever changes).

## Benchmark evidence (`got-prolly`, this machine)

Synthetic asset graph, **50,000 parameter nodes**, shaped
system→cluster→node→CEE→CM→parameter (`benches/diff_proportionality.rs`):

| metric | result |
| --- | --- |
| build 50k entries | 1592 distinct nodes, ~27 ms |
| **bar (a)** history independence | permuted-insert proptest: identical root (200 cases) ✅ |
| **structural sharing** | 1-value edit adds **4** new nodes → **99.75% shared** |
| **bar (b)** diff, 1 change | **4** of 1592 nodes visited (0.25%), ~15 µs |
| diff, 100 changes | 144 nodes visited |
| diff, 1000 changes | 843 nodes visited |

Visits scale with the change (≈ changes × tree-depth, bounded by tree size),
never with the tree alone. The bench asserts `visited ≤ changes·8 + 8` and fails
CI if diff regresses toward O(tree); a fast variant of the same gate runs in the
normal test job (`tests/properties.rs::diff_stays_proportional_to_change`).

## Frozen on-disk format (a format commitment, like FastCDC params)

The node-split function and node encoding determine **every root hash in every
repository, forever**. They get the same treatment as the M1 FastCDC cut-point
parameters: versioned, pinned, and migration-bearing.

Pinned (`got_prolly::FORMAT_VERSION = 1`):

- **Split boundary:** a node closes after a key whose **SHA-256** has
  `BOUNDARY_BITS = 5` low zero bits (little-endian first 4 bytes), average
  fan-out 32; hard cap `MAX_NODE = 512` entries.
- **Identity hash:** SHA-256 (I3), algorithm-tagged via `got_core::hash`.
- **Node encoding:** `kind/level u8` (0 = leaf), `count u32-le`, then entries —
  leaf `(klen u32, key, vlen u32, val)`, internal `(klen u32, key, u8 tagged-hash
  len, tagged child hash)`. All little-endian.

Guards:

- A **golden root-hash known-answer test**
  (`tests/properties.rs::frozen_format_golden_root`) pins a fixed 1000-entry set
  to `sha256:39dcd20e…51fc`. Any change to boundary, encoding, or hash breaks it.
- Each repository records `prolly_format_version` in its store `config`; the
  model layer refuses to open a repo whose version it does not implement.

Changing any of the above is a **repository-format migration**, never a
refactor: bump `FORMAT_VERSION`, provide a migration, and update the golden root.

## Consequences

- `got-prolly` is a first-class workspace crate (deps: `got-core` only). Added
  to the workspace layout in CLAUDE.md.
- The `prollytree` crate is **not** added to the dependency allowlist.
- Termination of the level-building loop is guaranteed by a max-node cap plus a
  no-progress collapse (never observed; a theoretical all-boundaries guard).
- The split parameters are a frozen on-disk format (above), not tunables.
