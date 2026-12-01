use assert_cmd::Command;
use predicates::prelude::*;
use std::fs;
use std::path::Path;
use tempfile::TempDir;

fn dupfind() -> Command {
    let mut cmd = Command::cargo_bin("dupfind").unwrap();
    cmd.arg("--color").arg("never");
    cmd
}

/// photos/a.jpg == backup/a-copy.jpg == backup/old/a.jpg, docs/x.txt == docs/y.txt, unique.txt
fn fixture() -> TempDir {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    for d in ["photos", "backup/old", "docs", "node_modules"] {
        fs::create_dir_all(root.join(d)).unwrap();
    }
    let photo: Vec<u8> = (0..100_000u32).map(|i| (i * 7 % 256) as u8).collect();
    fs::write(root.join("photos/a.jpg"), &photo).unwrap();
    fs::write(root.join("backup/a-copy.jpg"), &photo).unwrap();
    fs::write(root.join("backup/old/a.jpg"), &photo).unwrap();
    fs::write(root.join("docs/x.txt"), "same notes").unwrap();
    fs::write(root.join("docs/y.txt"), "same notes").unwrap();
    fs::write(root.join("unique.txt"), "only one").unwrap();
    fs::write(root.join("node_modules/dep.txt"), "same notes").unwrap();
    dir
}

fn exists(root: &Path, p: &str) -> bool {
    root.join(p).exists()
}

#[test]
fn help_shows_examples() {
    dupfind()
        .arg("--help")
        .assert()
        .success()
        .stdout(predicate::str::contains("Examples:"))
        .stdout(predicate::str::contains("--delete-interactive"));
}

#[test]
fn reports_groups_sorted_by_waste() {
    let dir = fixture();
    let out = dupfind()
        .arg(dir.path())
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let text = String::from_utf8(out).unwrap();
    assert!(
        text.contains("#1 3 copies × 97.7 KiB wasted 195.3 KiB"),
        "{text}"
    );
    assert!(text.contains("#2 3 copies × 10 B wasted 20 B"), "{text}");
    assert!(
        text.contains("Found 2 groups · 4 redundant files"),
        "{text}"
    );
    let first = text.find("a-copy.jpg").unwrap();
    let second = text.find("x.txt").unwrap();
    assert!(first < second);
}

#[test]
fn exclude_and_min_size_filter() {
    let dir = fixture();
    dupfind()
        .arg(dir.path())
        .args(["-e", "node_modules", "-m", "1K"])
        .assert()
        .success()
        .stdout(predicate::str::contains("Found 1 group "))
        .stdout(predicate::str::contains("x.txt").not());
}

#[test]
fn no_duplicates_message() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("a"), "1").unwrap();
    fs::write(dir.path().join("b"), "2").unwrap();
    dupfind()
        .arg(dir.path())
        .assert()
        .success()
        .stdout(predicate::str::contains("No duplicates found."));
}

#[test]
fn json_report_is_valid() {
    let dir = fixture();
    let out = dupfind()
        .arg(dir.path())
        .arg("--json")
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let v: serde_json::Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(v["summary"]["groups"], 2);
    assert_eq!(v["summary"]["duplicate_files"], 4);
    assert_eq!(v["summary"]["wasted_bytes"], 200_020);
    assert_eq!(v["groups"][0]["files"].as_array().unwrap().len(), 3);
    assert_eq!(v["groups"][0]["blake3"].as_str().unwrap().len(), 64);
}

#[test]
fn output_file_and_top() {
    let dir = fixture();
    let report = dir.path().join("report.json");
    dupfind()
        .arg(dir.path().join("photos"))
        .arg(dir.path().join("backup"))
        .arg(dir.path().join("docs"))
        .args(["--top", "1", "-o"])
        .arg(&report)
        .assert()
        .success()
        .stdout(predicate::str::contains("1 more groups"));
    let v: serde_json::Value = serde_json::from_str(&fs::read_to_string(report).unwrap()).unwrap();
    assert_eq!(v["groups"].as_array().unwrap().len(), 2);
}

#[test]
fn hardlink_is_dry_run_by_default() {
    let dir = fixture();
    dupfind()
        .arg(dir.path())
        .arg("--hardlink")
        .assert()
        .success()
        .stdout(predicate::str::contains("Dry run"))
        .stdout(predicate::str::contains("Would link 4 files"));
    // Files are still independent copies.
    fs::write(dir.path().join("docs/x.txt"), "edited").unwrap();
    assert_eq!(
        fs::read_to_string(dir.path().join("docs/y.txt")).unwrap(),
        "same notes"
    );
}

#[test]
fn hardlink_apply_links_copies() {
    let dir = fixture();
    dupfind()
        .arg(dir.path())
        .args(["--hardlink", "--apply"])
        .assert()
        .success()
        .stdout(predicate::str::contains("Linked 4 files"));
    fs::write(dir.path().join("backup/a-copy.jpg"), "edited").unwrap();
    assert_eq!(
        fs::read_to_string(dir.path().join("photos/a.jpg")).unwrap(),
        "edited"
    );
}

#[test]
fn delete_interactive_dry_run_keeps_everything() {
    let dir = fixture();
    dupfind()
        .arg(dir.path())
        .arg("--delete-interactive")
        .write_stdin("\n\n")
        .assert()
        .success()
        .stdout(predicate::str::contains("Would delete 4 files"));
    assert!(exists(dir.path(), "backup/old/a.jpg"));
    assert!(exists(dir.path(), "docs/y.txt"));
}

#[test]
fn delete_interactive_apply_deletes_unchosen() {
    let dir = fixture();
    // group 1 (photos): keep #3 (photos/a.jpg); group 2: skip
    dupfind()
        .arg(dir.path())
        .args(["--delete-interactive", "--apply"])
        .write_stdin("3\ns\n")
        .assert()
        .success()
        .stdout(predicate::str::contains("Deleted 2 files"));
    assert!(exists(dir.path(), "photos/a.jpg"));
    assert!(!exists(dir.path(), "backup/a-copy.jpg"));
    assert!(!exists(dir.path(), "backup/old/a.jpg"));
    assert!(exists(dir.path(), "docs/x.txt"));
    assert!(exists(dir.path(), "docs/y.txt"));
}

#[test]
fn missing_path_fails() {
    dupfind()
        .arg("definitely/not/here")
        .assert()
        .code(2)
        .stderr(predicate::str::contains("path does not exist"));
}

#[test]
fn invalid_size_fails() {
    dupfind()
        .args(["-m", "huge"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("invalid size"));
}
