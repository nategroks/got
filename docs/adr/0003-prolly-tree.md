# ADR 0003 — Prolly-tree backend for the asset graph

- Status: Accepted
- Date: 2026-08-20
- Milestone: M2
- Decision: **NO-GO** on the `prollytree` crate. Ship `got-prolly` (DIY content-defined B-tree) behind the `AssetTree` trait.

## Context

M2 needs a history-independent, content-addressed map for the plant asset graph
(system → cluster → node → CEE → CM → parameters, ≥ 50 000 parameter nodes):

- **(a) History independence.** Permuted insert orders produce the identical
  root hash (unicity). Two replicas that hold the same set converge without
  gossiping the insert log.
- **(b) Diff proportionality.** Time (and nodes visited) to diff two versions
  scales with the size of the change, not the size of the tree. Adjacent
  versions must structurally share the vast majority of nodes.

The `prollytree` crate was spike-only (CLAUDE.md allowlist). It is never a
production dependency without maintainer sign-off.

## Spike: `prollytree` 0.3 / 0.4

Evaluated with `default-features = false` and `prolly_balance_rolling_hash`
(the CDC splitter; the *default* splitter is `prolly_balance_max_nodes`, which
is a fixed-fanout B-tree and is **not** history-independent under incremental
inserts).

| Bar | Result | Notes |
| --- | ------ | ----- |
| Minimum deps | **FAIL** | `arrow` 58 and `parquet` are *unconditional* dependencies. Default features also pull `git` (`gix` + blocking network client) and `sql` (`gluesql` + tokio). This is the opposite of an air-gapped OT binary. |
| Identity hash | **FAIL** | Bare SHA-256. No algorithm-id tag (ADR-0001). Cannot store nodes as M1 chunks addressed by `got_core::Digest`. |
| Codec | **FAIL** | `bincode` 2. got standardized on ciborium (allowlist). |
| Vocabulary | **FAIL** | Git-backed versioned store: branch / commit / merge as first-class API. Forbidden in got UX; would leak into every example. |
| Store | **FAIL** | Git object database or GlueSQL. Does not speak the M1 pack/quarantine protocol. |
| History independence | untested in-tree | The rolling-hash feature *should* provide unicity, but we never got a clean compile without arrow/git. |
| Diff proportionality | untested in-tree | `diff` module exists; API fights `AssetTree`. |

**API fights us.** `ProllyTree::new(InMemoryNodeStorage::<32>::new(), …)` is a
generic over hash length, not over a `ChunkStore`. Wiring it onto M1 packs
would be an adapter thicker than the tree itself.

## Decision

Implement **got-prolly**: a content-defined B-tree over sorted keys, nodes
stored as SHA-256-addressed CBOR chunks in a `ChunkStore`.

- Split after an entry when the low 5 bits of SHA-256(key) are zero → average
  fanout 32. Split points depend only on keys, so insert order cannot change
  the tree (bar a).
- Internals are `(first_key, child_digest)` pairs, same split rule. If CDC
  would emit N singleton groups from N items, wrap the whole level in one
  node so height always shrinks.
- `diff` walks both roots, skips identical child hashes, merge-joins leaves.
  Nodes visited for a 1-key change is O(height × fanout), not O(tree) (bar b).
- Hidden behind `AssetTree`. A second backend can be dropped in without
  touching `Commit` / `Repository`.

## Benchmarks (synthetic plant, 50 000 parameters)

Shape: 1 system × 5 clusters × 10 nodes × 4 CEE × 5 CM × 50 parameters
= **50 000 parameters**, ~51 256 total `AssetNode`s.

Numbers from `cargo test -p got-model --test prolly_50k` and
`cargo bench -p got-model --bench diff_proportionality` (Linux, debug for
tests; see bench output for wall-clock). The **CI gate is node-visit count**,
not wall-clock: debug vs release must not flap.

| Measurement | Result | Gate |
| --- | --- | --- |
| History independence (fwd vs rev insert of the 50k plant) | identical root hash | equality |
| 1-key diff `nodes_visited` | ≪ 512 (typically a few dozen) | `< 512` in tests and the bench |
| 10-key structural sharing | chunk-store growth `< 5 %` of v1 nodes | `grown * 20 < chunks_v1` |
| Naive O(n) scan vs 1-key diff | scan walks 50k entries; diff does not | documented in bench stderr |

Wall-clock figures from `cargo bench -p got-model --bench diff_proportionality`
(Linux x86_64, release, 2026-08-20):

```
plant nodes: 51256 (params ≥ 50 000)
build+seal: 272.67361ms
diff 1-key:    828.381µs  visited=4  changes=1
diff 100-key:  1.802567ms  visited=6  changes=100
naive 100-key scan: 18.681311ms  mismatches=100
chunk growth after 1+100 edits (shared store): 10 (v1 nodes 1688)
PASS: diff is proportional to the change, not the tree
```

1-key diff is ~22× faster than a naive 100-key scan of the same tree and visits
**4 nodes** of 1 688. Adjacent versions share 1 678 / 1 688 nodes (99.4%).

## Consequences

- `got-model` depends on `ciborium`, `thiserror`, `rusqlite` (bundled, for the
  recomputable ledger projection). No `prollytree`, no `arrow`, no `gix`.
- M1 packs will implement `ChunkStore`; M2 ships `MemoryChunkStore` and
  `FileChunkStore` (atomic write protocol) so the tree is testable now.
- Replacing the DIY tree later is an `AssetTree` impl, not an object-model
  rewrite.

## Alternatives considered

- **Adopt `prollytree` behind a feature flag.** Rejected: unconditional arrow
  + default git/sql; allowlist violation; git vocabulary; untagged hashes.
- **Fixed-fanout Merkle B-tree (max-nodes).** Rejected: not history-independent
  under incremental inserts; a force-split at max size depends on order.
- **Rebuild a sorted vector + hash the concatenation.** History-independent
  but diffs and structural sharing are O(n). Fails bar (b).
