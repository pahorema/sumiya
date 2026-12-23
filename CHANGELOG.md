# Changelog

## Unreleased

### Linux
- Sumiya runs on Linux, on Wayland and X11, for x86-64 and ARM computers. Everything is there: extensions in isolated processes, enhancement, text and
  translation, notifications, the notification area, controllers, comics and covers in the file manager, sync, updates.
- Extensions are shut in with Landlock and a filter of system calls, and cannot reach the computer they run on.

### Graphics card
- On Linux pages are enhanced, read and translated on any card with Vulkan: AMD, Intel, NVIDIA, Apple, Qualcomm, old ones included. On Windows DirectML
  already did this for every DirectX 12 card. TensorRT and CUDA are there for NVIDIA cards on both.

### Fixed
- Extensions update. Since 0.3.0 every update of an installed extension failed with an error of the database.
- On Linux online sources start. The first files published for Linux looked for Java where Windows keeps it, and the page of the extensions never got past
  the first step.
- Alternative titles that come from sync or from a tracking service are found by the search.
- A translation no longer disappears when one of its words is wider than the balloon.

## 0.3.2

- The Discord status stays for as long as you read. In 0.3.1 Sumiya took a silent Discord for one that had been closed, and the status went away after a few seconds.

## 0.3.1

- The Discord status works. In 0.3.0 the switch did nothing: Sumiya was not registered with Discord, and the first chapter opened was never announced.
- The settings say whether your friends can see the status, and if not, why. It also comes back after Discord is closed and opened again.
- Bookmarks, other editions and the colour of the cover are always there from the first chapter opened. They could be missing until the next one.

## 0.3.0

Sumiya rewritten from the ground up: same profile, same progress, almost everything else is new.

### Reading
- Chapters flow into one another, strips can be any length, and reading resumes at the exact point, even inside a page.
- Zoom on the pointer, temporary zoom, a lens, inertia, reading panel by panel, automatic scrolling, several windows.
- An overview of the pages, previews on the slider, bookmarks, favourite pages and notes.
- Brightness, contrast, gamma, levels, saturation, temperature and sharpness in real time; preferences for everything, a source, a title or a volume.
- Any page of an archive in a fraction of a millisecond, solid RAR and 7z, TAR, ComicInfo.

### Library
- A home page to arrange, manual and smart collections with rules, tags, ratings, notes, reading states.
- Instant search that forgives typos, knows alternative titles and looks inside the text recognised on the pages.
- Folders that follow themselves: moved or renamed files keep their progress.
- A release calendar with predictions, duplicates, editions of the same work, undo for changes made in bulk.
- Hidden scanlators are neither listed nor counted as unread.
- Statistics with goals, streaks, habits and a review of the year to export as pictures.

### Sources and downloads
- Extensions stay awake between requests, each in an isolated process without access to your files.
- One search across all sources, with results grouped by work, and a Discover page.
- One queue with priorities, schedules, bandwidth limits, verification and repair, and chapters kept ready ahead of time.
- Back to the previous version of an extension, on its own if the new one does not start.

### Graphics card
- Pages enhanced two to nine times faster, starting from the visible part, even on huge strips.
- Your own ONNX models, a benchmark of the card, comparison side by side or with a slider, preparation while the computer is idle.
- Text recognition in five languages, translation lettered into the balloons (experimental), a Japanese dictionary. All on your computer.

### Data
- Verified automatic backups, exchange with Mihon, sync between computers over a folder or WebDAV, encrypted if you like.
- Separate profiles for several people. AniList, MyAnimeList and Discord, only if you connect them.

### Looks
- A new interface with tabs, context menus, multiple selection and a command palette with Ctrl+K.
- Dark, light, AMOLED and custom themes, and a colour taken from the cover.
- Complete in English and Italian. Another language is one more file.

### Distribution
- A base archive of about 45 MB. Everything else is installed from the settings, with digests and signatures checked.
- Optional, signed updates that can be undone.

### Good to know
- At the first start the 0.2 database is copied to `backups` and upgraded. Version 0.2 cannot open it any more.
- `manga-reader.exe` is gone: its commands are in `sumiya.exe`. Delete the old one if you extract over 0.2.
- Windows 10 is no longer tested.
