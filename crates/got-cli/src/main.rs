//! `got` — the single static command-line binary.
//!
//! Every verb in got's vocabulary is registered here (see `CLAUDE.md`
//! "Vocabulary"). git terms are forbidden in the UX on purpose: got is not git.
//!
//! M2 wires `log` (rename to `ledger` in M4) and `asset show`. Remaining verbs
//! are stubs that print the milestone they become real in.

#![forbid(unsafe_code)]

use anyhow::{bail, Result};
use clap::{Parser, Subcommand};
use got_core::{Milestone, Timestamp};
use got_model::{
    first_parameter_id, format_asset, format_commit, harvest_actor, synthetic_plant, EventKind,
    Repository, TimeAxis, MONDAY_RECORDED, TUESDAY_NOON, WEDNESDAY_LOADED,
};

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
                  M2: `got log` and `got asset show` are live. Other verbs \
                  print the milestone they become real in."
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
    /// Query the bitemporal, append-only event-sourced audit trail (M4).
    Ledger,
    /// Render records with both timestamps and author_class (M2; becomes `ledger` in M4).
    Log {
        /// Built-in fixture when no on-disk repository exists yet (M1).
        #[arg(long, default_value = "bitemporal")]
        fixture: String,
        /// Time axis: `recorded` (transaction_time) or `effective` (plant time).
        #[arg(long, default_value = "recorded")]
        axis: String,
        /// RFC-3339-ish millis timestamp; default depends on the fixture.
        #[arg(long)]
        at: Option<i64>,
    },
    /// Inspect a logical asset.
    Asset {
        #[command(subcommand)]
        cmd: AssetCmd,
    },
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

/// `got asset` subcommands.
#[derive(Debug, Subcommand)]
enum AssetCmd {
    /// Show one logical asset by stable GUID.
    Show {
        /// Asset id (`8-4-4-4-12` hex). Defaults to the fixture's first parameter.
        asset_id: Option<String>,
        /// Built-in fixture (`bitemporal` or `plant`).
        #[arg(long, default_value = "bitemporal")]
        fixture: String,
        /// Time axis: `recorded` or `effective`.
        #[arg(long, default_value = "recorded")]
        axis: String,
        /// Timestamp in unix millis.
        #[arg(long)]
        at: Option<i64>,
    },
}

impl Command {
    /// Which milestone makes this verb real.
    fn milestone(&self) -> Milestone {
        match self {
            Command::Init => Milestone::M1,
            Command::Log { .. } | Command::Asset { .. } => Milestone::M2,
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
            Command::Log { .. } => "log",
            Command::Asset { .. } => "asset",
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

    let result = match &cli.command {
        Command::Attest => {
            println!(
                "got attest: reserved for v2 (historian / proof-test \
                 attestation). Fields are reserved; no behavior is built."
            );
            Ok(())
        }
        Command::Log { fixture, axis, at } => cmd_log(fixture, axis, *at),
        Command::Asset { cmd } => cmd_asset(cmd),
        cmd => {
            println!(
                "got {}: not yet implemented ({})",
                cmd.verb(),
                cmd.milestone()
            );
            Ok(())
        }
    };
    if let Err(e) = result {
        eprintln!("got: {e:#}");
        std::process::exit(1);
    }
}

fn cmd_log(fixture: &str, axis: &str, at: Option<i64>) -> Result<()> {
    let repo = build_fixture(fixture)?;
    let axis = parse_axis(axis, at, fixture)?;
    println!("got log  axis={axis}  fixture={fixture}  (M2; becomes `got ledger` in M4)\n");
    let records = repo.log(axis);
    if records.is_empty() {
        println!("(no records visible on this axis)");
        return Ok(());
    }
    for c in records {
        println!("{}\n", format_commit(c));
    }
    println!(
        "hint: got asset show {} --fixture {fixture} --axis recorded",
        first_parameter_id()
    );
    Ok(())
}

fn cmd_asset(cmd: &AssetCmd) -> Result<()> {
    match cmd {
        AssetCmd::Show {
            asset_id,
            fixture,
            axis,
            at,
        } => {
            let repo = build_fixture(fixture)?;
            let axis = parse_axis(axis, *at, fixture)?;
            let id = match asset_id {
                Some(s) => got_model::AssetId::parse(s)?,
                None => first_parameter_id(),
            };
            match repo.asset_at(id, axis)? {
                Some(node) => {
                    println!("got asset show  axis={axis}\n");
                    println!("{}", format_asset(&node));
                }
                None => bail!("no asset {id} visible on this axis"),
            }
            Ok(())
        }
    }
}

fn parse_axis(axis: &str, at: Option<i64>, fixture: &str) -> Result<TimeAxis> {
    let default = match fixture {
        "bitemporal" => TUESDAY_NOON,
        _ => Timestamp::from_millis(at.unwrap_or(WEDNESDAY_LOADED.as_millis())),
    };
    let ts = at.map(Timestamp::from_millis).unwrap_or(default);
    match axis {
        "recorded" | "transaction" | "tx" => Ok(TimeAxis::recorded(ts)),
        "effective" | "plant" => Ok(TimeAxis::effective(ts)),
        other => bail!("unknown time axis {other:?} (use recorded|effective) — I4"),
    }
}

fn build_fixture(name: &str) -> Result<Repository<got_model::MemoryChunkStore>> {
    match name {
        "bitemporal" => Ok(fixture_bitemporal()?),
        "plant" => Ok(fixture_plant()?),
        other => bail!("unknown fixture {other:?} (use bitemporal|plant)"),
    }
}

fn fixture_bitemporal() -> Result<Repository<got_model::MemoryChunkStore>> {
    let mut repo = Repository::memory()?;
    let mut node = got_model::AssetNode {
        asset_id: first_parameter_id(),
        level: got_model::AssetLevel::Parameter,
        name: "TIC-101.SP".into(),
        parent_id: None,
        physical_instances: Default::default(),
        payload: b"72.0".to_vec(),
    };
    repo.put_asset(&node)?;
    repo.record(
        harvest_actor(),
        Timestamp::from_millis(MONDAY_RECORDED.as_millis() - 86_400_000),
        Some(Timestamp::from_millis(
            MONDAY_RECORDED.as_millis() - 86_400_000,
        )),
        None,
        "initial harvest".into(),
        true,
        EventKind::Harvest,
    )?;
    node.payload = b"80.0".to_vec();
    repo.put_asset(&node)?;
    let monday = repo.record(
        harvest_actor(),
        MONDAY_RECORDED,
        None,
        Some("WO-4417".into()),
        "SP 72 → 80, recorded Monday, awaiting load".into(),
        true,
        EventKind::ChangeOrder,
    )?;
    repo.load_commit(monday.id, WEDNESDAY_LOADED, harvest_actor())?;
    Ok(repo)
}

fn fixture_plant() -> Result<Repository<got_model::MemoryChunkStore>> {
    let mut repo = Repository::memory()?;
    for node in synthetic_plant() {
        repo.put_asset(&node)?;
    }
    repo.record(
        harvest_actor(),
        MONDAY_RECORDED,
        Some(MONDAY_RECORDED),
        None,
        "synthetic plant harvest".into(),
        true,
        EventKind::Harvest,
    )?;
    Ok(repo)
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
            "harvest",
            "drift",
            "reconcile",
            "lock",
            "unlock",
            "baseline",
            "lineage",
            "ledger",
            "log",
            "asset",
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
        // `log` is an M2 exception named by the milestone prompt; it is renamed
        // to `ledger` in M4. `commit` as a verb remains forbidden.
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
