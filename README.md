# got

**got** is a standalone version control system purpose-built for **DCS**
(distributed control systems; primarily Honeywell Experion PKS). It is a
bitemporal, reconciliation-centric configuration ledger for a **live plant** —
inspired by git's correctness engineering, but not git: its own object model,
storage engine, vocabulary, and a single static Rust binary.

The working tree is a living plant that legitimately changes itself. got records
**both human intent and plant reality**, and treats the gap between them (drift)
as a first-class object.

## Status

**M2 — object model + Prolly-tree asset graph.** M0 scaffold is in place; M1
pack store is still ahead (the tree talks to a `ChunkStore` trait so packs can
slot in). M2 shipped `got-prolly` after a NO-GO on the `prollytree` crate
([ADR 0003](./docs/adr/0003-prolly-tree.md)).

```bash
cargo build --workspace
cargo test  --workspace
cargo bench -p got-model --bench diff_proportionality
./target/debug/got --version
./target/debug/got log --fixture bitemporal --axis recorded
./target/debug/got log --fixture bitemporal --axis effective
./target/debug/got asset show --fixture bitemporal --axis recorded
```

## Where to start

- **[CLAUDE.md](./CLAUDE.md)** — prime directives, vocabulary, object model,
  storage doctrine, milestones.
- **[docs/adr/0001-identity-and-hashing.md](./docs/adr/0001-identity-and-hashing.md)**
- **[docs/adr/0002-storage-doctrine.md](./docs/adr/0002-storage-doctrine.md)**
- **[docs/adr/0003-prolly-tree.md](./docs/adr/0003-prolly-tree.md)** — spike, NO-GO, DIY tree.

## Workspace

| Crate        | Role                                             | Built in |
| ------------ | ------------------------------------------------ | -------- |
| `got-core`   | Shared types, `HashAlgo`/`Digest`, `Milestone`   | M0       |
| `got-store`  | Storage engine: packs + recomputable SQLite      | M1       |
| `got-model`  | Object model + Prolly-tree asset graph           | M2       |
| `got-format` | Versioned format drivers                         | M3       |
| `got-sync`   | Air-gapped bundle sync                           | M4       |
| `got-cli`    | The single static `got` binary                   | M0+      |

## Design tenets

Air-gap native (no network, no telemetry), byte-exact fidelity on restore,
dual-hash identity (byte + semantic, never conflated), bitemporal by
construction, and read-only production until an explicit two-phase deploy.

Licensed under Apache-2.0.
