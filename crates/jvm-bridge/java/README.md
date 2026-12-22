# The Java side of the extension workers

Plain Java 21, compiled against `apksig.jar` and `compat.jar` (Suwayomi 2.4.2373) into
`runtime/shim`. From the root of the project, in PowerShell:

```powershell
$rt = "$PWD\runtime"
$files = Get-ChildItem crates\jvm-bridge\java -Recurse -Filter *.java | ForEach-Object FullName
& "$rt\jdk-21.0.13.1+2\bin\javac.exe" -proc:none -encoding UTF-8 -Xlint:all,-classfile,-this-escape,-deprecation,-serial `
    -cp "$rt\apksig.jar;$rt\compat.jar" -d "$rt\shim" $files
```

- `sumiya/Host` serves the requests of `src/protocol.rs`; `Extension` holds the loaded sources; `Controls` turns
  filters and preferences into fields and back; `Verifier` checks and converts packages; `Compat` and `Network` set up
  AndroidCompat; `Task` is one request that can be stopped.
- `ca/gosyer/appdirs/AppDirsKt` and `eu/…/CloudflareInterceptor` stand in front of classes of the same name in
  `compat.jar`. The shim therefore has to come first in the class path.
- `Compat.flush` reads private fields of `JavaSharedPreferences`, and `Network.prepare` those of `NetworkHelper`. Check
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
