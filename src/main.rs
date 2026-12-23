mod handlers;

use std::process;

use handlers::handler::{handle_compress, handle_extract};

fn usage(argv0: &str) -> ! {
	eprintln!("usage: {} [-j threads] c <archive.zip> <file>...", argv0);
	eprintln!("       {} [-j threads] x <archive.zip> [outdir]", argv0);
	process::exit(2);
}

fn main() {
	let args: Vec<String> = std::env::args().collect();
	let mut nthreads = std::thread::available_parallelism()
		.map(|n| n.get())
		.unwrap_or(1);
	let mut ai = 1;
	while ai < args.len() && args[ai].starts_with('-') {
		if args[ai] == "-j" && ai + 1 < args.len() {
			nthreads = match args[ai + 1].parse::<usize>() {
				Ok(n) => n,
				Err(_) => usage(&args[0]),
			};
			ai += 2;
		} else {
			usage(&args[0]);
		}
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
		handle_compress(archive, &args[ai + 2..], nthreads)
	} else if cmd == "x" {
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
