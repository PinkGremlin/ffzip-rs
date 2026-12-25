use std::env;
use std::fs::{self, File};
use std::io::{self, BufWriter, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use flate2::Compression;
use flate2::write::DeflateEncoder;

const FIXTURE_DIR: &str = "tests/benchmark-data";
const REPORT_PATH: &str = "tests/benchmark-report.md";
const LEVEL: u32 = 6;
const RUNS: usize = 5;
const WARMUPS: usize = 1;
const LARGE_FILE_BYTES: usize = 4 * 1024 * 1024;
const LARGE_VARIANTS: usize = 2;

#[derive(Debug)]
struct FixtureEntry {
	path: PathBuf,
	arcname: String,
	is_dir: bool,
	size: u64,
}

#[derive(Debug)]
struct Sample {
	label: String,
	version: String,
	workers: String,
	size: u64,
	median: Duration,
	min: Duration,
	max: Duration,
}

#[derive(Debug)]
struct ZipEntry {
	name: String,
	method: u16,
	crc: u32,
	comp_size: u32,
	uncomp_size: u32,
	offset: u32,
}

fn main_cwd() -> Result<(), String> {
	let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
	env::set_current_dir(manifest).map_err(|e| format!("set cwd: {e}"))
}

fn collect_fixtures(dir: &Path, arcname: &str, out: &mut Vec<FixtureEntry>) -> Result<(), String> {
	let meta = fs::metadata(dir).map_err(|e| format!("stat {}: {e}", dir.display()))?;
	if !meta.is_dir() {
		return Err(format!("not a directory: {}", dir.display()));
	}
	out.push(FixtureEntry {
		path: dir.to_path_buf(),
		arcname: format!("{arcname}/"),
		is_dir: true,
		size: 0,
	});
	let mut children = fs::read_dir(dir)
		.map_err(|e| format!("read_dir {}: {e}", dir.display()))?
		.map(|entry| entry.map(|e| e.path()))
		.collect::<Result<Vec<_>, _>>()
		.map_err(|e| format!("read_dir {}: {e}", dir.display()))?;
	children.sort();
	for child in children {
		let name = child
			.file_name()
			.and_then(|n| n.to_str())
			.ok_or_else(|| format!("non-UTF-8 fixture path: {}", child.display()))?;
		let child_arc = format!("{arcname}/{name}");
		let meta = fs::metadata(&child).map_err(|e| format!("stat {}: {e}", child.display()))?;
		if meta.is_dir() {
			collect_fixtures(&child, &child_arc, out)?;
		} else if meta.is_file() {
			out.push(FixtureEntry {
				path: child,
				arcname: child_arc,
				is_dir: false,
				size: meta.len(),
			});
		} else {
			return Err(format!("unsupported fixture entry: {}", child.display()));
		}
	}
	Ok(())
}

fn fixtures() -> Result<Vec<FixtureEntry>, String> {
	let mut entries = Vec::new();
	collect_fixtures(Path::new(FIXTURE_DIR), FIXTURE_DIR, &mut entries)?;
	if entries.iter().all(|entry| entry.is_dir) {
		return Err("benchmark fixture directory contains no files".to_string());
	}
	Ok(entries)
}

fn remove_file(path: &Path) -> Result<(), String> {
	match fs::remove_file(path) {
		Ok(()) => Ok(()),
		Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
		Err(e) => Err(format!("remove {}: {e}", path.display())),
	}
}

fn measure<F>(label: &str, version: &str, workers: &str, archive: &Path, run: F) -> Result<Sample, String>
where
	F: Fn(&Path) -> Result<(), String>,
{
	for _ in 0..WARMUPS {
		remove_file(archive)?;
		run(archive)?;
	}
	let mut times = Vec::with_capacity(RUNS);
	let mut sizes = Vec::with_capacity(RUNS);
	for _ in 0..RUNS {
		remove_file(archive)?;
		let started = Instant::now();
		run(archive)?;
		times.push(started.elapsed());
		sizes.push(
			fs::metadata(archive)
				.map_err(|e| format!("stat benchmark archive: {e}"))?
				.len(),
		);
	}
	if sizes.windows(2).any(|pair| pair[0] != pair[1]) {
		return Err(format!("{label} produced different archive sizes across runs: {sizes:?}"));
	}
	let mut sorted = times.clone();
	sorted.sort();
	Ok(Sample {
		label: label.to_string(),
		version: version.to_string(),
		workers: workers.to_string(),
		size: sizes[0],
		median: sorted[sorted.len() / 2],
		min: sorted[0],
		max: *sorted.last().unwrap(),
	})
}

fn run_ffzip(archive: &Path, threads: usize) -> Result<(), String> {
	ffzip_rs::compress(archive, &[Path::new("benchmark-data")], threads, LEVEL)
		.map_err(|e| format!("ffzip compression failed: {e}"))
}

fn seven_zip_version() -> Option<String> {
	let output = Command::new("7z").arg("i").output().ok()?;
	if !output.status.success() {
		return None;
	}
	let text = String::from_utf8_lossy(&output.stdout);
	text
		.lines()
		.map(str::trim)
		.find(|line| !line.is_empty())
		.map(str::to_string)
}

fn zip_version() -> Option<String> {
	let output = Command::new("zip").arg("-v").output().ok()?;
	if !output.status.success() {
		return None;
	}
	let text = String::from_utf8_lossy(&output.stdout);
	text
		.lines()
		.map(str::trim)
		.find(|line| line.contains("Zip "))
		.map(str::to_string)
}
fn lock_version(package: &str) -> Option<String> {
	let lock = fs::read_to_string(
		Path::new(env!("CARGO_MANIFEST_DIR")).join("Cargo.lock"),
	)
	.ok()?;
	for block in lock.split("[[package]]").skip(1) {
		let mut name = None;
		let mut version = None;
		for line in block.lines().map(str::trim) {
			if let Some(value) = line.strip_prefix("name = ") {
				name = Some(value.trim_matches('"'));
			} else if let Some(value) = line.strip_prefix("version = ") {
				version = Some(value.trim_matches('"'));
			}
		}
		if name == Some(package) {
			return version.map(str::to_string);
		}
	}
	None
}


fn put_u16(out: &mut impl Write, value: u16) -> io::Result<()> {
	out.write_all(&value.to_le_bytes())
}

fn put_u32(out: &mut impl Write, value: u32) -> io::Result<()> {
	out.write_all(&value.to_le_bytes())
}

fn deflate_zlib_rs(data: &[u8]) -> Result<Vec<u8>, String> {
	let mut encoder = DeflateEncoder::new(Vec::new(), Compression::new(LEVEL));
	encoder
		.write_all(data)
		.map_err(|e| format!("zlib-rs write: {e}"))?;
	encoder.finish().map_err(|e| format!("zlib-rs finish: {e}"))
}

fn compress_zlib_rs(archive: &Path, entries: &[FixtureEntry]) -> Result<(), String> {
	let file = File::create(archive).map_err(|e| format!("create {}: {e}", archive.display()))?;
	let mut out = BufWriter::new(file);
	let mut central = Vec::with_capacity(entries.len());
	let mut offset = 0u64;
	for entry in entries {
		let (method, crc, payload, uncomp_size) = if entry.is_dir {
			(0u16, 0u32, Vec::new(), 0u64)
		} else {
			let data = fs::read(&entry.path)
				.map_err(|e| format!("read {}: {e}", entry.path.display()))?;
			let crc = crc32fast::hash(&data);
			let compressed = deflate_zlib_rs(&data)?;
			if compressed.len() >= data.len() || data.is_empty() {
				(0u16, crc, data, entry.size)
			} else {
				(8u16, crc, compressed, entry.size)
			}
		};
		let name = entry.arcname.as_bytes();
		let name_len = u16::try_from(name.len()).map_err(|_| "fixture name too long".to_string())?;
		put_u32(&mut out, 0x0403_4b50).map_err(|e| e.to_string())?;
		put_u16(&mut out, 20).map_err(|e| e.to_string())?;
		put_u16(&mut out, 0).map_err(|e| e.to_string())?;
		put_u16(&mut out, method).map_err(|e| e.to_string())?;
		put_u16(&mut out, 0).map_err(|e| e.to_string())?;
		put_u16(&mut out, 0).map_err(|e| e.to_string())?;
		put_u32(&mut out, crc).map_err(|e| e.to_string())?;
		put_u32(&mut out, payload.len() as u32).map_err(|e| e.to_string())?;
		put_u32(&mut out, uncomp_size as u32).map_err(|e| e.to_string())?;
		put_u16(&mut out, name_len).map_err(|e| e.to_string())?;
		put_u16(&mut out, 0).map_err(|e| e.to_string())?;
		out.write_all(name).map_err(|e| e.to_string())?;
		out.write_all(&payload).map_err(|e| e.to_string())?;
		central.push(ZipEntry {
			name: entry.arcname.clone(),
			method,
			crc,
			comp_size: payload.len() as u32,
			uncomp_size: uncomp_size as u32,
			offset: offset as u32,
		});
		offset += 30 + name.len() as u64 + payload.len() as u64;
	}
	let cd_start = offset;
	let mut cd_size = 0u64;
	for entry in &central {
		let name = entry.name.as_bytes();
		let name_len = name.len() as u16;
		put_u32(&mut out, 0x0201_4b50).map_err(|e| e.to_string())?;
		put_u16(&mut out, 20).map_err(|e| e.to_string())?;
		put_u16(&mut out, 20).map_err(|e| e.to_string())?;
		put_u16(&mut out, 0).map_err(|e| e.to_string())?;
		put_u16(&mut out, entry.method).map_err(|e| e.to_string())?;
		put_u16(&mut out, 0).map_err(|e| e.to_string())?;
		put_u16(&mut out, 0).map_err(|e| e.to_string())?;
		put_u32(&mut out, entry.crc).map_err(|e| e.to_string())?;
		put_u32(&mut out, entry.comp_size).map_err(|e| e.to_string())?;
		put_u32(&mut out, entry.uncomp_size).map_err(|e| e.to_string())?;
		put_u16(&mut out, name_len).map_err(|e| e.to_string())?;
		put_u16(&mut out, 0).map_err(|e| e.to_string())?;
		put_u16(&mut out, 0).map_err(|e| e.to_string())?;
		put_u16(&mut out, 0).map_err(|e| e.to_string())?;
		put_u16(&mut out, 0).map_err(|e| e.to_string())?;
		put_u32(&mut out, 0).map_err(|e| e.to_string())?;
		put_u32(&mut out, entry.offset).map_err(|e| e.to_string())?;
		out.write_all(name).map_err(|e| e.to_string())?;
		cd_size += 46 + name.len() as u64;
	}
	put_u32(&mut out, 0x0605_4b50).map_err(|e| e.to_string())?;
	put_u16(&mut out, 0).map_err(|e| e.to_string())?;
	put_u16(&mut out, 0).map_err(|e| e.to_string())?;
	put_u16(&mut out, central.len() as u16).map_err(|e| e.to_string())?;
	put_u16(&mut out, central.len() as u16).map_err(|e| e.to_string())?;
	put_u32(&mut out, cd_size as u32).map_err(|e| e.to_string())?;
	put_u32(&mut out, cd_start as u32).map_err(|e| e.to_string())?;
	put_u16(&mut out, 0).map_err(|e| e.to_string())?;
	out.flush().map_err(|e| format!("flush {}: {e}", archive.display()))
}

struct Lcg(u32);

impl Lcg {
	fn next(&mut self) -> u32 {
		let mut x = self.0;
		x ^= x << 13;
		x ^= x >> 17;
		x ^= x << 5;
		self.0 = x;
		x
	}

	fn fill(&mut self, out: &mut Vec<u8>, len: usize) {
		while out.len() + 4 <= len {
			out.extend_from_slice(&self.next().to_le_bytes());
		}
		while out.len() < len {
			out.push(self.next() as u8);
		}
	}
}

fn make_bundle(
	kind: usize,
	variant: usize,
	sources: &[Vec<u8>],
	size: usize,
) -> Vec<u8> {
	let mut out = Vec::with_capacity(size);
	let mut rng = Lcg(0x9e37_79b9 ^ ((kind as u32) << 16) ^ variant as u32);
	let mut source_idx = (variant * 3 + kind) % sources.len();
	let mut segment = 0usize;
	while out.len() < size {
		match kind {
			0 => {
				out.extend_from_slice(&sources[source_idx % sources.len()]);
				source_idx += 1 + variant;
				let marker = format!(
					"\n# bundle {} segment {} token {:08x}\n",
					variant,
					segment,
					rng.next()
				);
				out.extend_from_slice(marker.as_bytes());
			}
			1 => {
				out.extend_from_slice(&sources[source_idx % sources.len()]);
				source_idx += 1 + variant;
				let target = out.len() + 512;
				rng.fill(&mut out, target);
			}
			_ => rng.fill(&mut out, size),
		}
		segment += 1;
	}
	out.truncate(size);
	out
}

fn stage_corpus(tmp: &Path, base: &[FixtureEntry]) -> Result<Vec<FixtureEntry>, String> {
	let root = tmp.join("benchmark-data");
	let fixtures = root.join("fixtures");
	fs::create_dir_all(&fixtures).map_err(|e| format!("mkdir corpus: {e}"))?;
	for entry in base {
		let rel = entry
			.arcname
			.strip_prefix("tests/benchmark-data/")
			.unwrap_or("");
		if rel.is_empty() {
			continue;
		}
		let dst = fixtures.join(rel.trim_end_matches('/'));
		if entry.is_dir {
			fs::create_dir_all(&dst).map_err(|e| format!("mkdir {}: {e}", dst.display()))?;
		} else {
			if let Some(parent) = dst.parent() {
				fs::create_dir_all(parent)
					.map_err(|e| format!("mkdir {}: {e}", parent.display()))?;
			}
			fs::copy(&entry.path, &dst)
				.map_err(|e| format!("copy fixture to {}: {e}", dst.display()))?;
		}
	}
	let sources = base
		.iter()
		.filter(|entry| !entry.is_dir && entry.size > 0)
		.map(|entry| fs::read(&entry.path).map_err(|e| format!("read {}: {e}", entry.path.display())))
		.collect::<Result<Vec<_>, _>>()?;
	if sources.is_empty() {
		return Err("no non-empty fixture files".to_string());
	}
	let kinds = ["text", "mixed", "noise"];
	for (kind, name) in kinds.iter().enumerate() {
		let dir = root.join("large").join(name);
		fs::create_dir_all(&dir).map_err(|e| format!("mkdir {}: {e}", dir.display()))?;
		for variant in 0..LARGE_VARIANTS {
			let data = make_bundle(kind, variant, &sources, LARGE_FILE_BYTES);
			let path = dir.join(format!("bundle-{variant:02}.dat"));
			fs::write(&path, data).map_err(|e| format!("write {}: {e}", path.display()))?;
		}
	}
	env::set_current_dir(tmp).map_err(|e| format!("set staging cwd: {e}"))?;
	let mut entries = Vec::new();
	collect_fixtures(Path::new("benchmark-data"), "benchmark-data", &mut entries)?;
	Ok(entries)
}

fn validate_archive(archive: &Path, entries: &[FixtureEntry]) -> Result<(), String> {
	let tmp = tempfile::tempdir().map_err(|e| format!("tempdir: {e}"))?;
	ffzip_rs::extract(archive, tmp.path(), 2)
		.map_err(|e| format!("extract {} with ffzip: {e}", archive.display()))?;
	for entry in entries {
		if entry.is_dir {
			continue;
		}
		let extracted = tmp.path().join(&entry.arcname);
		let expected = fs::read(&entry.path).map_err(|e| format!("read fixture: {e}"))?;
		let actual = fs::read(&extracted)
			.map_err(|e| format!("read extracted {}: {e}", extracted.display()))?;
		if actual != expected {
			return Err(format!("round-trip mismatch for {}", entry.arcname));
		}
	}
	Ok(())
}

fn generated_at() -> String {
	let secs = SystemTime::now()
		.duration_since(UNIX_EPOCH)
		.map(|d| d.as_secs())
		.unwrap_or(0);
	format!("Unix time {secs}")
}

fn fmt_ratio(size: u64, input: u64) -> String {
	format!("{:.1}%", size as f64 * 100.0 / input as f64)
}

fn fmt_time(d: Duration) -> String {
	format!("{:.2}", d.as_secs_f64() * 1000.0)
}

fn fmt_mib_s(input: u64, d: Duration) -> String {
	let secs = d.as_secs_f64();
	if secs <= 0.0 {
		return "n/a".to_string();
	}
	format!("{:.1}", input as f64 / (1024.0 * 1024.0) / secs)
}

fn md_escape(text: &str) -> String {
	text.replace('|', "\\|").replace('\n', " ")
}

fn write_report(
	base_entries: &[FixtureEntry],
	entries: &[FixtureEntry],
	samples: &[Sample],
	uncompressed: u64,
	missing: &[String],
	runs: usize,
	threads: usize,
	report_path: &Path,
) -> Result<(), String> {
	let mut report = String::new();
	report.push_str("# ffzip-rs compression benchmark\n\n");
	report.push_str(&format!("Generated: {}\n\n", generated_at()));
	report.push_str("Command: `cargo test --release --test benchmark -- --ignored --nocapture`\n\n");
	report.push_str(&format!(
		"Environment: {} {}, {} logical CPUs, compression level {}, {} warm-up run and {} measured runs (median).\n\n",
		env::consts::OS,
		env::consts::ARCH,
		std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1),
		LEVEL,
		WARMUPS,
		runs
	));
	report.push_str("## Dataset\n\n");
	report.push_str(&format!(
		"Fixture root: `{FIXTURE_DIR}`: {} files, {} directories, {} bytes ({:.1} KiB) uncompressed.\n\n",
		base_entries.iter().filter(|e| !e.is_dir).count(),
		base_entries.iter().filter(|e| e.is_dir).count(),
		base_entries.iter().map(|e| e.size).sum::<u64>(),
		base_entries.iter().map(|e| e.size).sum::<u64>() as f64 / 1024.0
	));
	report.push_str(&format!(
		"Benchmark corpus: committed fixture tree plus {} files at {:.0} MiB each for each of text, mixed, and deterministic pseudo-random data staged in a temporary directory: {} files, {} directories, {} bytes ({:.1} MiB) uncompressed.\n\n",
		LARGE_VARIANTS, LARGE_FILE_BYTES as f64 / (1024.0 * 1024.0),
		entries.iter().filter(|e| !e.is_dir).count(),
		entries.iter().filter(|e| e.is_dir).count(),
		uncompressed,
		uncompressed as f64 / (1024.0 * 1024.0)
	));
	report.push_str("| Fixture path | Kind | Bytes |\n|---|---:|---:|\n");
	for entry in base_entries {
		let kind = if entry.is_dir { "directory" } else { "file" };
		report.push_str(&format!(
			"| `{}` | {} | {} |\n",
			md_escape(&entry.arcname),
			kind,
			if entry.is_dir { "-".to_string() } else { entry.size.to_string() }
		));
	}
	report.push_str("\n## Results\n\n");
	report.push_str("All archive sizes include ZIP headers and central-directory metadata. ffzip-rs uses the requested worker count; 7z uses its default ZIP threading; Info-ZIP `zip` is single-threaded; the zlib-rs comparison writes an equivalent ZIP container in this test using `flate2` with the `zlib-rs` backend.\n\n");
	let best_size = samples.iter().map(|s| s.size).min().unwrap_or(0);
	let best_time = samples.iter().map(|s| s.median).min().unwrap_or_default();
	report.push_str("| Compressor | Version | Workers | Archive bytes | Ratio | Median ms | Min-max ms | MiB/s | Size vs best | Time vs fastest |\n");
	report.push_str("|---|---|---:|---:|---:|---:|---:|---:|---:|---:|\n");
	for sample in samples {
		let size_vs = if sample.size == best_size {
			"best".to_string()
		} else {
			format!("+{} B", sample.size - best_size)
		};
		let time_vs = if sample.median == best_time {
			"fastest".to_string()
		} else {
			format!("{:.2}x", sample.median.as_secs_f64() / best_time.as_secs_f64())
		};
		report.push_str(&format!(
			"| {} | {} | {} | {} | {} | {} | {}-{} | {} | {} | {} |\n",
			sample.label,
			md_escape(&sample.version),
			sample.workers,
			sample.size,
			fmt_ratio(sample.size, uncompressed),
			fmt_time(sample.median),
			fmt_time(sample.min),
			fmt_time(sample.max),
			fmt_mib_s(uncompressed, sample.median),
			size_vs,
			time_vs
		));
	}
	report.push_str("\n## Notes\n\n");
	report.push_str(&format!(
		"- ffzip-rs was measured at worker counts shown in the table; parallel run requested {threads} worker(s).\n"
	));
	report.push_str(&format!("- 7z command: `7z a -tzip -mx={LEVEL} -bso0 -bsp0 <archive> benchmark-data`.\n"));
	report.push_str(&format!("- Info-ZIP command: `zip -q -r -{LEVEL} <archive> benchmark-data`.\n"));
	report.push_str(&format!("- zlib-rs uses `flate2` {} with `zlib-rs` {}; archive output is verified by extracting it with ffzip-rs.\n", lock_version("flate2").unwrap_or_else(|| "unknown".to_string()), lock_version("zlib-rs").unwrap_or_else(|| "unknown".to_string())));
	report.push_str("- Archive output from ffzip-rs and zlib-rs is round-trip checked against every fixture file; CLI archive output is validated by the tools themselves.\n");
	if !missing.is_empty() {
		report.push_str(&format!("- Skipped unavailable tools: {}.\n", missing.join(", ")));
	}
	fs::write(report_path, report).map_err(|e| format!("write {}: {e}", report_path.display()))
}

#[test]
#[ignore = "run with: cargo test --release --test benchmark -- --ignored --nocapture"]
fn benchmark_compression() {
	main_cwd().unwrap();
	let manifest = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
	let base_entries = fixtures().unwrap();
	let tmp = tempfile::tempdir().unwrap();
	let entries = stage_corpus(tmp.path(), &base_entries).unwrap();
	let uncompressed: u64 = entries.iter().filter(|e| !e.is_dir).map(|e| e.size).sum();
	let report_path = manifest.join(REPORT_PATH);
	let threads = env::var("FFZIP_BENCH_THREADS")
		.ok()
		.and_then(|value| value.parse::<usize>().ok())
		.filter(|&n| n > 0)
		.unwrap_or_else(|| std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1));
	let mut samples = Vec::new();
	let mut missing = Vec::new();
	let ffzip_version = env!("CARGO_PKG_VERSION");

	samples.push(
		measure(
			"ffzip-rs",
			ffzip_version,
			"1",
			&tmp.path().join("ffzip-1.zip"),
			|archive| run_ffzip(archive, 1),
		)
		.unwrap(),
	);
	samples.push(
		measure(
			"ffzip-rs",
			ffzip_version,
			&threads.to_string(),
			&tmp.path().join("ffzip-parallel.zip"),
			|archive| run_ffzip(archive, threads),
		)
		.unwrap(),
	);
	validate_archive(&tmp.path().join("ffzip-1.zip"), &entries).unwrap();
	validate_archive(&tmp.path().join("ffzip-parallel.zip"), &entries).unwrap();

	if let Some(version) = seven_zip_version() {
		let archive = tmp.path().join("7zip.zip");
		let level_arg = format!("-mx={LEVEL}");
		let options = ["a", "-tzip", "-y", &level_arg, "-bso0", "-bsp0"];
		samples.push(
			measure("7z", &version, "auto", &archive, |archive| {
				let output = Command::new("7z")
					.args(options)
					.arg(archive)
					.arg("benchmark-data")
					.output()
					.map_err(|e| format!("run 7z: {e}"))?;
				if output.status.success() {
					Ok(())
				} else {
					Err(format!(
						"7z failed: {}{}",
						String::from_utf8_lossy(&output.stdout),
						String::from_utf8_lossy(&output.stderr)
					))
				}
			})
			.unwrap(),
		);
	} else {
		missing.push("7z".to_string());
	}

	if let Some(version) = zip_version() {
		let archive = tmp.path().join("infozip.zip");
		let level_arg = format!("-{LEVEL}");
		samples.push(
			measure("zip", &version, "1", &archive, |archive| {
				let output = Command::new("zip")
					.args(["-q", "-r", &level_arg])
					.arg(archive)
					.arg("benchmark-data")
					.output()
					.map_err(|e| format!("run zip: {e}"))?;
				if output.status.success() {
					Ok(())
				} else {
					Err(format!(
						"zip failed: {}{}",
						String::from_utf8_lossy(&output.stdout),
						String::from_utf8_lossy(&output.stderr)
					))
				}
			})
			.unwrap(),
		);
	} else {
		missing.push("zip".to_string());
	}

	samples.push(
		measure(
			"zlib-rs (flate2)",
			&format!("flate2 {} (zlib-rs {})", lock_version("flate2").unwrap_or_else(|| "unknown".to_string()), lock_version("zlib-rs").unwrap_or_else(|| "unknown".to_string())),
			"1",
			&tmp.path().join("zlib-rs.zip"),
			|archive| compress_zlib_rs(archive, &entries),
		)
		.unwrap(),
	);
	validate_archive(&tmp.path().join("zlib-rs.zip"), &entries).unwrap();

	write_report(
		&base_entries,
		&entries,
		&samples,
		uncompressed,
		&missing,
		RUNS,
		threads,
		&report_path,
	)
	.unwrap();
	println!("wrote {}", report_path.display());
}
