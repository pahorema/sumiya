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

A tag publishes. *Release* (`.github/workflows/release.yml`) builds every archive and the APK, signs them and makes the GitHub release, which appears only when all of it is there.

1. Change the [version number](DEVELOPMENT.md#a-new-version), commit on `main` and push.
2. Tag that commit. The first line is the title; what follows is shown to those who are offered the update, and opens the text of the release:
   ```sh
   git tag -a v0.5.0 -F notes.txt && git push origin v0.5.0
   ```
3. If a job fails nothing has been published. Correct it, then move the tag, or run the failed jobs again if the fault was outside.

Started by hand, the workflow builds the archives of any commit and stops there.

### The keys

| Key | Signs | On GitHub, in the environment `release` |
| --- | --- | --- |
| `.secrets/release.key`, made once by `cargo xtask key` | updates, checked by every installed copy | `SUMIYA_SIGNING_KEY` |
| `.secrets/android.p12` with `android.pass` | the APK, checked by Android | `ANDROID_KEYSTORE` in base64, `ANDROID_STORE_PASS` |

Whoever has the first can send an update to every installed copy; whoever loses either can send none any more. Keep the files outside of the repository with a spare copy: GitHub does not give a secret back.
The environment hands them only to tags `v*`, which only an administrator can make. They reach one job, `publish`, which builds nothing while they are there and never runs what it signs; those that compile
have the public key alone. Do not add steps, actions or caches to that job.

### On one computer

Without the workflow, `cargo xtask dist --full --notes notes.txt --previous previous/update.json` builds and signs in one go, and `cargo xtask android` with the same options does it for the
APK, with its [own tools](../ANDROID.md#building). An archive built elsewhere with `--public-key` is signed with `cargo xtask sign`, a package with `cargo xtask sign-android`, both with the SHA-256 it had where it was built.
Each adds its system to `dist/update.json`; the package comes last, because it also writes `dist/SHA256SUMS.txt`.

`--previous` takes `update.json` of the last release, with its `.sig` beside it. Without it, updates leave obsolete files in place.

### Where updates come from

A release has the archives, the APK, one `SHA256SUMS.txt` and one signed `update.json`, for every system. Installed copies read `update.json` of the **latest** release, download the small archive it names for their system and take
out of it only the files that changed. Copies up to 0.4.0 looked for each file by itself: they need one update by hand.

### Java and the bridge

When Java or the bridge changes in `catalogue.json`, publish the components **before the application**:

1. Download `packages.json` and `packages.json.sig` from the current `components-1` release into `previous/`.
2. On Windows, with the signing key, run `cargo xtask setup` and `cargo xtask components --previous previous/packages.json`.
   The previous signature is checked and the list keeps all earlier versions. Only Windows packages the reduced Java runtime alongside the bridge.
3. Upload the new ZIP files from `dist/components/` to `components-1` first. Leave every previous ZIP in place.
   Then replace `packages.json` and `packages.json.sig` together with the ones from `dist/components/`.
