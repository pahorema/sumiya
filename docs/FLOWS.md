# Flows

What happens, step by step, from an action to its effect. Files are below `crates/`; look up the names in the code, they are exact.
Who does what is in [ARCHITECTURE](ARCHITECTURE.md), how to change it in [HOWTO](HOWTO.md).

- [How everything moves](#how-everything-moves): threads, work and answers, events, errors, settings
- [Starting and closing](#starting-and-closing): desktop, second start, hidden workers, command line, Android
- [Reading](#reading): open, a page to pixels, enhancement, turning, progress, text, panels
- [Library](#library): files, folders, shelf, search, changes, new chapters, moving a title
- [Online sources](#online-sources): repositories, extensions, requests, checks of a site
- [Downloads](#downloads)
- [Data](#data): backup, restore, Mihon, sync, profiles, tracking services
- [Optional parts and updates](#optional-parts-and-updates)
- [Conditions, upkeep, notifications](#conditions-upkeep-notifications)

## How everything moves

### Threads

| Where | What runs there | How to get there |
| --- | --- | --- |
| Interface | views, keys, presses, answers. Never waits | already there |
| Tokio runtime, 2 to 4 threads | futures: `Ui::work`, `Ui::act`, services, network | `Exec::spawn`, `Exec::service` |
| Pool `disk`, 4 threads | database and files | `Exec::disk`, `App::query` |
| Pool `cpu`, 2 to 16 threads | decoding, digests, resampling, compression | `Exec::cpu` |
| `gpu` (1), `gpu-open` (2) | calls to the driver, opening networks | `Engine` in `inference/src/sessions.rs` |
| Vital work | what has to land before the program ends | `Exec::vital`: closing waits for it |

Both pools order work by urgency. A `Ctl` travels with every request: `urgency`, which may rise while the work is queued; `cancel`; and `timeout`, which only
whoever talks to extensions and sites enforces. Cancelling takes queued work out; work already running ends by itself unless it calls `Ctl::check`.

### From the interface to a service and back

1. A handler reads what it needs from `Ui` and calls `Ui::work` or `Ui::act` (`ui/src/state.rs`) with a future on `App`.
2. The future runs on the runtime; `App::query` moves the part that touches the library to the pool `disk`.
3. The value goes to the `Desk`. `Ui::poll` runs the closures there, on the interface thread and in the window that asked, for at most 3 ms a frame. If that window is closed nothing runs.
4. The closure enters its page with `Ui::with_page`, which gives `None` if the page has been closed.

| | `Ui::work` | `Ui::act` |
| --- | --- | --- |
| Belongs to | the page: takes its `scope` | the application |
| When the page closes | stops, no answer | goes on, the closure runs |
| Errors | a value for the closure | a message, through `Ui::report` |
| For | loading what a screen shows | doing what the reader asked |

### From a change to every screen

1. Whoever writes emits an `Event` (`core/src/event.rs`) after the commit, with `Exec::emit`.
2. The bus (`exec/src/bus.rs`) puts it in the mailbox of every subscriber that asked for its kind. Progress replaces the progress before it, and an unread `Library` or `Queue` stands for the ones after it. After 1,024 unread events the
   oldest make way for one `Event::Library`, which therefore always means *read everything again*.
3. `Ui::poll` hands events to `Ui::dispatch`: settings, notices and covers first, then `Screen::event` of **every** page, also hidden ones. The progress of a download goes only to pages that show it, those in the history included.
4. A screen only takes note there (`stale = true`). `Screen::tick`, which runs for the page on show, reads the data again. A hidden page does so when it is shown.

| Event | Emitted by | Heard by, besides the screens |
| --- | --- | --- |
| `Manga`, `Library`, `Chapters` | `library`, `services`, `downloads`, `tracking`, `sync` | counters, tracking queue, prefetching, icon actions |
| `Categories`, `Collections` | `library`, `sync` | |
| `Queue`, `Download` | `downloads`, `library` | counters, taskbar, tray |
| `Extensions`, `SourceHealth`, `SourcePreferences` | `extensions`, `services/src/online` | counters |
| `Component` | `components`, `ai` | runtime of extensions, graphics card |
| `LibraryUpdate`, `Scan`, `Task` | `library`, `services` | |
| `Tracking`, `Sync` | `tracking`, `sync`, `library` | |
| `Settings` | `services`, `library`, `sync`, `tracking` | interface, tray, folders |
| `Memory`, `Status` | `services`, `tracking` | reader, sidebar |
| `Notice` | any service | a message on screen |

`Chapters` with an empty list means the whole title.

### An error becomes a sentence

1. Where it happens: `Error::new(kind, detail).key("error-…").arg(name, value)`. The detail is for the log, the key for the reader.
2. `Ui::report` ignores what was cancelled, logs the detail and shows the message. In the command line `cli/src/lib.rs` prints both to standard error.
3. `Error::message_key` gives the key, or the one of its `ErrorKind`. `i18n` picks the message, with the variant for the system if there is one.

### A setting changes

1. A control calls `Ui::change`, which calls `App::change_settings` (`services/src/lib.rs`).
2. Under the lock: the closure edits a copy, `Settings::checked` puts values back in range, language and library follow. The closure must not read `App::settings`.
3. After the lock: limits of the caches, extensions, followed folders, conditions of the downloads.
4. `Event::Settings` goes out at once; a vital task saves the latest value.
5. `settings_applied` (`ui/src/screens/settings/mod.rs`) does what only the interface can: log level and days, permission for notifications, texture budget. It runs for every change, also one that comes from a
   backup or from another computer: those are read from the database with `App::reload_settings`.

`Settings::from_saved` reads them at the start: a section that cannot be read goes back to its defaults and leaves the others alone.

### Going somewhere

`Ui::go` makes a page for a `Route` and puts the present one in the history of its tab. Going back swaps pages without making them again and calls `Screen::shown`;
a new page does not get that call. `Ui::replace` leaves no history. `screens::open` turns a route into a screen.

Android has one stack. `destinations` puts the same places below or beside the page and uses `Ui::start`. Links in More and the sections under `Route::Settings(None)` use `Ui::go`. Search opens `Route::Search`, not the command palette. `Sheet` supplies one heading; `Sheet::back` takes a detail view back to its list. The heading over a `scroller_at` stays in the tree and slides over a viewport that never changes size: it follows the finger, settles when the movement ends, and is always there at the top. Forms with their own Back keep theirs in sight. A link to one of the places at the bottom uses `Ui::start` as well. `Screen::takes_back` lets even a root page leave a local mode before Android leaves the application.

A key goes through `key` in `ui/src/lib.rs`: Escape closes what is on top, then the screen is asked, then `commands::dispatch` compares it with the shortcuts of
the reader. While a dialog, a menu or the palette is open nothing goes further.

## Starting and closing

### The window

`app/src/main.rs`, on the main thread:

1. `sumiya_platform::prepare`, before there is a second thread.
2. The first argument chooses: `--thumbnail`, `--jvm`, `--webview`, a command, or the window.
3. `services::locate` finds the profile: `MANGA_DATA`, then `portable.flag` beside the program, then the folder of the account.
4. One instance for each profile. If there is one already, it receives the arguments and this process ends.
5. `swap_pending` puts a downloaded update in place, before anything is loaded, and starts the program again.
6. Log, then `App::open`: `open_quietly` for database with its migrations, settings, language, budgets, `Exec`, library, extensions, graphics card, text, downloads, sync; then `App::start` for the
   background services.
7. `sumiya_ui::run` opens the window. Once it is up `confirm_version` accepts the new version, and links or files given at the start are opened.

### A second start, a link, a notification

`Request::parse` (`platform/src/launch.rs`) turns arguments and `sumiya:` links into `Launch` values. `Ui::requested` brings the window forward, or opens another with
`--new-window`; `Ui::launch` goes to the page. Saving, marking as read and pausing downloads happen without showing a window. Links that act are signed
with a digest of the machine, the user and what the link asks for.

### Closing

1. The last window closes and there is no tray: `Ui::closed` lets Rune end the program, which calls `leave` in `app/src/main.rs`.
2. `App::shutdown`: the session ends, progress is written, folders to clean on exit are cleaned, `Exec::shutdown` stops services, waits for vital work and joins the pools.
3. The instance is released, then `leave_card` waits for the driver to finish. The log closes last.

### Hidden workers

| Started as | By | Does |
| --- | --- | --- |
| `--jvm` | the pool of extensions | shuts itself in, then runs Java (`jvm-bridge/src/worker.rs`) |
| `--thumbnail ARCHIVE PICTURE SIZE` | file managers on Linux | one cover (`thumbnails/src/file.rs`) |
| `--webview`, or the program `sumiya-webview` on Linux | the check of a site | one browser window |

### The command line

`cli::run` parses, opens `App::open_quietly`, which starts no background service, runs one arm of `commands::run` and closes in order. JSON goes to standard output, errors to standard
error. It may run beside the window on the same profile.

### Android

1. `SumiyaApp` loads the library and calls `Host.open`. Rust keeps the virtual machine and registers who answers for documents (`platform/src/android`).
2. `MainActivity` starts Rune, which calls `start` in `android/src/lib.rs` for every window. The services open once, on a worker. Rune takes the window when they are ready.
   A button on a notice of new chapters can open the same services without a window. The graphics card is looked for after the first picture, or at the first need of it: asking Vulkan while Android opens it
   for the window can leave the window without a surface.
3. **Out of sight:** `Ui::put_away` saves reading progress as vital work. Automatic work waits. With `DownloadService` in the foreground the queue keeps its workers, page requests and processor, even if the task is swiped away. Without it `Hold::Away` gives the chapters back to the queue without using up an attempt. If Android ends the process, `saved_state` keeps a link that brings the page back.
4. **Back on show:** a signal wakes the scan of the followed folders, since nobody tells of changes to documents.
5. **Little memory:** covers go, books close unless one is being read, the page budget is worked out again.
6. **Asking the system** for a file, a folder, a place to save or an installation: `activity::pick` and its neighbours keep the closure under a number, `Host` starts the
   screen of the system, the answer comes back on another thread and reaches the interface through the `Desk`.

Rust calls `Host` by name through JNI, only in `platform/src/android/sys`. `Host` calls back `attach`, `prepare`, `enter`, `act`, `signal` and `answer`, and hands on the keys and sticks of controllers.

## Reading

### Opening a chapter

1. `Route::Read` makes a `Reader` (`ui/src/reader/mod.rs`), which asks for `App::open_chapter` (`services/src/chapters.rs`).
2. A local book is opened by `reader::Shelf`, with the saved index of the archive if the file has not changed. For an online chapter the downloads are asked how many pages there are.
3. Preferences come from the narrowest scope that has any: chapter, title, source, everything; otherwise from the preset for that kind of work.
4. `Reader::arrive` waits for the pages of the goal, then `Reader::land` swaps the screen in one go. A strip needs the first page only.

### From the disk to the screen

1. `Reader::ask` runs when something changed: `Reader::wants` lists pages with size and urgency, from what is on screen and from `reading::plan`, which looks at speed, direction,
   cost of a page and memory.
2. `Engine::want` (`services/src/reading/engine.rs`) compares the list with the work under way. What is no longer wanted is cancelled, what became visible moves ahead.
3. For each page: bytes (memory, book, or downloads) on `disk`; decoding and margins on `cpu`; then resampling in linear light to the exact pixels and a texture.
4. Results are published under one lock, with a serial number that rejects late ones. The window wakes up and `draw` paints the best layer it has.
5. Pages over 12 megapixels on screen, or taller than three bands, are prepared in bands of 2,048 rows, those near the window only.

An error stays on its page, with a button to try again. A change of size drops the textures, not the decoded picture. Colour adjustments are uniforms of a shader
(`renderer/src/adjust.rs`) and need no new texture.

### Enhancement

1. The plain page is shown first. `Enhance::enhance` is then asked for the rows on screen.
2. `App::enlarge` (`services/src/enhance.rs`) hashes the pixels and runs `Upscaler::work` (`inference/src/upscale.rs`) as a task of its own, so that a page that comes back within a moment finds
   it still running.
3. The page is analysed (grey, noise, screentone), a network chosen, and the result looked for on disk under a key made of content, network and factor.
4. Otherwise `Engine::session` opens the network on the best provider measured on this card. Three tiles are in flight, the visible part first: packed on `cpu`, run on `gpu`, merged on `cpu`.
5. The result replaces the page in place, and is saved in the background.

Running out of memory means smaller tiles, a network that does not open means the next provider. **Never the processor**: every session is made with the fallback disabled. When
everything fails the original stays.

### Turning, progress, sessions

1. `Reader::turn_page` moves the goal; the present page stays until the new one is ready. A strip changes chapter at the reading line.
2. `Reader::write_place` gives the position to `Library::progress`, which keeps it in memory and writes it 800 ms later as vital work: `Event::Chapters`, then `Event::Manga`.
3. `Library::track` receives views, input and absences; `SessionTracker` counts the time actually spent reading.
4. Incognito keeps neither position nor session.

Each window has its own `Reader`, engine and session. For the position, the last movement wins.

### Text and translation

1. The layer is turned on: `Reader::read_text` asks `TextService::read` (`services/src/text.rs`) for the pages on the sheet and their neighbours.
2. `Ai::text` (`ai/src/service.rs`) looks on disk by content, otherwise finds lines and balloons, groups them, reads the letters and puts them in order.
3. `Ai::translated` adds the translation, through the network for manga for Japanese and then through the general one if the language is not English. `Ai::lettered` cleans the balloons and letters them. The three share one copy of the picture.
4. What the reader corrects by hand is kept and never overwritten.

### Panel by panel

`App::panels` gives the network 600 ms, then uses blank gutters (`services/src/reading/panels.rs`). The camera flies from panel to panel and exact pages are made after the
flight.

## Library

### Opening a file, following a folder

- **A file:** dialog, drop or command → `App::open_path` (`services/src/local.rs`) → `LocalBook::from_path`, `Shelf::open`, digest, `Library::open_book` → `Route::Read`.
- **A folder:** `files::follow` → `App::follow_folder` → `App::scan_folder`. `reader::scan` lists the folder, skips files whose size and date have not changed, opens the others, and recognises a
  moved book by its digest. `Library::import_books` writes 200 at a time, more when books took each other's names, and `Library::finish_scan` marks what is gone.
- **Later:** the service `folders` listens to the file system and scans again after two quiet seconds; every half hour it looks anyway. A drive that does not
  answer marks books as missing and forgets nothing.

The kind of an archive comes from its first bytes, not from its name. Every read has a limit (`reader/src/limits.rs`). Files of the reader go through `sumiya-files`.

### The shelf and its search

1. `LibraryScreen` sends a `LibraryQuery` to `App::shelf`. `Library::summaries` turns collection, filters and rule into SQL every time: smart collections are never stored as lists.
2. Typing narrows what is already there without asking the database.
3. A change to a few titles replaces their tiles only; with a filter on, or in a smart collection, everything is read again, at most three times a second.
4. The search of the whole library (`library/src/search.rs`) tries word beginnings, then pieces, then typing slips, over folded titles kept by triggers.

### Changing titles

1. Selection → `act::change` (`ui/src/screens/library/act.rs`) → `App::change_titles` (`services/src/bulk.rs`), one transaction for all.
2. The answer is an `Undo`, offered in the message; `App::undo` applies it. Deleted files do not come back.
3. Fields edited by hand live in `manga_override`: a refresh from the source updates what is underneath and leaves the edit on top.

### New chapters

1. The button, or the hourly job `updates` for titles that are due → `App::update_library` (`services/src/updates.rs`).
2. `Library::run_update` asks up to six sources at once, one title at a time each. A source that fails five times in a row, or asks to wait, is left for later.
3. `Library::merge_chapters` recognises chapters by address, then by number and group. A chapter that vanished is deleted only if the reader left nothing in it.
4. New chapters of the library become releases; `Downloads::after_update` queues them if asked, and automatic runs send a notification.

### Editions and moving to another source

Titles from different sources are joined in a *work*. `Library::find_duplicates` proposes, `Library::group_editions` joins, `Library::separate_edition` parts. `Library::migrate` pairs chapters only when it is sure
and moves progress, marks, sessions and shelves, in one transaction.

## Online sources

### Trusting a repository

1. `App::preview_repository` → `Extensions::preview` downloads the index (`ext-repo`), checks its signature and shows the fingerprint. Nothing is written.
2. **Trust** → `Extensions::add_repository` compares the fingerprint again and writes the repository with its catalogue.
3. Older than 12 hours, it is read again. An index signed with another key is refused.

### Installing, updating, going back

1. `App::install_extension` reserves the package; progress is read with `App::installing` and announced with `Event::Task`.
2. `Extensions::install_version` (`extensions/src/install.rs`), one at a time: offer still valid, download, signature, digest, package, version. On a computer a worker checks the package without
   running it; on Android the system does.
3. It takes the package for itself, copies the file under its digest and loads the new version: its code runs for the first time here.
4. Only if that works does the database change. The previous version stays and `Extensions::roll_back` returns to it, as happens by itself when an extension stops loading.
5. Removing keeps the titles; settings and cookies go if the reader says so.

### A request to a source

```mermaid
sequenceDiagram
  participant S as Screen
  participant G as Gateway (extensions)
  participant P as Pool (jvm-bridge)
  participant W as Worker (Java)
  participant N as Site
  S->>G: list, details, pages…
  G->>G: remembered? already being asked?
  G->>P: Op with a Ctl
  P->>P: turn in the queue, a worker for the package
  P->>W: numbered frame through a private pipe
  W->>N: request, through the application on Linux and Android
  N-->>W: answer
  W-->>P: result, or an error with its stage
  P-->>G: answer, or a new try
  G-->>S: value, and the health of the source
```

Pages come in pieces through the same pipe and the application writes them. Dropping the request sends `cancel`. The messages are `Op` in `jvm-bridge/src/protocol.rs`, on the Java side `Host` and
`Extension` in `jvm-bridge/java/shared/sumiya`.

### The life of a worker

A worker is one process for one package. `Pool` starts it with the first request, confined ([ADR 001](adr/001-extensions.md)), and keeps it awake. It ends when idle, when memory is needed, when its version or its preferences change,
after 3,000 requests, or when it stops answering. After a crash the next start waits, longer each time. `lease.rs` keeps two windows of Sumiya from using the same folder.

### The check of a site

`Check::open` (`ui/src/screens/online/web.rs`) → `App::check_site` → `Extensions::web_check` opens a browser window: WebView2 on Windows, WebKitGTK in `sumiya-webview` on Linux, `CheckActivity` on Android. The person passes the
check and agrees; the cookies go to that extension only, and the request is made again.

## Downloads

1. `Downloads::enqueue` writes the queue; `Event::Queue`.
2. The scheduler (`downloads/src/scheduler.rs`) takes chapters within the limits: in all, for each source, speed. It holds while offline, on battery, on a metered line or out of hours, as the settings say.
3. For each chapter: page list, then pages through the gateway. Every picture is checked before it counts. Pages already read online are not downloaded again.
4. With a format in the settings, `Downloads::compress` writes the pages again before anything else looks at them (`reader/src/image/encode.rs`). A page is replaced only if it loses at least 15% of its bytes, or 60% if it already is in that format, and what
   takes its place opens; animations, pages cut short and, for JPEG, transparent ones stay as they came.
   `PageProcessor` enhances them if asked and available. Failure does not prevent saving the chapter. `storage::publish` moves it into place and closes the queue row in one transaction, as a folder or a CBZ.
5. Five consecutive failures without progress end a download. Waits grow from five seconds to half an hour. A site asking for a longer wait or a manual check holds its other queued chapters too. Stopping keeps the pages that arrived.

`App::compress_saved` does the same to chapters saved earlier, one at a time: `Downloads::compress_saved` prepares the new pages apart and `replace_pages`, which repairs use too, puts them in the profile, the folder or
the CBZ once all are ready. Enhanced pages of an export are written by `export_bytes` (`services/src/enhance.rs`): all in the format chosen for exports, black and white without loss and colour at 95. Only a page too large for that format, or for memory, is PNG instead.

A page read online takes the same road through `Downloads::page` and stays in a cache with a limit. Checking, repairing, compressing, moving and exporting are tasks (`run_task` in `services/src/tasks.rs`), one of each kind at a time, that can be stopped.

## Data

### The database

`Database::open` compares the schema. An older one is copied to `backups/before-schema-…`, then all the steps run in one transaction; a newer one is refused. Reading uses several connections, writing one:
`Database::write` inside another `write` waits for itself. Triggers keep counters and search up to date, with functions that Sumiya registers.

### Backup and restore

1. `App::make_backup` writes a ZIP of JSON lines from one read transaction to a temporary file, reads it all again, then gives it its name.
2. `App::restore` checks the whole file, copies the database, then writes everything in one transaction. Settings are read again.
3. Mihon backups (`sync/src/mihon.rs`) are imported all or nothing, and exported without replacing a file.
4. Automatic backups are a job of the upkeep. Their names carry a mark of the installation and the profile: in a folder of the reader only those with our mark are deleted, and only after the new one has been read again.

### Synchronising

1. `SyncService` (`sync/src/service.rs`) runs at intervals or on request. It reads the format of the shared place, and unlocks it if there is a passphrase.
2. **Capture:** `Tables` compares the database with the records and stamps differences with a logical clock.
3. **Receive:** the pieces of every other device, checked, decrypted and merged field by field. The later change wins.
4. **Send:** changes since last time, or everything when that is shorter. The list of pieces is written last.
5. `Event::Sync` says the round is over, and the settings are read again.

Visits that expire with `history_days` are not a change: `Library::prune_history` notes up to when they have expired here, and the comparison leaves them out.

How it is decided is in [ADR 004](adr/004-sync.md). Which settings travel is `PORTABLE` in `sync/src/tables.rs`.

### Profiles

A profile is a folder. Creating, renaming and deleting go through `Profiles` (`sync/src/profiles.rs`); switching starts the application again.

On Android `SwitchActivity` waits in a process of its own while the services close and the old process ends. The new one opens the other profile quietly, writes down the choice only when it has opened, then starts the background services. If
anything fails the old profile opens again. Notices, shortcuts and links that act carry their profile and are refused in another.

### Writing where the reader chose

`sumiya-files` writes a part beside the target, reads it again, then gives it its name. Documents have no replacement in one step: the old file steps aside first, and a private receipt says how to finish or go back after an interruption. From
that moment the work can no longer be cancelled. What does not answer is "not known", never "gone".

### Tracking services

1. **Signing in:** `Tracking::sign_in` waits for the browser on an address of this computer, or takes the address pasted by hand. The tokens are sealed by the system.
2. **A change:** chapters and titles that change are noted in `track_queue`. The service sends them, after comparing what is here, what is there and what both had last time.
3. **Both changed:** progress takes the furthest, state and score become a conflict for the reader.
4. **Discord:** the reader says what is open, `Presence` tells the client on this computer, and says nothing in incognito.

## Optional parts and updates

### Installing a part

1. `App::install_component` → `Components::install` (`components/src/parts.rs`): dependencies first, then hardware and space.
2. `Fetcher` downloads and resumes; nothing exists for Sumiya until its SHA-256 is that of `catalogue.json`. Our own packages come in a list signed with Ed25519.
3. The part is unpacked beside the old one; `active.json`, written last, makes it current.
4. `Event::Component` makes the runtime of extensions or the graphics card look again, without a restart.

### Updating the application

1. The daily job `newer`, if allowed, or the button → `App::check_update` (`services/src/version.rs`): signed list, higher version, files that differ.
2. `App::download_update` downloads the archive of the release and keeps only those. At the next start `swap_pending` (`components/src/update.rs`) puts them in place and removes the files the list says are gone.
3. A version that never gets as far as its window is taken back only if the previous version can still open the profiles. Going back never restores a pre-upgrade copy over the reader's library.
4. On Android the only file is the package, and the system installs it after asking.

## Conditions, upkeep, notifications

- **Conditions** (`services/src/conditions.rs`): power and network are watched; every change decides whether downloads hold. Coming back online wakes the tracking queue.
- **Upkeep** (`services/src/upkeep.rs`): the table `JOBS` has new chapters, caches, new version, history, database and automatic backups. Each remembers its last run in the settings of the database. On Android they wait while the window is away.
- **Preparing ahead:** when the computer is quiet, `services/src/enhance.rs` enhances saved chapters and `services/src/text.rs` reads their text, if the settings say so.
- **Notifications:** `App::notify` → `Toaster` of the system. Actions use signed `sumiya:` links. Download and Mark as read need no window on Android. For the downloads `services/src/notifications.rs` listens to the queue: one
  notification with the progress, at most every two seconds, then how many chapters are ready and how many failed. On Android the first running chapter starts `DownloadService` while the window is visible; a press on Download can also start it directly.
  The service uses that same notification. Pause sends its signed link straight to the queue without opening a window. With notifications off or permission refused the service gives Android a silent notice without progress.
- **Log:** `tracing` → personal data masked → a thread that writes JSON lines, with a limit for each file (`diagnostics/src/logs.rs`).
