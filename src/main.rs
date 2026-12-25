use std::process::ExitCode;

use clap::{Parser, Subcommand};
use modelcache_lens::{
    create_demo_fixture, render_json_report, render_text_report, run_tui, scan_roots, RootSpec,
};

#[derive(Debug, Parser)]
#[command(
    name = "modelcache-lens",
    version,
    about = "Read-only CLI/TUI inspector for local AI model caches (no home scan, no telemetry)"
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Scan explicitly supplied cache roots and print a text or JSON report.
    Scan {
        /// Explicit cache root in KIND=PATH form (kind: ollama, hf, lmstudio, llamacpp).
        #[arg(long = "root", value_name = "KIND=PATH", required = true)]
        roots: Vec<RootSpec>,
        /// Emit deterministic machine-readable JSON.
        #[arg(long)]
        json: bool,
    },
    /// Scan explicitly supplied cache roots and launch the interactive Ratatui dashboard.
    Tui {
        /// Explicit cache root in KIND=PATH form (kind: ollama, hf, lmstudio, llamacpp).
        #[arg(long = "root", value_name = "KIND=PATH", required = true)]
        roots: Vec<RootSpec>,
    },
    /// Run against an ephemeral synthetic fixture cleaned up automatically on exit.
    Demo {
        /// Emit deterministic machine-readable JSON.
        #[arg(long, conflicts_with = "tui")]
        json: bool,
        /// Launch the interactive Ratatui dashboard (falls back to text without a TTY).
        #[arg(long, conflicts_with = "json")]
        tui: bool,
    },
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    if let Err(err) = dispatch(cli) {
        eprintln!("error: {err}");
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}

fn dispatch(cli: Cli) -> Result<(), Box<dyn std::error::Error>> {
    match cli.command {
        Command::Scan { roots, json } => {
            let report = scan_roots(&roots);
            if json {
                println!("{}", render_json_report(&report)?);
            } else {
                print!("{}", render_text_report(&report));
            }
        }
        Command::Tui { roots } => {
            let report = scan_roots(&roots);
            run_tui(&report)?;
        }
        Command::Demo { json, tui } => {
            let (_temp_dir, roots) = create_demo_fixture()?;
            let report = scan_roots(&roots);
            if json {
                println!("{}", render_json_report(&report)?);
            } else if tui {
                run_tui(&report)?;
            } else {
                print!("{}", render_text_report(&report));
            }
        }
    }
    Ok(())
}
