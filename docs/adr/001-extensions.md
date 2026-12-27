# 001 · Extensions in separate, isolated Java processes

**Status:** adopted in 0.1, revised in 0.3.

Extensions are other people's programs, written for Android. They run in a JVM with AndroidCompat and Suwayomi's source API, in
processes that are Sumiya itself started with `--jvm`.

## Decision

- **One process for each package, and it stays awake.** AndroidCompat has one folder, one cookie jar and one service container for each
  JVM: two packages in the same one would see each other. A process is born with the first request, serves the next ones and ends when
  it is idle, when memory is needed or when the version changes. Version 0.2 started one for every request: filters took about a second,
  now less than a millisecond once the process is warm.
- **Private pipes, numbered requests.** Answers out of order, cancellation, a deadline for each request, Java errors with their kind and
  trace. Pages come through the pipe and the application writes them: the process does not know where they end up.
- **An AppContainer inside a job.** No documents, no Sumiya profile, no services of this computer, no other processes, limited memory.
  Where the container cannot be made it falls back to low integrity, then to the job alone, and the interface says which isolation is in use.
- **No server.** No open ports, not even local ones.

## On Linux

The same promises, kept by other means. The process shuts itself in before it runs anything: Landlock leaves it the runtime, its own
folder and its package; a filter takes away other programs, other processes and most of the kernel. Landlock cannot tell this computer
from the internet, so **every connection is made by the application**, which looks at the address first and refuses those of this computer
and nothing else. Without Landlock (Linux 5.13) or this kind of filter it falls back as on Windows, and the interface says so.

Changes of file permissions are answered with a yes and not made: Java asks for them after writing any archive, and a filter cannot see
which file they are for. Packages that come as Android code only are converted inside the same walls, which on Windows is not possible.

## Consequences

- A crash stops a source, not the reader. After an error the process starts again on its own.
- A source that is a server on this computer cannot be reached until the reader allows it for that extension.
- Isolation limits the damage, it does not prove that an extension is harmless: the publisher's signature and the digest are always
  checked before it runs, and trust is given by a person.
- Checks by sites (Cloudflare and the like) stay manual, in a separate window with WebView2, WebKitGTK or the WebView of Android. Extensions that need an embedded
  browser do not work.
