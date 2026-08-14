//! M1 acceptance suite for the chunk store.
//!
//! Covers: chunking determinism (proptest), byte-exact round-trip across the
//! boundary sizes (0/1/min/avg/max and a large streaming file), dedup ratio,
//! index rebuild from packs alone, and a UTF-16LE fixture that guards I2
//! against any sneaky text handling.
//!
//! The ≥2 GiB round-trip is `#[ignore]`d (heavy); run it with
//! `cargo test -p got-store --release -- --include-ignored`.

use std::fs::{self, File, OpenOptions};
use std::path::Path;
use std::time::{Duration, UNIX_EPOCH};

use got_core::HashAlgo;
use got_store::config::{StoreConfig, DEFAULT_AVG, DEFAULT_MAX, DEFAULT_MIN};
use got_store::Store;

// ---------------------------------------------------------------------------
// helpers
// ---------------------------------------------------------------------------

/// Deterministic pseudo-random bytes (xorshift64*) — portable across OSes and
/// reproducible, unlike `/dev/urandom`.
fn pseudo(seed: u64, len: usize) -> Vec<u8> {
    let mut x = seed | 1;
    let mut out = Vec::with_capacity(len);
    while out.len() < len {
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        let v = x.wrapping_mul(0x2545F4914F6CDD1D);
        out.extend_from_slice(&v.to_le_bytes());
    }
    out.truncate(len);
    out
}

const FIXED_MTIME_SECS: u64 = 1_600_000_000; // 2020-09-13

fn write_with_mtime(path: &Path, bytes: &[u8]) {
    fs::write(path, bytes).unwrap();
    let f = OpenOptions::new().write(true).open(path).unwrap();
    f.set_modified(UNIX_EPOCH + Duration::from_secs(FIXED_MTIME_SECS))
        .unwrap();
}

/// Hash a file by streaming it in blocks — never allocates the whole file.
fn hash_file(path: &Path) -> got_core::Digest {
    use std::io::Read;
    let mut f = File::open(path).unwrap();
    let mut hasher = HashAlgo::Sha256.hasher();
    let mut buf = vec![0u8; 4 * 1024 * 1024];
    loop {
        let n = f.read(&mut buf).unwrap();
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    hasher.finalize()
}

fn mtime_secs(path: &Path) -> u64 {
    File::open(path)
        .unwrap()
        .metadata()
        .unwrap()
        .modified()
        .unwrap()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs()
}

/// Ingest `bytes`, materialize by label, and assert byte-identical + mtime.
fn assert_round_trip(bytes: &[u8]) {
    let dir = tempfile::tempdir().unwrap();
    let mut store = Store::init(dir.path()).unwrap();

    let src = dir.path().join("src.bin");
    write_with_mtime(&src, bytes);

    let outcome = store.ingest(&src, b"obj").unwrap();
    assert_eq!(outcome.total_len, bytes.len() as u64);

    let out_dir = dir.path().join("staging");
    let out = store.materialize("obj", &out_dir).unwrap();
    let restored = fs::read(&out).unwrap();
    assert_eq!(restored.len(), bytes.len(), "length mismatch");
    assert!(restored == bytes, "content mismatch");
    assert_eq!(mtime_secs(&out), FIXED_MTIME_SECS, "mtime not preserved");

    // Also materialize by byte hash to exercise that resolution path.
    let by_hash = store
        .materialize(
            &outcome.byte_hash.to_prefixed_hex(),
            &dir.path().join("byhash"),
        )
        .unwrap();
    assert!(fs::read(&by_hash).unwrap() == bytes);
}

// ---------------------------------------------------------------------------
// round-trip across boundary sizes
// ---------------------------------------------------------------------------

#[test]
fn round_trip_boundary_sizes() {
    let sizes = [
        0usize,
        1,
        DEFAULT_MIN as usize,
        DEFAULT_AVG as usize,
        DEFAULT_MAX as usize,
        DEFAULT_MAX as usize + 1,
        3 * DEFAULT_AVG as usize + 7, // spans multiple chunks, non-aligned
    ];
    for (i, &n) in sizes.iter().enumerate() {
        assert_round_trip(&pseudo(0xABCD_0000 + i as u64, n));
    }
}

#[test]
fn round_trip_zero_byte_is_empty_hash() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = Store::init(dir.path()).unwrap();
    let src = dir.path().join("empty.bin");
    write_with_mtime(&src, &[]);
    let outcome = store.ingest(&src, b"empty").unwrap();
    // Known SHA-256 of the empty input.
    assert_eq!(
        outcome.byte_hash.to_hex(),
        "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
    );
    let out = store.materialize("empty", &dir.path().join("out")).unwrap();
    assert_eq!(fs::read(&out).unwrap().len(), 0);
}

#[test]
fn round_trip_medium_streaming_multi_pack() {
    // ~24 MiB forces many chunks and exercises the streaming path.
    assert_round_trip(&pseudo(0x5EED, 24 * 1024 * 1024));
}

#[test]
#[ignore = "heavy: ≥2 GiB; run with --include-ignored"]
fn round_trip_huge_file() {
    let bytes: usize = std::env::var("GOT_LARGE_BYTES")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(2 * 1024 * 1024 * 1024 + 1024); // ≥ 2 GiB

    let dir = tempfile::tempdir().unwrap();
    let mut store = Store::init(dir.path()).unwrap();
    let src = dir.path().join("huge.bin");

    // Stream-generate to disk so the generator itself never holds 2 GiB.
    {
        use std::io::Write;
        let mut f = std::io::BufWriter::new(File::create(&src).unwrap());
        let mut remaining = bytes;
        let mut seed = 0xDEAD_BEEFu64;
        let block = 8 * 1024 * 1024;
        while remaining > 0 {
            let n = remaining.min(block);
            f.write_all(&pseudo(seed, n)).unwrap();
            seed = seed.wrapping_add(0x9E37_79B9_7F4A_7C15);
            remaining -= n;
        }
        f.into_inner()
            .unwrap()
            .set_modified(UNIX_EPOCH + Duration::from_secs(FIXED_MTIME_SECS))
            .unwrap();
    }
    let src_hash = hash_file(&src);

    let outcome = store.ingest(&src, b"huge").unwrap();
    assert_eq!(outcome.byte_hash, src_hash);
    assert_eq!(outcome.total_len, bytes as u64);

    let out = store.materialize("huge", &dir.path().join("out")).unwrap();
    assert_eq!(mtime_secs(&out), FIXED_MTIME_SECS);
    // Compare by streaming hash rather than loading either file into memory.
    assert_eq!(hash_file(&out), src_hash);
}

// ---------------------------------------------------------------------------
// dedup
// ---------------------------------------------------------------------------

#[test]
fn dedup_writes_only_changed_region() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = Store::init(dir.path()).unwrap();

    let size = 8 * 1024 * 1024usize;
    let v1 = pseudo(0x1111, size);
    let src = dir.path().join("v1.bin");
    write_with_mtime(&src, &v1);
    let out1 = store.ingest(&src, b"v1").unwrap();
    assert!(
        out1.new_pack_bytes as usize >= size / 2,
        "v1 should store the bulk"
    );

    // Mutate a contiguous 2% region in the middle.
    let mut v2 = v1.clone();
    let start = size * 49 / 100;
    let span = size * 2 / 100;
    for b in &mut v2[start..start + span] {
        *b ^= 0xFF;
    }
    let src2 = dir.path().join("v2.bin");
    write_with_mtime(&src2, &v2);
    let out2 = store.ingest(&src2, b"v2").unwrap();

    let ratio = out2.new_pack_bytes as f64 / size as f64;
    eprintln!(
        "dedup: v2 wrote {} new bytes for a {} change ({:.2}% of file)",
        out2.new_pack_bytes,
        span,
        ratio * 100.0
    );
    // A 2% change must not rewrite anywhere near the whole file. Generous
    // bound to absorb chunk-boundary shifts around the edit.
    assert!(ratio < 0.15, "dedup ineffective: {ratio}");
    assert!(
        out2.dedup_chunks > out2.new_chunks,
        "most chunks should dedup"
    );

    // v2 still materializes byte-exact.
    let out = store.materialize("v2", &dir.path().join("out")).unwrap();
    assert!(fs::read(&out).unwrap() == v2);
}

// ---------------------------------------------------------------------------
// index rebuild from packs alone
// ---------------------------------------------------------------------------

#[test]
fn rebuild_index_from_packs_is_identical() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = Store::init(dir.path()).unwrap();

    for (i, tag) in [(0u64, "a"), (1, "b"), (2, "c")]
        .iter()
        .map(|(s, t)| (*s, *t))
    {
        let src = dir.path().join(format!("{tag}.bin"));
        write_with_mtime(&src, &pseudo(0x9000 + i, 512 * 1024 + i as usize * 4096));
        store.ingest(&src, tag.as_bytes()).unwrap();
    }

    let before = got_store::index::snapshot(store.index_conn()).unwrap();

    // Nuke the cache and rebuild from packs.
    drop(store);
    fs::remove_file(dir.path().join(".got/index.sqlite")).unwrap();
    let mut store = Store::open(dir.path()).unwrap();
    let report = store.fsck(true).unwrap();
    assert!(report.rebuilt_index);

    let after = got_store::index::snapshot(store.index_conn()).unwrap();
    assert_eq!(before, after, "rebuilt index differs from original");

    // And materialization still works post-rebuild.
    let out = store.materialize("b", &dir.path().join("out")).unwrap();
    assert!(!fs::read(&out).unwrap().is_empty());
}

// ---------------------------------------------------------------------------
// I2: no text handling — UTF-16LE with BOM survives byte-exact
// ---------------------------------------------------------------------------

#[test]
fn utf16le_with_bom_is_byte_exact() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = Store::init(dir.path()).unwrap();

    // BOM (FF FE) + "Ctrl:\r\nSP=1.0\r\n" encoded UTF-16LE. Contains CRLFs that
    // a text-normalizing VCS would corrupt — got must not touch them (I2).
    let text = "Ctrl:\r\nSP=1.0\r\n";
    let mut bytes = vec![0xFF, 0xFE];
    for u in text.encode_utf16() {
        bytes.extend_from_slice(&u.to_le_bytes());
    }
    let src = dir.path().join("params.cfg");
    write_with_mtime(&src, &bytes);
    store.ingest(&src, b"cfg").unwrap();

    let out = store.materialize("cfg", &dir.path().join("out")).unwrap();
    let restored = fs::read(&out).unwrap();
    assert_eq!(
        restored, bytes,
        "UTF-16LE bytes were altered — I2 violation"
    );
    // The BOM and CRLF bytes are exactly preserved.
    assert_eq!(&restored[..2], &[0xFF, 0xFE]);
    assert!(restored.windows(2).any(|w| w == [0x0D, 0x00]));
}

// ---------------------------------------------------------------------------
// determinism (proptest)
// ---------------------------------------------------------------------------

mod determinism {
    use super::*;
    use got_store::chunker::{chunk_slice, CutPoint};
    use proptest::prelude::*;

    fn cut_points(data: &[u8]) -> Vec<CutPoint> {
        chunk_slice(data, &StoreConfig::default(), HashAlgo::Sha256)
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(200))]

        // Identical input yields identical cut points and hashes across
        // independent chunker instantiations.
        #[test]
        fn chunking_is_deterministic(data in proptest::collection::vec(any::<u8>(), 0..120_000)) {
            let a = cut_points(&data);
            let b = cut_points(&data);
            prop_assert_eq!(&a, &b);

            // Cut points partition the input with no gaps or overlaps.
            let mut offset = 0u64;
            for c in &a {
                prop_assert_eq!(c.offset, offset);
                offset += c.length as u64;
            }
            prop_assert_eq!(offset, data.len() as u64);

            // Each recorded hash is the SHA-256 of its slice.
            for c in &a {
                let slice = &data[c.offset as usize..c.offset as usize + c.length];
                prop_assert_eq!(c.hash, HashAlgo::Sha256.hash(slice));
            }
        }
    }
}
