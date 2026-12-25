# ffzip-rs compression benchmark

Generated: Unix time 1798210370

Command: `cargo test --release --test benchmark -- --ignored --nocapture`

Environment: linux x86_64, 16 logical CPUs, compression level 6, 1 warm-up run and 5 measured runs (median).

## Dataset

Fixture root: `tests/benchmark-data`: 10 files, 9 directories, 21310 bytes (20.8 KiB) uncompressed.

Benchmark corpus: committed fixture tree plus two 4 MiB files each of text, mixed, and deterministic pseudo-random data staged in a temporary directory: 16 files, 14 directories, 25187134 bytes (24.0 MiB) uncompressed.

| Fixture path | Kind | Bytes |
|---|---:|---:|
| `tests/benchmark-data/` | directory | - |
| `tests/benchmark-data/assets/` | directory | - |
| `tests/benchmark-data/assets/lorem.txt` | file | 4515 |
| `tests/benchmark-data/data/` | directory | - |
| `tests/benchmark-data/data/records.json` | file | 2572 |
| `tests/benchmark-data/data/table.csv` | file | 1466 |
| `tests/benchmark-data/docs/` | directory | - |
| `tests/benchmark-data/docs/guide.md` | file | 1405 |
| `tests/benchmark-data/docs/guides/` | directory | - |
| `tests/benchmark-data/docs/guides/nested.md` | file | 648 |
| `tests/benchmark-data/empty/` | directory | - |
| `tests/benchmark-data/empty/.gitkeep` | file | 0 |
| `tests/benchmark-data/logs/` | directory | - |
| `tests/benchmark-data/logs/app.log` | file | 4291 |
| `tests/benchmark-data/src/` | directory | - |
| `tests/benchmark-data/src/lib.rs` | file | 1572 |
| `tests/benchmark-data/src/main.rs` | file | 3602 |
| `tests/benchmark-data/src/util/` | directory | - |
| `tests/benchmark-data/src/util/helpers.rs` | file | 1239 |

## Results

All archive sizes include ZIP headers and central-directory metadata. ffzip-rs uses the requested worker count; 7z uses its default ZIP threading; Info-ZIP `zip` is single-threaded; the zlib-rs comparison writes an equivalent ZIP container in this test using `flate2` with the `zlib-rs` backend.

| Compressor | Version | Workers | Archive bytes | Ratio | Median ms | Min-max ms | MiB/s | Size vs best | Time vs fastest |
|---|---|---:|---:|---:|---:|---:|---:|---:|---:|
| ffzip-rs | 0.1.0 | 1 | 10250340 | 40.7% | 102.16 | 97.57-110.84 | 235.1 | +127907 B | 1.69x |
| ffzip-rs | 0.1.0 | 16 | 10250340 | 40.7% | 60.28 | 58.56-77.46 | 398.5 | +127907 B | fastest |
| 7z | 7-Zip 26.06 (x64) : Copyright (c) 1999-2026 Igor Pavlov : 2026-11-06 | auto | 10131306 | 40.2% | 767.14 | 750.38-821.11 | 31.3 | +8873 B | 12.73x |
| zip | This is Zip 3.0 (July 5th 2008), by Info-ZIP. | 1 | 10122433 | 40.2% | 321.89 | 320.67-340.90 | 74.6 | best | 5.34x |
| zlib-rs (flate2) | flate2 1.1.11 | 1 | 10366590 | 41.2% | 218.90 | 213.61-220.41 | 109.7 | +244157 B | 3.63x |

## Notes

- ffzip-rs was measured at 1 worker and at 16 worker(s), with the worker count shown in the table.
- 7z command: `7z a -tzip -mx=6 -bso0 -bsp0 <archive> benchmark-data`.
- Info-ZIP command: `zip -q -r -6 <archive> benchmark-data`.
- zlib-rs uses `flate2` 1.1.11 with its `zlib-rs` feature; archive output is verified by extracting it with ffzip-rs.
- Archive output from ffzip-rs and zlib-rs is round-trip checked against every fixture file; CLI archive output is validated by the tools themselves.
