<div align="center">

# 🔍 dupfind

**Find duplicate files fast (size → partial hash → full BLAKE3) and reclaim space safely.**

[![CI](https://github.com/IvanowGG/dupfind/actions/workflows/ci.yml/badge.svg)](https://github.com/IvanowGG/dupfind/actions/workflows/ci.yml)
[![Release](https://img.shields.io/github/v/release/IvanowGG/dupfind)](https://github.com/IvanowGG/dupfind/releases)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)
![Rust](https://img.shields.io/badge/rust-1.88%2B-orange?logo=rust)

<img src="docs/screenshots/report.png" alt="dupfind listing duplicate groups sorted by wasted space" width="680">

</div>

## Features

- **Three-stage pipeline** so most files are never read completely:
  1. group by size, 2. hash the first and last 16 KiB, 3. full **BLAKE3** hash only for files that still collide
- **Parallel hashing** with [rayon](https://github.com/rayon-rs/rayon) (`-j N` to limit threads) and a progress bar for big trees
- **Groups sorted by wasted space** (or size, copy count, path) with human-readable sizes and a colored tree
- **Safe by default**: every action is a dry run until you add `--apply`
  - `--delete-interactive` asks which copy to keep in each group and deletes the others
  - `--hardlink` replaces copies with hard links to the kept file (atomic: temporary link + rename)
  - every file is **re-hashed right before it is touched**; files changed since the scan are skipped
- **Keep strategies**: `--keep first | oldest | newest | shortest`
- **JSON report** to stdout (`--json`) or to a file (`-o report.json`) next to the text report
- **Filters**: `--min-size` / `--max-size` (`4K`, `1.5M`, `2G`), `--exclude` globs, `--hidden`, `--follow-links`
- Overlapping paths are counted once; on Unix, files that are already hard links of each other are not reported as waste
- Colors respect `NO_COLOR` and `--color auto|always|never`; single static binary for Windows, Linux and macOS

## Quick start

```bash
cargo install --git https://github.com/IvanowGG/dupfind
dupfind ~/Pictures ~/Backup
dupfind ~/Pictures ~/Backup --hardlink --apply
```

## Installation

**Release binary**: download the archive for your platform from the
[releases page](https://github.com/IvanowGG/dupfind/releases) (`x86_64-unknown-linux-gnu`,
`x86_64-unknown-linux-musl`, `x86_64-apple-darwin`, `aarch64-apple-darwin`, `x86_64-pc-windows-msvc`),
extract it and put `dupfind` on your `PATH`:

```bash
curl -LO https://github.com/IvanowGG/dupfind/releases/download/v1.1.0/dupfind-v1.1.0-x86_64-unknown-linux-musl.tar.gz
tar xzf dupfind-v1.1.0-x86_64-unknown-linux-musl.tar.gz
sudo mv dupfind-v1.1.0-x86_64-unknown-linux-musl/dupfind /usr/local/bin/
```

On Windows, unzip `dupfind-v1.1.0-x86_64-pc-windows-msvc.zip` and add the folder to `PATH`.
Each release also has a `SHA256SUMS.txt`.

**With cargo** (Rust 1.88+):

```bash
cargo install --git https://github.com/IvanowGG/dupfind
```

**From source**:

```bash
git clone https://github.com/IvanowGG/dupfind.git
cd dupfind
cargo build --release   # binary in target/release/dupfind
```

## Usage

```text
dupfind [OPTIONS] [PATHS]...
```

```bash
dupfind ~/Pictures                              # report duplicate groups, biggest waste first
dupfind . -m 1M -e node_modules -e '*.tmp'      # only files >= 1 MiB, skip some paths
dupfind ~/Downloads --json > dups.json          # machine-readable report
dupfind . --hardlink                            # preview replacing copies with hard links
dupfind . --hardlink --keep oldest --apply      # ...and really do it
dupfind . --delete-interactive --apply          # choose which copy to keep, delete the rest
```

### Interactive delete

Each group lists its files; the default keeper (from `--keep`) is marked with `*`.
Type a number to keep that file, press Enter for the default, `s` to skip the group or `q` to stop.
Without `--apply` it only reports what it would delete.

<img src="docs/screenshots/interactive.png" alt="Interactive delete dry run" width="620">

### Exit codes

| Code | Meaning |
|------|---------|
| `0`  | Success (duplicates or not) |
| `1`  | An action skipped files (changed since the scan, permission denied, ...) |
| `2`  | Invalid arguments or a path that does not exist |

## Options

| Option | Default | Description |
|--------|---------|-------------|
| `-m, --min-size <SIZE>` | `1` | Ignore smaller files (`0` includes empty files) |
| `-M, --max-size <SIZE>` | – | Ignore larger files |
| `-e, --exclude <GLOB>` | – | Skip files/directories whose name or relative path matches; repeatable |
| `-H, --hidden` | off | Include names starting with `.` |
| `-L, --follow-links` | off | Follow symbolic links |
| `-s, --sort <KEY>` | `wasted` | `wasted`, `size`, `count`, `path` |
| `-n, --top <N>` | all | Show only the first N groups in the text report |
| `--json` | off | Print a JSON report instead of text |
| `-o, --output <FILE>` | – | Also write the JSON report to a file |
| `--delete-interactive` | off | Choose a keeper per group and delete the other copies |
| `--hardlink` | off | Replace copies with hard links to the keeper |
| `-k, --keep <WHICH>` | `first` | `first`, `oldest`, `newest`, `shortest` |
| `--apply` | off | Actually perform the action (otherwise a dry run) |
| `-j, --threads <N>` | all cores | Hashing threads |
| `--color <WHEN>` | `auto` | `auto`, `always`, `never` (`NO_COLOR` is respected) |
| `--no-progress` | off | Hide the progress bar (it is never shown when stderr is not a terminal) |

## Screenshots

| Report | Hard-link dry run |
|--------|-------------------|
| <img src="docs/screenshots/report.png" width="400"> | <img src="docs/screenshots/hardlink.png" width="400"> |
| **Interactive delete** | **JSON report** |
| <img src="docs/screenshots/interactive.png" width="400"> | <img src="docs/screenshots/json.png" width="400"> |

## How it works

```
walk (walkdir + globset filters)
  └─ group by size                 → drop unique sizes
      └─ partial BLAKE3 (head+tail) → drop unique partial hashes   (rayon, parallel)
          └─ full BLAKE3            → groups of identical files     (rayon, parallel)
              └─ report / JSON / hardlink / interactive delete (re-verified before each change)
```

Files up to 32 KiB are read completely by the partial stage, so they are never read twice.

```
src/
├── main.rs      # entry point, error printing, exit codes
├── cli.rs       # clap definition and the run() flow
├── scan.rs      # directory walk, filters, hard-link detection
├── dedupe.rs    # size → partial hash → full hash pipeline
├── actions.rs   # keep strategies, hard-linking, interactive delete
├── report.rs    # sorting, text report, JSON
├── units.rs     # size parsing/formatting
└── error.rs     # typed errors (thiserror)
tests/cli.rs     # end-to-end tests with assert_cmd + tempfile
```

## Development

```bash
cargo fmt --all --check
cargo clippy --all-targets -- -D warnings
cargo test
```

CI runs these on Linux, Windows and macOS plus an MSRV check (Rust 1.88). Pushing a `v*` tag builds
release binaries for five targets and attaches them to a GitHub Release.

## Roadmap

- [ ] Reflink (copy-on-write clone) action on Btrfs/XFS/APFS
- [ ] Cache of hashes between runs

## License

[MIT](LICENSE) © Ivailo Ivanov
