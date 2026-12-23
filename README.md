# ffzip

Fast parallel zip compressor and extractor written in Rust. Outputs standard `.zip` archives readable by `unzip`, `7z`, and other zip tools.

## Requirements

- Rust toolchain with edition 2024 support
- Dependencies are pinned in `Cargo.lock`; no system compression library is needed

## Build

```sh
cargo build --release --locked
```

Binary: `target/release/ffzip`

## Usage

```
ffzip [-j threads] [-l|--level 0..9] c <archive.zip> <file>...
ffzip [-j threads] x <archive.zip> [outdir]
```

- `c` creates an archive from one or more files.
- `x` extracts an archive into `outdir` (default: current directory).
- `-j N` sets worker threads (default: all available cores).
- `-l N` or `--level N` sets the compression level for `c`. `0` stores files as-is, `1` is fastest, and `9` (default) favors smaller archives.

```sh
ffzip c backup.zip notes.txt data.bin
ffzip x backup.zip restored
ffzip -j 8 --level 1 c big.zip file1.bin file2.bin
```

## Behavior

- Incompressible files are stored uncompressed.
- Extraction verifies each file's CRC32 before replacing an existing file.
- Memory usage is bounded regardless of file size.
- ZIP64 is supported for large files and archives.
- Extraction rejects absolute paths, `..` traversal, and symlink targets.

## Performance

10.57 MB CSV on 16 threads:

| | Time | Size |
|---|---:|---:|
| `ffzip c` | 51 ms | 2,491,913 B |
| `zip -9` | 1,123 ms | 2,482,156 B |
| `7z -tzip -mx=9` | 10,819 ms | 2,383,569 B |

`ffzip x` takes about 10 ms on the same archive, versus 109 ms for `unzip` and 82 ms for `7z x`.

## Tests

```sh
./tests/run_tests.sh
```

Runs Rust integration tests plus end-to-end checks against `unzip`, `7z`, and Python's `zipfile`.
