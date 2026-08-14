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

**M1 — chunk store + ingest/materialize.** The durable, content-addressed chunk
store is in place: FastCDC chunking, append-only packs, a recomputable SQLite
index, and byte-exact hash-verified restore.

```bash
cargo build --workspace
cargo test  --workspace

# Dev verbs (ingest is a stand-in for harvest, which arrives in M4):
./target/debug/got init
./target/debug/got ingest controller.ckpt --tag baseline-2026-08
./target/debug/got materialize baseline-2026-08 --out ./staging   # byte-exact
./target/debug/got fsck --rebuild-index                            # rebuild cache from packs
```

### Acceptance (crash + ≥2 GiB round-trip)

The heavy suites are `#[ignore]`d in the normal run. To execute them — including
the crash-consistency harness (kills a live ingest at random points) and the
≥2 GiB streaming round-trip — run this **single command** on the target machine
(this is the command to run on a real Windows workstation for final acceptance):

```bash
cargo test -p got-store -p got-cli --release -- --ignored
```

Override the huge-file size with `GOT_LARGE_BYTES=<n>` if needed (default ≥2 GiB).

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
