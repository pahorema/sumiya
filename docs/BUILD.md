# Building and publishing

How to work on the code, test it and look at it is in [DEVELOPMENT](DEVELOPMENT.md).

On Windows you need 64-bit Windows 11, Rust 1.100.1 MSVC and the Visual Studio Build Tools with the Windows SDK. On Linux, Rust 1.100.1, a C
compiler, `pkg-config` and, only for the window in which a site is checked by hand, the headers of WebKitGTK 4.1, version 2.40 or later:

```sh
sudo pacman -S --needed base-devel webkit2gtk-4.1                              # Arch
sudo apt install build-essential pkg-config libwebkit2gtk-4.1-dev              # Debian, Ubuntu
sudo dnf install gcc pkgconf-pkg-config webkit2gtk4.1-devel                    # Fedora
```

Without them everything but `sumiya-webview` builds: `cargo build --workspace --exclude sumiya-webview`. The commands below are the same on both
systems; where they start the program itself, it is `target/debug/sumiya` on Linux. The Android package has tools and commands of its own:
[ANDROID](../ANDROID.md).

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
| `MANGA_MOBILE` | only with the `headless` feature: the interface of Android, with this much of the window covered by the system (`32,0,24,0`: top, right, bottom, left) |
| `MANGA_FAKE` | only with the `headless` feature: made-up sources that answer without a network, `usual`, `missing` or `down` |
| `SUMIYA_SIGNING_KEY` | for `cargo xtask`: the private key itself, instead of `.secrets/release.key` |
| `SUMIYA_PUBLIC_KEY` | read while compiling, set by `cargo xtask dist`. A build without it accepts neither updates nor our own packages |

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

## Publishing a version

`cargo xtask key` makes the signing key once. Keep `.secrets/release.key` and a spare copy safe: it authorises updates for every installed copy.
Never put it in the repository or give it to the workflow. The signing commands also accept `SUMIYA_SIGNING_KEY`.

1. Change the [version number](DEVELOPMENT.md#a-new-version) and commit on `main`.
2. Run *Release archives* on that commit with the **public** key. It builds the Windows and Linux archives with `dist --public-key`.
   The Linux builds use Ubuntu 22.04: they run on that glibc or a newer one.
3. Put the archives, checksums and manifests from the workflow in `dist/`. Check each archive against its SHA-256 in the **run summary on GitHub**
   for that commit, not a file in the download. Run `cargo xtask verify ARCHIVE` on the system each archive is for.
4. Where the private key is, sign each **small** archive. Replace `DIGEST` with that archive’s SHA-256 from the run summary.
   The commands add files side by side in `dist/update`:
   ```sh
   cargo xtask sign dist/Sumiya-0.4.0-win-x64.zip --sha256 DIGEST --notes notes.txt --previous previous/update.json
   cargo xtask sign dist/Sumiya-0.4.0-linux-x64.tar.gz --sha256 DIGEST --notes notes.txt --previous previous/update-linux-x64.json
   cargo xtask sign dist/Sumiya-0.4.0-linux-aarch64.tar.gz --sha256 DIGEST --notes notes.txt --previous previous/update-linux-aarch64.json
   ```
5. Build the APK and its update with `cargo xtask android --notes notes.txt --previous previous/update-android-arm64.json`.
   Android also needs its [own tools and package key](../ANDROID.md#building).
6. Make one GitHub release with the archives, APK, `SHA256SUMS*.txt`, `manifest*.json` and **all the files** in `dist/update`.

`--previous` takes the last release’s `update*.json` for that system, with its `.sig` beside it. Without it, updates leave obsolete files in place.

For one computer, `cargo xtask dist --full --notes notes.txt --previous previous/update.json` builds and signs in one go. On Linux use the matching
previous manifest. This command empties `dist/update` for a native build, so run it before signing other archives or building the APK.

When Java or the bridge changes in `catalogue.json`, publish the components **before the application**:

1. Download `packages.json` and `packages.json.sig` from the current `components-1` release into `previous/`.
2. On Windows, with the signing key, run `cargo xtask setup` and `cargo xtask components --previous previous/packages.json`.
   The previous signature is checked and the list keeps all earlier versions. Only Windows packages the reduced Java runtime alongside the bridge.
3. Upload the new ZIP files from `dist/components/` to `components-1` first. Leave every previous ZIP in place.
   Then replace `packages.json` and `packages.json.sig` together with the ones from `dist/components/`.
