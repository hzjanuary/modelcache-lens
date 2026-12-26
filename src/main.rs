use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Parser, Subcommand};
use modelcache_lens::{
    compare_reports, create_demo_fixture, load_scan_report, render_json_comparison,
    render_json_report, render_largest_files, render_text_comparison, render_text_report, run_tui,
    scan_roots, scan_roots_with_duplicates, RootSpec,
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
        /// Skip SHA-256 hashing; still inspect file sizes and cache references.
        #[arg(long)]
        quick: bool,
        /// Return a nonzero status if any scan errors are reported.
        #[arg(long)]
        strict: bool,
    },
    /// Scan explicitly supplied cache roots and launch the interactive Ratatui dashboard.
    Tui {
        /// Explicit cache root in KIND=PATH form (kind: ollama, hf, lmstudio, llamacpp).
        #[arg(long = "root", value_name = "KIND=PATH", required = true)]
        roots: Vec<RootSpec>,
        /// Skip hashing; show metadata and references only.
        #[arg(long)]
        quick: bool,
    },
    /// Show largest regular file entries without hashing model contents.
    Largest {
        /// Explicit cache root in KIND=PATH form.
        #[arg(long = "root", value_name = "KIND=PATH", required = true)]
        roots: Vec<RootSpec>,
        /// Maximum number of entries to show.
        #[arg(long, default_value_t = 20)]
        limit: usize,
        /// Minimum logical file size (bytes).
        #[arg(long, default_value_t = 0)]
        min_bytes: u64,
    },
    /// Compare two saved JSON scan reports, without accessing cache roots.
    Compare {
        /// Earlier JSON report (from scan --json).
        before: PathBuf,
        /// Later JSON report (from scan --json).
        after: PathBuf,
        /// Emit a deterministic machine-readable comparison.
        #[arg(long)]
        json: bool,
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
        Command::Scan {
            roots,
            json,
            quick,
            strict,
        } => {
            let report = scan_roots_with_duplicates(&roots, !quick);
            if json {
                println!("{}", render_json_report(&report)?);
            } else {
                print!("{}", render_text_report(&report));
            }
            if strict && !report.errors.is_empty() {
                return Err(format!("scan reported {} errors", report.errors.len()).into());
            }
        }
        Command::Largest {
            roots,
            limit,
            min_bytes,
        } => {
            let report = scan_roots_with_duplicates(&roots, false);
            print!("{}", render_largest_files(&report, limit, min_bytes));
        }
        Command::Tui { roots, quick } => {
            let report = scan_roots_with_duplicates(&roots, !quick);
            run_tui(&report)?;
        }
        Command::Compare {
            before,
            after,
            json,
        } => {
            let before = load_scan_report(&before)?;
            let after = load_scan_report(&after)?;
            let comparison = compare_reports(&before, &after)?;
            if json {
                println!("{}", render_json_comparison(&comparison)?);
            } else {
                print!("{}", render_text_comparison(&comparison));
            }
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
