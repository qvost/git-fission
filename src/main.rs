mod diff;
mod git;

use std::process::ExitCode;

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
