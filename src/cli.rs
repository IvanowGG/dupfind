//! Command-line interface definition and the `run` entry point.

use crate::actions::{self, Keep};
use crate::dedupe::find_duplicates_with_progress;
use crate::report::{self, SortKey, Summary};
use crate::scan::{ScanOptions, scan};
use crate::units::{human_size, parse_size, plural};
use anyhow::{Context, Result};
use clap::{Parser, ValueEnum};
use colored::Colorize;
use indicatif::{ProgressBar, ProgressStyle};
use std::io::{self, IsTerminal, Write};
use std::path::PathBuf;
use std::time::Duration;
use std::time::Instant;

const EXAMPLES: &str = "\
Examples:
  dupfind ~/Pictures                       report duplicate groups, biggest waste first
  dupfind . -m 1M -e node_modules -e '*.tmp'  only files >= 1 MiB, skip some paths
  dupfind ~/Downloads --json > dups.json    machine-readable report
  dupfind . --hardlink                     preview replacing copies with hard links
  dupfind . --hardlink --keep oldest --apply   ...and really do it
  dupfind . --delete-interactive --apply   choose which copy to keep, delete the rest

Nothing is modified unless --apply is given.";

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum ColorChoice {
    Auto,
    Always,
    Never,
}

/// Find duplicate files fast (size → partial hash → full BLAKE3) and reclaim space safely.
#[derive(Debug, Parser)]
#[command(name = "dupfind", version, about, after_help = EXAMPLES)]
pub struct Cli {
    /// Directories (or files) to scan
    #[arg(default_value = ".")]
    pub paths: Vec<PathBuf>,

    /// Ignore files smaller than this (e.g. 0, 4K, 1.5M)
    #[arg(short = 'm', long, default_value = "1", value_parser = parse_size_arg)]
    pub min_size: u64,

    /// Ignore files larger than this
    #[arg(short = 'M', long, value_parser = parse_size_arg)]
    pub max_size: Option<u64>,

    /// Skip files and directories matching a glob (name or relative path); repeatable
    #[arg(short = 'e', long = "exclude", value_name = "GLOB")]
    pub excludes: Vec<String>,

    /// Include hidden files and directories (names starting with '.')
    #[arg(short = 'H', long)]
    pub hidden: bool,

    /// Follow symbolic links
    #[arg(short = 'L', long)]
    pub follow_links: bool,

    /// Order of the groups
    #[arg(short, long, value_enum, default_value_t = SortKey::Wasted)]
    pub sort: SortKey,

    /// Show only the first N groups in the text report
    #[arg(short = 'n', long, value_name = "N")]
    pub top: Option<usize>,

    /// Print a JSON report to stdout instead of text
    #[arg(long, conflicts_with_all = ["delete_interactive", "hardlink"])]
    pub json: bool,

    /// Also write the JSON report to this file
    #[arg(short, long, value_name = "FILE")]
    pub output: Option<PathBuf>,

    /// Ask for each group which file to keep and delete the other copies
    #[arg(long, conflicts_with = "hardlink")]
    pub delete_interactive: bool,

    /// Replace duplicate copies with hard links to the kept file
    #[arg(long)]
    pub hardlink: bool,

    /// Which copy to keep (default choice for --delete-interactive)
    #[arg(short, long, value_enum, default_value_t = Keep::First)]
    pub keep: Keep,

    /// Actually perform --hardlink / --delete-interactive (default is a dry run)
    #[arg(long)]
    pub apply: bool,

    /// Number of hashing threads (default: all cores)
    #[arg(short = 'j', long, value_name = "N")]
    pub threads: Option<usize>,

    /// When to use colors
    #[arg(long, value_enum, default_value_t = ColorChoice::Auto)]
    pub color: ColorChoice,

    /// Do not show the progress bar
    #[arg(long)]
    pub no_progress: bool,
}

fn parse_size_arg(s: &str) -> Result<u64, String> {
    parse_size(s).map_err(|e| e.to_string())
}

fn setup_colors(choice: ColorChoice) {
    let enabled = match choice {
        ColorChoice::Always => true,
        ColorChoice::Never => false,
        ColorChoice::Auto => io::stdout().is_terminal() && std::env::var_os("NO_COLOR").is_none(),
    };
    colored::control::set_override(enabled);
}

/// Runs dupfind with parsed arguments. Returns the process exit code.
pub fn run(cli: Cli) -> Result<i32> {
    setup_colors(cli.color);
    if let Some(n) = cli.threads {
        rayon::ThreadPoolBuilder::new()
            .num_threads(n.max(1))
            .build_global()
            .context("cannot configure the thread pool")?;
    }
    let started = Instant::now();
    let opts = ScanOptions {
        min_size: cli.min_size,
        max_size: cli.max_size,
        excludes: cli.excludes.clone(),
        hidden: cli.hidden,
        follow_links: cli.follow_links,
    };
    let show_progress = !cli.no_progress && !cli.json && io::stderr().is_terminal();
    let pb = if show_progress {
        let pb = ProgressBar::new_spinner();
        pb.enable_steady_tick(Duration::from_millis(100));
        pb.set_message("scanning files…");
        pb
    } else {
        ProgressBar::hidden()
    };
    let scanned = scan(&cli.paths, &opts)?;
    if show_progress {
        pb.set_style(
            ProgressStyle::with_template(
                "{spinner:.cyan} [{bar:30.cyan/blue}] {percent:>3}% {msg}",
            )
            .expect("valid template")
            .progress_chars("━╸─"),
        );
    }
    let mut errors = scanned.errors;
    let (mut groups, pipeline) = find_duplicates_with_progress(scanned.files, &mut errors, &pb);
    pb.finish_and_clear();
    report::sort_groups(&mut groups, cli.sort);

    let mut summary = Summary::from_groups(&groups);
    summary.files_scanned = scanned.seen;
    summary.bytes_scanned = scanned.seen_bytes;
    summary.hard_links_skipped = scanned.hard_links;
    summary.errors = errors.len() as u64;
    summary.pipeline = pipeline;
    summary.elapsed_ms = started.elapsed().as_millis();

    let stdout = io::stdout();
    let mut out = stdout.lock();

    if let Some(path) = &cli.output {
        let json = report::to_json(&groups, &summary)?;
        std::fs::write(path, json + "\n")
            .with_context(|| format!("cannot write report to {}", path.display()))?;
    }
    if cli.json {
        writeln!(out, "{}", report::to_json(&groups, &summary)?)?;
        print_errors(&errors);
        return Ok(0);
    }

    if cli.delete_interactive || cli.hardlink {
        if !cli.apply {
            writeln!(
                out,
                "{}",
                "Dry run: showing what would happen. Add --apply to make changes."
                    .yellow()
                    .bold()
            )?;
            if cli.hardlink {
                writeln!(out)?;
            }
        }
        let action = if cli.hardlink {
            actions::hardlink_all(&groups, cli.keep, cli.apply, &mut out)?
        } else {
            let stdin = io::stdin();
            let mut input = stdin.lock();
            let echo = !stdin.is_terminal();
            actions::delete_interactive(&groups, cli.keep, cli.apply, &mut input, echo, &mut out)?
        };
        writeln!(out)?;
        report::print_summary(&mut out, &summary)?;
        let verb = match (cli.hardlink, cli.apply) {
            (true, true) => "Linked",
            (true, false) => "Would link",
            (false, true) => "Deleted",
            (false, false) => "Would delete",
        };
        writeln!(
            out,
            "{} {} {}, {} freed",
            verb.bold(),
            action.files,
            plural(action.files, "file", "files"),
            human_size(action.bytes).green().bold()
        )?;
        for f in &action.failures {
            eprintln!("{} {f}", "warning:".yellow().bold());
        }
        print_errors(&errors);
        return Ok(if action.failures.is_empty() { 0 } else { 1 });
    }

    let shown = cli.top.unwrap_or(groups.len()).min(groups.len());
    report::print_groups(&mut out, &groups[..shown], groups.len())?;
    report::print_summary(&mut out, &summary)?;
    print_errors(&errors);
    Ok(0)
}

fn print_errors(errors: &[String]) {
    if errors.is_empty() {
        return;
    }
    eprintln!(
        "{} {} {} could not be read:",
        "warning:".yellow().bold(),
        errors.len(),
        plural(errors.len() as u64, "entry", "entries")
    );
    for e in errors.iter().take(10) {
        eprintln!("  {e}");
    }
    if errors.len() > 10 {
        eprintln!("  … and {} more", errors.len() - 10);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::CommandFactory;

    #[test]
    fn cli_is_valid() {
        Cli::command().debug_assert();
    }

    #[test]
    fn parses_flags() {
        let cli = Cli::try_parse_from([
            "dupfind",
            "a",
            "b",
            "-m",
            "1K",
            "--hardlink",
            "--keep",
            "oldest",
        ])
        .unwrap();
        assert_eq!(cli.paths.len(), 2);
        assert_eq!(cli.min_size, 1024);
        assert!(cli.hardlink && !cli.apply);
        assert_eq!(cli.keep, Keep::Oldest);
    }

    #[test]
    fn rejects_conflicting_actions() {
        assert!(Cli::try_parse_from(["dupfind", "--hardlink", "--delete-interactive"]).is_err());
        assert!(Cli::try_parse_from(["dupfind", "--json", "--hardlink"]).is_err());
        assert!(Cli::try_parse_from(["dupfind", "-m", "lots"]).is_err());
    }
}
