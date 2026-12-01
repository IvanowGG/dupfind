//! Walking the file system and collecting candidate files.

use crate::error::DupError;
use globset::{Glob, GlobSet, GlobSetBuilder};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::SystemTime;
use walkdir::{DirEntry, WalkDir};

/// A regular file found during the scan.
#[derive(Debug, Clone)]
pub struct FileEntry {
    pub path: PathBuf,
    pub size: u64,
    pub modified: Option<SystemTime>,
}

/// Options controlling which files are collected.
#[derive(Debug, Clone)]
pub struct ScanOptions {
    pub min_size: u64,
    pub max_size: Option<u64>,
    pub excludes: Vec<String>,
    pub hidden: bool,
    pub follow_links: bool,
}

impl Default for ScanOptions {
    fn default() -> Self {
        Self {
            min_size: 1,
            max_size: None,
            excludes: Vec::new(),
            hidden: false,
            follow_links: false,
        }
    }
}

/// Result of walking all roots.
#[derive(Debug, Default)]
pub struct ScanResult {
    pub files: Vec<FileEntry>,
    /// Regular files seen (before the size filter).
    pub seen: u64,
    pub seen_bytes: u64,
    /// Extra paths that point at an inode already collected (Unix hard links).
    pub hard_links: u64,
    pub errors: Vec<String>,
}

pub fn build_globset(patterns: &[String]) -> Result<GlobSet, DupError> {
    let mut builder = GlobSetBuilder::new();
    for pattern in patterns {
        let glob = Glob::new(pattern).map_err(|source| DupError::InvalidGlob {
            pattern: pattern.clone(),
            source,
        })?;
        builder.add(glob);
    }
    builder.build().map_err(|source| DupError::InvalidGlob {
        pattern: patterns.join(", "),
        source,
    })
}

fn is_hidden(entry: &DirEntry) -> bool {
    entry.depth() > 0 && entry.file_name().to_string_lossy().starts_with('.')
}

fn is_excluded(entry: &DirEntry, root: &Path, set: &GlobSet) -> bool {
    if entry.depth() == 0 || set.is_empty() {
        return false;
    }
    if set.is_match(entry.file_name()) {
        return true;
    }
    match entry.path().strip_prefix(root) {
        Ok(rel) => set.is_match(rel),
        Err(_) => false,
    }
}

/// Walks every root and returns the regular files that pass the filters.
pub fn scan(roots: &[PathBuf], opts: &ScanOptions) -> Result<ScanResult, DupError> {
    let excludes = build_globset(&opts.excludes)?;
    for root in roots {
        if !root.exists() {
            return Err(DupError::MissingPath(root.clone()));
        }
    }

    let mut result = ScanResult::default();
    let mut seen_paths: HashSet<PathBuf> = HashSet::new();
    #[cfg(unix)]
    let mut seen_inodes: HashSet<(u64, u64)> = HashSet::new();

    for root in roots {
        let walker = WalkDir::new(root)
            .follow_links(opts.follow_links)
            .sort_by_file_name()
            .into_iter()
            .filter_entry(|e| (opts.hidden || !is_hidden(e)) && !is_excluded(e, root, &excludes));

        for entry in walker {
            let entry = match entry {
                Ok(e) => e,
                Err(err) => {
                    result.errors.push(err.to_string());
                    continue;
                }
            };
            if !entry.file_type().is_file() {
                continue;
            }
            let meta = match entry.metadata() {
                Ok(m) => m,
                Err(err) => {
                    result
                        .errors
                        .push(format!("{}: {err}", entry.path().display()));
                    continue;
                }
            };
            // Overlapping roots (e.g. `dupfind . ./sub`) must not report a file twice.
            let key = std::fs::canonicalize(entry.path()).unwrap_or_else(|_| entry.path().into());
            if !seen_paths.insert(key) {
                continue;
            }
            result.seen += 1;
            result.seen_bytes += meta.len();
            let size = meta.len();
            if size < opts.min_size || opts.max_size.is_some_and(|max| size > max) {
                continue;
            }
            #[cfg(unix)]
            {
                use std::os::unix::fs::MetadataExt;
                if !seen_inodes.insert((meta.dev(), meta.ino())) {
                    result.hard_links += 1;
                    continue;
                }
            }
            result.files.push(FileEntry {
                path: entry.into_path(),
                size,
                modified: meta.modified().ok(),
            });
        }
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn tree() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("a.txt"), "hello").unwrap();
        fs::write(dir.path().join("empty.txt"), "").unwrap();
        fs::create_dir_all(dir.path().join(".git")).unwrap();
        fs::write(dir.path().join(".git/config"), "x").unwrap();
        fs::create_dir_all(dir.path().join("node_modules/pkg")).unwrap();
        fs::write(dir.path().join("node_modules/pkg/index.js"), "x").unwrap();
        fs::write(dir.path().join("big.bin"), vec![0u8; 4096]).unwrap();
        dir
    }

    fn names(res: &ScanResult) -> Vec<String> {
        let mut v: Vec<String> = res
            .files
            .iter()
            .map(|f| f.path.file_name().unwrap().to_string_lossy().into_owned())
            .collect();
        v.sort();
        v
    }

    #[test]
    fn skips_hidden_empty_and_excluded() {
        let dir = tree();
        let opts = ScanOptions {
            excludes: vec!["node_modules".into()],
            ..Default::default()
        };
        let res = scan(&[dir.path().to_path_buf()], &opts).unwrap();
        assert_eq!(names(&res), vec!["a.txt", "big.bin"]);
        assert_eq!(res.seen, 3);
    }

    #[test]
    fn includes_hidden_when_asked() {
        let dir = tree();
        let opts = ScanOptions {
            hidden: true,
            min_size: 0,
            ..Default::default()
        };
        let res = scan(&[dir.path().to_path_buf()], &opts).unwrap();
        assert_eq!(
            names(&res),
            vec!["a.txt", "big.bin", "config", "empty.txt", "index.js"]
        );
    }

    #[test]
    fn applies_size_limits() {
        let dir = tree();
        let opts = ScanOptions {
            min_size: 2,
            max_size: Some(100),
            ..Default::default()
        };
        let res = scan(&[dir.path().to_path_buf()], &opts).unwrap();
        assert_eq!(names(&res), vec!["a.txt"]);
    }

    #[test]
    fn overlapping_roots_count_once() {
        let dir = tree();
        let roots = vec![dir.path().to_path_buf(), dir.path().to_path_buf()];
        let res = scan(&roots, &ScanOptions::default()).unwrap();
        assert_eq!(res.files.len(), 3);
    }

    #[cfg(unix)]
    #[test]
    fn hard_links_are_counted_once() {
        let dir = tree();
        fs::hard_link(dir.path().join("big.bin"), dir.path().join("link.bin")).unwrap();
        let res = scan(&[dir.path().to_path_buf()], &ScanOptions::default()).unwrap();
        assert_eq!(res.files.len(), 3);
        assert_eq!(res.hard_links, 1);
    }

    #[test]
    fn missing_root_is_an_error() {
        let err = scan(&[PathBuf::from("does/not/exist")], &ScanOptions::default()).unwrap_err();
        assert!(matches!(err, DupError::MissingPath(_)));
    }

    #[test]
    fn bad_glob_is_an_error() {
        let opts = ScanOptions {
            excludes: vec!["a[".into()],
            ..Default::default()
        };
        assert!(matches!(
            scan(&[PathBuf::from(".")], &opts),
            Err(DupError::InvalidGlob { .. })
        ));
    }
}
