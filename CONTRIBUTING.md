# Contributing to ffzip-rs

Use stable Rust. Run the tests and build the API reference before opening a pull
request:

```sh
cargo test --locked
cargo doc --locked --no-deps
```

Keep changes focused and include a regression test for bug fixes. Update the
Rustdoc examples when the public API changes. For ZIP format changes, include
the readers and writers you tested. For performance changes, include the
baseline, input size, thread count, timing, and archive size.

Keep CLI and GUI changes in [ffzip-tools](https://github.com/PinkGremlin/ffzip-tools).
Use [SECURITY.md](SECURITY.md) for private vulnerability reports.
