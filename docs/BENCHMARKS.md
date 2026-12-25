# Benchmarks

## 0.3.3 · Linux ARM64, before and after

Same machine and inputs on both sides: Apple M5 Pro, Arch Linux, Mesa 27.0.0-devel, Rust 1.100.1. **Before** is the source tree
before the changes below, not the Windows measurements further down. These are small comparisons, not promises for other machines.

| Operation | Before | After |
| --- | ---: | ---: |
| Apply 1,000 page sizes to an already open strip, µs | 2,817 | 4.24 |
| Plan 1,000 pages with split spreads, µs | 6.68 | 1.54 |
| Cut out an 800 × 2048 RGBA band, µs | 227 | 112 |
| Find margins, 1600 × 2400 scan, ms | 2.00 | 0.144 |
| Resize grey 1600 × 2400 to 933 × 1400, ms | 6.67 | 5.94 |
| Resize colour at the same sizes, ms | 22.29 | 19.07 |
| Cover 1600 × 2400 to 336 × 504, ms | 4.77 | 4.30 |
| Decode lossless WebP 1600 × 2400, ms | 17.26 | 16.84 |
| Library filtered by text, ms | 1.132 | 0.521 |
| Filter choices and counts, ms | 20.45 | 18.90 |
| Search hints, ms | 0.369 | 0.330 |
| Decode repository fixture, ms | 1.365 | 1.333 |

Criterion median estimates, optimised builds with `CARGO_PROFILE_BENCH_LTO=false CARGO_PROFILE_BENCH_CODEGEN_UNITS=16`.
The benches are `sumiya-reader` (`layout` and `reader`), `sumiya-renderer` (`resample`), `sumiya-library` (`library`, 5,000 titles and
300,000 chapters) and `ext-repo` (`catalog`). For the short runs use `--sample-size 12 --warm-up-time 0.1 --measurement-time 0.45 --noplot`
after `--`; individual groups can override this. For the old strip API, apply those same sizes one by one. Texture preparation and JPEG XL
timings varied too much to claim an improvement.

### Native window at 120 Hz

Release builds on Wayland, 3024 × 1890 at 150%, enhancement off, same directory of 56 JPEG pages (800 × 1200, FFmpeg `testsrc2`,
quality 3). Three separate runs per build on copies of one profile, reversing the order in the middle pair. Median of the three results
for each column. Each run has 32 back-and-forth turns, 48 sequential turns and 360 intervals for each scrolling exercise.
`MANGA_MEASURE_UI=1 MANGA_SCREEN=read/1`: page turns measure input to frame drawn, **not** screen presentation. Scrolling measures
the interval between drawn frames, ideally 8.33 ms on this screen.

| Milliseconds | Before median | After median | Before p95 | After p95 |
| --- | ---: | ---: | ---: | ---: |
| Back and forth | 3.095 | 1.079 | 7.246 | 6.555 |
| Reading on | 3.993 | 1.708 | 11.109 | 3.935 |
| Fast strip sweep | 8.251 | 8.284 | 10.394 | 9.385 |
| Wheel | 8.307 | 8.301 | 9.643 | 9.123 |

Median peak process RSS went from 1,486 to 1,271 MiB, user plus system CPU time from 11.80 to 11.39 seconds (`getrusage` for the
child process). These are not measurements of power consumption. The final texture count and size stayed at seven and 106,509,264 bytes.
Sequential p95 on the new build ranged from 3.245 to 4.646 ms; even this short exercise does not always fit a 4.17 ms budget.

### Vulkan and WebGPU

`cargo run --profile bench -p sumiya-inference --example page -- gray.png factor=2 tile=256 provider=webgpu rounds=3`.
The image was one frame of FFmpeg's `testsrc=s=479x479:r=1,format=gray`, chosen to exercise a tile-rounding boundary and flat greys.
Use separate `data=...` directories. This is a case where **both** tile counts change; a page that still needs the same grid will not see that gain.

| MangaJaNai 1200p, 2× | Before | After |
| --- | ---: | ---: |
| Tiles | 16 | 9 |
| Median with the network open, ms | 2,623 | 1,467 |
| Mean absolute difference from a single 640-pixel tile, out of 255 | 6.67 | 0.77 |
| Reported memory of the 256-pixel session, MiB | 320 | 324 |

The single-tile reference uses the corresponding processing of flat areas. In a solid 70 × 70 patch of the output at (265, 520),
pixels ranged from 0 to 252 before, and were all 105 afterwards. This does not imply identical results: the largest individual difference
from the single-tile reference was still 203 on this synthetic chart. In `tiles_match_the_whole_picture` (a different drawing with real dots
and fine lines), 0.0064% of MangaJaNai 1600p values differed by over four levels, with a maximum of eight.

`text_of_every_language` gave the same character error rates to the displayed precision on all nine drawn samples. The worst was 2.5%.
This is not a measurement of hand-lettered Korean. `translation_into_the_same_balloons` completed six language pairs. The median time for
the lettering and cleaning step was 16.5 ms, previously 62.5 ms. Different pairs use different text, so this is not a prediction for any one language.

## Historical measurements

Windows 11 Pro 26300, Ryzen 5 5600X, 32 GB, RTX 5070 12 GB with driver 621.47, 240 Hz monitor, Rust 1.100.1, release build. They hold
for this computer. Times are in milliseconds; where there is a comparison, version 0.2 was measured with its own executables on the same
machine.

## A real window, on a quiet computer

| | 0.2 | 0.3 |
| --- | ---: | ---: |
| From starting the program to its first screen with content, median | 376 | 96 |
| Slowest of six starts | 404 | 100 |
| Memory with the library open | 175 MB | 145 MB |
| Processor time in the first six seconds | 2.5 s | 0.8 s |
| Closing, everything saved | 67 | 80 |

A profile with 83 titles, brought over from 0.2. 0.3 paints the first frame while Direct3D is still getting ready. With the transparent window background, off by
default, it has to wait for the graphics card and takes 410. The very first start after copying the program is slower in both, because
Windows checks the file: 1.5 s here, up to 4.6 s for 0.2.

| Reader, 240 Hz | median | p95 | max |
| --- | ---: | ---: | ---: |
| 0.2, going back and forth between two pages | 1.35 | 7.61 | 8.64 |
| 0.3, going back and forth between two pages | 1.63 | 3.61 | 3.70 |
| 0.3, reading on through a book | 3.26 | 4.29 | 4.44 |
| 0.3, strip under a brisk wheel, time between frames | 4.16 | 4.69 | 7.30 |
| 0.3, strip swept at twelve windows in a third of a second | 4.16 | 6.49 | 13.71 |

The book is a 115 MB CBZ of 200 JPEG pages, 1600 × 2400. A page turn goes from the key to the drawn frame; scrolling measures the distance
between two frames, which at 240 Hz is 4.17. The time the monitor takes is not included. These are the figures of the median run of four; in
one of them a single page took 124 because of one slow texture upload. The 0.2 figures come from its own test, on smaller pages.

## Archives and pictures

| | 0.2 | 0.3 |
| --- | ---: | ---: |
| Any page of a ZIP of 3,000 | 12.8 | 0.009 |
| Any page of a ZIP of 200 large pages | 3.2 | 0.11 |
| Any page of a RAR | 1.35 | 0.10 |
| Solid 7z, 60 pages | 1,234 | 15.9 |
| JPEG 1600 × 2400 | 13.3 | 9.7 |
| PNG 1600 × 2400 | 26.8 | 22.6 |
| WebP 1600 × 2400 | 63 | 67 |

Version 0.2 opened the archive again for every page, 0.3 keeps the index. WebP is the one format that did not get faster.

## Library

5,000 made-up titles and 300,000 chapters, database on disk.

| | |
| --- | ---: |
| The whole library | 13 |
| Search while typing | 1.1 to 5.2 |
| Statistics of all time | 246 |
| Review of a year | 129 |
| Looking for duplicates | 248 |
| A month of the calendar | 100 |

## Sources

Medians over a home connection. The difference comes from the Java process, which now stays awake between requests.

| | 0.2 | 0.3 |
| --- | ---: | ---: |
| Filters | 712 | 18 |
| Preferences | 854 | 6 |
| Popular | 2,294 | 940 |
| Latest | 2,020 | 394 |
| Search | 1,826 | 490 |
| Title and chapters | 2,007 | 790 |
| First page of a chapter | 1,915 | 638 |

The first start of a Java process takes about 540.

## Page enhancement

Speed profile on an RTX 5070, session already open.

| | 0.2, TensorRT | 0.3, TensorRT | 0.3, DirectML | 0.3, CUDA |
| --- | ---: | ---: | ---: | ---: |
| 800 × 800, colour | 370 | 29 | 39 | 66 |
| 1600 × 2400, grey | 2,565 | 852 | 1,696 | 2,246 |
| Strip 800 × 12000 | 3,754 | 422 | 643 | 855 |

The 0.2 times include reading the file and writing a PNG, which 0.3 does elsewhere. For the same work on the card the gain is about 6, 2 and
4 to 9 times. The first time TensorRT meets a network it compiles it, 6 to 22 seconds.

## Text and translation

With everything loaded: recognition 60 to 110, translation 700 to 3,800 for a page. Wrong characters on pages drawn with comic fonts:
Japanese up to 3.6%, Chinese 6.7%, Italian 5.3%, English close to none, Korean up to 22%.

## On Linux

Arch Linux for ARM, Apple M5 Pro with its own graphics, Mesa 27.0.0-devel, Plasma on Wayland in a window nobody sees. Another computer, so these numbers say
nothing about Linux against Windows.

| | |
| --- | ---: |
| From starting the program to its first screen with content, median of four | 55 |
| The first start after extracting it | 304 |
| 800 × 800, colour, speed profile, WebGPU | 419 |
| 800 × 1200, grey, WebGPU | 3,690 |
| Strip 1600 × 20000, colour, through the disk, WebGPU | 18,200 |
| Text of a page | 175 to 580 |
| Translation of a page | 2,900 to 4,300 |

One tile of 256 × 256 on WebGPU, with the sums in half precision as the provider makes them, as Sumiya asks for them, and with the whole network in full
precision, as cards without 16-bit arithmetic get it. The error is the largest difference from full precision, out of 255.

| | half | error | as used | error | full |
| --- | ---: | ---: | ---: | ---: | ---: |
| 2× colour, FDAT M | 105 | 31 | 112 | 1.7 | 164 |
| 4× colour, FDAT M | 436 | 86 | 462 | 1.8 | 725 |
| 4× colour, FDAT XL | 1,829 | 88 | 1,997 | 1.5 | 3,221 |
| 2× grey | 157 | 3.6 | 157 | 3.6 | 195 |

## Repeating them

```powershell
cargo xtask dist
$env:MANGA_DATA = "C:\path\to\a\test\profile"
$env:MANGA_MEASURE_UI = "start"; target\release\sumiya.exe                                          # start
$env:MANGA_MEASURE_UI = "1"; $env:MANGA_SCREEN = "read/1"; target\release\sumiya.exe > reader.csv   # at least 50 pages
target\release\sumiya.exe bench --rounds 50                                                         # library and pages, no window
target\release\sumiya.exe calibrate                                                                 # graphics card
```
