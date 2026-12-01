//! The duplicate detection pipeline: size -> partial hash -> full BLAKE3 hash.

use crate::scan::FileEntry;
use indicatif::{HumanBytes, ProgressBar};
use rayon::prelude::*;
use serde::Serialize;
use std::collections::HashMap;
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::Path;

/// Bytes read from the start (and the end) of a file for the partial hash.
pub const PARTIAL_BLOCK: u64 = 16 * 1024;

/// A set of files with identical content.
#[derive(Debug, Clone)]
pub struct DupGroup {
    pub size: u64,
    pub hash: String,
    pub files: Vec<FileEntry>,
}

impl DupGroup {
    /// Bytes that could be reclaimed by keeping only one copy.
    pub fn wasted(&self) -> u64 {
        self.size * (self.files.len() as u64).saturating_sub(1)
    }
}

/// How many files survived each stage of the pipeline.
#[derive(Debug, Default, Clone, Serialize)]
pub struct PipelineStats {
    pub size_candidates: u64,
    pub partial_candidates: u64,
    pub fully_hashed: u64,
}

/// Hashes the first and last [`PARTIAL_BLOCK`] bytes of a file (the whole file when it is small).
pub fn partial_hash(path: &Path, size: u64) -> io::Result<blake3::Hash> {
    let mut file = File::open(path)?;
    let mut hasher = blake3::Hasher::new();
    let mut buf = vec![0u8; PARTIAL_BLOCK as usize];
    let n = read_up_to(&mut file, &mut buf)?;
    hasher.update(&buf[..n]);
    if size > 2 * PARTIAL_BLOCK {
        file.seek(SeekFrom::End(-(PARTIAL_BLOCK as i64)))?;
        let n = read_up_to(&mut file, &mut buf)?;
        hasher.update(&buf[..n]);
    } else if size > PARTIAL_BLOCK {
        let mut rest = Vec::new();
        file.read_to_end(&mut rest)?;
        hasher.update(&rest);
    }
    Ok(hasher.finalize())
}

/// Hashes the complete contents of a file with BLAKE3.
pub fn full_hash(path: &Path) -> io::Result<blake3::Hash> {
    let mut hasher = blake3::Hasher::new();
    hasher.update_reader(File::open(path)?)?;
    Ok(hasher.finalize())
}

fn read_up_to(file: &mut File, buf: &mut [u8]) -> io::Result<usize> {
    let mut total = 0;
    while total < buf.len() {
        match file.read(&mut buf[total..])? {
            0 => break,
            n => total += n,
        }
    }
    Ok(total)
}

/// Keeps only the buckets that contain at least two files.
fn multi<K: std::hash::Hash + Eq>(map: HashMap<K, Vec<FileEntry>>) -> Vec<(K, Vec<FileEntry>)> {
    map.into_iter().filter(|(_, v)| v.len() > 1).collect()
}

/// Runs the full pipeline and returns duplicate groups (unsorted) plus statistics.
/// Files that cannot be read are reported through `errors` and left out.
pub fn find_duplicates(
    files: Vec<FileEntry>,
    errors: &mut Vec<String>,
) -> (Vec<DupGroup>, PipelineStats) {
    find_duplicates_with_progress(files, errors, &ProgressBar::hidden())
}

/// Same as [`find_duplicates`], reporting progress on `pb`: files during the partial stage,
/// bytes during the full-hash stage.
pub fn find_duplicates_with_progress(
    files: Vec<FileEntry>,
    errors: &mut Vec<String>,
    pb: &ProgressBar,
) -> (Vec<DupGroup>, PipelineStats) {
    let mut stats = PipelineStats::default();

    // Stage 1: group by size.
    let mut by_size: HashMap<u64, Vec<FileEntry>> = HashMap::new();
    for f in files {
        by_size.entry(f.size).or_default().push(f);
    }
    let size_groups = multi(by_size);
    stats.size_candidates = size_groups.iter().map(|(_, v)| v.len() as u64).sum();

    // Stage 2: partial hash in parallel.
    let candidates: Vec<FileEntry> = size_groups.into_iter().flat_map(|(_, v)| v).collect();
    pb.set_length(candidates.len() as u64);
    pb.set_position(0);
    pb.set_message("comparing first and last 16 KiB");
    let partials: Vec<(FileEntry, io::Result<blake3::Hash>)> = candidates
        .into_par_iter()
        .map(|f| {
            let h = partial_hash(&f.path, f.size);
            pb.inc(1);
            (f, h)
        })
        .collect();
    let mut by_partial: HashMap<(u64, blake3::Hash), Vec<FileEntry>> = HashMap::new();
    for (f, h) in partials {
        match h {
            Ok(h) => by_partial.entry((f.size, h)).or_default().push(f),
            Err(e) => errors.push(format!("{}: {e}", f.path.display())),
        }
    }
    let partial_groups = multi(by_partial);
    stats.partial_candidates = partial_groups.iter().map(|(_, v)| v.len() as u64).sum();

    // Stage 3: full hash. Small files were already read completely by stage 2.
    let mut groups = Vec::new();
    let mut to_hash = Vec::new();
    for ((size, partial), files) in partial_groups {
        if size <= 2 * PARTIAL_BLOCK {
            groups.push(DupGroup {
                size,
                hash: partial.to_hex().to_string(),
                files,
            });
        } else {
            to_hash.extend(files);
        }
    }
    stats.fully_hashed = to_hash.len() as u64;
    let bytes: u64 = to_hash.iter().map(|f| f.size).sum();
    pb.set_length(bytes);
    pb.set_position(0);
    pb.set_message(format!(
        "full BLAKE3 of {} files ({})",
        to_hash.len(),
        HumanBytes(bytes)
    ));
    let fulls: Vec<(FileEntry, io::Result<blake3::Hash>)> = to_hash
        .into_par_iter()
        .map(|f| {
            let h = full_hash(&f.path);
            pb.inc(f.size);
            (f, h)
        })
        .collect();
    let mut by_full: HashMap<(u64, blake3::Hash), Vec<FileEntry>> = HashMap::new();
    for (f, h) in fulls {
        match h {
            Ok(h) => by_full.entry((f.size, h)).or_default().push(f),
            Err(e) => errors.push(format!("{}: {e}", f.path.display())),
        }
    }
    for ((size, hash), files) in multi(by_full) {
        groups.push(DupGroup {
            size,
            hash: hash.to_hex().to_string(),
            files,
        });
    }

    for g in &mut groups {
        g.files.sort_by(|a, b| a.path.cmp(&b.path));
    }
    (groups, stats)
}

/// Hash that identifies a group: matches what [`find_duplicates`] stores in [`DupGroup::hash`].
pub fn content_hash(path: &Path, size: u64) -> io::Result<String> {
    let h = if size <= 2 * PARTIAL_BLOCK {
        partial_hash(path, size)?
    } else {
        full_hash(path)?
    };
    Ok(h.to_hex().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn entry(path: &Path) -> FileEntry {
        let meta = fs::metadata(path).unwrap();
        FileEntry {
            path: path.to_path_buf(),
            size: meta.len(),
            modified: meta.modified().ok(),
        }
    }

    #[test]
    fn finds_small_and_large_duplicates() {
        let dir = tempfile::tempdir().unwrap();
        let big: Vec<u8> = (0..200_000u32).map(|i| (i % 251) as u8).collect();
        let mut big_other = big.clone();
        big_other[100_000] ^= 0xff; // same size, same head and tail, different middle
        let files = [
            ("a.txt", b"same text".to_vec()),
            ("b.txt", b"same text".to_vec()),
            ("c.txt", b"diff text".to_vec()),
            ("big1.bin", big.clone()),
            ("big2.bin", big.clone()),
            ("big3.bin", big_other),
        ];
        for (name, data) in &files {
            fs::write(dir.path().join(name), data).unwrap();
        }
        let entries = files
            .iter()
            .map(|(n, _)| entry(&dir.path().join(n)))
            .collect();
        let mut errors = Vec::new();
        let (mut groups, stats) = find_duplicates(entries, &mut errors);
        groups.sort_by_key(|g| g.size);
        assert!(errors.is_empty());
        assert_eq!(groups.len(), 2);
        assert_eq!(groups[0].files.len(), 2);
        assert_eq!(groups[0].wasted(), 9);
        assert_eq!(groups[1].files.len(), 2);
        assert!(groups[1].files[0].path.ends_with("big1.bin"));
        assert_eq!(stats.size_candidates, 6);
        assert_eq!(stats.partial_candidates, 5);
        assert_eq!(stats.fully_hashed, 3);
        assert_eq!(
            groups[1].hash,
            content_hash(&groups[1].files[0].path, groups[1].size).unwrap()
        );
    }

    #[test]
    fn partial_hash_covers_mid_sized_files_completely() {
        let dir = tempfile::tempdir().unwrap();
        let a: Vec<u8> = vec![1; 20_000];
        let mut b = a.clone();
        b[17_000] = 2;
        fs::write(dir.path().join("a"), &a).unwrap();
        fs::write(dir.path().join("b"), &b).unwrap();
        let ha = partial_hash(&dir.path().join("a"), 20_000).unwrap();
        let hb = partial_hash(&dir.path().join("b"), 20_000).unwrap();
        assert_ne!(ha, hb);
    }

    #[test]
    fn wasted_space() {
        let g = DupGroup {
            size: 10,
            hash: String::new(),
            files: vec![
                FileEntry {
                    path: "a".into(),
                    size: 10,
                    modified: None
                };
                3
            ],
        };
        assert_eq!(g.wasted(), 20);
    }

    #[test]
    fn progress_counts_hashed_bytes() {
        let dir = tempfile::tempdir().unwrap();
        let big = vec![9u8; 100_000];
        for name in ["x", "y"] {
            fs::write(dir.path().join(name), &big).unwrap();
        }
        let entries = ["x", "y"]
            .iter()
            .map(|n| entry(&dir.path().join(n)))
            .collect();
        let pb = ProgressBar::hidden();
        let (groups, _) = find_duplicates_with_progress(entries, &mut Vec::new(), &pb);
        assert_eq!(groups.len(), 1);
        assert_eq!(pb.length(), Some(200_000));
        assert_eq!(pb.position(), 200_000);
    }
}
