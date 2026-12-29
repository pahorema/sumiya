# Status of Sumiya 0.5.2

## 0.5.2

- **Enhanced exports:** on Linux ARM64, seven pages written with PNG, WebP and JPEG XL, all in the chosen format. Those in black and white have the same pixels in all three. On seven pages in colour, next to JPEG
  at 95 (1,987 KB, SSIMULACRA2 88.6), JPEG XL at 95 took 1,265 KB with 90.3 and WebP at 95 1,167 KB with 86.4.
- **Not tried:** the same as for 0.5.1.

## Earlier checks: 0.5.1

- **Linux ARM64:** Arch Linux, Apple M5 Pro, WebGPU. Five black-and-white pages enhanced with MangaJaNai 1600p; the two compared with a build from before 0.3.3 have the same pixels.
- **Page formats:** on the same computer, a chapter of 21 pages saved in each format. `avifdec`, `djxl` and FFmpeg open the files. At the usual qualities 12.3 MB of PNG become 3.7 as AVIF, 5.5 as WebP, 5.9 as
  JPEG XL and 8.2 as JPEG. The same chapter, saved before, was compressed in 3 seconds as AVIF and in about 1 or less in the others; a second time nothing changed.
- **Enhanced exports:** ten pages written with PNG, WebP and JPEG XL. The six in black and white have the same pixels in all three. On seven pages in colour JPEG XL at 95 took 36% less than JPEG at 95, with a higher SSIMULACRA2
  score on each.
- **Not tried:** the same pages on Windows with TensorRT-RTX, CUDA and DirectML, and on Android. The part that changed is the same on every system. Saving in another format on a phone, where AVIF takes longest.

## Earlier checks: 0.5.0

- **Linux ARM64:** Arch Linux, Apple M5 Pro. The whole test suite, and the journeys through the interface on the computer and on the phone.
- **Android:** an emulator with Android 17, 120 Hz, drawn by the card of a computer. Scrolling and turning pages film by film, profiles switched with the process ended at each step, controllers made up by software,
  sync, backups and downloads in a folder of the device, enhancement, recognition and translation with the models installed. Sixty starts without a black screen.
- **Not tried:** a real phone, and so deep sleep, the speed of the models there, a real cloud drive or memory card, TalkBack and the keyboard on the screen. Android 10 and 11. An export that Android itself ends while it
  replaces a file can lose both: choose a new name.
- **Windows x64:** the code passes `cargo check` with the compiler for C left out, on the new version of Rune. Nothing was run there.
- **Known limit:** with a controller, the directional pad does not move through every menu of the reader.

## Earlier checks: 0.4.0

- **Linux ARM64:** Arch Linux, Apple M5 Pro. The whole test suite, the journeys through the interface, on the computer and on the phone, and real Java workers in
  their container.
- **Upgrade:** a profile of 0.3.4 with 5,500 titles and 300,000 chapters goes from schema 9 to 11 in 1.5 seconds, with a copy made first. 0.3.4 refuses the
  new schema and says why.
- **Android:** screens, menus, keyboard, large text, English and Italian, the three themes, portrait and landscape on an emulator with Android 17. Cloud document
  providers were only simulated, and no real phone was used.
- **Windows x64:** the program and its tests pass `cargo check` with the compiler for C left out. Nothing was run there.
- **Not tried:** a driver that restarts while a network runs, networks added by hand on Windows, signing in to AniList and MyAnimeList.

## Earlier checks: 0.3.3

- **Linux ARM64:** Arch Linux, Apple M5 Pro, Mesa Vulkan, Wayland. Native tests, the Rune reader journeys, real JVM workers under Landlock and seccomp, and
  signed Pepper&Carrot installation, reading, removal and rollback from the Keiyoushi repository. The base and full portable archives were checked for
  extraction, checksums, launch and reading a CBZ.
- **Reading:** verified frame timing on a 120 Hz screen and with a 240 fps off-screen script. The latter is not a measurement of a 240 Hz display.
  Inspected English and Italian screens, dark, light and AMOLED, including 720 × 520 and 3840 × 2160 pixels.
- **WebGPU:** all 22 official networks, one-tile comparisons, cancellation, sharing a request, text in five languages, corrections and translation.
  See [measurements and limitations](docs/BENCHMARKS.md). With no Vulkan adapter, the commands refused inference.
- **Data:** schema 9 preserves separate case-sensitive paths on Linux. A profile that had already merged two paths can recover only one history;
  it stays with the last recorded spelling. Tested a backup and restore, SQLite integrity and foreign keys, WebDAV with and without ETags, and two profiles
  exchanging reading progress and categories through WsgiDAV 4.4.1 on loopback.
- **Other systems:** cross-checked the Windows x64 and Linux x64 application with `cargo check`. These builds have not been run on their target systems.

## Earlier checks: 0.3.2

What was tested, what was not, and the limits we know of. Updated on 22 December 2026, on Windows 11 Pro 26300, Ryzen 5 5600X, 32 GB,
RTX 5070 with driver 621.47, 240 Hz monitor.

## Tested

- **Upgrade from 0.2:** four test profiles with schemas 1, 2 and 6. Titles, chapters, favourites, progress, downloaded files and local books
  match, integrity is checked, the copy made first exists.
- **Real sources:** Keiyoushi's repository (1,737 extensions), Webtoons, Pepper&Carrot and MangaDex from installation to reading. Of a sample
  of 20 extensions 16 work; two ask for a manual check by the site, two need an embedded browser Sumiya does not have.
- **Graphics card:** the 22 official networks on TensorRT-RTX, DirectML and CUDA; seams, cancellation, strips up to 128 megapixels.
- **Text:** drawn pages and pages of Pepper&Carrot in five languages.
- **Interface:** drawn without a window from 720 × 520 to 3440 × 1440 points, up to 4K, dark, light and AMOLED, in English and Italian.
- **Discord:** the status kept through page turns and three chapters, and taken away on closing, with a real Discord on the same
  computer.
- **Linux:** on Arch Linux for ARM, Apple M5 Pro, KDE Plasma 6.8 on Wayland. The whole test suite; the 22 official networks, text in five languages and
  translation on WebGPU; extensions made for the tests, confined, from checking the package to its pages; the real window, a second start, links,
  notifications, the window for sites; parts installed from their publishers.
- **Synchronisation:** 400 random histories on three devices with clocks out of step, all in agreement.

## Not tried for real

They need hardware, accounts or situations that were not there.

- AMD and Intel cards, a driver that hangs, graphics memory running out.
- On Linux: x86-64 computers (only the earlier command line under emulation), NVIDIA cards with TensorRT and CUDA, cards without 16-bit arithmetic, GNOME and other desktops, X11, an update of the application.
- Signing in to AniList and MyAnimeList, a hosted WebDAV service over TLS, a backup opened in the Mihon app.
- Touch, pen, controllers, Narrator, HDR monitors, battery and metered networks.
- A site's anti-bot check completed by hand in Sumiya's window.
- Slow network shares and archives over 4 GB.

## Known limits

- **Translation** is experimental. It gives the meaning, but gets names and tenses wrong. Vertical Japanese and Chinese are lettered in lines.
- **Local books:** sync matches progress and bookmarks by file content. Paths and the favourite flag of a local title stay on each computer.
- **Korean text:** up to 22% of characters wrong on hand-drawn comics, against 7% or less for the other languages.
- **Covers in Explorer:** Windows has to be able to start a separate process to draw them. Where it does not allow it, as on the test
  computer, Sumiya undoes the registration and says so.
- **Black and white networks** can still invent screentone on gradients and near edges. Flat fills in opaque grey pages are protected; noisy scans are not flat fills.
- **First use of a network on RTX:** TensorRT compiles it, 6 to 22 seconds. It does not happen again until the driver changes.
- **Updates and notifications** arrive only while Sumiya is open or in the notification area.
- **Signature:** the program has no commercial certificate, so SmartScreen may warn.
- **Speed on Linux:** WebGPU knows nothing special about any card. An RTX card is several times faster with TensorRT.
- **Translation on Linux** needs a card with 16-bit arithmetic: not the GeForce GTX 900 and 1000.
- **Extension isolation:** a host that already supervises system calls may not allow another seccomp listener. Check the isolation shown for the extension;
  reduced isolation does not offer the same protection as a container.
- **Checks of sites on Linux** open in WebKitGTK, which some sites trust less than Chrome.
- **Covers on GNOME:** its file manager only runs programs below `/usr`. Elsewhere Sumiya says so and leaves things as they are.
- **Fonts on Linux:** titles in Japanese, Chinese or Korean need a font with those letters, such as Noto Sans CJK.
- **Windows 11 before 24H2:** a black window may flash at the start. Windows 10 is not among the tested systems.
