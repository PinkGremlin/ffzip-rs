<div align="center">

# ffzip-rs

[![Documentation](https://github.com/PinkGremlin/ffzip-rs/actions/workflows/pages.yml/badge.svg?branch=master)](https://github.com/PinkGremlin/ffzip-rs/actions/workflows/pages.yml)
[![License](https://img.shields.io/badge/license-Apache--2.0-blue.svg?style=flat-square)](LICENSE)

A Rust ZIP library for two workloads that are usually awkward: multi-megabyte
files and directories made of hundreds of tiny ones.

</div>

Large members are split into independent 1 MiB chunks and compressed by a worker
pool. Small members use reusable per-worker encoders, with a bounded parallel
batch path when there are enough threads and the folder is not huge. Either way
the output is an ordinary ZIP archive, written in input order so worker count
does not change a single byte.

The public surface is two functions, `compress` and `extract`. A command-line
tool built on this crate lives in
[ffzip-tools](https://github.com/PinkGremlin/ffzip-tools).

## Three paths through one archive

| Input | Condition | Compression path |
|---|---|---|
| Stored member | Level 0, empty file, or compressed data not smaller than raw | Bytes copied straight through; CRC-32 calculated while copying |
| Tiny batch | File size <= 1 MiB | Serial run or bounded parallel batch: up to 32 MiB input, at most 32 scoped workers, one reusable `Encoder` per worker |
| Chunked member | File size > 1 MiB | Split into 1 MiB chunks, pushed through the worker pool, reordered before writing; chunk sizes are recorded in a local-header extra field |

Each chunk and each tiny file starts with a fresh logical matcher. Resetting is a
generation-counter bump rather than a table clear: lookup entries carry a 12-bit
generation tag and stale entries read as missing. Directory discovery sorts
children before recursion, and worker results pass through a reorder buffer, so
the same input list and level always produce the same archive.

## Get started

```sh
cargo add --git https://github.com/PinkGremlin/ffzip-rs
```

```rust
fn main() -> Result<(), ffzip_rs::Error> {
    // archive, inputs, workers, level
    ffzip_rs::compress("backup.zip", &["notes.txt", "photos"], 4, 6)?;

    // archive, output directory, workers
    ffzip_rs::extract("backup.zip", "restored", 4)?;
    Ok(())
}
```

`compress` walks files and directories recursively, keeps empty directories, and
rejects symlinks, non-regular inputs, non-UTF-8 paths, and names that normalize
to an unsafe path. The archive itself cannot be one of the inputs. Levels are
`0..=9`; level 0 stores everything, and a worker count of 0 behaves like 1.

`extract` creates the output directory when needed. Separate small DEFLATE
entries and ffzip chunked entries are inflated in parallel; other entries stream
through fixed-size buffers. Entry paths are validated before writing, output
files are staged in the destination directory and moved into place after size
and CRC checks, and symlinks are refused.

## Benchmark: 24 MiB mixed tree at level 6

Measured on Linux x86_64 with 16 logical CPUs: one warm-up run and five measured
runs per tool, median shown. The corpus combines the committed fixture tree with
two 4 MiB files each of text, mixed, and deterministic pseudo-random data.
Archive bytes include local headers and central-directory records. 7z uses its
default ZIP threading, Info-ZIP `zip` is single-threaded, and the zlib-rs row
builds an equivalent ZIP through `flate2` with its `zlib-rs` backend.

| Compressor | Version | Workers | Archive bytes | Ratio | Median ms | Min-max ms | MiB/s | Size vs best | Time vs fastest |
|---|---|---:|---:|---:|---:|---:|---:|---:|---:|
| ffzip-rs | 0.1.0 | 1 | 10250340 | 40.7% | 102.16 | 97.57-110.84 | 235.1 | +127907 B | 1.69x |
| **ffzip-rs** | **0.1.0** | **16** | **10250340** | **40.7%** | **60.28** | 58.56-77.46 | **398.5** | +127907 B | **fastest** |
| 7z | 7-Zip 26.06 | auto | 10131306 | 40.2% | 767.14 | 750.38-821.11 | 31.3 | +8873 B | 12.73x |
| zip | Info-ZIP Zip 3.0 | 1 | 10122433 | 40.2% | 321.89 | 320.67-340.90 | 74.6 | best | 5.34x |
| zlib-rs (flate2) | flate2 1.1.11 | 1 | 10366590 | 41.2% | 218.90 | 213.61-220.41 | 109.7 | +244157 B | 3.63x |

Reproduce the table with:

```sh
cargo test --release --test benchmark -- --ignored --nocapture
```

The committed report has the fixture listing, exact tool versions, and
min/max timings: [tests/benchmark-report.md](tests/benchmark-report.md).

## The extra field other readers ignore

Chunked members are one standard DEFLATE stream made from independently parsed
1 MiB pieces, with a sync-flush boundary between pieces. A local-header extra
field (id `0xCAFE`) records the chunk size, chunk count, and each chunk's
compressed length. ffzip-rs uses that table to inflate chunks in parallel. Other
ZIP readers skip the unknown extra field and decompress the stream normally.

## Paths, symlinks, and staged writes

Archive names use forward slashes. Backslashes are converted, leading `/` and
`./` are stripped, and any `..` component is rejected; absolute input paths keep
their components with the leading separator removed. Directories are included as
entries, even when empty, and children are visited in sorted order.

On extraction, every name is resolved under the canonical output directory.
Existing symlinks or non-directory components are refused, missing directories
are created one component at a time, and each regular file is written to a
temporary file beside its destination. The temporary file is only moved into
place after the inflater reports the expected size and the CRC matches.

## What the format refuses

Only unencrypted ZIP and ZIP64 archives are read. Store (0) and DEFLATE (8) are
supported; unsupported methods, encrypted members, and multi-disk archives
return an error. ZIP64 local headers and central records are emitted
automatically when sizes or offsets exceed the 32-bit fields. Archives written
by other tools extract normally, with parallel inflate limited to separate
small entries unless they carry the ffzip chunk table.

## Manual, internals, and tools

- [API reference](https://pinkgremlin.github.io/ffzip-rs/ffzip_rs/)
- [How ffzip-rs works](https://pinkgremlin.github.io/ffzip-rs/ffzip_rs/how_it_works/index.html):
  matcher tables, exact-cost block planner, chunk table, buffering, and the
  extraction path.
- [ffzip-tools](https://github.com/PinkGremlin/ffzip-tools): command-line front end.
- [Benchmark report](tests/benchmark-report.md)
- [CONTRIBUTING.md](CONTRIBUTING.md) and [SECURITY.md](SECURITY.md)

## Local checks

```sh
cargo test --locked
cargo doc --locked --no-deps
```

## License

Apache-2.0. See [LICENSE](LICENSE).
