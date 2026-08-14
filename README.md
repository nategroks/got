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

**M0 — scaffold + CI.** The workspace, the algorithm-tagged hash abstraction,
and the CLI verb surface (stubs) are in place. No storage code yet.

```bash
cargo build --workspace
cargo test  --workspace
./target/debug/got --version
./target/debug/got harvest        # → "got harvest: not yet implemented (M4)"
```

## Where to start

- **[CLAUDE.md](./CLAUDE.md)** — prime directives, vocabulary, object model,
  storage doctrine, milestones, and a build-M1-from-scratch guide.
- **[docs/adr/0001-identity-and-hashing.md](./docs/adr/0001-identity-and-hashing.md)**
- **[docs/adr/0002-storage-doctrine.md](./docs/adr/0002-storage-doctrine.md)**

## Workspace

| Crate        | Role                                             | Built in |
| ------------ | ------------------------------------------------ | -------- |
| `got-core`   | Shared types, `HashAlgo`/`Digest`, `Milestone`   | M0       |
| `got-store`  | Storage engine: packs + recomputable SQLite      | M1       |
| `got-model`  | Object model records                             | M2       |
| `got-format` | Versioned format drivers                         | M3       |
| `got-sync`   | Air-gapped bundle sync                           | M4       |
| `got-cli`    | The single static `got` binary                   | M0       |

## Design tenets

Air-gap native (no network, no telemetry), byte-exact fidelity on restore,
dual-hash identity (byte + semantic, never conflated), bitemporal by
construction, and read-only production until an explicit two-phase deploy.

Licensed under Apache-2.0.
