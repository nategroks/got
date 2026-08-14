//! `got` — the single static command-line binary.
//!
//! Every verb in got's vocabulary is registered here (see `CLAUDE.md`
//! "Vocabulary"). git terms are forbidden in the UX on purpose: got is not git.
//!
//! In M0 every verb is a **stub** that prints the milestone it becomes real in.
//! This keeps the surface honest — a user always learns *when* a capability
//! arrives, never gets a silent no-op, and never sees git vocabulary.

#![forbid(unsafe_code)]

use clap::{Parser, Subcommand};
use got_core::Milestone;

/// got — a bitemporal, reconciliation-centric configuration ledger for live
/// distributed control systems.
#[derive(Debug, Parser)]
#[command(
    name = "got",
    version,
    about = "got — version control for live distributed control systems",
    long_about = "got records both human intent and plant reality for DCS \
                  configuration. It is inspired by git's correctness \
                  engineering but is not git: its own object model, storage \
                  engine, and vocabulary.\n\n\
                  This build is an M0 scaffold: every verb is registered but \
                  prints the milestone it becomes real in."
)]
struct Cli {
    /// Increase log verbosity (repeat for more: -v, -vv).
    #[arg(short, long, action = clap::ArgAction::Count, global = true)]
    verbose: u8,

    #[command(subcommand)]
    command: Command,
}

/// The full got verb set. Ordering groups verbs by workflow, not alphabet.
#[derive(Debug, Subcommand)]
enum Command {
    /// Initialize a new got repository (chunk packs + recomputable index).
    Init,

    // --- capture & compare -------------------------------------------------
    /// Read-only capture from a plant or its exports. Never writes to prod.
    Harvest,
    /// Compare live plant state against a baseline (live vs baseline).
    Drift,

    // --- decide ------------------------------------------------------------
    /// Three-way decision (baseline / as-found / intended) — replaces "merge".
    Reconcile,
    /// Acquire a per-asset lock (lock-first concurrency).
    Lock,
    /// Release a per-asset lock.
    Unlock,

    // --- record ------------------------------------------------------------
    /// Record or query a typed compliance tag (CIP-010 / IEC-61511 / internal).
    Baseline,
    /// Show the durable per-asset evolution line (not a cheap branch).
    Lineage,
    /// Query the bitemporal, append-only event-sourced audit trail.
    Ledger,
    /// Record a signed human MOC commit with a work-order reference.
    ChangeOrder,

    // --- deploy (read-only prod until M5) ----------------------------------
    /// Stage an atomic two-phase deploy (phase 1 of 2). Prod stays read-only.
    StageDeploy,
    /// Commit a staged deploy (phase 2 of 2), with rollback on failure.
    CommitDeploy,

    // --- air-gapped sync ---------------------------------------------------
    /// Produce a one-way air-gapped sync bundle (chunk-index-diff).
    Bundle,
    /// Apply an air-gapped sync bundle received across the gap.
    ApplyBundle,

    // --- v2 (reserved) -----------------------------------------------------
    /// Link commits to historian ranges / proof tests. Reserved for v2.
    Attest,
}

impl Command {
    /// Which milestone makes this verb real. Every stub reports this so users
    /// know exactly when to expect the capability.
    fn milestone(&self) -> Milestone {
        match self {
            Command::Init => Milestone::M1,

            Command::Harvest
            | Command::Drift
            | Command::Reconcile
            | Command::Lock
            | Command::Unlock
            | Command::Baseline
            | Command::Lineage
            | Command::Ledger
            | Command::ChangeOrder
            | Command::Bundle
            | Command::ApplyBundle => Milestone::M4,

            Command::StageDeploy | Command::CommitDeploy => Milestone::M5,

            // attest is reserved for v2 — fields only, no behavior. It is not
            // on the M0–M5 track; report it as the last shipping milestone so
            // the message is unambiguous but not misleading.
            Command::Attest => Milestone::M5,
        }
    }

    /// Stable, human-facing verb name as typed on the command line.
    fn verb(&self) -> &'static str {
        match self {
            Command::Init => "init",
            Command::Harvest => "harvest",
            Command::Drift => "drift",
            Command::Reconcile => "reconcile",
            Command::Lock => "lock",
            Command::Unlock => "unlock",
            Command::Baseline => "baseline",
            Command::Lineage => "lineage",
            Command::Ledger => "ledger",
            Command::ChangeOrder => "change-order",
            Command::StageDeploy => "stage-deploy",
            Command::CommitDeploy => "commit-deploy",
            Command::Bundle => "bundle",
            Command::ApplyBundle => "apply-bundle",
            Command::Attest => "attest",
        }
    }
}

fn main() {
    let cli = Cli::parse();
    init_tracing(cli.verbose);

    match &cli.command {
        // `attest` gets a bespoke, honest message: it is a v2 reservation, not
        // a scheduled M0–M5 verb.
        Command::Attest => {
            println!(
                "got attest: reserved for v2 (historian / proof-test \
                 attestation). Fields are reserved; no behavior is built."
            );
        }
        cmd => {
            println!(
                "got {}: not yet implemented ({})",
                cmd.verb(),
                cmd.milestone()
            );
        }
    }
}

/// Wire up `tracing` to stderr. Verbosity from `-v` flags is overridden by
/// `RUST_LOG` when that env var is set, matching common CLI expectations.
fn init_tracing(verbose: u8) {
    use tracing_subscriber::{EnvFilter, FmtSubscriber};

    let default_level = match verbose {
        0 => "warn",
        1 => "info",
        2 => "debug",
        _ => "trace",
    };
    let filter =
        EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new(default_level));

    let subscriber = FmtSubscriber::builder()
        .with_env_filter(filter)
        .with_writer(std::io::stderr)
        .finish();

    // Ignore the error if a subscriber is already set (e.g. in tests).
    let _ = tracing::subscriber::set_global_default(subscriber);
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::CommandFactory;

    #[test]
    fn cli_definition_is_valid() {
        // Fails at test time if the derive produces an inconsistent command
        // tree (duplicate names, bad arg config, etc.).
        Cli::command().debug_assert();
    }

    #[test]
    fn every_verb_is_registered() {
        let cmd = Cli::command();
        let names: Vec<&str> = cmd.get_subcommands().map(clap::Command::get_name).collect();
        for expected in [
            "init",
            "harvest",
            "drift",
            "reconcile",
            "lock",
            "unlock",
            "baseline",
            "lineage",
            "ledger",
            "change-order",
            "stage-deploy",
            "commit-deploy",
            "bundle",
            "apply-bundle",
            "attest",
        ] {
            assert!(names.contains(&expected), "missing verb: {expected}");
        }
    }

    #[test]
    fn no_git_vocabulary_leaks_into_verbs() {
        // git terms are forbidden in the UX (CLAUDE.md "Vocabulary").
        let cmd = Cli::command();
        let forbidden = [
            "merge", "branch", "checkout", "clone", "commit", "push", "pull", "stash",
        ];
        for sub in cmd.get_subcommands() {
            let name = sub.get_name();
            assert!(
                !forbidden.contains(&name),
                "git vocabulary leaked into a verb: {name}"
            );
        }
    }
}
