# Building, testing, publishing

On Windows you need 64-bit Windows 11, Rust 1.100.1 MSVC and the Visual Studio Build Tools with the Windows SDK. On Linux, Rust 1.100.1, a C
compiler, `pkg-config` and, only for the window in which a site is checked by hand, the headers of WebKitGTK 4.1:

```sh
sudo pacman -S --needed base-devel webkit2gtk-4.1                              # Arch
sudo apt install build-essential pkg-config libwebkit2gtk-4.1-dev              # Debian, Ubuntu
sudo dnf install gcc pkgconf-pkg-config webkit2gtk4.1-devel                    # Fedora
```

Without them everything but `sumiya-webview` builds: `cargo build --workspace --exclude sumiya-webview`. The commands below are the same on both
systems; where they start the program itself, it is `target/debug/sumiya` on Linux.

```powershell
cargo run -p sumiya                        # window; profile in %LOCALAPPDATA%\MangaReader or ~/.local/share/sumiya
cargo run -p sumiya -- library             # command line
cargo xtask setup                          # Java and the bridge for extensions, in runtime/
cargo xtask setup all                      # DirectML or WebGPU, TensorRT, models, text and translation too
```

Without `setup` the local reader is complete. Development builds look for parts in `runtime/`; others install them from
**Settings → Components**.

## Variables

| Name | Effect |
| --- | --- |
| `MANGA_DATA` | data folder, instead of `portable.flag`, `%LOCALAPPDATA%\MangaReader` or `$XDG_DATA_HOME/sumiya` |
| `MANGA_RUNTIME` | folder with the optional parts, ahead of all others |
| `MANGA_TEXTURE_MIB`, `MANGA_CACHE_MIB` | limits for textures and enhanced pages |
| `MANGA_SCREEN` | first screen: `library`, `manga/3`, `read/12`, `settings/reader`… |
| `MANGA_MEASURE_UI` | `start` times the start and closes; `1` with `MANGA_SCREEN=read/N` times page turns and scrolling |

## Command line

`sumiya --help` lists the commands. The shell waits for them, as for any console program; without a command the window opens and the
terminal is free again. Answers are JSON; errors go to standard error with an exit code other than zero.

```powershell
$exe = "target\release\sumiya.exe"
$repo = & $exe repo https://github.com/keiyoushi/extensions/raw/repo/index.pb | ConvertFrom-Json
$repo.fingerprint   # compare it with the one its publisher shows before going on
& $exe repo $repo.url --trust $repo.fingerprint
& $exe install 1 eu.kanade.tachiyomi.extension.all.webtoons
& $exe browse (& $exe sources | ConvertFrom-Json | Where-Object language -eq en)[0].id "pepper"
& $exe upscale page.png --scale 2 --profile quality
& $exe text page.png --from ja --to en
& $exe bench
```

One executable does both jobs: it is a console program whose manifest asks Windows not to open a console when it is not started from
one (`consoleAllocationPolicy`, Windows 11 24H2).

On Linux it has one more job: file managers start it with `--thumbnail ARCHIVE PICTURE SIZE` for the cover of a comic. `RUNE_LINUX_FRAME=0` gives its
windows the frame of the desktop in place of their own.

## Tests

```powershell
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
cargo test -p sumiya --features headless                  # whole journeys without a window
```

Those that need a graphics card, a network or optional parts are `ignored` and say why:

```powershell
cargo test -p sumiya-inference -- --ignored --test-threads=1   # GPU, runtime and models
cargo test -p sumiya-ai -- --ignored --test-threads=1          # GPU and text models
cargo test -p sumiya-jvm --test live -- --ignored              # Java
cargo test -p sumiya-extensions --test online -- --ignored     # network, Keiyoushi's repository
cargo test -p sumiya-extensions --test sample -- --ignored     # twenty extensions, from search to first page
```

Each graphics provider has to be tested alone: `SUMIYA_TEST_PROVIDER=rtx|cuda|directml|webgpu`, TensorRT-RTX if you do not say on Windows and WebGPU
on Linux. The tests of the text networks draw their pages with the fonts of Windows, or with Noto Sans CJK on Linux. `-p sumiya-platform --test desktop -- --ignored` shows
real notifications and opens a link.

`cargo bench -p sumiya-reader`, `-p sumiya-library` and `-p sumiya-renderer` time the critical parts. Reference numbers are in
[BENCHMARKS](BENCHMARKS.md).

## Screenshots without a window

Build with `--features headless` to draw a screen to a file and play a script, including with optimisations on.
A normal build rejects these flags rather than opening a window. Do not distribute tooling builds.

```powershell
cargo build --locked -p sumiya --features headless
$env:MANGA_DATA = "C:\scratch"; $env:MANGA_SCREEN = "library"
target\debug\sumiya.exe --size 1920x1080 --scale 1 --realtime --fps 15 --at 2.5 --snap library.png
```

`MANGA_FAKE=usual` adds made-up sources that answer without a network. Neither exists in the distributed builds.

## Publishing a version

```powershell
cargo xtask key                              # only once: the key stays in .secrets/
cargo xtask components                       # reduced Java and the bridge, with a signed list
cargo xtask dist --full --notes notes.txt    # archives, update, digests, manifest in dist/
cargo xtask verify dist\Sumiya-0.3.3-win-x64.zip
```

On Linux the same commands make `Sumiya-0.3.3-linux-x64.tar.gz` (or `linux-aarch64`; `dist --target x86_64-unknown-linux-gnu` builds the one for the other
processor, given its compiler and libraries), with `SHA256SUMS-linux-x64.txt` and `manifest-linux-x64.json`, and
the part of `dist/update` for that system. A program runs on the glibc it was built with and on newer ones, so releases are built on the oldest
distribution they are for; the CI uses Ubuntu 22.04. `components` is only needed on Windows: the bridge is the same everywhere, and Java for Linux comes
from its authors.

- `dist` builds with the public key inside, removes the folders of this computer from the program, collects the licences and writes
  reproducible archives: sorted names, fixed dates.
- `verify` extracts to a temporary folder, compares every file with its digest, looks for private files and personal paths, starts the
  program without development variables and opens a test book.
- On GitHub a release holds the archives of every system, their `SHA256SUMS` and `manifest` files, and the content of every `dist/update`. The packages of
  `dist/components` live in a release of their own, `components-1`, which every installed copy points to.

The key in `.secrets/release.key` authorises updates for every existing copy. It never goes into the repository, and it needs a copy
somewhere safe.
