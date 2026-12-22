# Building, testing, publishing

You need 64-bit Windows 11, Rust 1.100.1 MSVC and the Visual Studio Build Tools with the Windows SDK.

```powershell
cargo run -p sumiya                        # window, profile in %LOCALAPPDATA%\MangaReader
cargo run -p sumiya -- library             # command line
cargo xtask setup                          # Java and the bridge for extensions, in runtime/
cargo xtask setup all                      # DirectML, TensorRT, models, text and translation too
```

Without `setup` the local reader is complete. Development builds look for parts in `runtime/`; others install them from
**Settings → Components**.

## Variables

| Name | Effect |
| --- | --- |
| `MANGA_DATA` | data folder, instead of `portable.flag` or `%LOCALAPPDATA%\MangaReader` |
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

`cargo bench -p sumiya-reader`, `-p sumiya-library` and `-p sumiya-renderer` time the critical parts. Reference numbers are in
[BENCHMARKS](BENCHMARKS.md).

## Screenshots without a window

Development builds with `--features headless` draw a screen to a file and can play a script:

```powershell
$env:MANGA_DATA = "C:\scratch"; $env:MANGA_SCREEN = "library"
target\debug\sumiya.exe --size 1920x1080 --scale 1 --realtime --fps 15 --at 2.5 --snap library.png
```

`MANGA_FAKE=usual` adds made-up sources that answer without a network. Neither exists in release builds.

## Publishing a version

```powershell
cargo xtask key                              # only once: the key stays in .secrets/
cargo xtask components                       # reduced Java and the bridge, with a signed list
cargo xtask dist --full --notes notes.txt    # archives, update, digests, manifest in dist/
cargo xtask verify dist\Sumiya-0.3.1-win-x64.zip
```

- `dist` builds with the public key inside, removes the folders of this computer from the program, collects the licences and writes
  reproducible ZIPs: sorted names, fixed dates.
- `verify` extracts to a temporary folder, compares every file with its digest, looks for private files and personal paths, starts the
  program without development variables and opens a test book.
- On GitHub a release holds the ZIPs, `SHA256SUMS.txt`, `manifest.json` and the content of `dist/update`. The packages of
  `dist/components` live in a release of their own, `components-1`, which every installed copy points to.

The key in `.secrets/release.key` authorises updates for every existing copy. It never goes into the repository, and it needs a copy
somewhere safe.
