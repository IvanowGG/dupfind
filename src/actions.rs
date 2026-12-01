//! Safe actions on duplicate groups. Nothing is changed unless `apply` is true, and every
//! file is re-hashed right before it is touched.

use crate::dedupe::{DupGroup, content_hash};
use crate::error::DupError;
use crate::scan::FileEntry;
use crate::units::human_size;
use anyhow::{Context, Result};
use clap::ValueEnum;
use colored::Colorize;
use serde::Serialize;
use std::fs;
use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};

/// Which file of a group is kept.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Keep {
    /// First path in sorted order
    First,
    /// Oldest modification time
    Oldest,
    /// Newest modification time
    Newest,
    /// Shortest path (fewest characters)
    Shortest,
}

/// Index of the file to keep in a group according to the strategy.
pub fn keeper_index(files: &[FileEntry], keep: Keep) -> usize {
    let indexed = files.iter().enumerate();
    match keep {
        Keep::First => 0,
        Keep::Oldest => indexed
            .min_by_key(|(i, f)| (f.modified, *i))
            .map_or(0, |(i, _)| i),
        Keep::Newest => indexed
            .max_by_key(|(i, f)| (f.modified, std::cmp::Reverse(*i)))
            .map_or(0, |(i, _)| i),
        Keep::Shortest => indexed
            .min_by_key(|(i, f)| (f.path.as_os_str().len(), *i))
            .map_or(0, |(i, _)| i),
    }
}

/// Outcome of running an action over all groups.
#[derive(Debug, Default, Serialize)]
pub struct ActionSummary {
    pub applied: bool,
    pub files: u64,
    pub bytes: u64,
    pub skipped: u64,
    pub failures: Vec<String>,
}

fn verify(file: &FileEntry, group: &DupGroup) -> Result<()> {
    let meta =
        fs::metadata(&file.path).with_context(|| format!("cannot read {}", file.path.display()))?;
    if meta.len() != group.size || content_hash(&file.path, group.size)? != group.hash {
        return Err(DupError::Changed {
            path: file.path.clone(),
        }
        .into());
    }
    Ok(())
}

/// Replaces `dup` with a hard link to `keeper` atomically (temporary link + rename).
pub fn replace_with_hardlink(keeper: &Path, dup: &Path) -> Result<()> {
    let parent = dup.parent().unwrap_or(Path::new("."));
    let name = dup.file_name().unwrap_or_default().to_string_lossy();
    let tmp: PathBuf = parent.join(format!(".{name}.dupfind-{}", std::process::id()));
    fs::hard_link(keeper, &tmp).with_context(|| {
        format!(
            "cannot create hard link {} -> {} (different file systems?)",
            tmp.display(),
            keeper.display()
        )
    })?;
    if let Err(e) = fs::rename(&tmp, dup) {
        let _ = fs::remove_file(&tmp);
        return Err(e).with_context(|| format!("cannot replace {}", dup.display()));
    }
    Ok(())
}

fn label(applied: bool, done: &str, planned: &str) -> String {
    if applied {
        done.to_string()
    } else {
        planned.to_string()
    }
}

/// Replaces every duplicate with a hard link to the kept file of its group.
pub fn hardlink_all(
    groups: &[DupGroup],
    keep: Keep,
    apply: bool,
    out: &mut dyn Write,
) -> Result<ActionSummary> {
    let mut summary = ActionSummary {
        applied: apply,
        ..Default::default()
    };
    for group in groups {
        let k = keeper_index(&group.files, keep);
        let keeper = &group.files[k];
        if apply && let Err(e) = verify(keeper, group) {
            summary.skipped += (group.files.len() - 1) as u64;
            summary.failures.push(format!("{e:#}"));
            continue;
        }
        for (i, dup) in group.files.iter().enumerate() {
            if i == k {
                continue;
            }
            if apply {
                let result =
                    verify(dup, group).and_then(|_| replace_with_hardlink(&keeper.path, &dup.path));
                if let Err(e) = result {
                    summary.skipped += 1;
                    summary.failures.push(format!("{e:#}"));
                    writeln!(out, "  {} {}", "skip".yellow().bold(), dup.path.display())?;
                    continue;
                }
            }
            summary.files += 1;
            summary.bytes += group.size;
            writeln!(
                out,
                "  {} {} {} {}",
                label(apply, "linked", "would link").cyan().bold(),
                dup.path.display(),
                "->".dimmed(),
                keeper.path.display()
            )?;
        }
    }
    Ok(summary)
}

/// Asks, group by group, which file to keep and deletes the others.
/// With `echo`, answers read from a non-terminal input are repeated in the output.
pub fn delete_interactive(
    groups: &[DupGroup],
    keep: Keep,
    apply: bool,
    input: &mut dyn BufRead,
    echo: bool,
    out: &mut dyn Write,
) -> Result<ActionSummary> {
    let mut summary = ActionSummary {
        applied: apply,
        ..Default::default()
    };
    'groups: for (gi, group) in groups.iter().enumerate() {
        let default = keeper_index(&group.files, keep);
        writeln!(
            out,
            "\n{} {} files of {} each",
            format!("Group {}/{}:", gi + 1, groups.len()).bold(),
            group.files.len(),
            human_size(group.size)
        )?;
        for (i, f) in group.files.iter().enumerate() {
            let marker = if i == default { "*" } else { " " };
            writeln!(out, "  {marker}[{}] {}", i + 1, f.path.display())?;
        }
        let choice = loop {
            write!(
                out,
                "Keep which? [1-{}, Enter={}, s=skip, q=quit] ",
                group.files.len(),
                default + 1
            )?;
            out.flush()?;
            let mut line = String::new();
            if input.read_line(&mut line)? == 0 {
                writeln!(out)?;
                break 'groups; // end of input: stop safely
            }
            if echo {
                writeln!(out, "{}", line.trim_end().cyan())?;
            }
            match line.trim() {
                "" => break default,
                "s" | "S" => continue 'groups,
                "q" | "Q" => break 'groups,
                other => match other.parse::<usize>() {
                    Ok(n) if (1..=group.files.len()).contains(&n) => break n - 1,
                    _ => writeln!(out, "  {}", "please enter a number from the list".red())?,
                },
            }
        };
        let keeper = &group.files[choice];
        if apply && let Err(e) = verify(keeper, group) {
            summary.skipped += (group.files.len() - 1) as u64;
            summary.failures.push(format!("{e:#}"));
            continue;
        }
        for (i, dup) in group.files.iter().enumerate() {
            if i == choice {
                continue;
            }
            if apply {
                let result = verify(dup, group).and_then(|_| {
                    fs::remove_file(&dup.path)
                        .with_context(|| format!("cannot delete {}", dup.path.display()))
                });
                if let Err(e) = result {
                    summary.skipped += 1;
                    summary.failures.push(format!("{e:#}"));
                    writeln!(out, "  {} {}", "skip".yellow().bold(), dup.path.display())?;
                    continue;
                }
            }
            summary.files += 1;
            summary.bytes += group.size;
            writeln!(
                out,
                "  {} {}",
                label(apply, "deleted", "would delete").red().bold(),
                dup.path.display()
            )?;
        }
    }
    Ok(summary)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dedupe::find_duplicates;
    use std::time::{Duration, SystemTime};

    fn fe(path: &str, secs: u64) -> FileEntry {
        FileEntry {
            path: path.into(),
            size: 1,
            modified: Some(SystemTime::UNIX_EPOCH + Duration::from_secs(secs)),
        }
    }

    #[test]
    fn keep_strategies() {
        let files = vec![fe("b/long/name", 30), fe("c", 10), fe("dd", 20)];
        assert_eq!(keeper_index(&files, Keep::First), 0);
        assert_eq!(keeper_index(&files, Keep::Oldest), 1);
        assert_eq!(keeper_index(&files, Keep::Newest), 0);
        assert_eq!(keeper_index(&files, Keep::Shortest), 1);
    }

    fn setup() -> (tempfile::TempDir, Vec<DupGroup>) {
        let dir = tempfile::tempdir().unwrap();
        for name in ["a.txt", "b.txt", "c.txt"] {
            fs::write(dir.path().join(name), "duplicate content").unwrap();
        }
        let res = crate::scan::scan(&[dir.path().to_path_buf()], &Default::default()).unwrap();
        let (groups, _) = find_duplicates(res.files, &mut Vec::new());
        (dir, groups)
    }

    #[test]
    fn interactive_dry_run_changes_nothing() {
        let (dir, groups) = setup();
        let mut input = "2\n".as_bytes();
        let mut out = Vec::new();
        let s =
            delete_interactive(&groups, Keep::First, false, &mut input, false, &mut out).unwrap();
        assert_eq!(s.files, 2);
        assert!(!s.applied);
        assert!(dir.path().join("a.txt").exists());
        assert!(String::from_utf8(out).unwrap().contains("would delete"));
    }

    #[test]
    fn interactive_apply_keeps_the_chosen_file() {
        let (dir, groups) = setup();
        let mut input = "x\n2\n".as_bytes();
        let mut out = Vec::new();
        let s =
            delete_interactive(&groups, Keep::First, true, &mut input, false, &mut out).unwrap();
        assert_eq!(s.files, 2);
        assert_eq!(s.bytes, 34);
        assert!(!dir.path().join("a.txt").exists());
        assert!(dir.path().join("b.txt").exists());
        assert!(!dir.path().join("c.txt").exists());
        assert!(
            String::from_utf8(out)
                .unwrap()
                .contains("please enter a number")
        );
    }

    #[test]
    fn interactive_skip_and_eof_are_safe() {
        let (dir, groups) = setup();
        let s = delete_interactive(
            &groups,
            Keep::First,
            true,
            &mut "s\n".as_bytes(),
            false,
            &mut Vec::new(),
        )
        .unwrap();
        assert_eq!(s.files, 0);
        let s = delete_interactive(
            &groups,
            Keep::First,
            true,
            &mut "".as_bytes(),
            false,
            &mut Vec::new(),
        )
        .unwrap();
        assert_eq!(s.files, 0);
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 3);
    }

    #[test]
    fn changed_files_are_skipped() {
        let (dir, groups) = setup();
        fs::write(dir.path().join("c.txt"), "different content!").unwrap();
        let s = delete_interactive(
            &groups,
            Keep::First,
            true,
            &mut "\n".as_bytes(),
            false,
            &mut Vec::new(),
        )
        .unwrap();
        assert_eq!(s.files, 1);
        assert_eq!(s.skipped, 1);
        assert!(dir.path().join("c.txt").exists());
        assert!(!dir.path().join("b.txt").exists());
    }

    #[test]
    fn hardlink_apply_links_files() {
        let (dir, groups) = setup();
        let s = hardlink_all(&groups, Keep::First, true, &mut Vec::new()).unwrap();
        assert_eq!(s.files, 2);
        // Writing through one name is visible through the others.
        fs::write(dir.path().join("a.txt"), "changed").unwrap();
        assert_eq!(
            fs::read_to_string(dir.path().join("c.txt")).unwrap(),
            "changed"
        );
        // No temporary files are left behind.
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 3);
    }

    #[test]
    fn hardlink_dry_run_changes_nothing() {
        let (dir, groups) = setup();
        let mut out = Vec::new();
        let s = hardlink_all(&groups, Keep::First, false, &mut out).unwrap();
        assert_eq!(s.files, 2);
        fs::write(dir.path().join("a.txt"), "changed").unwrap();
        assert_eq!(
            fs::read_to_string(dir.path().join("c.txt")).unwrap(),
            "duplicate content"
        );
        assert!(String::from_utf8(out).unwrap().contains("would link"));
    }
}
