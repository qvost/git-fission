mod diff;
mod git;
mod patch;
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

fn run(cli: &Cli) -> Result<()> {
    let store = Store::open()?;
    match &cli.action {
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
    Ok(())
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    match run(&cli) {
        Ok(()) => ExitCode::SUCCESS,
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
