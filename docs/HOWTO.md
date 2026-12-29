# How to

The files to touch, in order, for the changes that come up most. Paths are below `crates/`. Every recipe ends with the tests that cover it; how to run them is in [DEVELOPMENT](DEVELOPMENT.md).

- **Interface:** [text](#a-text) · [setting](#a-setting) · [settings page](#a-page-of-the-settings) · [screen](#a-screen) · [command](#a-command-with-a-shortcut) · [dialog](#a-dialog) · [control](#a-control)
- **Services:** [service call](#a-service-call) · [event](#an-event) · [error](#an-error) · [periodic job](#a-periodic-job) · [CLI command](#a-command-of-the-command-line) · [system function](#a-function-of-the-system)
- **Library:** [table or column](#a-table-or-a-column) · [something that synchronises](#something-that-synchronises) · [rule and filter](#a-rule-for-smart-collections-and-filters) · [order](#an-order-of-the-library) · [bulk action](#an-action-on-many-titles) · [statistic](#a-statistic)
- **Reading:** [layout](#a-way-of-laying-out-pages) · [option](#an-option-of-the-reader) · [colour adjustment](#a-colour-adjustment) · [archive](#an-archive-format) · [picture](#a-picture-format)
- **Outside:** [worker message](#a-message-to-the-workers) · [Java side](#the-java-side) · [optional part](#an-optional-part) · [network](#an-official-network) · [provider](#a-graphics-provider) · [language of text](#a-language-for-text-and-translation) · [tracking service](#a-tracking-service)

## Interface

### A text

1. The same key, in the same section, in `i18n/locales/en.ftl` and `it.ftl`, with the same variables. Typographic quotes, no exclamation marks.
2. Where a system needs other words, a second message with `-linux` or `-android` after the key, in both files. Android uses `-linux` if it has none of its own.
3. `t("key")`, `t_args("key", …)` or `tr!`. Write the key as a literal: the tests look for it in the code.

Tests: `sumiya-i18n`.

### A setting

1. `core/src/settings.rs`: field, `Default`, range in `Settings::checked`. Enums that are saved use `coded!`, and their numbers never change.
2. The code that obeys it.
3. `ui/src/screens/settings/table.rs`: a row in `everything` with `flag!`, `choice!` or `row!`. Search and reset follow by themselves. `DESKTOP_ROWS` if it means nothing on a phone. A last argument
   hides the row while it has no effect.
4. `set-<section>-<field>` and the same with `-hint`, in both languages; the names of a new enum in `i18n/src/names.rs`.
5. Something to do at the moment it changes: `App::change_settings` for services, `settings_applied` for the interface.
6. A new section that should travel between computers: `PORTABLE` in `sync/src/tables.rs`.

Tests: `sumiya-core`, `sumiya-i18n`, `sumiya-ui settings`. None of them can tell that nothing obeys the setting: step 2 is yours.

### A page of the settings

`SETTINGS` in `ui/src/screens/mod.rs` (and `FOR_DESKTOPS`), an arm in `everything`, an icon in `glyph` of `settings/mod.rs`, `settings-<name>` in both languages. If it loads data: a module, a field of
`SettingsScreen`, and its cases in `enter`, `event` and `tick`. `MANGA_SCREEN=settings/<name>` then opens it.

### A screen

1. `ui/src/state.rs`: a `Route`, and its arm in `Route::section`.
2. `ui/src/screens/<name>.rs`: a struct with a `Ctx`, and `impl Screen`. `marks.rs` is a complete example. Load with `ui.work(&ctx.scope, …)`, answer inside `ui.with_page`, take note of events in `event` and read
   again in `tick`.
3. `ui/src/screens/mod.rs`: the module and the arm of `open`.
4. A place in the sidebar: `PLACES` in `shell.rs`, `CLOSEST` for the bar of a phone, an icon in `icons.rs`, a command, `nav-…` texts.
   Use `Sheet` for the heading, `scroller_at` for the list, `under_heading` for rows that stay above it. The parents of a list keep the same keys whatever is shown: a list that is mounted again loses its place and its speed. On phones keep one or two actions beside the title; use `overlay::options` for filters, `overlay::menu` for commands and `overlay::form` for a long editor. Use `Sheet::back` for details within a list. Links in More and settings sections go through `Ui::go` so Back returns to the list.
5. `first_route` in `app/src/main.rs`; `Launch` in `platform/src/launch.rs` if links or notifications lead there; `place` and `go_back_to` in `ui/src/system/android.rs` if it should survive the end of the process.

Tests: a journey in `app/tests`.

### A command with a shortcut

An entry in `GENERAL` (`ui/src/commands.rs`) or `COMMANDS` (`ui/src/reader/commands.rs`) with an `id`, usual keys, icon, condition and function; `command-<id>` in both languages. Palette and list of shortcuts follow. The `id` is
saved in the settings of readers: it does not change.

Tests: `sumiya-ui commands`, `sumiya-i18n`.

### A dialog

A question: `ui.confirm(Question::new(title, text, yes, run))`, with `.danger()` if something is lost. With a state of its own: `impl Dialog`, drawn with `overlay::dialog` or `from_below` on a phone, opened with `ui.overlays().show(…)`. Read the
values, close, then `ui.act`. Work that must stop with it is cancelled in `Drop`. `Note` in `screens/marks.rs` is an example.

### A control

A function in `ui/src/kit` that takes finished text, a key and a closure, and returns an `El`. Colours from `p()`, sizes from `touch(…)` and `dense(…)`; set `role` and `label`.

## Services

### A service call

1. The query in the crate that owns the data; emit the event after the write.
2. An `async fn` on `App` in the module of `services/src` that fits: `self.query(…)` for the library, `exec().disk` or `cpu` for the rest. Take a `&Ctl` if a page may give up on it. Long work the reader starts goes through `run_task`.
3. Export new types in `services/src/lib.rs`, then call it from the screen or the command line.

Tests: in the same file, on `testing::Bench`.

### An event

A variant in `core/src/event.rs` that says what changed. If only the last one counts, `supersedes` in `exec/src/bus.rs`. Emit it after the write. Listen in `Screen::event`, in `Ui::dispatch` if it concerns every page, in `services/src/status.rs` if it
moves a counter of the sidebar.

### An error

`Error::new(kind, detail).key("error-…").arg("name", value)` where it happens, and the message in both languages. Name every value of the message in the same file as the error. Keys are stored with failed downloads and backups: do not rename
them. A new `ErrorKind` also needs `message_key`, `is_transient` and the list in `i18n/src/tests.rs`.

### A periodic job

An entry in `JOBS` of `services/src/upkeep.rs`. Its name is the key under which the last run is saved.

### A command of the command line

A variant of `Command` in `cli/src/lib.rs` (the comment is the help) and an arm in `commands::run` that calls `App`. `app.find_parts()` first if it needs the graphics card. JSON on standard output.

Tests: `sumiya-cli`.

### A function of the system

1. Types and the public function in `platform/src/<area>.rs`, which calls `os::<area>`.
2. The same signature in `windows`, `linux` and `android`; `kernel` for what Linux and Android share. `unsafe` only in `sys`.
3. On Android a `@JvmStatic` function in `Host.kt` that returns `Long` or `ByteArray`, called by name.

Tests: beside the common file; effects on a desktop in `platform/tests/desktop.rs`, ignored. Then the [check for Android](../ANDROID.md#building).

## Library

### A table or a column

1. `database/migrations/NNN.sql` with the next number, ending in `PRAGMA user_version=NNN`. Released steps are never edited.
2. `database/src/migrate.rs`: `LATEST`, `STEPS`, and a step in Rust if SQL is not enough.
3. For titles: `library/src/row.rs` and the model in `core`; `library/src/edit.rs` if the reader can change it.
4. The number of the schema in [ARCHITECTURE](ARCHITECTURE.md).
5. Ask whether it [synchronises](#something-that-synchronises), and whether it follows a title to another source (`hand_over` in `library/src/works.rs`).

Tests: `sumiya-database` upgrades every older schema; `hot_queries_follow_an_index` in `sumiya-library`.

### Something that synchronises

1. A column: the trigger `manga_modified` or `chapter_modified`, reading and writing in `sync/src/tables.rs`, `mihon.rs` if Mihon has it.
2. A table: also a `Kind` in `sync/src/record.rs`, in the order things have to be written, and `row::bury` where the reader deletes one.
3. Older versions take a field they do not know for a removed one. Decide on `VERSION` in `sync/src/service.rs` for the shared place, and in `native.rs` for backups.

Tests: `three_computers_converge` and `a_new_computer_gets_everything` in `sync/src/engine.rs`, `a_whole_profile_comes_back` in `native.rs`.

### A rule for smart collections, and filters

1. `RuleField` in `core/src/query.rs`; its name on disk does not change.
2. `library/src/rules.rs`: what it becomes in SQL, and the same in plain Rust in the tests.
3. `i18n/src/names.rs` and both languages.
4. `ui/src/screens/collections/rules.rs`: `input`, `FIELDS`, `ops`, `first_value`; suggested values in `editor.rs`.
5. In the panel of the library too: `library/src/facets.rs` and `ui/src/screens/library/filters.rs`.

Tests: `sql_and_rust_agree`, `rules_survive_the_editor`, `counts_are_those_the_filter_finds`.

### An order of the library

`SortKey` in `core/src/query.rs` with a new number, `order` in `library/src/shelf.rs`, its name in both languages. Test: `every_order_is_total_and_puts_blanks_last`.

### An action on many titles

`Change` and its undo in `services/src/bulk.rs`; `told` and `items` in `ui/src/screens/library/act.rs`, `bulk` in `bar.rs`. Test: `every_change_can_be_taken_back`.

### A statistic

Computed in `Library::statistics` (`library/src/stats.rs`), or in `services/src/statistics.rs` if it needs single sessions. Drawn as a block in `ui/src/screens/statistics/mod.rs`; for the review of the year `Review` and a `Card` in `story.rs`.

## Reading

### A way of laying out pages

1. `Mode` in `core/src/reading.rs`, units in `reader/src/layout.rs`.
2. `ui/src/reader`: `mod.rs` (`is_strip`, `lay_on`), `moves.rs` (`goal_pages`, `start_turn`), `input.rs`, `bars.rs`, `options.rs`, a command.
3. `ui/src/screens/settings/presets.rs`, names in both languages, `sync/src/mihon.rs` for the exchange with Mihon.

Tests: `sumiya-reader layout`, `sumiya-ui reader`, the journeys in `app/tests/reader.rs`.

### An option of the reader

- **Kept for each title:** `Preferences` in `core/src/reading.rs`, a control in `ui/src/reader/options.rs`, `settings/presets.rs`, `pref-<id>` and its `-hint`. If it moves pages, the group `arranged` in `Reader::apply`. If it changes pixels, `Want` and the key of the pictures in memory.
- **For all reading:** a [setting](#a-setting) in the section `reader`, and a control in the same `options.rs`.

### A colour adjustment

`Adjust` in `core/src/reading.rs`; `renderer/src/adjust.rs`, where the shader and its twin on the processor (`adjusted`) say the same thing; a slider in `ui/src/reader/options.rs`; `adjust-<name>`. Tests: `sumiya-renderer adjust`.

### An archive format

1. `reader/Cargo.toml`: a parser without `unsafe` surprises and without default features.
2. `reader/src/book/<format>.rs` with `open`, `list`, `read`: counts through `ensure_count`, headers through `charge_headers`.
3. `book/index.rs` (`BookFormat`, `Place`; `INDEX_VERSION` if saved indexes change) and `book/mod.rs` (`sniff`, `analyse_file`, `read`).
4. The endings: `book/folder.rs`, `ui/src/files.rs`, `platform/src/shell.rs`, `platform/src/linux` and `windows`, the manifest of Android.

Tests: `packed` in `reader/tests/books.rs` runs a format through every case, damage included.

### A picture format

`reader/src/image`: `format.rs` recognises it, `probe.rs` reads its size from the first bytes, `decode.rs` decodes it within a budget; `system/` if the system does. Then the endings in `ui/src/files.rs`. Tests: `reader/tests/pictures.rs`.

## Outside

### A message to the workers

1. `Op` and its answer in `jvm-bridge/src/protocol.rs`, a method in `pool.rs`, the call in `extensions/src/gateway.rs` or `sources.rs`.
2. `Extension.answer` in `jvm-bridge/java/shared/sumiya`.
3. If the process on Android lacks something for it: `Away.java`, `ExtensionService.kt`, `Workers.kt`.
4. [The Java side](#the-java-side) again. Copies already installed have the previous bridge until they are offered a new one: both ends must bear a message they do not know.

Tests: `requests_look_as_the_host_expects`, and `jvm-bridge/tests/live.rs`.

### The Java side

`shared` for both, `desktop` and `android` for what differs; `Compat` has the same methods in both. `cargo xtask shim` and `cargo xtask bridge` compile it. A class of `compat.jar` that Android needs goes in `LIBRARIES` of `xtask/src/android.rs`. Before a release raise the version of the bridge in `components/catalogue.json` and publish it with `cargo xtask components`, [on Windows](BUILD.md#publishing-a-version). More in
[its README](../crates/jvm-bridge/java/README.md).

### An optional part

1. `components/catalogue.json`, or `ai/components.json` for text: address, size, SHA-256, licence, what to take from it, one entry for each platform.
2. `<title>` and `<title>-text` in both languages; `ui/src/screens/settings/own.rs`, so that the search finds it.
3. `INCLUDED` in `xtask/src/dist.rs` if the full archive should have it; [THIRD_PARTY_NOTICES](../THIRD_PARTY_NOTICES.md).

Tests: `sumiya-components`, and one real installation.

### An official network

Digest and name in `inference/models.sha256`; the name must be one that `official` in `models.rs` understands, with its reference timings; the archive in `components/catalogue.json`; the licence in the notices. Tests: the counts in `models.rs` and `catalogue.rs`, then
`every_official_network_runs` on a card.

### A graphics provider

`Provider` in `core/src/upscaling.rs`; `inference/src/engine.rs` (libraries, requirements, options, always without the processor), `sessions.rs`, `models.rs`, `calibrate.rs`; the part in the catalogue; `ai/src/vision.rs` and `translate/mod.rs`; [ADR 002](adr/002-gpu.md). Test it alone with `SUMIYA_TEST_PROVIDER`.

### A language for text and translation

`ai/src/language.rs`, the alphabet in `read.rs`, a font in `fonts.rs`, its name in `translate/mod.rs`, syllables in `typeset.rs`, the choices in `ui/src/screens/settings/table.rs`. Raise `read::ENGINE` if pages already read would read differently.

### A tracking service

`Service` in `tracking/src/model.rs`, a module that implements `Tracker`, its addresses in `lib.rs`, the cases in `service.rs`; `sync/src/mihon.rs`; the panel in `ui/src/screens/settings/accounts.rs`. Tests: `tracking/tests/services.rs`, against a server of its own.
