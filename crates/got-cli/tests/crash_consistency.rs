//! Crash-consistency harness.
//!
//! A child `got` process ingests while the test kills it (`Child::kill()` →
//! SIGKILL on Unix, `TerminateProcess` on Windows) at randomized points. After
//! every kill the store must:
//!   * open clean and pass `fsck --rebuild-index`;
//!   * still materialize a prior, committed blob byte-exact;
//!   * never expose partial state — a killed ingest's blob is either fully
//!     present (and byte-exact) or cleanly absent, never corrupt.
//!
//! `#[ignore]`d because it spawns processes and is timing-based; run with
//! `cargo test -p got-cli --release -- --include-ignored`.

use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, SystemTime};

fn got() -> Command {
    Command::new(env!("CARGO_BIN_EXE_got"))
}

/// Run `got` to completion in `repo`, returning the captured output.
fn run_in(repo: &Path, args: &[&str]) -> std::process::Output {
    got()
        .current_dir(repo)
        .args(args)
        .output()
        .expect("spawn got")
}

fn pseudo(seed: u64, len: usize) -> Vec<u8> {
    let mut x = seed | 1;
    let mut out = Vec::with_capacity(len);
    while out.len() < len {
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        out.extend_from_slice(&x.wrapping_mul(0x2545F4914F6CDD1D).to_le_bytes());
    }
    out.truncate(len);
    out
}

fn write_file(path: &Path, bytes: &[u8]) {
    let mut f = File::create(path).unwrap();
    f.write_all(bytes).unwrap();
    f.sync_all().unwrap();
}

#[test]
#[ignore = "heavy: spawns processes and kills them; run with --include-ignored"]
fn ingest_survives_random_kills() {
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path();

    assert!(run_in(repo, &["init"]).status.success(), "init failed");

    // A prior, fully-committed blob that must survive every crash.
    let prior = pseudo(0xC0FFEE, 1024 * 1024);
    let prior_path = repo.join("prior.bin");
    write_file(&prior_path, &prior);
    assert!(
        run_in(repo, &["ingest", "prior.bin", "--tag", "v1"])
            .status
            .success(),
        "prior ingest failed"
    );

    // Seed a simple PRNG for kill delays from wall-clock nanos.
    let mut rng = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map(|d| d.subsec_nanos() as u64)
        .unwrap_or(0x1234_5678)
        | 1;
    let mut next_delay = || {
        rng ^= rng >> 12;
        rng ^= rng << 25;
        rng ^= rng >> 27;
        3 + (rng.wrapping_mul(0x2545F4914F6CDD1D) >> 40) % 400 // 3..=402 ms
    };

    const ITERS: u64 = 8;
    let big_size = 16 * 1024 * 1024;

    for i in 0..ITERS {
        // Fresh content each round so every ingest does real work.
        let big = pseudo(0xB16 + i, big_size);
        let big_path = repo.join("big.bin");
        write_file(&big_path, &big);
        let tag = format!("big{i}");

        // Kick off an ingest and kill it mid-flight.
        let mut child = got()
            .current_dir(repo)
            .args(["ingest", "big.bin", "--tag", &tag])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn ingest");
        std::thread::sleep(Duration::from_millis(next_delay()));
        let _ = child.kill(); // SIGKILL / TerminateProcess (may already have exited)
        let _ = child.wait();

        // 1) Store opens clean and fsck passes.
        let fsck = run_in(repo, &["fsck", "--rebuild-index"]);
        assert!(
            fsck.status.success(),
            "fsck failed after kill {i}: {}",
            String::from_utf8_lossy(&fsck.stderr)
        );

        // 2) The prior blob still materializes byte-exact.
        let out_dir = repo.join(format!("prior_out_{i}"));
        let mat = run_in(
            repo,
            &["materialize", "v1", "--out", out_dir.to_str().unwrap()],
        );
        assert!(
            mat.status.success(),
            "prior materialize failed after kill {i}: {}",
            String::from_utf8_lossy(&mat.stderr)
        );
        assert_eq!(
            fs::read(out_dir.join("v1")).unwrap(),
            prior,
            "prior blob corrupted after kill {i}"
        );

        // 3) No partial state: the killed ingest's blob is either fully present
        //    (byte-exact) or cleanly absent — never a fidelity mismatch.
        let big_out = repo.join(format!("big_out_{i}"));
        let mat2 = run_in(
            repo,
            &["materialize", &tag, "--out", big_out.to_str().unwrap()],
        );
        if mat2.status.success() {
            assert_eq!(
                fs::read(big_out.join(&tag)).unwrap(),
                big,
                "committed blob {tag} was not byte-exact"
            );
        } else {
            let err = String::from_utf8_lossy(&mat2.stderr).to_lowercase();
            assert!(
                err.contains("not found") || err.contains("object not found"),
                "killed ingest left partial/corrupt state for {tag}: {err}"
            );
        }
    }
}

/// A torn temp pack left in `quarantine/` is swept on open and never surfaces.
#[test]
fn quarantine_junk_is_swept_on_open() {
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path();
    assert!(run_in(repo, &["init"]).status.success());

    // Simulate a crashed ingest's leftover temp file.
    let q = repo.join(".got/quarantine");
    let junk = q.join("ingest-DEADBEEF.gotpack");
    OpenOptions::new()
        .create(true)
        .truncate(true)
        .write(true)
        .open(&junk)
        .unwrap()
        .write_all(b"not a real pack")
        .unwrap();
    assert!(junk.exists());

    // Any command that opens the store sweeps it.
    assert!(run_in(repo, &["fsck"]).status.success());
    assert!(!junk.exists(), "quarantine junk was not swept");
}
