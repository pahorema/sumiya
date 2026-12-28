# 005 · Android, with the same crates

**Status:** adopted in 0.3.4.

Android runs Rust and Vulkan, but has no paths to the reader's files, no second process of ours to start at will, and one window that comes
and goes. The interface and the services had to stay one code for every system.

## Decision

**One more folder for the system, one small crate for the package.** `platform`, `reader/src/image/system`, `i18n/src/system`,
`jvm-bridge/src/os` and `ui/src/system` have an `android` beside the others, with the same functions. `crates/android` is what `crates/app` is on a
computer: it opens the services, starts the interface, and holds the manifest, the resources and the Kotlin half.

**The kernel is Linux, the rest is Java.** What the kernel says (memory, cores, Vulkan) is shared with Linux in `platform/src/kernel`. Everything else
goes through one Kotlin object, `Host`. Rust calls it by name; it calls back to open the services, start the window, pass on a signal or a button press and
answer a question. No Java type is known outside `platform/src/android/sys`.

**Documents are paths.** The Storage Access Framework hands out addresses, not files. Every document gets a path below `/documents`, made of a digest of the
permission it comes under and the names that lead to it. It is the same after a restart, sorts and joins like any other, and lives in the database
without a new schema. Who touches a file of the reader goes through `sumiya-files`, which on a computer is `std::fs`; Sumiya's own files never do.
A document is read through its descriptor, without a copy, unless its program answers with a pipe.

**The way in is a copy, the way out as well.** What needs a real file (a backup to restore, a cover) is copied to the cache first. What Sumiya writes for
the reader is made in the cache and then handed to the place they choose.

**The interface asks what there is, not where it runs.** `Frame::mobile`, `phone()` and `safe` describe the window; `system::HAS_WINDOWS` and
`SHOWS_FOLDERS`, what makes sense in it. With the `headless` feature `MANGA_MOBILE=24,0,24,0` draws the phone on a computer.

**A foreground service for downloads.** Android can cut the network and freeze a process without a window. The queue starts a `dataSync` service while the window is visible or when someone presses Download on a notification. It keeps the processor awake only while downloading.
It waits up to ten minutes for a connection, an unmetered line or power. A pause, a full disk or the end of the chosen hours stops the service. If Android refuses it or its time runs out
(six hours in 24 on Android 15 and later), work out of sight waits for the next opening. The queue and the pages already received stay on disk.

**No Gradle.** The CLI of Rune builds, links the resources and signs, from a terminal, with the tools of the SDK.

**Android installs its updates.** They are found, downloaded and checked as on a computer, from a list signed with the key of the releases, whose only file is
the package. Then it goes to `PackageInstaller`, which asks each time, and refuses any package signed with another key. There is no version to go back to.

## Extensions

On a computer an extension is Java in a confined process of ours. Android forbids running programs that were downloaded, but has what is needed: a service
with `isolatedProcess`, which has no permissions, no network and no files, and ART, which runs the code of extensions as it is.

**One service, one process for each worker.** `bindIsolatedService` starts it, and gets the two pipes of the usual protocol, the package of the extension as a
descriptor, and a `Binder` for the few things such a process cannot do. `jvm-bridge/src/os/android.rs` starts and ends it with the same functions as
the other systems, so the pool, its limits and its restarts are the same.

**The application opens the connections.** It looks up names, connects, and hands over the socket: TLS and HTTP stay with the extension, and whether it may reach servers on this
device is decided outside of it. Preferences and cookies are files the application writes. Scripts run in an empty page of the browser of the system, without network.

**The classes come with the package.** They are those of `compat.jar`, without the server and the copy of Android, converted by D8 with ours on top
(`cargo xtask bridge`). They have a class loader of their own, and extensions one that prefers what they bring. Nothing is downloaded but extensions, and their code
is only ever in memory.

**The system verifies packages.** It reads the signature, which has to cover the whole file (v2 or v3), and we compare key, name and version with the index. No JAR is
downloaded or converted.

## Enhancement

Models run on ONNX Runtime with WebGPU. The official package for Android (`onnxruntime-android`, on Maven Central) has that provider built in, where on a computer it is
a library beside it: the engine asks for it by name instead of registering it, and forbids the processor as everywhere. The library is a part of the catalogue, kept in the private folder and made
read-only: one that can be written to is not loaded. The card is shared with the drawing and the memory with everything, so tiles are smaller, two at a time, and sessions go after a minute of rest, when the window goes, or when the phone is
too warm.

## Writing

Sync, backups and downloads write in folders of the reader's. A permission to write is asked for only there; the folders of the library stay read-only. It is given back when nothing in any profile needs it. Only complete
files with their final name count, so programs that cannot give a file a name are refused.

## Profiles

One process has one profile open. Changing it means ending the process, and Android has no way to start again by itself: a small activity in another process waits for the end and opens the new window.

## Hardware acceleration

It stays on in every window.

## Consequences

- Android remembers a limited number of permissions (512; 128 before Android 11). A followed folder takes one, whatever is in it.
- Nothing tells of changes to documents: followed folders are looked at when the window comes back.
- A first scan is slower than on a computer: every document is a question to another program.
