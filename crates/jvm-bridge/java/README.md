# The Java side of the extension workers

Plain Java 21 against `compat.jar` (Suwayomi 2.4.2373). `shared` goes everywhere, with one of the other two: `desktop`, compiled with
`apksig.jar` into `runtime/shim` by `cargo xtask shim`, on any system; `android`, compiled with `android.jar` and converted with the
libraries it needs into `crates/android/res/raw/bridge.jar` by `cargo xtask bridge`.

- `sumiya/Host` serves the requests of `src/protocol.rs`; `Extension` holds the loaded sources; `Controls` turns
  filters and preferences into fields and back; `Network` watches over requests; `Task` is one request that can be stopped.
- `Compat` is what differs: on a computer it sets up AndroidCompat, and `Verifier` checks and converts packages. On Android it loads the package from
  memory; `Away` asks the application for what an isolated process cannot do, `Wire` is a socket it opened, `Preferences` a file it keeps.
- `ca/gosyer/appdirs/AppDirsKt`, `eu/…/CloudflareInterceptor`, and on Android `NetworkHelper`, `AppInfo`, `KoinRegistrar` and `QuickJs`, stand in front of classes
  of the same name in `compat.jar`. The shim therefore has to come first in the class path.
- A class of `compat.jar` that Android needs has to be among the `LIBRARIES` of `crates/xtask/src/android.rs`.
- `Compat.flush` reads private fields of `JavaSharedPreferences`, and `Compat.keepAnswers` sets those of `NetworkHelper`. Check
  both, and the two classes above, before changing `compat.jar`.

## classes.lst

The classes a worker loads until it has shown a few pages. A process of its own turns them into an archive on first
use, and workers then start in about half the time. The list goes with the versions of the runtime and of `compat.jar`; a class
missing from it only costs time. To record it again, with an installed extension for each kind of site (HTML, JSON):

```powershell
$env:SUMIYA_JVM_OPTIONS = "-Xshare:off -XX:DumpLoadedClassList=C:/temp/one.lst"
cargo run -p sumiya-jvm --example measure -- JAR CLASSES PACKAGE SOURCE "search words"
python crates/jvm-bridge/java/merge-classes.py C:/temp/one.lst C:/temp/two.lst > crates/jvm-bridge/java/classes.lst
```

`SUMIYA_JVM_OPTIONS` works in debug builds only. The `measure` example runs such a worker without confinement, so that it
can write the list. Without the variable the example prints the timings and the memory of a worker.
