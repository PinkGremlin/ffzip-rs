//! Read and write ZIP archives with parallel DEFLATE and bounded chunk buffers.
//!
//! # Getting started
//!
//! Use paths relative to the working directory for predictable archive names.
//! Compression levels range from 0 (store) to 9. A thread count of 0 uses one worker.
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
//! # Compatibility
//!
//! This library supports unencrypted ZIP and ZIP64 archives using Store or DEFLATE.
//! It can extract separate small DEFLATE entries in parallel. Parallel extraction
//! within a single large entry requires the chunk index written by ffzip.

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

/// Create a ZIP from files and directories whose paths can be represented as UTF-8.
///
/// Directories are included recursively. An existing archive at the destination is replaced.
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

/// Extract a ZIP into a directory, creating it if needed.
///
/// Each file is checked before it replaces an existing file. If extraction fails
/// partway through, files that were already extracted are not rolled back.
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