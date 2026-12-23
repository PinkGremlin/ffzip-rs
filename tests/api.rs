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
