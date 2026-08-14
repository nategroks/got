# ADR 0001 — Identity and hashing

- Status: Accepted
- Date: 2026-08-14
- Milestone: M0

## Context

got is a configuration ledger for live distributed control systems (DCS). Its
records are compliance evidence: an auditor must be able to trust that the bytes
got restores are exactly the bytes it captured, and that the identity of an
artifact is stable and defensible for the lifetime of a plant (30+ years).

Two forces shape the identity design:

1. **Fidelity vs. meaning.** A DCS artifact has a *byte* identity (the exact
   file/blob captured) and, when got understands its format, a *logical*
   identity (the meaningful configuration, ignoring incidental byte
   differences). These must never be conflated — prime directive **I3
   (DUAL-HASH)**.
2. **Algorithm longevity.** git welded object identity to SHA-1 and paid for it
   with a decade-long, still-incomplete transition. A system meant to outlive
   several hashing eras cannot repeat that mistake.

## Decision

### Every hash is algorithm-tagged from commit #1

A stored hash is never a bare digest. Its canonical form is:

```
[algorithm_id: 1 byte][raw digest: algorithm-defined length]
```

Algorithm-id bytes are a permanent part of the storage format:

| id     | algorithm | role                                        |
| ------ | --------- | ------------------------------------------- |
| `0x00` | reserved  | permanently invalid (an all-zero buffer never decodes) |
| `0x01` | SHA-256   | **identity hash** — content addressing, ledger, compliance |
| `0x02` | BLAKE3    | optional internal dirty-check, large inputs only |

The enum discriminants are deliberately decoupled from these wire bytes so that
reordering the Rust enum can never change on-disk identity.

### SHA-256 is the identity hash; BLAKE3 is a dirty-check only

- **SHA-256** addresses all content, names all chunks/blobs, and is the only
  algorithm permitted in the ledger and in compliance artifacts. It is widely
  accepted by auditors and regulators.
- **BLAKE3** is an *optional* fast pre-check for large inputs (e.g. "has this
  10 GB controller image changed since last harvest?"). It is never an identity
  and `HashAlgo::is_identity()` returns `false` for it. A BLAKE3 match still
  triggers a SHA-256 confirmation before anything is treated as identical.

### Dual hash: `byte_hash` and `semantic_hash` are separate fields

Every artifact carries a `byte_hash` (fidelity identity, always present) and,
when a format driver exists, a `semantic_hash` (logical identity). They are
reported separately and never combined into one value. A change that alters
`byte_hash` but not `semantic_hash` is a cosmetic/whitespace-class change; a
change to `semantic_hash` is a real configuration change. Auditors see both.

### Hash abstraction lives in `got-core` behind a small surface

`HashAlgo` (enum), `Digest` (algorithm + raw bytes), and `Hasher` (streaming)
are defined once in `got-core::hash`. `Digest`:

- serializes as `"<algo>:<hex>"` in human-readable formats (JSON/TOML) and as
  tagged bytes in binary codecs (CBOR) — round-tripping preserves identity;
- compares equal only when both algorithm *and* bytes match, so a SHA-256 and a
  BLAKE3 digest of the same content are never equal.

## Consequences

- Adding a future algorithm (e.g. a post-quantum hash) means adding an enum
  variant and an id byte; existing stored hashes remain unambiguous forever.
- No code path may emit a bare, untagged digest into storage or the ledger.
- Restoring content always re-hashes with SHA-256 and verifies against the
  stored `byte_hash` before the bytes are trusted (see ADR-0002 and I2).
- BLAKE3 must never leak into a place that expects an identity hash; this is
  enforced by `is_identity()` and reviewed at every call site that persists a
  hash.

## Alternatives considered

- **Bare SHA-256 everywhere (git's model).** Rejected: no migration path.
- **BLAKE3 as identity.** Rejected: weaker regulatory acceptance today; we keep
  it as an internal accelerator only.
- **A single combined "content id" mixing byte + semantic.** Rejected: violates
  I3; auditors need the two identities reported independently.
