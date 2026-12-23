use flate2::write::DeflateEncoder;
use flate2::Compression;
use std::fs;
use std::io::Write;
use std::path::PathBuf;
use std::process::Command;

fn build_zip(name: &str, data: &[u8], method: u16, declared_uncomp: u32) -> Vec<u8> {
	let payload = if method == 8 {
		let mut enc = DeflateEncoder::new(Vec::new(), Compression::default());
		enc.write_all(data).unwrap();
		enc.finish().unwrap()
	} else {
		data.to_vec()
	};
	let crc = crc32fast::hash(data);
	let name = name.as_bytes();
	let mut z = Vec::new();
	z.extend_from_slice(&0x0403_4b50u32.to_le_bytes());
	z.extend_from_slice(&20u16.to_le_bytes());
	z.extend_from_slice(&0u16.to_le_bytes());
	z.extend_from_slice(&method.to_le_bytes());
	z.extend_from_slice(&0u16.to_le_bytes());
	z.extend_from_slice(&0u16.to_le_bytes());
	z.extend_from_slice(&crc.to_le_bytes());
	z.extend_from_slice(&(payload.len() as u32).to_le_bytes());
	z.extend_from_slice(&declared_uncomp.to_le_bytes());
	z.extend_from_slice(&(name.len() as u16).to_le_bytes());
	z.extend_from_slice(&0u16.to_le_bytes());
	z.extend_from_slice(name);
	z.extend_from_slice(&payload);

	let cd_off = z.len() as u32;
	z.extend_from_slice(&0x0201_4b50u32.to_le_bytes());
	z.extend_from_slice(&((3u16 << 8) | 20).to_le_bytes());
	z.extend_from_slice(&20u16.to_le_bytes());
	z.extend_from_slice(&0u16.to_le_bytes());
	z.extend_from_slice(&method.to_le_bytes());
	z.extend_from_slice(&0u16.to_le_bytes());
	z.extend_from_slice(&0u16.to_le_bytes());
	z.extend_from_slice(&crc.to_le_bytes());
	z.extend_from_slice(&(payload.len() as u32).to_le_bytes());
	z.extend_from_slice(&declared_uncomp.to_le_bytes());
	z.extend_from_slice(&(name.len() as u16).to_le_bytes());
	z.extend_from_slice(&0u16.to_le_bytes());
	z.extend_from_slice(&0u16.to_le_bytes());
	z.extend_from_slice(&0u16.to_le_bytes());
	z.extend_from_slice(&0u16.to_le_bytes());
	z.extend_from_slice(&(0o100644u32 << 16).to_le_bytes());
	z.extend_from_slice(&0u32.to_le_bytes());
	z.extend_from_slice(name);
	let cd_size = z.len() as u32 - cd_off;

	z.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
	z.extend_from_slice(&0u16.to_le_bytes());
	z.extend_from_slice(&0u16.to_le_bytes());
	z.extend_from_slice(&1u16.to_le_bytes());
	z.extend_from_slice(&1u16.to_le_bytes());
	z.extend_from_slice(&cd_size.to_le_bytes());
	z.extend_from_slice(&cd_off.to_le_bytes());
	z.extend_from_slice(&0u16.to_le_bytes());
	z
}

fn temp_dir(tag: &str) -> PathBuf {
	let mut p = std::env::temp_dir();
	p.push(format!("ffzip-test-{}-{}", std::process::id(), tag));
	let _ = fs::remove_dir_all(&p);
	fs::create_dir_all(&p).unwrap();
	p
}

#[test]
fn roundtrip_multi_file() {
	let dir = temp_dir("roundtrip");
	let ffzip = env!("CARGO_BIN_EXE_ffzip");
	let text = "hello rust ffzip\n".repeat(5000);
	fs::write(dir.join("a.txt"), &text).unwrap();
	fs::write(dir.join("empty.txt"), "").unwrap();
	let status = Command::new(ffzip)
		.current_dir(&dir)
		.args(["c", "out.zip", "a.txt", "empty.txt"])
		.status()
		.unwrap();
	assert!(status.success());
	let bytes = fs::read(dir.join("out.zip")).unwrap();
	assert_eq!(&bytes[28..30], &[0, 0]);
	let status = Command::new(ffzip)
		.current_dir(&dir)
		.args(["x", "out.zip", "extracted"])
		.status()
		.unwrap();
	assert!(status.success());
	assert_eq!(
		fs::read_to_string(dir.join("extracted/a.txt")).unwrap(),
		text
	);
	assert_eq!(fs::read(dir.join("extracted/empty.txt")).unwrap().len(), 0);
	let _ = fs::remove_dir_all(&dir);
}

#[test]
fn rejects_bad_archive() {
	let dir = temp_dir("bad");
	let ffzip = env!("CARGO_BIN_EXE_ffzip");
	fs::write(dir.join("bad.zip"), b"not a zip at all, definitely not a zip").unwrap();
	let status = Command::new(ffzip)
		.current_dir(&dir)
		.args(["x", "bad.zip", "out"])
		.status()
		.unwrap();
	assert!(!status.success());
	let _ = fs::remove_dir_all(&dir);
}

#[test]
fn extraction_replaces_output_only_after_entry_is_valid() {
	let dir = temp_dir("replace-output");
	let ffzip = env!("CARGO_BIN_EXE_ffzip");
	let out = dir.join("out");
	fs::create_dir(&out).unwrap();
	let file = out.join("notes.txt");
	fs::write(&file, b"original").unwrap();

	let data = b"updated notes";
	let good = build_zip("notes.txt", data, 0, data.len() as u32);
	let mut damaged = good.clone();
	damaged[30 + "notes.txt".len()] ^= 1;
	fs::write(dir.join("damaged.zip"), damaged).unwrap();
	fs::write(dir.join("good.zip"), good).unwrap();

	let extract = |zip| {
		Command::new(ffzip)
			.current_dir(&dir)
			.args(["-j", "2", "x", zip, "out"])
			.output()
			.unwrap()
	};
	assert!(!extract("damaged.zip").status.success());
	assert_eq!(fs::read(&file).unwrap(), b"original");
	assert_eq!(fs::read_dir(&out).unwrap().count(), 1);
	assert!(extract("good.zip").status.success());
	assert_eq!(fs::read(&file).unwrap(), data);
	assert_eq!(fs::read_dir(&out).unwrap().count(), 1);

	fs::remove_file(&file).unwrap();
	assert!(!extract("damaged.zip").status.success());
	assert_eq!(fs::read_dir(&out).unwrap().count(), 0);
	let _ = fs::remove_dir_all(&dir);
}

#[test]
fn compression_levels_roundtrip() {
	let dir = temp_dir("levels");
	let ffzip = env!("CARGO_BIN_EXE_ffzip");
	let data = b"hello rust ffzip\n".repeat(70_000);
	fs::write(dir.join("big.txt"), &data).unwrap();
	fs::write(dir.join("small.txt"), &data[..4096]).unwrap();
	fs::write(dir.join("small2.txt"), &data[..8192]).unwrap();

	for (flag, level, method) in [("-l", "0", 0), ("--level", "1", 8), ("-l", "9", 8)] {
		let zip = format!("level{level}.zip");
		let status = Command::new(ffzip)
			.current_dir(&dir)
			.args(["-j", "2", flag, level, "c", &zip, "small.txt", "small2.txt", "big.txt"])
			.status()
			.unwrap();
		assert!(status.success());
		let bytes = fs::read(dir.join(&zip)).unwrap();
		assert_eq!(u16::from_le_bytes([bytes[8], bytes[9]]), method);
		assert_eq!(&bytes[28..30], &[0, 0]);
		let out = format!("out{level}");
		assert!(Command::new(ffzip)
			.current_dir(&dir)
			.args(["-j", "2", "x", &zip, &out])
			.status()
			.unwrap()
			.success());
		assert_eq!(fs::read(dir.join(&out).join("big.txt")).unwrap(), data);
		assert_eq!(fs::read(dir.join(&out).join("small.txt")).unwrap(), &data[..4096]);
		assert_eq!(fs::read(dir.join(&out).join("small2.txt")).unwrap(), &data[..8192]);
	}
	let fast = fs::metadata(dir.join("level1.zip")).unwrap().len();
	let best = fs::metadata(dir.join("level9.zip")).unwrap().len();
	assert!(best < fast);
	let _ = fs::remove_dir_all(&dir);
}

#[test]
fn rejects_invalid_compression_levels() {
	let dir = temp_dir("bad-levels");
	let ffzip = env!("CARGO_BIN_EXE_ffzip");
	fs::write(dir.join("input.txt"), "hello").unwrap();
	for args in [
		&["-l", "10", "c", "out.zip", "input.txt"][..],
		&["--level", "-1", "c", "out.zip", "input.txt"],
		&["--level", "fast", "c", "out.zip", "input.txt"],
		&["--level"],
		&["-l", "9", "x", "out.zip"],
	] {
		let output = Command::new(ffzip).current_dir(&dir).args(args).output().unwrap();
		assert_eq!(output.status.code(), Some(2), "{args:?}");
	}
	assert!(!dir.join("out.zip").exists());
	let _ = fs::remove_dir_all(&dir);
}

#[test]
fn rejects_path_traversal_entries() {
	let dir = temp_dir("traversal");
	let ffzip = env!("CARGO_BIN_EXE_ffzip");
	let names = [
		"../escape.txt".to_string(),
		format!("{}/abs.txt", dir.display()),
		"a/../../escape.txt".to_string(),
		"..\\escape.txt".to_string(),
	];
	for (i, name) in names.iter().enumerate() {
		let archive = dir.join(format!("evil{i}.zip"));
		let data = b"owned";
		fs::write(&archive, build_zip(name, data, 0, data.len() as u32)).unwrap();
		let out = dir.join(format!("out{i}"));
		let output = Command::new(ffzip)
			.current_dir(&dir)
			.args(["x", archive.to_str().unwrap(), out.to_str().unwrap()])
			.output()
			.unwrap();
		assert!(!output.status.success(), "{name}");
		assert!(!dir.join("escape.txt").exists(), "{name}");
		assert!(!dir.join("abs.txt").exists(), "{name}");
		assert!(fs::read_dir(&out).unwrap().next().is_none(), "{name}");
	}
	let _ = fs::remove_dir_all(&dir);
}

#[test]
fn compress_rejects_parent_segments() {
	let dir = temp_dir("compress-traversal");
	let ffzip = env!("CARGO_BIN_EXE_ffzip");
	fs::write(dir.join("outside.txt"), "x").unwrap();
	fs::create_dir_all(dir.join("sub")).unwrap();
	let output = Command::new(ffzip)
		.current_dir(dir.join("sub"))
		.args(["c", "out.zip", "../outside.txt"])
		.output()
		.unwrap();
	assert!(!output.status.success());
	let _ = fs::remove_dir_all(&dir);
}

#[cfg(unix)]
#[test]
fn refuses_symlink_escapes() {
	use std::os::unix::fs::symlink;

	let dir = temp_dir("symlink");
	let ffzip = env!("CARGO_BIN_EXE_ffzip");
	let outside = dir.join("outside");
	let out = dir.join("out");
	fs::create_dir_all(&outside).unwrap();
	fs::create_dir_all(&out).unwrap();
	symlink(&outside, out.join("link")).unwrap();
	let target = outside.join("target.txt");
	fs::write(&target, b"keep").unwrap();
	symlink(&target, out.join("target.txt")).unwrap();

	for (i, name) in ["link/escape.txt", "target.txt"].iter().enumerate() {
		let archive = dir.join(format!("link{i}.zip"));
		let data = b"owned";
		fs::write(&archive, build_zip(name, data, 0, data.len() as u32)).unwrap();
		let output = Command::new(ffzip)
			.current_dir(&dir)
			.args(["x", archive.to_str().unwrap(), out.to_str().unwrap()])
			.output()
			.unwrap();
		assert!(!output.status.success(), "{name}");
	}
	assert!(!outside.join("escape.txt").exists());
	assert_eq!(fs::read(&target).unwrap(), b"keep");
	let _ = fs::remove_dir_all(&dir);
}

#[test]
fn caps_inflate_at_declared_size() {
	let dir = temp_dir("inflate-cap");
	let ffzip = env!("CARGO_BIN_EXE_ffzip");
	let data = vec![b'a'; 3 * 1024 * 1024];
	let declared = (1usize << 20) + 1;
	let archive = dir.join("bomb.zip");
	fs::write(&archive, build_zip("bomb.bin", &data, 8, declared as u32)).unwrap();
	let out = dir.join("out");
	let output = Command::new(ffzip)
		.current_dir(&dir)
		.args(["x", "bomb.zip", "out"])
		.output()
		.unwrap();
	assert!(!output.status.success());
	let written = fs::metadata(out.join("bomb.bin"))
		.map(|m| m.len())
		.unwrap_or(0);
	assert!(written <= declared as u64, "wrote {written} bytes");
	let _ = fs::remove_dir_all(&dir);
}


#[test]
fn parallel_output_matches_single_worker_across_directory_batches() {
	let dir = tempfile::tempdir().unwrap();
	let ffzip = env!("CARGO_BIN_EXE_ffzip");
	let mut names = Vec::new();
	for i in 0..700 {
		let name = format!("{i:04}-{}.txt", "x".repeat(80));
		let data = format!("entry {i}\n").repeat(20 + i % 100);
		fs::write(dir.path().join(&name), data).unwrap();
		names.push(name);
	}
	let large = b"parallel deflate chunks\n".repeat(300_000);
	fs::write(dir.path().join("large.txt"), large).unwrap();
	names.push("large.txt".to_string());

	for (threads, zip) in [("1", "serial.zip"), ("4", "parallel.zip")] {
		assert!(Command::new(ffzip)
			.current_dir(dir.path())
			.args(["-j", threads, "c", zip])
			.args(&names)
			.status()
			.unwrap()
			.success());
	}
	assert_eq!(
		fs::read(dir.path().join("serial.zip")).unwrap(),
		fs::read(dir.path().join("parallel.zip")).unwrap()
	);
	assert!(Command::new(ffzip)
		.current_dir(dir.path())
		.args(["-j", "4", "x", "parallel.zip", "out"])
		.status()
		.unwrap()
		.success());
	for name in names {
		assert_eq!(
			fs::read(dir.path().join(&name)).unwrap(),
			fs::read(dir.path().join("out").join(&name)).unwrap()
		);
	}
}