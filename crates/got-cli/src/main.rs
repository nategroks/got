//! `got` — the single static command-line binary.
//!
//! Every verb in got's vocabulary is registered here (see `CLAUDE.md`
//! "Vocabulary"). git terms are forbidden in the UX on purpose: got is not git.
//!
//! M1 makes `init`, `ingest`, `materialize`, and `fsck` real (the chunk store);
//! every other verb is still a stub that prints the milestone it becomes real
//! in. `ingest` is a **temporary dev verb** — `harvest` replaces it in M4.

#![forbid(unsafe_code)]

use std::path::PathBuf;

use anyhow::{Context, Result};
use clap::{Parser, Subcommand};
use got_core::Milestone;
use got_store::Store;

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
                  engine, and vocabulary."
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
    Init {
        /// Directory to initialize (defaults to the current directory).
        path: Option<PathBuf>,
    },

    /// Ingest a file's bytes into the store (temporary dev verb; `harvest`
    /// replaces it in M4).
    Ingest {
        /// File to ingest.
        path: PathBuf,
        /// Label to tag the ingested content with.
        #[arg(long)]
        tag: String,
    },

    /// Reconstruct stored content into a staging directory, byte-exact.
    Materialize {
        /// A byte hash (`sha256:…` or 64-hex) or a label.
        target: String,
        /// Staging directory to write into.
        #[arg(long)]
        out: PathBuf,
    },

    /// Verify packs and optionally rebuild the index from packs alone.
    Fsck {
        /// Rebuild the SQLite index entirely from the packs.
        #[arg(long)]
        rebuild_index: bool,
    },

    /// Show the commit log with both time axes and author class (temporary dev
    /// verb; renamed to `ledger` in M4).
    Log,

    /// Inspect the plant asset graph.
    Asset {
        #[command(subcommand)]
        command: AssetCommand,
    },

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

/// Subcommands of `got asset`.
#[derive(Debug, Subcommand)]
enum AssetCommand {
    /// Show a single asset by its stable asset_id (32 hex chars).
    Show {
        /// The asset's stable GUID, in hex.
        asset_id: String,
    },
}

impl Command {
    /// Milestone for verbs that are still stubs.
    fn stub_milestone(&self) -> Milestone {
        match self {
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
            Command::Attest => Milestone::M5,
            // Real verbs never reach here.
            Command::Init { .. }
            | Command::Ingest { .. }
            | Command::Materialize { .. }
            | Command::Fsck { .. } => Milestone::M1,
            Command::Log | Command::Asset { .. } => Milestone::M2,
        }
    }

    /// Stable, human-facing verb name for stub messaging.
    fn stub_verb(&self) -> &'static str {
        match self {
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
            _ => "",
        }
    }
}

fn main() -> std::process::ExitCode {
    let cli = Cli::parse();
    init_tracing(cli.verbose);
    match run(&cli.command) {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("error: {e:#}");
            std::process::ExitCode::FAILURE
        }
    }
}

fn run(command: &Command) -> Result<()> {
    match command {
        Command::Init { path } => {
            let parent = match path {
                Some(p) => p.clone(),
                None => std::env::current_dir().context("resolving current directory")?,
            };
            let store = Store::init(&parent).context("initializing repository")?;
            let _ = store;
            println!(
                "initialized empty got repository in {}/.got",
                parent.display()
            );
            Ok(())
        }
        Command::Ingest { path, tag } => {
            let cwd = std::env::current_dir().context("resolving current directory")?;
            let mut store = Store::discover(&cwd).context("opening repository")?;
            let outcome = store
                .ingest(path, tag.as_bytes())
                .with_context(|| format!("ingesting {}", path.display()))?;
            println!("ingested {}", path.display());
            println!("  byte_hash:   {}", outcome.byte_hash);
            println!("  total_len:   {} bytes", outcome.total_len);
            println!(
                "  chunks:      {} new, {} deduplicated",
                outcome.new_chunks, outcome.dedup_chunks
            );
            match &outcome.pack_id {
                Some(id) => println!("  pack:        {id} ({} bytes)", outcome.new_pack_bytes),
                None => println!("  pack:        none (fully deduplicated)"),
            }
            Ok(())
        }
        Command::Materialize { target, out } => {
            let cwd = std::env::current_dir().context("resolving current directory")?;
            let store = Store::discover(&cwd).context("opening repository")?;
            let path = store
                .materialize(target, out)
                .with_context(|| format!("materializing {target}"))?;
            println!("materialized (hash-verified) to {}", path.display());
            Ok(())
        }
        Command::Fsck { rebuild_index } => {
            let cwd = std::env::current_dir().context("resolving current directory")?;
            let mut store = Store::discover(&cwd).context("opening repository")?;
            let report = store.fsck(*rebuild_index).context("fsck")?;
            println!(
                "fsck: {} packs, {} chunks, {} blobs{}",
                report.packs,
                report.chunks,
                report.blobs,
                if report.rebuilt_index {
                    " (index rebuilt)"
                } else {
                    ""
                }
            );
            Ok(())
        }
        Command::Log => {
            let cwd = std::env::current_dir().context("resolving current directory")?;
            let model = got_model::Model::discover(&cwd).context("opening repository")?;
            let log = model.log().context("reading log")?;
            if log.is_empty() {
                println!("no commits yet");
            }
            for (id, c) in log {
                let short: String = id.to_hex().chars().take(12).collect();
                println!("commit {short}  [{}]", c.author_class.label());
                println!("  author:          {}", c.author);
                println!("  transaction_time: {}", c.transaction_time);
                match c.effective_time {
                    Some(t) => println!("  effective_time:   {t}"),
                    None => println!("  effective_time:   (not yet effective on plant)"),
                }
                if let Some(wo) = &c.work_order_ref {
                    println!("  work_order:       {wo}");
                }
                if !c.message.is_empty() {
                    println!("  {}", c.message);
                }
                println!();
            }
            Ok(())
        }
        Command::Asset {
            command: AssetCommand::Show { asset_id },
        } => {
            let cwd = std::env::current_dir().context("resolving current directory")?;
            let model = got_model::Model::discover(&cwd).context("opening repository")?;
            let id = got_model::AssetId::from_hex(asset_id)
                .with_context(|| format!("invalid asset_id (need 32 hex chars): {asset_id}"))?;
            match model.asset_show(&id).context("looking up asset")? {
                None => println!("asset {asset_id}: not found at HEAD"),
                Some(node) => {
                    println!("asset {}", node.asset_id);
                    println!("  level:  {:?}", node.level);
                    println!("  name:   {}", node.name);
                    if let Some(p) = &node.parent {
                        println!("  parent: {p}");
                    }
                    if !node.physical_instances.is_empty() {
                        println!("  physical_instances:");
                        for pi in &node.physical_instances {
                            println!("    - {} = {}", pi.instance_id, pi.value_hash);
                        }
                    }
                    if !node.value.is_empty() {
                        println!("  value:  {}", String::from_utf8_lossy(&node.value));
                    }
                }
            }
            Ok(())
        }
        Command::Attest => {
            println!(
                "got attest: reserved for v2 (historian / proof-test \
                 attestation). Fields are reserved; no behavior is built."
            );
            Ok(())
        }
        stub => {
            println!(
                "got {}: not yet implemented ({})",
                stub.stub_verb(),
                stub.stub_milestone()
            );
            Ok(())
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

    let _ = tracing::subscriber::set_global_default(subscriber);
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::CommandFactory;

    #[test]
    fn cli_definition_is_valid() {
        Cli::command().debug_assert();
    }

    #[test]
    fn every_verb_is_registered() {
        let cmd = Cli::command();
        let names: Vec<&str> = cmd.get_subcommands().map(clap::Command::get_name).collect();
        for expected in [
            "init",
            "ingest",
            "materialize",
            "fsck",
            "log",
            "asset",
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
