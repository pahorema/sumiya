# Benchmarks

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
