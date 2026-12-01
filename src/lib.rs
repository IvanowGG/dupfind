//! dupfind: a fast, safe duplicate file finder.
//!
//! The pipeline narrows candidates in three stages so that most files are never read completely:
//! 1. group files by size,
//! 2. hash the first and last 16 KiB of each same-size file,
//! 3. hash the full contents with BLAKE3 (in parallel) for files that still collide.

pub mod actions;
pub mod cli;
pub mod dedupe;
pub mod error;
pub mod report;
pub mod scan;
pub mod units;
