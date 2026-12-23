# ffzip-rs

A Rust library for parallel ZIP compression and extraction. It writes standard ZIP
archives using Store or DEFLATE and supports ZIP64 for large files and archives.

- [Getting started and API reference](https://pinkgremlin.github.io/ffzip-rs/)
- [Command-line utility](https://github.com/PinkGremlin/ffzip-tools)

## Use from Cargo

```sh
cargo add --git https://github.com/PinkGremlin/ffzip-rs
```

```rust
ffzip_rs::compress("backup.zip", &["notes.txt"], 4, 6)?;
ffzip_rs::extract("backup.zip", "restored", 4)?;
```

Run `cargo test --locked` to check the library and compile the documentation examples.
