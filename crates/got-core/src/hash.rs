//! Algorithm-tagged hashing — the foundation of got's content addressing.
//!
//! Prime directive **I3 (DUAL-HASH)** requires that every stored artifact can
//! carry a `byte_hash` (fidelity identity) and, when a format driver exists, a
//! `semantic_hash` (logical identity). Both are represented by [`Digest`].
//!
//! Storage doctrine requires that **every stored hash is tagged with an
//! algorithm-id byte** from commit #1, so identity is never welded to a single
//! algorithm (git's painful SHA-1 → SHA-256 transition is the cautionary tale).
//! The on-disk / on-wire form of a digest is therefore:
//!
//! ```text
//! ┌────────────┬───────────────────────────┐
//! │ algo_id: 1 │ raw digest: digest_len()   │
//! └────────────┴───────────────────────────┘
//! ```
//!
//! Policy (see CLAUDE.md):
//! * [`HashAlgo::Sha256`] is the **identity hash** — compliance-defensible,
//!   used for all content addressing and any hash that appears in the ledger.
//! * [`HashAlgo::Blake3`] is an **optional internal dirty-check** for large
//!   inputs only. It is never an identity hash and must never appear where a
//!   compliance artifact is expected.

use std::fmt;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// Largest digest length, in bytes, of any supported [`HashAlgo`].
///
/// Both currently supported algorithms produce 32-byte digests. If an
/// algorithm with a longer digest is ever added, bump this constant (and the
/// `Digest` storage below will accommodate it without a heap allocation).
pub const MAX_DIGEST_LEN: usize = 32;

/// Algorithm-id byte `0x00` is permanently reserved as *invalid* so that an
/// all-zero buffer can never be mistaken for a valid tagged hash.
const ALGO_ID_RESERVED: u8 = 0x00;
const ALGO_ID_SHA256: u8 = 0x01;
const ALGO_ID_BLAKE3: u8 = 0x02;

/// The set of hash algorithms got understands.
///
/// The discriminants are *not* the on-disk algorithm ids; use
/// [`HashAlgo::algorithm_id`] / [`HashAlgo::from_algorithm_id`] for the stable
/// wire values, which are decoupled from Rust enum ordering on purpose.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum HashAlgo {
    /// SHA-256 — the identity hash. Compliance-defensible; used for all
    /// content addressing and any hash recorded in the ledger.
    Sha256,
    /// BLAKE3 — optional internal dirty-check on large inputs only. Never an
    /// identity hash.
    Blake3,
}

impl HashAlgo {
    /// Stable on-disk / on-wire algorithm-id byte. These values are a
    /// permanent part of the storage format and must never be reused or
    /// reordered.
    #[must_use]
    pub const fn algorithm_id(self) -> u8 {
        match self {
            HashAlgo::Sha256 => ALGO_ID_SHA256,
            HashAlgo::Blake3 => ALGO_ID_BLAKE3,
        }
    }

    /// Recover an algorithm from its stable id byte.
    ///
    /// # Errors
    /// Returns [`HashError::UnknownAlgorithmId`] for any byte that is not a
    /// recognized algorithm (including the reserved `0x00`).
    pub const fn from_algorithm_id(id: u8) -> Result<Self, HashError> {
        match id {
            // 0x00 is permanently reserved as invalid; reject it explicitly so
            // an all-zero buffer can never decode to a valid algorithm.
            ALGO_ID_RESERVED => Err(HashError::UnknownAlgorithmId(ALGO_ID_RESERVED)),
            ALGO_ID_SHA256 => Ok(HashAlgo::Sha256),
            ALGO_ID_BLAKE3 => Ok(HashAlgo::Blake3),
            other => Err(HashError::UnknownAlgorithmId(other)),
        }
    }

    /// Length of a raw digest produced by this algorithm, in bytes.
    #[must_use]
    pub const fn digest_len(self) -> usize {
        match self {
            HashAlgo::Sha256 | HashAlgo::Blake3 => 32,
        }
    }

    /// Short, stable, lowercase name used in prefixed-hex form (`"sha256"`).
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            HashAlgo::Sha256 => "sha256",
            HashAlgo::Blake3 => "blake3",
        }
    }

    /// Whether this algorithm may serve as an *identity* hash (I3). Only
    /// SHA-256 qualifies; BLAKE3 is a non-authoritative dirty-check.
    #[must_use]
    pub const fn is_identity(self) -> bool {
        matches!(self, HashAlgo::Sha256)
    }

    /// One-shot hash of `data`.
    #[must_use]
    pub fn hash(self, data: &[u8]) -> Digest {
        let mut hasher = self.hasher();
        hasher.update(data);
        hasher.finalize()
    }

    /// Begin an incremental hash. Use this for streaming large inputs so the
    /// whole artifact never has to be resident in memory at once.
    #[must_use]
    pub fn hasher(self) -> Hasher {
        match self {
            HashAlgo::Sha256 => Hasher::Sha256(Box::new(sha2::Sha256::new())),
            HashAlgo::Blake3 => Hasher::Blake3(Box::new(blake3::Hasher::new())),
        }
    }
}

impl fmt::Display for HashAlgo {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

impl fmt::Debug for HashAlgo {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "HashAlgo::{}", self.name())
    }
}

/// An incremental hasher for a chosen [`HashAlgo`].
///
/// `blake3::Hasher` and `sha2::Sha256` are boxed so that the enum stays small
/// on the stack regardless of the (large) BLAKE3 state.
pub enum Hasher {
    /// Incremental SHA-256 state.
    Sha256(Box<sha2::Sha256>),
    /// Incremental BLAKE3 state.
    Blake3(Box<blake3::Hasher>),
}

// Bring the `Digest`/`Update` trait methods into scope for the impl below
// without leaking them into got-core's public surface.
use sha2::Digest as _;

impl Hasher {
    /// Which algorithm this hasher computes.
    #[must_use]
    pub fn algo(&self) -> HashAlgo {
        match self {
            Hasher::Sha256(_) => HashAlgo::Sha256,
            Hasher::Blake3(_) => HashAlgo::Blake3,
        }
    }

    /// Feed more bytes into the hash. May be called any number of times.
    pub fn update(&mut self, data: &[u8]) {
        match self {
            Hasher::Sha256(h) => sha2::Digest::update(h.as_mut(), data),
            Hasher::Blake3(h) => {
                h.update(data);
            }
        }
    }

    /// Consume the hasher and produce the tagged [`Digest`].
    #[must_use]
    pub fn finalize(self) -> Digest {
        match self {
            Hasher::Sha256(h) => {
                let out = h.finalize();
                Digest::from_raw(HashAlgo::Sha256, out.as_slice())
                    .expect("sha256 always yields 32 bytes")
            }
            Hasher::Blake3(h) => {
                let out = h.finalize();
                Digest::from_raw(HashAlgo::Blake3, out.as_bytes())
                    .expect("blake3 always yields 32 bytes")
            }
        }
    }
}

/// An algorithm-tagged digest: the pair (algorithm, raw bytes) that uniquely
/// identifies content under a named hash function.
///
/// Equality and hashing consider both the algorithm and the raw bytes, so a
/// SHA-256 digest and a BLAKE3 digest over the same content are never equal —
/// exactly the property I3 depends on.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Digest {
    algo: HashAlgo,
    /// Only the first `algo.digest_len()` bytes are significant; the remainder
    /// is always zero. Both current algorithms fill all 32 bytes.
    bytes: [u8; MAX_DIGEST_LEN],
}

impl Digest {
    /// Build a digest from raw bytes already produced by `algo`.
    ///
    /// # Errors
    /// Returns [`HashError::LengthMismatch`] if `raw.len()` is not exactly
    /// `algo.digest_len()`.
    pub fn from_raw(algo: HashAlgo, raw: &[u8]) -> Result<Self, HashError> {
        let expected = algo.digest_len();
        if raw.len() != expected {
            return Err(HashError::LengthMismatch {
                algo: algo.name(),
                expected,
                actual: raw.len(),
            });
        }
        let mut bytes = [0u8; MAX_DIGEST_LEN];
        bytes[..expected].copy_from_slice(raw);
        Ok(Digest { algo, bytes })
    }

    /// The algorithm that produced this digest.
    #[must_use]
    pub fn algo(&self) -> HashAlgo {
        self.algo
    }

    /// The significant raw digest bytes (`algo().digest_len()` long).
    #[must_use]
    pub fn raw(&self) -> &[u8] {
        &self.bytes[..self.algo.digest_len()]
    }

    /// Length of [`Digest::to_tagged_bytes`] output for this digest.
    #[must_use]
    pub fn tagged_len(&self) -> usize {
        1 + self.algo.digest_len()
    }

    /// The canonical storage / wire form: `[algorithm_id][raw digest…]`.
    #[must_use]
    pub fn to_tagged_bytes(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(self.tagged_len());
        out.push(self.algo.algorithm_id());
        out.extend_from_slice(self.raw());
        out
    }

    /// Parse the canonical tagged form produced by [`Digest::to_tagged_bytes`].
    ///
    /// # Errors
    /// * [`HashError::EmptyInput`] if `input` is empty (no algorithm id).
    /// * [`HashError::UnknownAlgorithmId`] if the leading byte is unknown.
    /// * [`HashError::LengthMismatch`] if the remaining length is wrong for
    ///   the tagged algorithm.
    pub fn from_tagged_bytes(input: &[u8]) -> Result<Self, HashError> {
        let (&id, rest) = input.split_first().ok_or(HashError::EmptyInput)?;
        let algo = HashAlgo::from_algorithm_id(id)?;
        Digest::from_raw(algo, rest)
    }

    /// Lowercase hex of the raw digest, with no algorithm prefix.
    #[must_use]
    pub fn to_hex(&self) -> String {
        encode_hex(self.raw())
    }

    /// Human-facing form: `"<algo>:<hex>"`, e.g. `"sha256:deadbeef…"`. This is
    /// how digests appear in logs and the CLI; the algorithm is always shown so
    /// a byte_hash and a semantic_hash can never be confused (I3).
    #[must_use]
    pub fn to_prefixed_hex(&self) -> String {
        format!("{}:{}", self.algo.name(), self.to_hex())
    }

    /// Parse the `"<algo>:<hex>"` form produced by
    /// [`Digest::to_prefixed_hex`].
    ///
    /// # Errors
    /// Returns [`HashError`] variants for an unknown algorithm name, malformed
    /// hex, or a digest of the wrong length.
    pub fn from_prefixed_hex(s: &str) -> Result<Self, HashError> {
        let (name, hex) = s
            .split_once(':')
            .ok_or_else(|| HashError::InvalidHex(format!("missing '<algo>:' prefix in {s:?}")))?;
        let algo = match name {
            "sha256" => HashAlgo::Sha256,
            "blake3" => HashAlgo::Blake3,
            other => return Err(HashError::UnknownAlgorithmName(other.to_string())),
        };
        let raw = decode_hex(hex)?;
        Digest::from_raw(algo, &raw)
    }
}

impl fmt::Display for Digest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.to_prefixed_hex())
    }
}

impl fmt::Debug for Digest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Digest({})", self.to_prefixed_hex())
    }
}

// A digest serializes as its human-readable prefixed-hex form for
// self-describing formats (JSON, TOML) and as its compact tagged bytes for
// binary codecs (CBOR). Round-tripping through either preserves identity.
impl Serialize for Digest {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        if serializer.is_human_readable() {
            serializer.serialize_str(&self.to_prefixed_hex())
        } else {
            serializer.serialize_bytes(&self.to_tagged_bytes())
        }
    }
}

impl<'de> Deserialize<'de> for Digest {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        use serde::de::Error as _;
        if deserializer.is_human_readable() {
            let s = String::deserialize(deserializer)?;
            Digest::from_prefixed_hex(&s).map_err(D::Error::custom)
        } else {
            let bytes = <Vec<u8>>::deserialize(deserializer)?;
            Digest::from_tagged_bytes(&bytes).map_err(D::Error::custom)
        }
    }
}

/// Errors from parsing or constructing algorithm-tagged hashes.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum HashError {
    /// A tagged hash carried an algorithm-id byte got does not recognize.
    #[error("unknown hash algorithm id: 0x{0:02x}")]
    UnknownAlgorithmId(u8),
    /// A prefixed-hex string named an algorithm got does not recognize.
    #[error("unknown hash algorithm name: {0:?}")]
    UnknownAlgorithmName(String),
    /// A tagged hash had no bytes at all — not even an algorithm id.
    #[error("tagged hash is empty: need at least 1 byte for the algorithm id")]
    EmptyInput,
    /// The raw digest length did not match the algorithm's fixed length.
    #[error("digest length mismatch for {algo}: expected {expected} bytes, got {actual}")]
    LengthMismatch {
        /// Name of the algorithm whose length was violated.
        algo: &'static str,
        /// The digest length the algorithm requires.
        expected: usize,
        /// The digest length actually supplied.
        actual: usize,
    },
    /// A hex string was malformed (odd length or non-hex character).
    #[error("invalid hex: {0}")]
    InvalidHex(String),
}

fn encode_hex(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    out
}

fn decode_hex(s: &str) -> Result<Vec<u8>, HashError> {
    if s.len() % 2 != 0 {
        return Err(HashError::InvalidHex(format!(
            "odd-length hex string ({} chars)",
            s.len()
        )));
    }
    let nibble = |c: u8| -> Result<u8, HashError> {
        match c {
            b'0'..=b'9' => Ok(c - b'0'),
            b'a'..=b'f' => Ok(c - b'a' + 10),
            b'A'..=b'F' => Ok(c - b'A' + 10),
            other => Err(HashError::InvalidHex(format!(
                "non-hex character {:?}",
                other as char
            ))),
        }
    };
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len() / 2);
    for pair in bytes.chunks_exact(2) {
        out.push((nibble(pair[0])? << 4) | nibble(pair[1])?);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    // Known-answer vectors for the empty input, straight from the standards.
    const SHA256_EMPTY_HEX: &str =
        "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";
    const BLAKE3_EMPTY_HEX: &str =
        "af1349b9f5f9a1a6a0404dea36dcc9499bcb25c9adc112b7cc9a93cae41f3262";

    #[test]
    fn sha256_known_answer() {
        let d = HashAlgo::Sha256.hash(b"");
        assert_eq!(d.to_hex(), SHA256_EMPTY_HEX);
        assert_eq!(d.algo(), HashAlgo::Sha256);
        assert_eq!(d.raw().len(), 32);
        assert!(d.algo().is_identity());
    }

    #[test]
    fn blake3_known_answer() {
        let d = HashAlgo::Blake3.hash(b"");
        assert_eq!(d.to_hex(), BLAKE3_EMPTY_HEX);
        assert_eq!(d.algo(), HashAlgo::Blake3);
        assert_eq!(d.raw().len(), 32);
        assert!(!d.algo().is_identity());
    }

    #[test]
    fn streaming_matches_one_shot() {
        for algo in [HashAlgo::Sha256, HashAlgo::Blake3] {
            let one_shot = algo.hash(b"honeywell experion pks");
            let mut h = algo.hasher();
            h.update(b"honeywell ");
            h.update(b"experion ");
            h.update(b"pks");
            assert_eq!(h.finalize(), one_shot, "{algo} streaming vs one-shot");
        }
    }

    #[test]
    fn algorithm_id_bytes_are_stable() {
        assert_eq!(HashAlgo::Sha256.algorithm_id(), 0x01);
        assert_eq!(HashAlgo::Blake3.algorithm_id(), 0x02);
        assert_eq!(HashAlgo::from_algorithm_id(0x01), Ok(HashAlgo::Sha256));
        assert_eq!(HashAlgo::from_algorithm_id(0x02), Ok(HashAlgo::Blake3));
    }

    #[test]
    fn reserved_and_unknown_ids_rejected() {
        assert_eq!(
            HashAlgo::from_algorithm_id(0x00),
            Err(HashError::UnknownAlgorithmId(0x00))
        );
        assert_eq!(
            HashAlgo::from_algorithm_id(0xff),
            Err(HashError::UnknownAlgorithmId(0xff))
        );
    }

    #[test]
    fn tagged_bytes_round_trip() {
        for algo in [HashAlgo::Sha256, HashAlgo::Blake3] {
            let d = algo.hash(b"drift harvested from a live plant");
            let tagged = d.to_tagged_bytes();
            assert_eq!(tagged.len(), d.tagged_len());
            assert_eq!(tagged[0], algo.algorithm_id());
            assert_eq!(Digest::from_tagged_bytes(&tagged), Ok(d));
        }
    }

    #[test]
    fn tagged_bytes_carry_the_algorithm() {
        // Same content, different algorithms → different tagged bytes and the
        // digests are never equal (the property I3 relies on).
        let a = HashAlgo::Sha256.hash(b"C300");
        let b = HashAlgo::Blake3.hash(b"C300");
        assert_ne!(a, b);
        assert_ne!(a.to_tagged_bytes(), b.to_tagged_bytes());
    }

    #[test]
    fn prefixed_hex_round_trip() {
        for algo in [HashAlgo::Sha256, HashAlgo::Blake3] {
            let d = algo.hash(b"reconcile");
            let s = d.to_prefixed_hex();
            assert!(s.starts_with(algo.name()));
            assert_eq!(Digest::from_prefixed_hex(&s), Ok(d));
        }
    }

    #[test]
    fn from_tagged_rejects_bad_input() {
        assert_eq!(Digest::from_tagged_bytes(&[]), Err(HashError::EmptyInput));
        assert_eq!(
            Digest::from_tagged_bytes(&[0x01, 0x00, 0x00]),
            Err(HashError::LengthMismatch {
                algo: "sha256",
                expected: 32,
                actual: 2,
            })
        );
        assert!(matches!(
            Digest::from_tagged_bytes(&[0x00]),
            Err(HashError::UnknownAlgorithmId(0x00))
        ));
    }

    #[test]
    fn from_raw_rejects_wrong_length() {
        assert!(Digest::from_raw(HashAlgo::Sha256, &[0u8; 31]).is_err());
        assert!(Digest::from_raw(HashAlgo::Sha256, &[0u8; 32]).is_ok());
        assert!(Digest::from_raw(HashAlgo::Sha256, &[0u8; 33]).is_err());
    }

    #[test]
    fn hex_decoder_rejects_malformed() {
        assert!(decode_hex("abc").is_err()); // odd length
        assert!(decode_hex("zz").is_err()); // non-hex
        assert_eq!(decode_hex("00ff").unwrap(), vec![0x00, 0xff]);
    }

    #[test]
    fn json_uses_prefixed_hex() {
        // A stand-in serializer check: the human-readable path must emit the
        // prefixed-hex string, keeping the algorithm visible in text formats.
        let d = HashAlgo::Sha256.hash(b"");
        // to_prefixed_hex is what Serialize emits on human-readable sinks.
        assert_eq!(d.to_prefixed_hex(), format!("sha256:{SHA256_EMPTY_HEX}"));
    }
}
