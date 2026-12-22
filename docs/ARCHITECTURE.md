# Architecture

`x86_64-pc-windows-msvc` only. Everything Sumiya can do lives in crates without a window; the interface and the command line sit
on top of `sumiya-services` and see nothing else.

```mermaid
flowchart TB
  app["sumiya<br/>window, commands, hidden workers"] --> ui & cli
  ui["ui<br/>screens in Rune"] --> services & renderer
  cli["cli<br/>commands, JSON"] --> services
  services["services<br/>one App that ties everything together"] --> library & downloads & extensions & inference & ai & sync & tracking & components & reader & platform
  extensions --> jvm["jvm-bridge<br/>Java processes"]
  extensions --> repo["ext-repo<br/>repositories and HTTP"]
  metadata --> library
  services --> metadata
  ai --> inference
  library & downloads & extensions & inference & sync & tracking --> base
  base["core · exec · database · cache · diagnostics · i18n"]
```

| Crate | Job |
| --- | --- |
| `core` | identifiers, models, settings, errors, events, shared traits, tolerant text and search |
| `exec` | one Tokio runtime, two pools for disk and processor ordered by urgency, shared requests, event bus, orderly shutdown |
| `diagnostics` | rotating JSON logs with personal data masked, metrics with percentiles |
| `database` | SQLite in WAL mode, schema 8, migrations with a copy made first, sealed secrets |
| `cache` | bounded memory and disk caches, budgets worked out from the machine |
| `reader` | archives, pictures, page layout, scanning and watching folders, writing CBZ |
| `renderer` | resampling, textures, the shader for colour adjustments |
| `library` | titles, chapters, collections, search, history, statistics, local books, updates |
| `metadata` | the same work in different sources, AniList's public catalogue |
| `ext-repo`, `extensions`, `jvm-bridge` | repositories, installing and rolling back, isolated Java processes |
| `downloads` | queue, limits, verification, repair, export |
| `inference` | ONNX sessions on the GPU only, tiled enlargement, benchmark of the card |
| `ai` | text recognition, translation, panels, cleaning, dictionary |
| `components` | optional parts and updates of the application |
| `tracking`, `sync` | AniList, MyAnimeList, Discord; backups, Mihon, synchronisation, profiles |
| `platform-windows`, `thumbnails` | power, network, secrets, notifications, Explorer, controllers; covers in Explorer |
| `i18n` | texts in Fluent, plurals, dates, numbers |
| `xtask` | development runtime, packages, verification, licences |

## Rules

- **The interface thread never waits.** A view is a function of `Ui`. Work starts with `ui.work` or `ui.act`, and the answer comes back
  as a closure if the page that asked still exists.
- **Every request carries a `Ctl`:** urgency, cancellation, deadline. Urgency can rise while the work is queued: a page that was only
  expected and becomes visible moves ahead without starting over.
- **Changes are announced after they are written**, with an `Event` on the bus. Whoever is looking updates only what changed.
- **Whatever comes from outside has a limit:** size, count, depth, time.
- **Unsafe code is confined** to `platform-windows/src/sys`, `jvm-bridge/src/win.rs`, `worker.rs`, `thumbnails` and the tensor loans of
  `inference`. Everywhere else the compiler forbids it.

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
profiles live in `profiles/<id>` and share only the optional parts. The previous schema is copied to `backups/before-schema-…` before
every migration. Triggers call functions registered by `sumiya-database`: another program can read the file, not write to it.

Works join titles from different sources. A local book is a title of source zero; its chapter is recognised by the digest of the file,
so moving or renaming it does not lose the progress.

Decisions: [extensions](adr/001-extensions.md), [graphics card](adr/002-gpu.md), [components](adr/003-components.md),
[synchronisation](adr/004-sync.md).
