# ADR 0002 — Storage and durability doctrine

- Status: Accepted
- Date: 2026-08-14
- Milestone: M0 (doctrine); implemented across M1+

## Context

got stores compliance-grade configuration history for plants that run for
decades on Windows engineering workstations, often against network shares and
sometimes air-gapped. The storage layer must survive power loss, `SQLite`
corruption, network-filesystem quirks, and Windows path pathologies without
ever losing a captured byte (prime directive **I2, BYTE-EXACT FIDELITY**). The
hard lessons in git's source (object store, `bulk-checkin`, `tmp-objdir`,
reftable, racy-git) are treated as a design corpus.

## Decision

### Packs are truth; SQLite is a recomputable cache

- Captured content lives in **append-only chunk packs** (FastCDC-cut,
  SHA-256-addressed).
- **SQLite is an index/cache only.** Deleting the SQLite database must never
  lose data: a full rebuild from packs is a first-class, tested operation
  (Fossil / commit-graph ethos). Nothing is "in SQLite but not in the packs".

### Atomic write protocol for every mutable file

1. Write to a temp file in the same directory.
2. `fsync` the file data.
3. Atomically `rename`/`link` into the final content-addressed name.
   `EEXIST` on a content-addressed name is **dedup success, not an error.**
4. `fsync` the containing directory.

Manifests and refs mutate via `.lock` files (`O_CREAT | O_EXCL`) + atomic
rename. `fsync` is **batched once per ingest transaction**, not per chunk (the
git `bulk-checkin` lesson): thousands of small chunks in one harvest pay one
durability barrier, not thousands.

### Quarantine, then migrate

`harvest` and `apply-bundle` stage incoming chunks in a **quarantine
directory**, verify every hash against its algorithm-tagged identity, and only
then migrate them atomically into the packs (git's `tmp-objdir` lesson). A
**sweeper** reclaims orphaned quarantines left by crashes. Partial or unverified
content never becomes visible as committed state.

### Refs / lineage / ledger follow reftable ideas

A **binary block store**: names are uninterpreted bytes, **never filesystem
paths**. This sidesteps Windows case-insensitivity and reserved device names,
and keeps asset identity independent of any path encoding. Updates use
**tombstones + geometric compaction** rather than in-place edits.

### Hash abstraction from commit #1

Every stored hash is algorithm-tagged (see ADR-0001). SHA-256 is identity;
BLAKE3 is an optional dirty-check on large inputs only.

### SQLite pragmas by storage locality

- Auto-detect **UNC / network paths** → `journal_mode = DELETE`,
  `synchronous = FULL` (safe on filesystems where WAL's shared-memory mapping is
  unreliable).
- **Local disk** → `journal_mode = WAL`, `synchronous = NORMAL`.
- Always: `busy_timeout = 5000`, `foreign_keys = ON`.
- The **index strongly prefers local disk**; packs may live on shares.

### Windows file I/O rules

- All file I/O uses `\\?\` long-path prefixes.
- Any derived path rejects/escapes reserved device names: `NUL`, `CON`, `AUX`,
  `PRN`, `COM1`–`COM9`, `LPT1`–`LPT9`, and names ending in a space or dot.
- **Asset identity is never encoded as a filesystem path.**

### Stat-cache rule (racy-git)

Never trust an `mtime` equal to the index's own timestamp — re-hash. **Content
hash is truth; stat is only a hint.**

## Consequences

- Backup/restore of the index is optional; backup of the packs is mandatory.
- Corruption recovery is "delete the index, rebuild from packs", not a bespoke
  repair tool.
- The storage engine must expose a `verify`/`rebuild` path from day one of M1.
- Cross-platform tests must include a Windows reserved-name and long-path suite,
  and a network-path pragma-selection test.

## Alternatives considered

- **SQLite (or a KV store) as the source of truth.** Rejected: a single
  corrupt DB file would be a data-loss event; violates I2's spirit.
- **Loose files per object (git's original object store).** Rejected: pathological
  on Windows network shares (inode/handle pressure, path length, case folding).
- **In-place ref edits.** Rejected in favor of reftable-style append +
  compaction for crash-safety and network-share friendliness.
