<div align="center">

<img src="crates/app/assets/sumiya.svg" width="168" alt="">

# Sumiya

**The manga reader for Windows and Linux that starts at once, scrolls at 240 Hz and sharpens pages with your graphics card.**

[![CI](https://github.com/pahorema/sumiya/actions/workflows/ci.yml/badge.svg)](https://github.com/pahorema/sumiya/actions/workflows/ci.yml)
[![Release](https://img.shields.io/github/v/release/pahorema/sumiya?color=fd83ab)](https://github.com/pahorema/sumiya/releases/latest)
![Windows 11](https://img.shields.io/badge/Windows%2011-24H2%2B-151829)
![Linux](https://img.shields.io/badge/Linux-Wayland%20%C2%B7%20X11-151829)
![Rust](https://img.shields.io/badge/Rust-1.100-151829)
[![MIT](https://img.shields.io/badge/licence-MIT-151829)](LICENSE)

[Download](https://github.com/pahorema/sumiya/releases/latest) · [What's new](CHANGELOG.md) · [Known limits](STATUS.md)

<img src="docs/media/library.png" alt="The library">

</div>

Sumiya is on screen in a tenth of a second. It reads your files, follows your sources and remembers where you stopped, even halfway down an endless strip. It is written in
Rust and drawn directly with Direct3D 12 or Vulkan: no browser in a window, no account, no telemetry. Whatever it computes, it computes on
your computer.

<table>
<tr>
<td width="50%"><img src="docs/media/page.jpg" alt="A page in Japanese"></td>
<td width="50%"><img src="docs/media/translated.jpg" alt="The same page in English"></td>
</tr>
<tr>
<td colspan="2"><b>Translation on the page</b> (experimental). Reads five languages, cleans the balloons and letters them again. Nothing leaves your computer.</td>
</tr>
<tr>
<td><img src="docs/media/title.png" alt="A title"></td>
<td><img src="docs/media/statistics.png" alt="Reading statistics"></td>
</tr>
<tr>
<td><b>A library that keeps itself in order.</b> Smart collections, tags, editions of the same work, and a search that forgives typos.</td>
<td><b>Statistics that stay yours.</b> Habits, streaks, goals, and a review of the year to share as pictures.</td>
</tr>
</table>

## What it does

- **Opens everything:** folders, pictures, CBZ, CBR, CB7, CBT, EPUB; JPEG, PNG, WebP, JPEG XL, and AVIF and HEIC through the system.
- **Reads your way:** single pages, spreads, vertical, webtoon strips, right to left or left to right, chapter after chapter, panel by panel.
- **Enhances pages** with MangaJaNai, IllustrationJaNai or your own ONNX model, on the graphics card only: TensorRT-RTX or CUDA on NVIDIA, DirectML or WebGPU on every other.
- **Runs Mihon and Tachiyomi extensions**, each confined to a process that cannot see your files. You choose the repositories.
- **Downloads** with priorities, schedules and bandwidth limits, checks the files, keeps the next chapters ready, exports CBZ with ComicInfo.
- **Keeps count:** AniList and MyAnimeList, automatic backups, exchange with Mihon, encrypted sync over a folder or WebDAV.
- **Adapts:** dark, light, AMOLED and custom themes, every shortcut editable, controllers, from 720 × 520 to 4K. English and Italian.

## Getting started

1. Download **`Sumiya-…-win-x64.zip`**, or **`Sumiya-…-linux-x64.tar.gz`** (`linux-aarch64` for ARM), from the
   [latest release](https://github.com/pahorema/sumiya/releases/latest), extract the folder, open `sumiya.exe` or `sumiya`.
   On Android open **`Sumiya-…-android-arm64.apk`** and allow the installation.
2. Drop a comic on the window, or add a folder in the settings.
3. Add the rest when you need it, from **Settings → Components**: online sources, graphics card, text and translation. Every part
   comes from whoever publishes it and is verified before use.

The **`-full`** archive (Windows, Linux on ARM) already contains Java and the libraries for the graphics card, for computers without a network. The enhancement models are
always a separate download, because their licence forbids commercial use.

> [!NOTE]
> Sumiya has no commercial signature, so Windows may warn you the first time. Compare the ZIP with `SHA256SUMS.txt`.

**Coming from 0.2?** Replace the files and keep the `data` folder. The database is copied to `backups` and upgraded at the first start.

## Requirements

- **Windows:** 64-bit Windows 11 24H2 or later. A DirectX 12 card to enhance pages.
- **Linux:** 64-bit with glibc 2.35 or later. A card with Vulkan 1.1 to enhance pages, kernel 5.13 to isolate extensions. If they are there Sumiya uses libheif for AVIF and
  HEIC, WebKitGTK 4.1 (2.40 or later) to pass the check of a site by hand, and the keyring of the desktop.
- **Android:** version 10 or later on ARM64, with Vulkan 1.1. A first version: it reads your own comics and online sources, without
  enhancement. See [ANDROID](ANDROID.md).

Translating takes at least 5 GB of graphics memory. Tested on an RTX 5070 with Windows and on an Apple M5 Pro with Linux: other cards go through the same
libraries, but were not tried. [STATUS](STATUS.md) says exactly what was.

## For developers

```powershell
cargo run -p sumiya
```

That is enough for the local reader. [Contributing](CONTRIBUTING.md) · [Developing](docs/DEVELOPMENT.md) · [Architecture](docs/ARCHITECTURE.md) ·
[Flows](docs/FLOWS.md) · [How to](docs/HOWTO.md) · [Building and publishing](docs/BUILD.md) · [Android](ANDROID.md) · [Benchmarks](docs/BENCHMARKS.md) ·
[Security](SECURITY.md)

## Licences and content

Sumiya's code is under the [MIT licence](LICENSE). It contains no comics, distributes none and does not say where to find any. Respect the authors' rights and the rules of the sites
you use. The work of others it stands on is listed in [THIRD_PARTY_NOTICES](THIRD_PARTY_NOTICES.md).

The library above is made up, covers included. The pages are from [Pepper&Carrot](https://www.peppercarrot.com) by David Revoy,
[CC BY 4.0](https://creativecommons.org/licenses/by/4.0/), with two balloons lettered in Japanese for the example.
