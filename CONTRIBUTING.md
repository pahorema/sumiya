# Contributing

Thank you. Open an issue for a bug or an idea; for a large change, talk about it there before writing it.

## Getting started

You need 64-bit Windows 11, Rust 1.100.1 (MSVC) and the Visual Studio Build Tools with the Windows SDK.

```powershell
cargo run -p sumiya                  # the local reader, nothing else needed
cargo xtask setup                    # Java and the bridge for extensions
cargo xtask setup all                # graphics libraries and models too
```

The code is split into crates with one job each: [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) says which does what and who may
depend on whom. [docs/BUILD.md](docs/BUILD.md) covers builds, tests, screenshots without a window and packages.

## House rules

- No text for readers in the code: sentences live in `crates/i18n/locales/en.ftl` and `it.ftl`, always in both.
- Errors have a kind and a key. Readers see a sentence, the detail goes to the log.
- The interface never waits: disk, database and network go through `Exec`.
- Neural networks run on the graphics card only. No fallback to the processor, not even an implicit one.
- Archives, pictures, backups and answers from sites are hostile until proven otherwise: every read has a limit.
- Performance is measured before and after, on the same machine, and the numbers go to [docs/BENCHMARKS.md](docs/BENCHMARKS.md).

Before a pull request:

```powershell
cargo fmt --all
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
```
