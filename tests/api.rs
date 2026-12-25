use std::fs;
use std::path::Path;

#[test]
fn creates_and_extracts_a_zip_through_the_public_api() {
	let tmp = tempfile::tempdir().unwrap();
	let archive = tmp.path().join("project.zip");
	let out = tmp.path().join("extracted");
	let input = Path::new("Cargo.toml");

	assert!(ffzip_rs::compress(&archive, &[input], 2, 10).is_err());
	assert!(!archive.exists());
	ffzip_rs::compress(&archive, &[input], 2, 6).unwrap();
	ffzip_rs::extract(&archive, &out, 2).unwrap();

	assert_eq!(fs::read(input).unwrap(), fs::read(out.join(input)).unwrap());
}

#[test]
fn compresses_and_extracts_directories() {
	let tmp = tempfile::tempdir().unwrap();
	let archive = tmp.path().join("dirs.zip");
	let src = tmp.path().join("project");
	let out = tmp.path().join("out");
	fs::create_dir_all(src.join("empty")).unwrap();
	fs::create_dir_all(src.join("sub")).unwrap();
	fs::write(src.join("a.txt"), b"alpha").unwrap();
	fs::write(src.join("sub/b.txt"), b"beta").unwrap();

	ffzip_rs::compress(&archive, &[src.as_path()], 2, 6).unwrap();
	ffzip_rs::extract(&archive, &out, 2).unwrap();

	let base = out.join(src.strip_prefix(src.ancestors().last().unwrap()).unwrap());
	assert_eq!(fs::read(base.join("a.txt")).unwrap(), b"alpha");
	assert_eq!(fs::read(base.join("sub/b.txt")).unwrap(), b"beta");
	assert!(base.join("empty").is_dir());
}
