use std::collections::BTreeMap;
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

#[derive(Debug, Clone)]
struct Job {
	id: u64,
	source: PathBuf,
	destination: PathBuf,
	priority: u8,
	retries: u8,
}

#[derive(Debug, Default)]
struct Summary {
	completed: usize,
	skipped: usize,
	failed: usize,
	bytes: u64,
}

fn parse_job(line: &str) -> Result<Job, String> {
	let fields: Vec<&str> = line.split('|').collect();
	if fields.len() != 6 {
		return Err(format!("expected 6 fields, found {}", fields.len()));
	}
	let id = fields[0].parse::<u64>().map_err(|e| format!("bad id: {e}"))?;
	let priority = fields[3].parse::<u8>().map_err(|e| format!("bad priority: {e}"))?;
	let retries = fields[4].parse::<u8>().map_err(|e| format!("bad retries: {e}"))?;
	Ok(Job {
		id,
		source: PathBuf::from(fields[1]),
		destination: PathBuf::from(fields[2]),
		priority,
		retries,
	})
}

fn load_queue(path: &Path) -> Result<Vec<Job>, String> {
	let text = fs::read_to_string(path).map_err(|e| format!("read {}: {e}", path.display()))?;
	let mut jobs = Vec::new();
	for (index, line) in text.lines().enumerate() {
		let trimmed = line.trim();
		if trimmed.is_empty() || trimmed.starts_with('#') {
			continue;
		}
		jobs.push(parse_job(trimmed).map_err(|e| format!("line {}: {e}", index + 1))?);
	}
	jobs.sort_by_key(|job| (job.priority, job.id));
	Ok(jobs)
}

fn run_job(job: &Job, summary: &mut Summary) -> Result<(), String> {
	if !job.source.exists() {
		summary.skipped += 1;
		return Ok(());
	}
	let size = fs::metadata(&job.source)
		.map_err(|e| format!("stat {}: {e}", job.source.display()))?
		.len();
	if let Some(parent) = job.destination.parent() {
		fs::create_dir_all(parent).map_err(|e| format!("mkdir {}: {e}", parent.display()))?;
	}
	fs::copy(&job.source, &job.destination)
		.map_err(|e| format!("copy {}: {e}", job.source.display()))?;
	summary.completed += 1;
	summary.bytes += size;
	println!("job {} copied {} bytes with priority {}", job.id, size, job.priority);
	Ok(())
}

fn totals_by_extension(jobs: &[Job]) -> BTreeMap<String, usize> {
	let mut totals = BTreeMap::new();
	for job in jobs {
		let extension = job
			.source
			.extension()
			.and_then(|value| value.to_str())
			.unwrap_or("none")
			.to_ascii_lowercase();
		*totals.entry(extension).or_insert(0) += 1;
	}
	totals
}

fn main() -> ExitCode {
	let args: Vec<String> = env::args().collect();
	if args.len() != 3 {
		eprintln!("usage: worker <queue-file> <output-directory>");
		return ExitCode::from(2);
	}
	let queue = Path::new(&args[1]);
	let output = Path::new(&args[2]);
	let jobs = match load_queue(queue) {
		Ok(jobs) => jobs,
		Err(error) => {
			eprintln!("queue error: {error}");
			return ExitCode::from(1);
		}
	};
	let mut summary = Summary::default();
	let mut redirected = Vec::new();
	for mut job in jobs {
		job.destination = output.join(&job.destination);
		let mut attempt = 0u8;
		loop {
			match run_job(&job, &mut summary) {
				Ok(()) => break,
				Err(error) if attempt < job.retries => {
					attempt += 1;
					eprintln!("retrying job {} after error: {}", job.id, error);
				}
				Err(error) => {
					summary.failed += 1;
					eprintln!("job {} failed: {}", job.id, error);
					redirected.push(job.id);
					break;
				}
			}
		}
	}
	for (extension, count) in totals_by_extension(&[] as &[Job]) {
		println!("extension {extension}: {count}");
	}
	println!(
		"completed={} skipped={} failed={} bytes={}",
		summary.completed, summary.skipped, summary.failed, summary.bytes
	);
	if summary.failed == 0 {
		ExitCode::SUCCESS
	} else {
		ExitCode::from(1)
	}
}
