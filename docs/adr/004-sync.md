# 004 · Synchronising without a server

**Status:** adopted in 0.3.

Two computers have to agree through a shared folder or a WebDAV, without an account and without either being always on.

## Decision

Titles, chapters, bookmarks and settings become records made of fields. Each field remembers when and where it changed, with a logical
clock: a change made after seeing another always counts as later, whatever the clock of the computer says. Merging is commutative, associative and
idempotent, so the order of arrival does not matter. Each computer writes only its own files, beside one shared file that says the format, so no locks are
needed; only forgetting a computer removes files of another. With a passphrase the files are encrypted with XChaCha20-Poly1305 and a key derived with Argon2id.

Backups use the same records in a ZIP of JSON lines: they can be restored in part, into a profile that already has data and with another
version of the database.

## Consequences

- When the same thing changes on two computers the later change wins, and the list of decisions can be read.
- Chapter files, covers chosen by hand and sign-ins stay on the computer they are on.
