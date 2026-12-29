mod cli_cleanup;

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
    about = "Local AI cache inspector with read-only scans and opt-in interactive GGUF cleanup"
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
    /// Preview one standalone GGUF; optionally open an explicitly confirmed cleanup session.
    Cleanup {
        /// Explicit standalone root (must be llamacpp=ABSOLUTE_PATH).
        #[arg(long, value_name = "KIND=PATH")]
        root: RootSpec,
        /// Exact absolute path to the selected non-sharded GGUF file.
        #[arg(long, value_name = "ABSOLUTE_PATH")]
        file: PathBuf,
        /// An existing directory on the same filesystem, outside every configured cache.
        #[arg(long = "quarantine-dir", value_name = "ABSOLUTE_PATH")]
        quarantine_dir: PathBuf,
        /// Additional configured cache roots to exclude (repeatable).
        #[arg(long = "other-root", value_name = "KIND=PATH")]
        other_roots: Vec<RootSpec>,
        /// Explicitly open a terminal-only cleanup session. Without this flag, preview only.
        #[arg(long)]
        interactive: bool,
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
        eprintln!(
            "error: {}",
            modelcache_lens::sanitize_for_terminal(&err.to_string())
        );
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
        Command::Cleanup {
            root,
            file,
            quarantine_dir,
            other_roots,
            interactive,
        } => {
            if interactive {
                cli_cleanup::require_terminal()?;
            }
            let mut roots = vec![root.clone()];
            roots.extend(other_roots);
            let plan = modelcache_lens::cleanup::CleanupPlan::prepare(
                &root,
                &file,
                &quarantine_dir,
                &roots,
            )?;
            if interactive {
                cli_cleanup::run(plan)?;
            } else {
                print!("{}", cli_cleanup::preview(&plan));
                println!("Preview only. No files changed. Use --interactive to review a cleanup session.");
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
