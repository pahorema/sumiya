# Status of Sumiya 0.3.2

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
- **Synchronisation:** 400 random histories on three devices with clocks out of step, all in agreement.

## Not tried for real

They need hardware, accounts or situations that were not there.

- AMD and Intel cards, a driver that hangs, graphics memory running out.
- Signing in to AniList and MyAnimeList, a real WebDAV server, a backup opened in the Mihon app.
- Touch, pen, controllers, Narrator, HDR monitors, battery and metered networks.
- A site's anti-bot check completed by hand in Sumiya's window.
- Slow network shares and archives over 4 GB.

## Known limits

- **Translation** is experimental. It gives the meaning, but gets names and tenses wrong. Vertical Japanese and Chinese are lettered in lines.
- **Korean text:** up to 22% of characters wrong on hand-drawn comics, against 7% or less for the other languages.
- **Covers in Explorer:** Windows has to be able to start a separate process to draw them. Where it does not allow it, as on the test
  computer, Sumiya undoes the registration and says so.
- **4× black and white networks** can invent screentone in flat areas, with small differences along the seams.
- **First use of a network on RTX:** TensorRT compiles it, 6 to 22 seconds. It does not happen again until the driver changes.
- **Updates and notifications** arrive only while Sumiya is open or in the notification area.
- **Signature:** the program has no commercial certificate, so SmartScreen may warn.
- **Windows 11 before 24H2:** a black window may flash at the start. Windows 10 is not among the tested systems.
