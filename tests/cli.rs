use std::fs;
use std::path::PathBuf;
use std::process::Command;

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
