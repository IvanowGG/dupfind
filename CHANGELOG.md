# Changelog

All notable changes to this project are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [1.1.0] - 2026-12-01

### Added

- Progress bar on stderr while hashing (files for the partial stage, bytes for full BLAKE3), hidden when
  stderr is not a terminal or with `--no-progress`.

## [1.0.0] - 2026-12-01

### Added

- Duplicate detection pipeline: size, partial (head + tail) BLAKE3 hash, full BLAKE3 hash, hashing in parallel.
- Colored report sorted by wasted space, size, copy count or path; `--top N`.
- JSON report on stdout (`--json`) or to a file (`--output`).
- `--hardlink` and `--delete-interactive` actions, dry run unless `--apply` is given;
  files are re-hashed before every change and hard links are created atomically.
- Keep strategies `first`, `oldest`, `newest`, `shortest`.
- Filters: `--min-size`, `--max-size`, `--exclude` globs, `--hidden`, `--follow-links`.
- Release binaries for Linux (gnu, musl), macOS (x86_64, arm64) and Windows.

[Unreleased]: https://github.com/IvanowGG/dupfind/compare/v1.1.0...HEAD
[1.1.0]: https://github.com/IvanowGG/dupfind/compare/v1.0.0...v1.1.0
[1.0.0]: https://github.com/IvanowGG/dupfind/releases/tag/v1.0.0
