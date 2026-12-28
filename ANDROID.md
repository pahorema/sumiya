# Sumiya on Android

The same application as on Windows and Linux: same crates, same database, same interface, fitted to a phone or a tablet.
Android 10 or later, ARM64, Vulkan 1.1. Why it is made this way: [ADR 005](docs/adr/005-android.md).

## Building

Everything runs in a terminal, natively on Linux ARM64 as well. There is no Gradle and no Android Studio.

| Tool | Version used |
| --- | --- |
| Rust | 1.100.1, with the target `aarch64-linux-android` |
| Android SDK | platform 36, build-tools 37.0.0, platform-tools |
| Android NDK | 31.0.16996043 (r31 beta 1, in the beta channel) |
| JDK | Temurin 27 |
| Kotlin | `kotlinc` 2.5.0 |
| Rune CLI | the revision in `Cargo.toml` |

```sh
rustup target add aarch64-linux-android
sdkmanager --channel=1 "platforms;android-36" "build-tools;37.0.0" "platform-tools" "ndk;31.0.16996043"
cargo install --locked --git https://github.com/anomalyco/rune --rev b78a8852b1348eb025400c1cc30b784f3bc2955b rune-cli

export ANDROID_HOME=~/Android/Sdk ANDROID_NDK_HOME=~/Android/Sdk/ndk/31.0.16996043 JAVA_HOME=~/Android/jdk
cargo xtask setup                   # once: Java 21 and the classes of Suwayomi, in runtime/
cargo xtask bridge                  # what extensions run on, in crates/android/res/raw/bridge.jar
cd crates/android
rune android build --release        # target/android/sumiya-android/sumiya-android-arm64-v8a.apk
rune android run --release          # the same, then installs and starts it with adb
```

- **`bridge.jar`** is not in the repository, and the package cannot be built without it. Make it again after a change in `crates/jvm-bridge/java`.
- **Linux ARM64.** The NDK has to be the one for this processor, which Google publishes since r31, with
  `toolchains/llvm/prebuilt/linux-x86_64` leading to `linux-arm64`; the SDK tools that are Java run as they are.
- **Platform names.** The CLI of Rune reads whole numbers only: `android-36` is found, `android-37.0` is not.
- **D8** prints `Unexpected error during rewriting of Kotlin metadata` with Kotlin 2.5. They are warnings about reflection on Kotlin classes, which nothing here does.
- **Signature.** Without a key the CLI makes a debug one, good for trying and not for publishing. For a release:
  `RUNE_ANDROID_KEYSTORE`, `RUNE_ANDROID_STORE_PASS`, `RUNE_ANDROID_KEY_ALIAS`, `RUNE_ANDROID_KEY_PASS`.
- **Version.** It is also in `crates/android/AndroidManifest.xml`, where 1.2.3 has the `versionCode` 10203; the build fails if either differs from `Cargo.toml`.

The workflow *Release* builds and signs what is published ([BUILD](docs/BUILD.md#publishing-a-version)). On a computer `cargo xtask android --notes notes.txt`, with `--previous`, builds `bridge.jar` and the package with the keys of the releases and leaves it in `dist/`, with its digest and its part
of `update.json`. It signs updates like the other systems and the package with `.secrets/android.p12` (alias `sumiya`, password in `android.pass`), or with the
key in the variables above. Android accepts a new version only with the same key: whoever loses it can no longer update existing copies.

Checks without a device:

```sh
export CC_aarch64_linux_android=$NDK_BIN/aarch64-linux-android29-clang AR_aarch64_linux_android=$NDK_BIN/llvm-ar
export CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER=$CC_aarch64_linux_android      # NDK_BIN: …/prebuilt/*/bin
cargo clippy --locked --target aarch64-linux-android -p sumiya-android -- -D warnings

cargo build -p sumiya --features headless                                       # the phone, drawn on a computer
MANGA_MOBILE=32,0,24,0 MANGA_SCREEN=library target/debug/sumiya --size 412x915 --snap phone.png
```

`MANGA_MOBILE` is what the system covers of the window: top, right, bottom, left.

## What is there

**Library.** Folders are followed through the Storage Access Framework, with a permission that survives restarts. CBZ, CBR, CB7, CBT, EPUB and folders of pictures are
read in place, from the device or from any program that offers documents. Files open from the file manager and from "Share".
When another application shares a file only temporarily, Sumiya keeps a copy of the last 20 such files, even if you add them to the library.
Collections, search, history, statistics, backups, exchange with Mihon and sync, over WebDAV or in a folder, work as on a computer.

**Folders to write in.** Sync, automatic backups and downloads can go to a folder of the reader's, on the device or of a cloud drive that writes whole files. Downloads are saved there as CBZ and can be moved both ways. If the
folder does not answer, downloads wait and the page asks to connect it again; nothing is taken for lost. Enhanced pages stay in the private cache.

**Reader.** The whole engine, drawn with Vulkan: single, vertical, double and strip, bands for tall pages, colour adjustments, panel by panel. One page at a time by
default. Swipe or touch the sides to turn, pinch or touch twice to zoom, hold for the menu, touch the middle for the bars. With gesture navigation, on Android 12 and later, Back and Home are the
system's own also with the bars hidden; with three buttons, and on Android 10 and 11, a swipe from the very edge turns the page.

**Enhancement, text and translation.** ONNX Runtime with WebGPU is a part to install, about 57 MB to download, with the networks beside it. Everything runs on the graphics card, never on the processor. Automatic work stops on
battery, unless allowed, and when the phone is too warm; work asked for by hand stops only for heat. Translation needs a card with 16-bit arithmetic.

**Controllers.** Buttons, sticks, triggers and directional pad, several at once. *Settings → Reading → Controller buttons* changes what they do.

**Profiles.** *Settings → Profiles*. Switching closes the services, ends the process and opens the other library in a new one. A download pauses and goes on when its profile is open again.

**Extensions.** Those of Mihon, from the repositories the reader adds, with sources, discovery, search, downloads and new chapters. They need no component to
download. Each runs in an isolated process of Android, without permissions, files or network of its own: Sumiya opens the connections. The package has to be signed with the key of its
repository. Preferences and cookies are kept, sites that ask for a check open in the browser of the system, and scripts run in an empty page of it.

**Interface.** On a phone the main places are at the bottom. Turn the phone sideways and the same places move to the left. More holds the others, search, incognito and offline mode. Search opens recent titles and searches. There are no tabs. The heading slides away as you scroll down and comes back on the way up. More → Search titles and commands is the palette of the computer. The button next to library search opens Filters, Sort and View, at the side in landscape. Long forms fill the screen. In Settings, open a section and use Back to return to the list. Links such as `sumiya://settings` and `sumiya://settings/reader` open these pages directly.

Back closes a menu, sheet or selection first, then goes back, then leaves. Tap the middle of a page for the reader controls. On a phone, options and thumbnails sit at either end of the page number.

**System.**

| | |
| --- | --- |
| Storage | profile in the private folder; documents through `Host` and `SafDocuments`; exports through the chooser of the system |
| Permissions | network, a foreground service for downloads and a lock to keep the processor awake; notifications, asked for when they are turned on. None for storage |
| Lifecycle | progress is written when the window goes; the page comes back after the process was ended; folders are looked at on return. Downloads go on with the screen off or the task swiped away. Other automatic work on the network waits. If Android stops the service, open Sumiya to go on |
| Memory | the page cache follows what is free; a warning of the system, or leaving the window, empties covers and idle connections to the database and closes the books nobody is reading |
| Drawing | an idle page draws nothing. While it scrolls the whole surface is drawn; a small thing that moves for a while, such as a progress bar, redraws only its place |
| Notifications | a channel for each kind, buttons and links back into Sumiya. One notification follows the queue, with progress and Pause. With download notifications off the service gives Android a silent notice without progress |
| Updates | found and checked by Sumiya, installed by Android with the consent of the person |
| Also | full screen while reading, screen kept on, battery and metered networks, HEIC and AVIF through the system, secrets in the Android keystore, titles read last on the icon, `sumiya:` links |

## Still to port

| | What is missing |
| --- | --- |
| Extensions that need a browser of their own | the system gives none to isolated processes |
| A cache elsewhere | enhancement works in it while it runs: a card that can be taken out is not a place for it |
| Discord, several windows, tray | no place for them on Android |
| x86-64, 32-bit ARM | only `arm64-v8a` is built |

## Where things are

| | |
| --- | --- |
| `crates/android` | entry point, manifest, resources, Kotlin (`SumiyaApp`, `MainActivity`, `Host`, `DownloadService`, `SafDocuments`, `Installer`; for extensions `Workers`, `ExtensionService`, `Scripts` and `CheckActivity`) |
| `crates/jvm-bridge/java` | what serves extensions: `shared` everywhere, `android` here, `desktop` elsewhere |
| `crates/files` | the reader's files: `std::fs`, or whoever keeps the documents |
| `crates/platform/src/android` | the Rust half of `Host`; JNI only in `sys` |
| `crates/platform/src/kernel` | what Linux and Android have in common |
| `crates/ui/src/system` | dialogs, bars and lifecycle, one file for each kind of system |
| `crates/ui/src/shell.rs`, `theme.rs` | the frame of a phone, measures for fingers |
