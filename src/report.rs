//! Text and JSON reports.

use crate::dedupe::{DupGroup, PipelineStats};
use crate::units::{human_size, plural, thousands};
use clap::ValueEnum;
use colored::Colorize;
use serde::Serialize;
use std::io::{self, Write};
use std::time::{Duration, UNIX_EPOCH};

/// Order of the reported groups.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum SortKey {
    /// Most reclaimable space first
    Wasted,
    /// Largest file size first
    Size,
    /// Most copies first
    Count,
    /// By first path
    Path,
}

pub fn sort_groups(groups: &mut [DupGroup], key: SortKey) {
    groups.sort_by(|a, b| {
        let primary = match key {
            SortKey::Wasted => b.wasted().cmp(&a.wasted()),
            SortKey::Size => b.size.cmp(&a.size),
            SortKey::Count => b.files.len().cmp(&a.files.len()),
            SortKey::Path => std::cmp::Ordering::Equal,
        };
        primary.then_with(|| a.files[0].path.cmp(&b.files[0].path))
    });
}

/// Totals over all groups.
#[derive(Debug, Default, Clone, Serialize)]
pub struct Summary {
    pub files_scanned: u64,
    pub bytes_scanned: u64,
    pub groups: u64,
    pub duplicate_files: u64,
    pub wasted_bytes: u64,
    pub hard_links_skipped: u64,
    pub errors: u64,
    pub elapsed_ms: u128,
    pub pipeline: PipelineStats,
}

impl Summary {
    pub fn from_groups(groups: &[DupGroup]) -> Self {
        Self {
            groups: groups.len() as u64,
            duplicate_files: groups.iter().map(|g| g.files.len() as u64 - 1).sum(),
            wasted_bytes: groups.iter().map(DupGroup::wasted).sum(),
            ..Default::default()
        }
    }
}

#[derive(Serialize)]
struct JsonFile {
    path: String,
    modified: Option<u64>,
}

#[derive(Serialize)]
struct JsonGroup {
    size: u64,
    wasted: u64,
    blake3: String,
    files: Vec<JsonFile>,
}

#[derive(Serialize)]
struct JsonReport<'a> {
    version: &'static str,
    summary: &'a Summary,
    groups: Vec<JsonGroup>,
}

/// Serializes the report as pretty JSON.
pub fn to_json(groups: &[DupGroup], summary: &Summary) -> serde_json::Result<String> {
    let report = JsonReport {
        version: env!("CARGO_PKG_VERSION"),
        summary,
        groups: groups
            .iter()
            .map(|g| JsonGroup {
                size: g.size,
                wasted: g.wasted(),
                blake3: g.hash.clone(),
                files: g
                    .files
                    .iter()
                    .map(|f| JsonFile {
                        path: f.path.display().to_string(),
                        modified: f
                            .modified
                            .and_then(|m| m.duration_since(UNIX_EPOCH).ok())
                            .map(|d| d.as_secs()),
                    })
                    .collect(),
            })
            .collect(),
    };
    serde_json::to_string_pretty(&report)
}

/// Prints the duplicate groups, one block per group.
pub fn print_groups(out: &mut dyn Write, groups: &[DupGroup], total: usize) -> io::Result<()> {
    for (i, g) in groups.iter().enumerate() {
        writeln!(
            out,
            "{} {} {} {} {}",
            format!("#{}", i + 1).bold().blue(),
            format!("{} copies", g.files.len()).bold(),
            format!("× {}", human_size(g.size)).normal(),
            format!("wasted {}", human_size(g.wasted())).yellow().bold(),
            format!("blake3:{}", &g.hash[..12]).dimmed()
        )?;
        for (j, f) in g.files.iter().enumerate() {
            let branch = if j + 1 == g.files.len() {
                "└─"
            } else {
                "├─"
            };
            writeln!(out, "  {} {}", branch.dimmed(), f.path.display())?;
        }
        writeln!(out)?;
    }
    if total > groups.len() {
        writeln!(
            out,
            "{}",
            format!(
                "… {} more groups (use --top to show more)",
                total - groups.len()
            )
            .dimmed()
        )?;
    }
    Ok(())
}

fn secs(d: Duration) -> String {
    format!("{:.2}s", d.as_secs_f64())
}

/// Prints the summary footer.
pub fn print_summary(out: &mut dyn Write, s: &Summary) -> io::Result<()> {
    writeln!(
        out,
        "{} {} {} ({}) in {}",
        "Scanned".dimmed(),
        thousands(s.files_scanned),
        plural(s.files_scanned, "file", "files"),
        human_size(s.bytes_scanned),
        secs(Duration::from_millis(s.elapsed_ms as u64))
    )?;
    writeln!(
        out,
        "{} {} same size → {} same head/tail → {} fully hashed",
        "Pipeline".dimmed(),
        thousands(s.pipeline.size_candidates),
        thousands(s.pipeline.partial_candidates),
        thousands(s.pipeline.fully_hashed)
    )?;
    if s.groups == 0 {
        writeln!(out, "{}", "No duplicates found.".green().bold())?;
    } else {
        writeln!(
            out,
            "{} {} {} · {} redundant {} · {} reclaimable",
            "Found".bold(),
            thousands(s.groups).bold(),
            plural(s.groups, "group", "groups"),
            thousands(s.duplicate_files).bold(),
            plural(s.duplicate_files, "file", "files"),
            human_size(s.wasted_bytes).yellow().bold()
        )?;
    }
    if s.hard_links_skipped > 0 {
        writeln!(
            out,
            "{}",
            format!(
                "{} already hard-linked {} counted once",
                s.hard_links_skipped,
                plural(s.hard_links_skipped, "path", "paths")
            )
            .dimmed()
        )?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scan::FileEntry;

    fn group(size: u64, n: usize, first: &str) -> DupGroup {
        DupGroup {
            size,
            hash: "0123456789abcdef0123".into(),
            files: (0..n)
                .map(|i| FileEntry {
                    path: format!("{first}{i}").into(),
                    size,
                    modified: None,
                })
                .collect(),
        }
    }

    #[test]
    fn sorts_by_key() {
        let mut gs = vec![group(100, 2, "a"), group(10, 5, "b"), group(60, 3, "c")];
        sort_groups(&mut gs, SortKey::Wasted);
        assert_eq!(gs.iter().map(|g| g.size).collect::<Vec<_>>(), [60, 100, 10]);
        sort_groups(&mut gs, SortKey::Size);
        assert_eq!(gs.iter().map(|g| g.size).collect::<Vec<_>>(), [100, 60, 10]);
        sort_groups(&mut gs, SortKey::Count);
        assert_eq!(gs.iter().map(|g| g.size).collect::<Vec<_>>(), [10, 60, 100]);
        sort_groups(&mut gs, SortKey::Path);
        assert_eq!(gs.iter().map(|g| g.size).collect::<Vec<_>>(), [100, 10, 60]);
    }

    #[test]
    fn summary_totals() {
        let gs = vec![group(100, 2, "a"), group(10, 5, "b")];
        let s = Summary::from_groups(&gs);
        assert_eq!(s.groups, 2);
        assert_eq!(s.duplicate_files, 5);
        assert_eq!(s.wasted_bytes, 140);
    }

    #[test]
    fn json_has_groups_and_summary() {
        let gs = vec![group(100, 2, "a")];
        let json = to_json(&gs, &Summary::from_groups(&gs)).unwrap();
        let v: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert_eq!(v["summary"]["wasted_bytes"], 100);
        assert_eq!(v["groups"][0]["files"][1]["path"], "a1");
    }

    #[test]
    fn text_report_mentions_more_groups() {
        colored::control::set_override(false);
        let gs = vec![group(100, 2, "a")];
        let mut out = Vec::new();
        print_groups(&mut out, &gs, 3).unwrap();
        let text = String::from_utf8(out).unwrap();
        assert!(text.contains("#1 2 copies × 100 B wasted 100 B"));
        assert!(text.contains("2 more groups"));
    }
}
