mod check;
mod diff;
mod git;
mod groups;
mod patch;
mod search;
mod tree;

use std::{path::PathBuf, process::ExitCode};

use anyhow::Result;
use clap::{Args, Parser, Subcommand};

use diff::Diff;
use git::Store;

#[derive(Parser)]
#[command(name = "git fission", bin_name = "git fission", version, about)]
struct Cli {
    /// Print a single JSON document to stdout.
    #[arg(long, global = true)]
    json: bool,
    #[command(subcommand)]
    action: Action,
}

#[derive(Subcommand)]
enum Action {
    /// List the changes that can be assigned to either patch.
    Inspect(Range),
    /// Replay saved patches and run newly supplied trusted checks.
    Verify {
        #[command(flatten)]
        range: Range,
        #[command(flatten)]
        checks: check::Checks,
        /// Directory containing evidence.json and all four patches.
        #[arg(long)]
        bundle: PathBuf,
    },
    /// Search for two independently working patches. Runs trusted shell commands.
    Split {
        #[command(flatten)]
        range: Range,
        #[command(flatten)]
        options: search::Options,
        /// New directory outside the source repository. Created only on success.
        #[arg(long)]
        out: PathBuf,
    },
    /// Export a manual split and verify patch replay without running checks.
    Partition {
        #[command(flatten)]
        range: Range,
        /// Comma-separated unit IDs for the feature side.
        #[arg(long, value_delimiter = ',', required = true)]
        take: Vec<usize>,
        /// New directory outside the source repository.
        #[arg(long)]
        out: PathBuf,
    },
}

#[derive(Args)]
struct Range {
    /// Base revision for both patches.
    #[arg(long)]
    from: String,
    /// Revision containing all changes.
    #[arg(long, default_value = "HEAD")]
    to: String,
    /// Include only this literal repo-relative file. Repeat for more files.
    #[arg(long = "path")]
    paths: Vec<String>,
}

fn run(cli: &Cli) -> Result<u8> {
    let store = Store::open()?;
    match &cli.action {
        Action::Verify {
            range,
            checks,
            bundle,
        } => {
            let diff = Diff::read(&store, &range.from, &range.to, &range.paths)?;
            let builder = tree::Builder::new(&store, &diff)?;
            let saved = patch::Bundle::load(&builder, bundle)?;
            let mut trace = search::Trace::default();
            let outcome = trace.verify(&builder, checks, &saved.split.feature.units)?;
            if cli.json {
                println!(
                    "{}",
                    serde_json::json!({
                        "schema": 1, "status": outcome.status, "reason": outcome.reason,
                        "diff": diff, "scoped_tree": builder.scoped_tree, "split": saved.split,
                        "timeout_seconds": checks.timeout, "checks": trace.checks,
                        "trials": trace.trials,
                    })
                );
            } else {
                println!("Replayed both patch orders to {}", builder.scoped_tree);
                println!("{}", outcome.reason);
            }
            return Ok(outcome.status.exit());
        }
        Action::Split {
            range,
            options,
            out,
        } => {
            let dir = git::destination(out)?;
            let diff = Diff::read(&store, &range.from, &range.to, &range.paths)?;
            let builder = tree::Builder::new(&store, &diff)?;
            let mut trace = search::Trace::default();
            let outcome = trace.search(&builder, options)?;
            let bundle = outcome
                .selected
                .map(|units| patch::Bundle::build(&builder, units))
                .transpose()?;
            let split = bundle.as_ref().map(|b| &b.split);
            let report = serde_json::to_string_pretty(&serde_json::json!({
                "schema": 1, "status": outcome.status, "reason": outcome.reason,
                "diff": diff, "scoped_tree": builder.scoped_tree, "split": split,
                "search": { "strategy": trace.strategy, "groups": trace.groups, "minimum_proven": trace.minimum_proven,
                    "one_minimal": trace.one_minimal, "budget": options.budget,
                    "attempts": trace.trials.len(), "trials": trace.trials },
                "timeout_seconds": options.checks.timeout, "checks": trace.checks,
            }))?;
            if let Some(bundle) = &bundle {
                bundle.save(&dir, &report)?;
            }
            if cli.json {
                println!("{report}");
            } else {
                if let Some(split) = split {
                    println!(
                        "Verified feature {:?} and remainder {:?}",
                        split.feature.units, split.remainder.units
                    );
                    println!("Both patch orders reproduced {}", builder.scoped_tree);
                    println!("{}", outcome.reason);
                    println!("Wrote {dir:?}");
                } else {
                    eprintln!("No patches written. {}", outcome.reason);
                }
                eprintln!(
                    "{} candidates, {} checks, {} cache hits",
                    trace.trials.len(),
                    trace.checks.runs,
                    trace.checks.cache_hits
                );
            }
            return Ok(outcome.status.exit());
        }
        Action::Inspect(range) => {
            let diff = Diff::read(&store, &range.from, &range.to, &range.paths)?;
            if cli.json {
                println!("{}", serde_json::to_string(&diff)?);
            } else {
                diff.print();
            }
        }
        Action::Partition { range, take, out } => {
            let dir = git::destination(out)?;
            let diff = Diff::read(&store, &range.from, &range.to, &range.paths)?;
            let builder = tree::Builder::new(&store, &diff)?;
            let bundle = patch::Bundle::build(&builder, take.iter().copied().collect())?;
            let report = serde_json::to_string_pretty(&serde_json::json!({
                "schema": 1, "status": "partitioned", "diff": diff, "split": bundle.split,
            }))?;
            bundle.save(&dir, &report)?;
            if cli.json {
                println!("{report}");
            } else {
                println!(
                    "Wrote {dir:?}. Both patch orders reproduced {}. No checks ran.",
                    builder.scoped_tree
                );
            }
        }
    }
    Ok(0)
}

fn main() -> ExitCode {
    let cli = match Cli::try_parse() {
        Ok(cli) => cli,
        Err(error) if error.use_stderr() && std::env::args_os().any(|arg| arg == "--json") => {
            println!(
                "{}",
                serde_json::json!({"status": "error", "message": error.to_string()})
            );
            return ExitCode::from(2);
        }
        Err(error) => error.exit(),
    };
    match run(&cli) {
        Ok(code) => ExitCode::from(code),
        Err(error) => {
            if cli.json {
                println!(
                    "{}",
                    serde_json::json!({"status": "error", "message": format!("{error:#}")})
                );
            } else {
                eprintln!("git fission: {error:#}");
            }
            ExitCode::from(2)
        }
    }
}
