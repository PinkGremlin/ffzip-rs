//! ZIP compression and extraction where thread count is not tied to file size.
//!
//! `ffzip-rs` splits large members into independent 1 MiB chunks and batches
//! small files through reusable per-worker encoders. Both paths write ordinary
//! ZIP archives using Store or DEFLATE, with ZIP64 where sizes or offsets need
//! it. Entries stay in input order, so the same input list and level produce
//! identical archive bytes regardless of how many workers are used.
//!
//! # Two calls, explicit knobs
//!
//! Use paths relative to the working directory when archive names should match
//! the paths on disk. Compression levels run from 0 (store only) through 9
//! (smallest output, slowest). A thread count of 0 is treated as 1.
//!
//! ```no_run
//! # fn main() -> Result<(), ffzip_rs::Error> {
//! let threads = 4;
//! ffzip_rs::compress("backup.zip", &["notes.txt", "data.bin"], threads, 6)?;
//! ffzip_rs::extract("backup.zip", "restored", threads)?;
//! # Ok(())
//! # }
//! ```
//!
//! # What lands in the archive
//!
//! Inputs may be files or directories. Directories are walked recursively in
//! sorted order, including empty ones, and entries are written in discovery
//! order. Symlinks and non-regular files are refused. Archive names use forward
//! slashes; backslashes are converted, leading `/` and `./` are stripped, and
//! names containing `..` are rejected.
//!
//! Entries use method 0 when compression does not make them smaller, otherwise
//! method 8 (DEFLATE). Large members are split into 1 MiB chunks separated by a
//! sync-flush boundary, and a local-header extra field records each chunk's
//! compressed length so extraction can inflate chunks in parallel. Other ZIP
//! readers ignore that extra field and read the member as one normal DEFLATE
//! stream.
//!
//! # Extraction rules
//!
//! [`extract`] accepts archives from ffzip-rs and ordinary ZIP writers. Entry
//! names are validated under the canonical output directory before anything is
//! written. Output files are staged in the destination directory and moved into
//! place only after size and CRC checks, and symlinks are refused in both the
//! archive and the output tree. Separate small DEFLATE entries and large members
//! carrying ffzip's chunk table are inflated in parallel; other entries stream
//! through fixed-size buffers.
//!
//! Unencrypted ZIP and ZIP64 are supported. Unsupported compression methods,
//! encrypted members, and multi-disk archives return an error.
//!
//! # Internals, benchmark, and project links
//!
//! The [`how_it_works`] module walks through the matcher, block planner, chunk
//! table, worker buffering, and extraction path. The README carries the current
//! benchmark table and build notes.
//!
//! - [Project README](https://github.com/PinkGremlin/ffzip-rs#readme)
//! - [Benchmark report](https://github.com/PinkGremlin/ffzip-rs/blob/master/tests/benchmark-report.md)
//! - [ffzip-tools command line](https://github.com/PinkGremlin/ffzip-tools)
//!
//! [how_it_works]: crate::how_it_works

pub mod how_it_works;

mod codec;
mod handlers;

use std::fmt;
use std::path::Path;

use handlers::handler::{handle_compress, handle_extract};

/// An archive, path, or I/O error.
#[derive(Debug)]
pub struct Error(String);

impl fmt::Display for Error {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		f.write_str(&self.0)
	}
}

impl std::error::Error for Error {}

/// Create a ZIP archive from files and directories.
///
/// Paths must be valid UTF-8. Directories are added recursively in sorted order,
/// including empty ones, and entries are written in that discovery order. Symlinks,
/// non-regular inputs, and unsafe archive names are rejected. Passing the
/// destination archive among the inputs returns an error.
///
/// `threads` may be 0, which behaves like 1. `level` must be in `0..=9`; level 0
/// stores entries without compression. An existing archive at `archive` is
/// replaced on success.
///
/// # Errors
///
/// Returns an error for an invalid level, empty input list, non-UTF-8 path,
/// unsafe entry name, or an I/O or compression failure.
pub fn compress(
	archive: impl AsRef<Path>,
	files: &[impl AsRef<Path>],
	threads: usize,
	level: u32,
) -> Result<(), Error> {
	if level > 9 {
		return Err(Error("compression level must be 0..=9".into()));
	}
	if files.is_empty() {
		return Err(Error("no input files".into()));
	}
	let files = files.iter()
		.map(|file| path_str(file.as_ref()).map(str::to_owned))
		.collect::<Result<Vec<_>, _>>()?;
	handle_compress(path_str(archive.as_ref())?, &files, threads.max(1), level).map_err(Error)
}

/// Extract a ZIP archive into a directory, creating the output directory if needed.
///
/// Entry names are validated under the canonical output directory. Output files
/// are written to temporary files beside their destinations and moved into place
/// after size and CRC checks; symlinks are refused. Separate small DEFLATE
/// entries and large members carrying ffzip's chunk table are inflated in
/// parallel. If extraction fails partway through, files already moved into place
/// are not rolled back.
///
/// `threads` may be 0, which behaves like 1.
///
/// # Errors
///
/// Returns an error for a malformed or unsupported archive, an unsafe entry
/// path, a size or CRC mismatch, or an I/O failure.
pub fn extract(
	archive: impl AsRef<Path>,
	outdir: impl AsRef<Path>,
	threads: usize,
) -> Result<(), Error> {
	handle_extract(path_str(archive.as_ref())?, path_str(outdir.as_ref())?, threads.max(1))
		.map_err(Error)
}

fn path_str(path: &Path) -> Result<&str, Error> {
	path.to_str().ok_or_else(|| Error(format!("path is not UTF-8: {}", path.display())))
}