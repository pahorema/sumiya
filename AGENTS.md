# Sumiya, for coding agents

A manga reader in Rust for Windows, Linux and Android: 28 crates, interface drawn with [Rune](https://github.com/anomalyco/rune), SQLite, extensions in isolated Java processes, neural networks
on the graphics card. This file is the short version; read the document that fits before a change that is not small:

| Question | Document |
| --- | --- |
| Which crate does what, who may depend on whom | [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) |
| What happens from an action to its effect, function by function | [docs/FLOWS.md](docs/FLOWS.md) |
| Which files a common change touches | [docs/HOWTO.md](docs/HOWTO.md) |
| Which command checks which change, tests, screenshots, debugging | [docs/DEVELOPMENT.md](docs/DEVELOPMENT.md) |
| Requirements, variables, command line, publishing | [docs/BUILD.md](docs/BUILD.md) |
| Android: tools, building, what is there | [ANDROID.md](ANDROID.md) |
| Why it is made this way | [docs/adr](docs/adr) |

## Commands

```sh
cargo run -p sumiya                                                   # the window
cargo clippy --locked -p sumiya-library --all-targets -- -D warnings  # one crate, while working
cargo test --locked -p sumiya-library folders                         # its tests, by name
cargo test --locked -p sumiya --features headless --test library      # journeys through the interface
cargo test --locked -p sumiya-i18n                                    # after touching texts

cargo fmt --all -- --check                                            # before finishing
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
cargo clippy --locked --target aarch64-linux-android -p sumiya-android -- -D warnings   # needs the NDK, see ANDROID.md
```

- Packages are `sumiya-<folder>`, except `sumiya` (`crates/app`), `sumiya-jvm` (`crates/jvm-bridge`), `ext-repo` and `xtask`.
- Never run the program or a test on the reader's profile: set `MANGA_DATA` to an empty folder. `cargo run -p sumiya-services --example fixture -- FOLDER small` fills one.
- See a change of the interface before calling it done:
  `cargo build --locked -p sumiya --features headless`, then
  `MANGA_DATA=FOLDER MANGA_SCREEN=library target/debug/sumiya --size 1360x880 --scale 1 --realtime --fps 15 --at 2.5 --snap out.png`. With `MANGA_MOBILE=32,0,24,0` and `--size 412x915` it is the phone.
- Ignored tests need a card, a network, Java or a desktop. Their reason says which.

## Where things are

| | |
| --- | --- |
| Entry points | `crates/app/src/main.rs`, `crates/android/src/lib.rs`, `crates/cli/src/lib.rs` |
| `App`, the one door to everything without a window | `crates/services/src/lib.rs`, one module for each subject beside it |
| Models, settings, events, errors, `Ctl` | `crates/core/src` |
| Interface state, `Ui::work`, `Ui::act`, `Screen`, `Route` | `crates/ui/src/state.rs` |
| Screens · reader · controls | `crates/ui/src/screens` · `reader` · `kit` |
| Schema | `crates/database/migrations`, `src/migrate.rs` |
| Words | `crates/i18n/locales/en.ftl`, `it.ftl` |
| Systems | `windows`, `linux`, `kernel`, `android` in `crates/platform/src`; `os`, `system` folders elsewhere |
| Java and Kotlin | `crates/jvm-bridge/java`, `crates/android/java` |
| Packaging | `crates/xtask/src` (`cargo xtask --help`) |

## Rules

- **The interface thread never waits.** Disk, database, network and heavy work go through `Exec`. Page work is `ui.work`, what the reader asked for is `ui.act`.
- **Events come after the write.** Screens take note in `event` and read again in `tick`. `Event::Library` means *read everything again*.
- **No words in the code.** A message in both languages, same section, same variables. Errors have a kind, a key for the reader and a detail for the log.
- **Networks run on the graphics card only.** No fallback to the processor, not even an implicit one.
- **What comes from outside is hostile:** archives, pictures, backups, sites. Every read has a limit on size, count, depth and time.
- **The reader's files are opened through `sumiya-files`,** never `std::fs`: on Android they are documents. Sumiya's own files are not.
- **What works on one system works on the others.** The same function in every system folder; `cfg` above them only to leave out what does not exist there.
- **`unsafe` stays where it is:** the `sys` folders and the few files listed in ARCHITECTURE. Every other crate forbids it.
- **Dependencies** have an exact version in the root `Cargo.toml` and one of the licences in `deny.toml`.
- **Comments and documents** are short, plain English about how things are now, for someone who does not know the history. No reports of tests or work done.

## Easy to get wrong

- The closure of `App::change_settings` runs under the lock: calling `app.settings()` in it never returns. Neither does `Database::write` inside `write`.
- While a screen handles something it is taken out of the state: `ui.with::<Self>` inside it gives `None`.
- An answer runs in the window that asked, but the page may be gone or covered by then: go through `ui.with_page`.
- A setting with a row in the table and texts passes every test even if nothing obeys it.
- What is saved never changes meaning: numbers of `coded!` enums, names of rules and commands, keys of errors, `Scope` keys, element keys used by the journeys, folder names of extensions.
- Released files in `migrations` are never edited. A column that synchronises also needs its trigger and `crates/sync/src/tables.rs`.
- Rust calls the functions of `Host.kt` by name through JNI, and extensions use Java classes nobody here mentions: a search that finds no caller is not enough to delete them.
- Variants of texts are chosen by suffix (`-linux`, `-android`) and some keys are made of parts (`set-…`, `metric-…`, `…-text`). `cargo test -p sumiya-i18n unused -- --ignored --nocapture` knows about them.
- `crates/android/res/raw/bridge.jar`, `runtime/` and `dist/` are made by `cargo xtask` and ignored by git: do not delete them to tidy up.
- Changed Java reaches installed copies only with a higher bridge version in `crates/components/catalogue.json`.
- The CI does not run the journeys nor the tests of the Java workers: run them when you touch what they cover.
- `a_container_sees_only_what_it_is_given` and some of `sumiya-jvm --test live` fail inside a sandbox that has a seccomp listener of its own (`grep Seccomp /proc/self/status` says 2). Run them with
  `systemd-run --user`, as [DEVELOPMENT](docs/DEVELOPMENT.md#tests-that-need-something-more) shows.

## Before finishing

1. The checks for what you touched, from the table in [DEVELOPMENT](docs/DEVELOPMENT.md#what-a-change-also-needs).
2. A line under *Unreleased* in `CHANGELOG.md` if readers can notice it, in their words.
3. The documents above, if a flow, a rule or a command changed.
4. Commit only when asked. The subject says what is now true, without prefixes: *Extensions start on Linux, and update everywhere*. The tree may hold work of others: no `stash`, `clean` or `checkout` of files you did not change.
