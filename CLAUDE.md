# CLAUDE.md — got

Guidance for any engineer or agent working in this repository. Read it before
writing code. It encodes what got **is**, the inviolable rules it is built
around, and enough of the design that the next milestone can be built from this
file alone.

---

## Prime directives (inviolable)

These are not guidelines. Code that violates one is wrong, no matter how
convenient. They are referenced by id (I1–I6) throughout the codebase.

- **I1 — READ-ONLY PROD.** No code path ever writes to a live system except an
  explicit two-phase `stage-deploy` / `commit-deploy` with approval. That path
  is built in **M5** and is stubbed (prints, never writes) until then. Any
  other write to a plant is a bug.
- **I2 — BYTE-EXACT FIDELITY.** Restore/materialize always sources from stored
  **raw bytes**, hash-verified against the stored `byte_hash`. Semantic models
  are **derived caches — never a restore source.** No content conversion, ever:
  no CRLF handling, no encoding normalization, no smudge/clean. git's
  `convert.c` is our explicit anti-pattern.
- **I3 — DUAL-HASH.** Every artifact carries a `byte_hash` (fidelity identity)
  and, when a format driver exists, a `semantic_hash` (logical identity). They
  are reported **separately** and **never conflated.**
- **I4 — BITEMPORAL.** Every `Commit` and `LedgerEvent` carries
  `transaction_time` (when got recorded it) **and** `effective_time` (when it
  applied on the plant; nullable until loaded). **Every query must name its
  time axis.**
- **I5 — REDUNDANT-AS-ONE.** A logical asset with redundant physical instances
  (e.g. C300 primary/secondary) versions as **one**. Divergence between
  instances raises a **fault event**, not a commit.
- **I6 — AUTHOR HONESTY.** Drift harvested from the plant is committed with
  `author_class = process` or `node`, **never silently attributed to a person.**
- **No credentials in code, config, or scripts. Ever.** got is **air-gap
  native**: no network calls, no telemetry.

When a change appears to require breaking a directive, stop and escalate to the
maintainer — do not work around it.

---

## Identity — what got is

got is a **bitemporal, reconciliation-centric configuration ledger for a live
plant** (distributed control systems; primarily Honeywell Experion PKS). It is
inspired by git's correctness engineering but is **not git**: its own object
model, storage engine, vocabulary, and a single static Rust binary.

It is **not "git for DCS."** The working tree is a **living plant** that
legitimately changes itself. got records **both human intent and plant
reality**, and the gap between them (drift) is a first-class object, not an
error to be flattened away.

---

## Vocabulary (use these verbs everywhere; git terms are forbidden in UX)

git terminology (merge, branch, checkout, clone, commit-as-verb, push, pull,
stash, …) must never appear in user-facing surfaces. There is a test that fails
if a git term leaks into a CLI verb.

| Verb / term                    | Meaning |
| ------------------------------ | ------- |
| **harvest**                    | Read-only capture from plant or exports. |
| **drift**                      | Live-vs-baseline comparison. |
| **reconcile**                  | Three-way decision (baseline / as-found / intended). Replaces "merge". |
| **baseline**                   | Typed compliance tag. **NERC CIP-010** carries `review_due ≤ 30d` and `monitoring_interval ≤ 35d`. |
| **lineage**                    | Durable per-asset evolution line — **not** a cheap branch. |
| **stage-deploy / commit-deploy** | OSTree-style two-phase atomic deploy with rollback. |
| **bundle / apply-bundle**      | One-way air-gapped chunk-index-diff sync. |
| **ledger**                     | Bitemporal, event-sourced, append-only audit trail. |
| **change-order**               | Signed human MOC (management-of-change) commit with a work-order ref. |
| **attest**                     | *(v2)* Link commits to historian ranges / proof tests. Reserve fields; build nothing now. |
| **lock / unlock**              | Lock-first concurrency, per asset. |

---

## Object model

Implemented across M1–M5 (crate `got-model`, persisted by `got-store`).

- **Chunk** — FastCDC-cut, SHA-256-addressed unit of content.
- **Blob** — an ordered list of chunks plus a `byte_hash`.
- **SemanticModel** — derived from a Blob by a format driver; carries
  `semantic_hash`, `derived = true`. **Never restorable** (I2).
- **AssetNode** — a node in the plant asset graph
  (system → cluster → node → CEE → CM/SCM). Prolly-tree-backed. Carries a
  **stable GUID `asset_id`** that survives renames, and a `physical_instances`
  set (I5).
- **Commit** — `parents`, `root`,
  `author_class ∈ {human, process, node, auto-tuner, importer}`,
  `transaction_time`, `effective_time`, `work_order_ref?`, `signatures[]?`,
  `sis_dual_approval?`, `historian_ref` (reserved). Bitemporal (I4).
- **Baseline** — `commit`, `regime ∈ {CIP-010, IEC-61511, internal}`,
  `approvers`, `effective_from`, `review_due`, `monitoring_interval`.
- **LedgerEvent** — append-only; kind ∈
  `{harvest, drift-detected, change-order, approve, stage-deploy,
  commit-deploy, reconcile, baseline, proof-test-attest}`.
- **FormatDriver** — a **versioned artifact** exposing
  `identify` / `semantic_model` / `diff` / `merge_policy` / `fidelity_check`.
- **FidelityRecord** — per-harvest observability: `full | partial | opaque`. A
  **partial harvest must never masquerade as byte-exact.**

### Object model (M2) — as built

Crates `got-prolly` (asset-graph tree) and `got-model` (records + orchestration).

- **Asset graph = a content-defined B-tree** behind the `AssetTree` trait
  (backend: `got-prolly`). Keyed by the stable `asset_id` GUID (16 bytes, never
  a path); values are CBOR `AssetNode`s. **History-independent** (content-defined
  key boundaries → root hash is a pure function of the entry set),
  **structurally sharing** (a 1-value edit rewrites ~tree-depth nodes; measured
  at +6 objects on a 50k tree), **O(change) diff**. The split function + node
  encoding are a **frozen on-disk format** (`FORMAT_VERSION`, golden root-hash
  test, `prolly_format_version` in the repo config) — changing them is a
  migration. See ADR-0003.
- **Tree nodes, commits, and ledger blocks are content-addressed objects** in
  the M1 store via `Store::put_objects` / `get_object` (single-chunk packs,
  dedup by hash). Mutable pointers (`HEAD`, `refs/ledger/head`) are durable refs
  in `.got/refs` (atomic write; reftable geometric compaction deferred to M4).
- **Bitemporal (I4).** A `Commit`'s `transaction_time` is intrinsic;
  `effective_time` is **not** part of its identity — it is resolved from a
  durable `CommitDeploy` ledger event (the commit object is never mutated).
  Queries name their axis: `state_as_recorded_at(t)` vs `state_effective_at(t)`.
- **I5.** `reconcile_instances` collapses agreeing redundant instances to one;
  divergence returns a `FaultEvent` → recorded as a `Fault` ledger event with
  **no commit created**.
- **I6.** `commit_assets` picks the ledger `EventKind` from `author_class`:
  node/process-authored changes are `harvest`, human ones `change-order`.
- **Ledger** = append-only chained blocks (`LedgerBlock { prev, events }`) in
  the object store; the flat event projection is recomputed from blocks (pure,
  like the SQLite index). Tombstone events void earlier events for a commit;
  `compact_ledger` rebuilds the chain into power-of-two blocks (geometric,
  O(log n)).
- **Baseline** carries `regime`/`approvers`/`effective_from`/`review_due`/
  `monitoring_interval_days`; `validate()` enforces CIP-010 (`review_due ≤ 30d`,
  `monitoring ≤ 35d`).

---

## Storage & durability doctrine

Full rationale in `docs/adr/0002-storage-doctrine.md`. Summary:

- **Packs are truth; SQLite is a recomputable cache.** Append-only chunk packs
  hold content; SQLite is an index/cache. Deleting SQLite must **never** lose
  data — full rebuild from packs is a supported, tested operation.
- **Atomic write protocol** for every mutable file: write temp → `fsync` data →
  atomic rename/link into place (`EEXIST` on a content-addressed name = dedup
  success, not an error) → `fsync` the directory. Manifests/refs via `.lock`
  files (`O_CREAT | O_EXCL`) + atomic rename. **Batch `fsync` once per ingest
  transaction, not per chunk** (git `bulk-checkin` lesson).
- **Quarantine pattern.** `harvest` / `apply-bundle` stage new chunks in a
  quarantine dir, verify hashes, then migrate atomically (git `tmp-objdir`
  lesson). A **sweeper** reclaims orphaned quarantines.
- **Refs / lineage / ledger** follow **reftable** ideas: binary block store,
  names as **uninterpreted bytes** (never filesystem paths — sidesteps Windows
  case-insensitivity and reserved names); **tombstones + geometric compaction.**
- **Hash abstraction from commit #1.** `HashAlgo` trait/enum; every stored hash
  tagged with an **algorithm-id byte**. **SHA-256 = identity hash**
  (compliance-defensible). **BLAKE3 = optional internal dirty-check on large
  inputs only.** Never weld identity to one algorithm (git's SHA-1 transition is
  the cautionary tale). See `docs/adr/0001-identity-and-hashing.md`.
- **SQLite config.** Bundled. Auto-detect **UNC/network paths** →
  `journal_mode = DELETE` + `synchronous = FULL`; **local** →
  `WAL` + `synchronous = NORMAL`; always `busy_timeout = 5000`,
  `foreign_keys = ON`. The **index strongly prefers local disk**; packs may live
  on shares.
- **Windows.** All file I/O uses `\\?\` long-path prefixes; reject/escape
  reserved device names (`NUL`, `CON`, `AUX`, `PRN`, `COM1`–`COM9`,
  `LPT1`–`LPT9`, names ending in space/dot) in any derived path; **never encode
  asset identity as a filesystem path.**
- **Stat-cache rule** (racy-git lesson): never trust an `mtime` equal to the
  index's own timestamp — **re-hash. Content hash is truth; stat is a hint.**

### Storage engine (M1) — as built

The `got-store` crate implements the above. Details a later milestone builds on:

- **On-disk layout:** `.got/{config, packs/, quarantine/, index.sqlite}` and
  `packs/MANIFEST`. `config` is versioned ciborium (pins FastCDC min/avg/max =
  16/64/256 KiB and the identity `HashAlgo`).
- **Pack = the atomic commit unit.** A pack is a self-describing stream of
  `chunk` and `blob` records (format in `crates/got-store/src/pack.rs`), named
  `pack-<sha256-of-pack-bytes>.gotpack`. Each ingest writes **one complete pack**
  into `quarantine/`, fsyncs it, then atomically renames it into `packs/` — that
  rename is the **commit point**. `EEXIST` on the content-addressed name is dedup
  success. A torn write can therefore only ever exist in `quarantine/`, which the
  sweeper reclaims on open; no partial state is visible.
- **Commit order:** pack rename → `MANIFEST` (`.lock` + atomic rename) → SQLite
  **last**, in one transaction. Durability barrier is **one** data fsync + one
  dir fsync per ingest, never per chunk.
- **SQLite tables:** `packs`, `chunks` (hash → pack/offset/len/compression),
  `blobs` (`byte_hash` → total_len, mtime_nanos, ordered chunk list), `tags`
  (label bytes → `byte_hash`; labels are uninterpreted bytes, never paths).
- **`fsck --rebuild-index`** scans `packs/*.gotpack`, re-hashing every chunk, and
  rebuilds the index **and** manifest from packs alone. The manifest is an
  ordering aid, not a source of truth. Deleting `index.sqlite` loses nothing.
- **Deviations from the M1 sketch (with reasons):** `memmap2` is **not** used —
  every crate is `#![forbid(unsafe_code)]` and its `map` is unsafe; pack reads
  use buffered `seek`+`read`. Directory fsync is **unix-only** (Windows directory
  handles do not support `sync_all`; the atomic rename is relied on there). Chunk
  payloads are zstd-compressed with a **raw fallback** when compression would not
  shrink them (so incompressible controller data never inflates).

---

## Concurrency

- **Lock-first per `AssetNode`** (Perforce / PDM model). An engineer locks an
  asset before changing it.
- **The only automatic combination** is **disjoint-parameter auto-reconcile**:
  two pending changes touching **strictly disjoint parameter sets**, verified via
  the format driver's parameter maps, may combine automatically. Everything else
  is a **human reconcile**.
- **Do NOT build** general three-way text merge, patch-theory pushouts, or
  CRDTs. Reconciliation is a human decision aided by semantic diff, not an
  algorithm that invents a merged state.

---

## Dependency allowlist

Adding anything outside this list requires explicit maintainer sign-off. The
canonical registry lives in `[workspace.dependencies]` in the root
`Cargo.toml`; declare versions there and opt in per crate.

`clap` (derive) · `serde` (+ a binary codec: **ciborium** — chosen; bincode was
the alternative) · `thiserror` · `anyhow` · `tracing` · `sha2` · `blake3` ·
`fastcdc` (**pin the v2020 module**; pin chunk params min/avg/max in versioned
config — cut points must be reproducible forever) · `rusqlite` (bundled) ·
`zstd` · `memmap2` · `tempfile` · `ed25519-dalek` · `proptest` · `walkdir`.

- `gix-lock` / `gix-tempfile` are allowed **if** wrapping them beats
  reimplementing.
- The **`prollytree` crate was SPIKE-ONLY in M2** and the spike returned
  **NO-GO** (116+ transitive deps even minimal; default balancing is
  insertion-order-dependent — see ADR-0003). It is **not** in the allowlist. M2
  ships the DIY `got-prolly` (deps: `got-core` only) behind the `AssetTree`
  trait, so the backend stays swappable.
- `hex` is intentionally **not** used — got-core hand-rolls hex to keep the
  dependency surface minimal.

---

## Milestones

Build strictly in order. Do not start a milestone's code before the previous
one's Definition of Done is met.

- **M0 — scaffold + CI.** ✅ done
- **M1 — chunk store + ingest/materialize.** ✅ done
- **M2 — object model + Prolly-tree asset graph** (spike-first, DIY fallback).
  ✅ done *(current)* — spike NO-GO on the `prollytree` crate; DIY `got-prolly`
  backend shipped (see ADR-0003).
- **M3 — format drivers + dual-hash + semantic diff.**
- **M4 — verbs** (harvest / drift / ledger / baseline / lock) **+ bundle sync.**
- **M5 — deploy gating + signatures.**

Verb → milestone map (also encoded in `got-cli`): `init` → M1; `harvest`,
`drift`, `reconcile`, `lock`, `unlock`, `baseline`, `lineage`, `ledger`,
`change-order`, `bundle`, `apply-bundle` → M4; `stage-deploy`, `commit-deploy`
→ M5; `attest` → reserved for v2.

**Dev verbs (M1, temporary).** `ingest <path> --tag <label>` (a stand-in for
`harvest`, which replaces it in M4), `materialize <byte_hash|label> --out <dir>`
(byte-exact, hash-verified restore), and `fsck [--rebuild-index]` (integrity
check + full index reconstruction from packs). These exist to exercise the
store; `ingest` is **not** a harvest and carries no plant semantics.

**Dev verbs (M2, temporary).** `log` (renamed to `ledger` in M4) renders commits
with **both** time axes and `author_class`; `asset show <asset_id>` inspects a
node by its stable GUID. Both read the object model; there is no M2 CLI verb to
*create* commits (that arrives with `harvest` / `change-order` in M4), so on a
fresh repo they render empty.

---

## Workspace layout

```
got/
├── Cargo.toml                 # workspace + dependency allowlist registry
├── rust-toolchain.toml        # pinned toolchain + msvc target
├── CLAUDE.md                  # this file
├── docs/adr/                  # architecture decision records
│   ├── 0001-identity-and-hashing.md
│   └── 0002-storage-doctrine.md
├── .github/workflows/ci.yml   # Linux test + Windows static exe + wine smoke
└── crates/
    ├── got-core/              # shared types, HashAlgo/Digest, Milestone, fspath
    ├── got-store/             # storage engine (packs + recomputable SQLite)  [M1]
    ├── got-prolly/            # DIY content-defined B-tree (asset graph)       [M2]
    ├── got-model/             # object model records                          [M2]
    ├── got-format/            # versioned format drivers                       [M3]
    ├── got-sync/              # air-gapped bundle sync                         [M4]
    └── got-cli/               # the single static `got` binary
```

Crate dependency direction (no cycles): `got-core` ← everything;
`got-prolly` depends on `got-core` only (storage-agnostic); `got-model` depends
on `got-core` + `got-prolly` + `got-store`; `got-store` ← `got-sync`; `got-cli`
depends on all.

---

## Build, test, and CI

```bash
cargo build --workspace
cargo test  --workspace
cargo fmt --all --check
cargo clippy --workspace --all-targets --all-features   # CI treats warnings as errors
./target/debug/got --version
```

CI (`.github/workflows/ci.yml`) runs three gates:

1. **Linux build + test** — fmt, clippy (`-D warnings`), build, test.
2. **Windows static `.exe` (MSVC)** — builds `x86_64-pc-windows-msvc` with
   `RUSTFLAGS="-C target-feature=+crt-static"` for a single standalone binary
   (no VC++ redistributable), checks it runs, and uploads `got.exe`.
   - **mingw fallback** (documented in the workflow, not the default):
     cross-compile `x86_64-pc-windows-gnu` from Linux with `gcc-mingw-w64`. It
     is a convenience build; **final acceptance is always on real Windows.**
3. **Wine smoke** — downloads `got.exe` and asserts `got --version` runs under
   wine on Linux. An early tripwire, **not** acceptance.

The single static Windows binary is got's real deliverable: it must run on a
bare OT engineering workstation with nothing else installed.

---

## Conventions

- **`#![forbid(unsafe_code)]`** in every crate. If unsafe is ever needed, it is
  a maintainer decision with an ADR.
- **Warnings are errors in CI.** Keep the tree clean (`cargo fmt`, `cargo
  clippy` before pushing).
- Reference prime directives by id in code comments where they constrain a
  decision (e.g. `// I2: raw bytes only`).
- Errors: libraries use `thiserror` typed errors; the CLI uses `anyhow` at the
  top level. No `unwrap()`/`expect()` on fallible I/O paths — reserve `expect`
  for genuine invariants (e.g. "SHA-256 always yields 32 bytes").
- Every stored hash goes through `got_core::hash` — never emit a bare digest.

---

## Definition of Done — M0

- CI green on Linux.
- A **static Windows binary artifact** is produced and `got --version` runs
  under wine.
- `HashAlgo` tests pass (SHA-256 + BLAKE3 known-answer, tagged round-trip,
  reserved/unknown id rejection).
- This `CLAUDE.md` exists and a fresh reader can build M1 from it alone.

---

## Building M1 from here (the next reader's starting point)

M1 is **chunk store + ingest (`harvest`-lite) + materialize**, in `got-store`,
wired to `got init` and a minimal ingest/restore path in `got-cli`. To build it
without re-reading anything but this file and the two ADRs:

1. **Repository layout on disk.** `got init` creates a `.got/` directory with:
   `packs/` (append-only chunk packs), `quarantine/` (staging for unverified
   chunks), `index.sqlite` (the recomputable cache), and a `config` (versioned;
   pins FastCDC params and the identity `HashAlgo`). Asset identity is **never**
   a path under here (reftable rule).

2. **Chunking.** Use `fastcdc` **v2020** module. Put `min`/`avg`/`max` chunk
   sizes in the versioned `config` and read them from there — never hard-code —
   so cut points are reproducible forever. Each chunk is SHA-256-addressed via
   `got_core::hash` (identity hash, algorithm-tagged).

3. **Ingest (write path).** Stream input → FastCDC → for each chunk: hash,
   write to `quarantine/` using the **atomic write protocol** (temp → fsync →
   rename; `EEXIST` = dedup success), verify hash, then migrate into `packs/`.
   Record the Blob (ordered chunk list + `byte_hash`) and update SQLite in **one
   transaction with a single batched `fsync`**. Compress pack payloads with
   `zstd`.

4. **Materialize (read path, I2).** Given a `byte_hash`, read the chunk list
   from the index (or rebuild it from packs), stream chunks from `packs/`
   (`memmap2` for large packs), **re-hash while streaming, and verify** against
   the stored `byte_hash` before the bytes are handed out. Never source from any
   derived/semantic form.

5. **SQLite is a cache.** Provide `got verify` / rebuild that reconstructs the
   entire index from packs alone, and a test that deletes `index.sqlite`,
   rebuilds, and materializes byte-identical output. This test is M1's
   non-negotiable acceptance gate for I2.

6. **Hashing.** Everything goes through `got_core::hash`. SHA-256 is identity;
   BLAKE3 may be used only as a fast pre-check on large chunks before the
   SHA-256 confirmation.

7. **Platform.** Wrap paths with `\\?\` on Windows and screen reserved device
   names now, in the store's path helpers, so nothing downstream has to remember
   to. Select SQLite pragmas by local-vs-network path detection.

M1 Definition of Done: `got init`, ingest a directory, delete the SQLite index,
rebuild from packs, materialize byte-identical output (SHA-256-verified), all
green on the Linux + Windows-static + wine CI matrix.
