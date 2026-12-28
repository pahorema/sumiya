# Developing

From a fresh clone to a pull request: what to run, when, and how to look at the result. What to install is in [BUILD](BUILD.md), how the
code is divided in [ARCHITECTURE](ARCHITECTURE.md), what happens at run time in [FLOWS](FLOWS.md), recipes for common changes in [HOWTO](HOWTO.md).

## The first time

```sh
rustup toolchain install 1.100.1 --component clippy,rustfmt
cargo run -p sumiya                          # the local reader: nothing else is needed
cargo xtask setup                            # Java and the bridge, for extensions
cargo xtask setup all                        # graphics libraries, networks, text and translation too
```

A development build uses the parts in `runtime/`, which `setup` fills, and the profile of the account. To leave your own library alone, give it a folder:

```sh
cargo run -p sumiya-services --example fixture -- /tmp/sumiya small       # made-up titles, covers, history
MANGA_DATA=/tmp/sumiya cargo run -p sumiya
```

```powershell
$env:MANGA_DATA = "C:\scratch"; cargo run -p sumiya                       # the same in PowerShell
```

Made-up sources that answer without a network:

```sh
cargo run -p sumiya-services --features fake-sources --example online -- /tmp/sumiya 200 20
MANGA_DATA=/tmp/sumiya MANGA_FAKE=usual cargo run -p sumiya --features sumiya-services/fake-sources
```

`MANGA_FAKE` is `usual`, `missing` (no runtime for extensions) or `down` (sites that fail).

## The loop

1. **Find the place.** [FLOWS](FLOWS.md) names the functions a feature goes through; [HOWTO](HOWTO.md) lists the files of a common change.
2. **Start from below.** Data and rules in the crate that owns them, then one function in `sumiya-services`, then the screen or the command.
3. **Check that crate only** while you work:

   ```sh
   cargo clippy --locked -p sumiya-library --all-targets -- -D warnings
   cargo test --locked -p sumiya-library folders            # tests with "folders" in the name
   cargo test --locked -p sumiya-reader --test books        # one file of tests/
   ```

4. **Look at it** if it is on screen: [without a window](#the-interface-without-a-window), then in the real one.
5. **Check what your change also touches**, with the table below.
6. **Before the pull request** run the [three commands of the CI](#before-a-pull-request).

The packages are called `sumiya-` and the name of their folder, except `sumiya` (`crates/app`), `sumiya-jvm` (`crates/jvm-bridge`), `ext-repo` and `xtask`.

## What a change also needs

| Changed | Also |
| --- | --- |
| `core`, `exec`, `database` | nearly everything depends on them: check the workspace |
| `ui`, or a service a screen uses | `cargo test --locked -p sumiya --features headless`: the CI does not run it |
| Code for one system | the same function for the others; for Android the [check without a device](../ANDROID.md#building) |
| Texts | `en.ftl` and `it.ftl` together, `cargo test --locked -p sumiya-i18n` |
| The schema | a new file in `migrations`, never an old one; `cargo test --locked -p sumiya-database` |
| Java in `shared` or `desktop` | `cargo xtask shim`, then `cargo test --locked -p sumiya-jvm --test live -- --ignored` |
| Java in `shared` or `android` | `cargo xtask bridge`, then build the package |
| Java, before a release | a higher version of the bridge in `catalogue.json`: installed copies ask for it by version |
| Kotlin, resources, manifest | `rune android build --release` in `crates/android` |
| `catalogue.json` | `cargo test --locked -p sumiya-components`, then install that part once |
| Dependencies | an exact version in the root `Cargo.toml`, one build without `--locked`, `Cargo.lock` in the same commit, `cargo deny check licenses bans sources`, and the list shown in the application: `cargo test -p sumiya-ui write_the_list -- --ignored` |
| Speed | the bench of that crate before and after, numbers in [BENCHMARKS](BENCHMARKS.md) |
| Something readers notice | a line under *Unreleased* in [CHANGELOG](../CHANGELOG.md), in their words |

## Tests

```sh
cargo test --workspace --locked                          # everything that needs only this computer
cargo test --locked -p sumiya --features headless        # whole journeys through the interface
```

| About | Command | Where |
| --- | --- | --- |
| Archives, pictures, scanning | `-p sumiya-reader` | `tests/books.rs`, `pictures.rs`, `library.rs` |
| Titles, search, statistics | `-p sumiya-library` | beside the code |
| Schema and migrations | `-p sumiya-database` | `src/migrate.rs` |
| Services | `-p sumiya-services` | beside the code, on `testing::Bench` |
| Downloads | `-p sumiya-downloads` | `tests/downloads.rs`, with a made-up gateway |
| Sync, backups, Mihon | `-p sumiya-sync` | `src/service_tests.rs`, `src/engine.rs`, `src/native.rs` |
| Tracking services | `-p sumiya-tracking` | `tests/services.rs`, with a server of its own |
| Repositories, extensions | `-p ext-repo`, `-p sumiya-extensions`, `-p sumiya-jvm` | beside the code; `tests/live.rs` needs Java |
| Parts and updates | `-p sumiya-components` | `tests/install.rs` |
| Networks, text | `-p sumiya-inference`, `-p sumiya-ai` | `src/gpu_tests.rs`, `tests/gpu.rs` need a card |
| Texts | `-p sumiya-i18n` | `src/tests.rs`: same messages, same variables, every key used in the code exists |
| Screens | `-p sumiya --features headless --test library`, `manage`, `online`, `reader` | `crates/app/tests` |

### Tests that need something more

They are `ignored` and say why. Add `-- --ignored`:

| Command | Needs |
| --- | --- |
| `cargo test -p sumiya-jvm --test live` | Java: `cargo xtask setup` |
| `cargo test -p sumiya-extensions --test online`, `--test sample` | network, Java, Keiyoushi's repository |
| `cargo test -p sumiya-inference`, with `--test-threads=1` | card, `cargo xtask setup all` |
| `cargo test -p sumiya-ai`, with `--test-threads=1` | card, text and translation networks, dictionary |
| `cargo test -p sumiya-platform --test desktop`, with `--test-threads=1` | a desktop: shows notifications, opens a link |
| `cargo test -p sumiya-components --test install` | the folder `runtime/`; one test downloads 330 MB |
| `cargo test -p sumiya-metadata --test catalogue`, `-p sumiya-tracking --test services` | network |
| `cargo test -p sumiya-thumbnails --test explorer` | Explorer on Windows |
| `cargo test -p sumiya-i18n unused -- --ignored --nocapture` | nothing: lists messages no code mentions |

Each graphics provider has to be tested alone: `SUMIYA_TEST_PROVIDER=rtx|cuda|directml|webgpu`, TensorRT-RTX if you do not say on Windows and WebGPU on Linux. The tests of the text
networks draw their pages with the fonts of Windows, or with Noto Sans CJK on Linux.

The tests of extension processes put a seccomp listener on a process, and the kernel allows only one: under another supervisor, such as the sandbox of a container or of a coding agent, they
answer *Device or resource busy* or fail without a reason. Run them outside of it:

```sh
systemd-run --user --wait --pipe -E PATH="$PATH" --working-directory="$PWD" cargo test --locked -p sumiya-jvm -- --include-ignored
```

### Writing one

- The name is a sentence that says what holds: `a_drive_that_goes_away`, `every_change_can_be_taken_back`.
- Pictures, archives and answers of sites are made in the test. A file by others goes in `tests/fixtures` with its source, licence and digest.
- What needs a network, a card or a desktop is `#[ignore = "why"]`.
- What comes from outside is tested damaged, too large and too many, beside the good case.

## The interface without a window

With the feature `headless` the program draws to a file and plays a script. A normal build refuses these flags. Do not distribute tooling builds.

```sh
cargo build --locked -p sumiya --features headless
MANGA_DATA=/tmp/sumiya MANGA_SCREEN=library target/debug/sumiya \
  --size 1920x1080 --scale 1 --realtime --fps 15 --at 2.5 --snap library.png
```

```powershell
$env:MANGA_DATA = "C:\scratch"; $env:MANGA_SCREEN = "library"
target\debug\sumiya.exe --size 1920x1080 --scale 1 --realtime --fps 15 --at 2.5 --snap library.png
```

- `MANGA_SCREEN` is a place: `library`, `manga/3`, `read/12`, `settings/reader`… The full list is `first_route` in `crates/app/src/main.rs`.
- `--at` is the moment in seconds, `--size` in points, `--scale` 2 if you do not say. `--script FILE` plays keys and presses, `--tree FILE` writes what is on screen.
- `MANGA_MOBILE=32,0,24,0 … --size 412x915` draws the phone. The numbers are what the system covers: top, right, bottom, left.
- Look at a new screen at 720 × 520 and at 4K, in dark, light and AMOLED, in both languages.

**A journey** is a test that does the same and then asks the screen and the database what happened:

```rust
#[test]
fn typing_narrows_the_shelf_at_once() {
    let stage = Stage::new();                       // a temporary profile, in English
    let scene = stage.play("library", json!([
        tap(1.2, "library-search"),                 // seconds from the start, key of the element
        typed(1.6, "north"),
        key(2.0, "Enter"),
    ]));
    assert!(scene.has("library-search"));           // or .says("…"), .label("…")
    stage.library(|l| { /* what is in the database */ });
}
```

It goes in `library`, `manage`, `online` or `reader` of `crates/app/tests`. The keys are those given to elements in `crates/ui`: they are part of what the tests rely on.

## Android

Tools, variables and commands are in [ANDROID](../ANDROID.md#building). In short:

```sh
cargo clippy --locked --target aarch64-linux-android -p sumiya-android -- -D warnings      # no device needed
cargo xtask bridge                                        # after a change in crates/jvm-bridge/java
cd crates/android && rune android run --release           # builds, installs, starts
adb logcat -s Rune Sumiya                                 # panics and prints of Rust; the Kotlin half
adb shell am start -a android.intent.action.VIEW -d sumiya://library com.sumiya.mangareader
```

What does not depend on the system is tested on a computer. The Rust half of the package has no tests of its own. Those of the Kotlin half need `kotlinc` and Java, no device:

```sh
kotlinc crates/android/java/com/sumiya/mangareader/{DocumentIO,RequestQueue,WindowStart}.kt crates/android/tests/Native.kt \
  -include-runtime -d target/native-tests.jar && java -jar target/native-tests.jar
```

## Finding out what went wrong

- **Log:** JSON lines in `logs/` of the profile. The level is in **Settings → Diagnostics**; tokens, cookies and paths of the reader are masked.
- **Tests and examples** of extensions print it instead: `RUST_LOG=debug`.
- **State of the installation:** `sumiya doctor`. **Timings on a real profile:** `sumiya bench --rounds 50`.
- **An extension that does not start:** look for `extension process` in the log at level *debug*, then for `crash.log` in its folder below `jvm/`. To run it alone:
  `cargo run -p sumiya-jvm --example measure -- JAR CLASSES PACKAGE SOURCE`.
- **A network that is refused:** `sumiya upscale page.png --scale 2` prints the reason; `cargo run -p sumiya-inference --example page` tries one tile size and provider at a time.
- **The database** can be read with any SQLite program while Sumiya runs. Writing needs the functions Sumiya registers.
- **Page turns and scrolling:** `MANGA_MEASURE_UI=1 MANGA_SCREEN=read/12` on an optimised build; `MANGA_MEASURE_UI=start` times the start.

## Measuring

```sh
cargo bench -p sumiya-reader          # archives, pictures, layout
cargo bench -p sumiya-library         # 5,000 titles, 300,000 chapters
cargo bench -p sumiya-renderer        # resampling
cargo bench -p ext-repo               # reading a repository
```

Before and after, on the same machine and with nothing else running. [BENCHMARKS](BENCHMARKS.md) says how to make short runs.

## Before a pull request

```sh
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
cargo test --locked -p sumiya --features headless        # if the interface or a service changed
```

| Job of the CI | Runs |
| --- | --- |
| Format and Clippy, Tests | on Windows |
| Linux | Clippy and tests on Ubuntu 22.04, the oldest system releases are for |
| Android | Clippy for that target, `setup`, `bridge`, a package signed with a throwaway key |
| Licences and sources | `cargo deny` |
| Portable archive | `dist` and `verify`, after a merge and not on pull requests: run them yourself if you change `xtask` |

The subject of a commit is a sentence about what is now true for readers or developers, without prefixes: *A translation stays when a word is wider than its balloon*.

## A new version

1. `version` in the root `Cargo.toml`, then a build so that `Cargo.lock` follows.
2. `versionName` and `versionCode` in `crates/android/AndroidManifest.xml`; the package does not build if they differ.
3. `crates/app/assets/sumiya.manifest`, the title of [STATUS](../STATUS.md), the example in `.github/ISSUE_TEMPLATE/bug.yml`.
4. *Unreleased* in [CHANGELOG](../CHANGELOG.md) becomes the number.
5. [Publishing](BUILD.md#publishing-a-version).
