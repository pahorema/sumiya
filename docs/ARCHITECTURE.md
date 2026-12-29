# Architecture

`x86_64-pc-windows-msvc`, Linux with glibc on `x86_64` and `aarch64`, and `aarch64-linux-android`. Everything Sumiya can do lives in crates without a
window. The interface and the command line reach it through `App` in `sumiya-services`; from the crates below they take types, and the services `App` hands them.

What happens at run time, step by step, is in [FLOWS](FLOWS.md); how to change something, in [HOWTO](HOWTO.md).

```mermaid
flowchart TB
  app["sumiya<br/>window, commands, hidden workers"] --> ui & cli & thumbnails & webview
  android["android<br/>package, activity"] --> ui
  ui["ui<br/>screens in Rune"] --> services & renderer
  cli["cli<br/>commands, JSON"] --> services
  services["services<br/>one App that ties everything together"] --> library & downloads & extensions & inference & ai & sync & tracking & components & reader & platform
  extensions --> jvm["jvm-bridge<br/>Java processes"]
  extensions --> repo["ext-repo<br/>repositories and HTTP"]
  metadata --> library
  services --> metadata
  ai --> inference & components
  downloads --> reader
  thumbnails["thumbnails<br/>covers in the file manager"] --> reader
  webview["webview<br/>checks of a site"] --> extensions
  reader --> files["files<br/>paths or documents"]
  library & downloads & extensions & inference & sync & tracking --> base
  base["core · exec · database · cache · diagnostics · i18n"]
```

| Crate | Job |
| --- | --- |
| `core` | identifiers, models, settings, errors, events, shared traits, tolerant text and search |
| `exec` | one Tokio runtime, two pools for disk and processor ordered by urgency, shared requests, event bus, orderly shutdown |
| `diagnostics` | rotating JSON logs with personal data masked, metrics with percentiles |
| `database` | SQLite in WAL mode, schema 11, migrations with a copy made first, sealed secrets |
| `cache` | bounded memory and disk caches, budgets worked out from the machine |
| `files` | the reader's own files, wherever the system lets them be: paths, or documents of Android |
| `reader` | archives, reading and writing pictures, page layout, scanning and watching folders, writing CBZ |
| `renderer` | resampling, textures, the shader for colour adjustments |
| `library` | titles, chapters, collections, search, history, statistics, local books, updates |
| `metadata` | the same work in different sources, AniList's public catalogue |
| `ext-repo`, `extensions`, `jvm-bridge` | repositories, installing and rolling back, isolated Java processes |
| `downloads` | queue, limits, verification, repair, export |
| `inference` | ONNX sessions on the GPU only, tiled enlargement, benchmark of the card |
| `ai` | text recognition, translation, panels, cleaning, dictionary |
| `components` | optional parts and updates of the application |
| `tracking`, `sync` | AniList, MyAnimeList, Discord; backups, Mihon, synchronisation, profiles |
| `platform`, `thumbnails` | power, network, secrets, notifications, file manager, controllers; covers in the file manager |
| `webview` | the window in which a person passes the check of a site; on Linux a program of its own |
| `android` | entry point, manifest, resources and Kotlin half of the Android package |
| `i18n` | texts in Fluent, plurals, dates, numbers |
| `xtask` | development runtime, packages, verification, licences |

## Rules

- **The interface thread never waits.** A view is a function of `Ui`. What a page needs starts with `ui.work` and ends with the page; what the reader
  asked for starts with `ui.act` and goes on without it. The answer comes back as a closure.
- **Every request carries a `Ctl`:** urgency, cancellation, and a time limit for what depends on others. Urgency can rise while the work is queued: a
  page that was only expected and becomes visible moves ahead without starting over.
- **Changes are announced after they are written**, with an `Event` on the bus. Whoever is looking updates only what changed. Settings are the exception: they
  apply at once and are saved right after.
- **Whatever comes from outside has a limit:** size, count, depth, time.
- **Unsafe code is confined** to `platform/src/{windows,linux,android}/sys`, `platform/src/kernel/vulkan.rs`, `jvm-bridge/src/os` and `worker.rs`,
  `thumbnails/src/com.rs` and `inference/src/gpu/dxgi.rs`. Everywhere else the compiler forbids it.
- **Systems differ in few places.** A crate that needs the system has a folder for each, with the same functions: `platform`,
  `jvm-bridge/src/os`, `reader/src/image/system`, `extensions/src/webview`, `i18n/src/system`, `ui/src/system`. Above them `cfg` only leaves out what does not exist
  on a system, or says where its profile and its programs are.
- **The reader's files are read through `sumiya-files`,** never through `std::fs`: on Android they are documents of other programs. Files of Sumiya are not, nor are
  the folders of a computer it writes to.

## Windows and Linux

| | Windows | Linux |
| --- | --- | --- |
| Drawing | Direct3D 12 | Vulkan, on Wayland or X11 |
| Networks on any card | DirectML | WebGPU over Vulkan |
| Extensions | AppContainer and a job | Landlock, a filter of system calls, and connections made by the application |
| AVIF and HEIC | Windows Imaging Component | libheif, if it is there |
| Passwords | DPAPI | the keyring of the desktop, or a file only the account can read |
| Notifications, power, network, metered lines | WinRT | D-Bus: Notifications, UPower, NetworkManager |
| File manager | registry, a library Explorer loads | desktop entries, menus of Dolphin and Nemo, a thumbnailer |
| Recent titles on the icon | jump list | actions of the desktop entry |
| Checks of a site by hand | WebView2, in the same program | WebKitGTK, in `sumiya-webview` |
| Data | `%LOCALAPPDATA%\MangaReader` | `$XDG_DATA_HOME/sumiya` |

What a Linux desktop does not have is left out, never fatal: without a keyring, a notification service or libheif the rest works.

A text that has to say something else on Linux has a second message with `-linux` after its key. It takes the place of the first there and
is dropped elsewhere. Android uses the texts of Linux, unless there is one with `-android`.

## Android

The kernel is the one of Linux, and `platform/src/kernel` has what they share. The rest is asked of the framework through `Host`, in Kotlin. The interface
is the same, with a frame for phones and measures for fingers. What works, what does not yet, and how to build it: [ANDROID](../ANDROID.md).

## A page, from disk to screen

1. `reading::plan` decides what to prepare from speed, direction, mode and memory.
2. `reading::Engine` asks for the bytes: from a book (`reader::Shelf`, with the index of the archive already in memory) or from the
   downloads, which ask the extension.
3. Decoding, margin trimming, resampling in linear light to the exact size in pixels, texture.
4. If enhancement is on, the original goes to the graphics card, visible part first; the result replaces it without moving anything
   and stays on disk under a key made of content, network and choices.

Very tall pages are prepared in bands of 2048 pixels, only those near the screen. Colour adjustments are a shader: moving a slider
costs one frame.

## Data

A profile is a folder: `reader.sqlite`, `chapters`, `covers`, `extensions`, `jvm`, `upscaled`, `components`, `backups`, `logs`. Further
profiles live in `profiles/<id>` and share the optional parts, the networks added by hand, the compiled ones and the log. The previous schema is copied to `backups/before-schema-…` before
every migration. Triggers call functions registered by `sumiya-database`: another program can read the tables, not write to them.

Works join titles from different sources. A local book is a title of source zero; its chapter is recognised by the digest of the file,
so moving or renaming it does not lose the progress.

Decisions: [extensions](adr/001-extensions.md), [graphics card](adr/002-gpu.md), [components](adr/003-components.md),
[synchronisation](adr/004-sync.md), [Android](adr/005-android.md).
