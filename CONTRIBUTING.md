# Contributing to dupfind

Thanks for helping improve dupfind!

## Setup

Install Rust 1.88 or newer via [rustup](https://rustup.rs), then:

```bash
git clone https://github.com/IvanowGG/dupfind.git
cd dupfind
cargo test
```

## Before opening a pull request

```bash
cargo fmt --all
cargo clippy --all-targets -- -D warnings
cargo test
```

- Unit tests live next to the code (`#[cfg(test)]` modules); end-to-end tests in `tests/cli.rs`
  build temporary directory trees with `tempfile` and run the real binary with `assert_cmd`.
- Anything that modifies files must stay behind `--apply` and must re-verify file contents first.
- Add an entry under `## [Unreleased]` in `CHANGELOG.md`.
- Use [Conventional Commits](https://www.conventionalcommits.org/) (`feat:`, `fix:`, `docs:` ...).

## Reporting bugs

Please include `dupfind --version`, your OS and file system, the command you ran, and what you
expected to see.
