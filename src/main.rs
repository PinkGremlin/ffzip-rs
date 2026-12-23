mod handlers;

use std::process;

use handlers::handler::{handle_compress, handle_extract};

fn usage(argv0: &str) -> ! {
	eprintln!("usage: {} [-j threads] [-l|--level 0..9] c <archive.zip> <file>...", argv0);
	eprintln!("       {} [-j threads] x <archive.zip> [outdir]", argv0);
	process::exit(2);
}

fn main() {
	let args: Vec<String> = std::env::args().collect();
	let mut nthreads = std::thread::available_parallelism()
		.map(|n| n.get())
		.unwrap_or(1);
	let mut level = None;
	let mut ai = 1;
	while ai < args.len() && args[ai].starts_with('-') {
		let Some(value) = args.get(ai + 1) else {
			usage(&args[0]);
		};
		match args[ai].as_str() {
			"-j" => nthreads = value.parse().unwrap_or_else(|_| usage(&args[0])),
			"-l" | "--level" => match value.parse::<u32>() {
				Ok(n @ 0..=9) => level = Some(n),
				_ => usage(&args[0]),
			},
			_ => usage(&args[0]),
		}
		ai += 2;
	}
	if nthreads < 1 {
		nthreads = 1;
	}
	if args.len() - ai < 2 {
		usage(&args[0]);
	}
	let cmd = &args[ai];
	let archive = &args[ai + 1];
	let result = if cmd == "c" {
		if args.len() - ai < 3 {
			usage(&args[0]);
		}
		handle_compress(archive, &args[ai + 2..], nthreads, level.unwrap_or(9))
	} else if cmd == "x" {
		if level.is_some() {
			usage(&args[0]);
		}
		let outdir = if args.len() - ai >= 3 {
			args[ai + 2].as_str()
		} else {
			"."
		};
		handle_extract(archive, outdir, nthreads)
	} else {
		usage(&args[0]);
	};
	if let Err(e) = result {
				eprintln!("ffzip: {}", e);
		process::exit(1);
	}
}
