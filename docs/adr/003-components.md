# 003 · A small archive, and parts that are added

**Status:** adopted in 0.3.

The complete archive of 0.2 weighed 1.35 GB, nearly all of it for features many people do not use. The program now contains the local
reader and a catalogue of optional parts: Java and the bridge for extensions, graphics libraries, models, a dictionary.

## Decision

- **From the producer, with the digest in the program.** Each file is downloaded from its official address and does not exist for Sumiya
  until its SHA-256 matches the compiled one. Only the reduced Java and the bridge are packages of our own, listed in a document signed
  with Ed25519.
- **Folders with a version.** A part is installed beside the previous one and activated by a file written last. An interruption leaves
  everything as it was.
- **Updates of the application work the same way:** a signed list, the archive of the release, of which only the changed files are kept, the swap at the start,
  and a version that twice does not get as far as its window makes way for the previous one at the third start. No check without consent.
- **The private key never enters the repository.** A build without `SUMIYA_PUBLIC_KEY` accepts neither signed packages nor updates.

Every part says which system it is for. On Linux Java comes from Eclipse Temurin as it is: its reduced runtime is small enough, and there is
nothing to pack ourselves. An update has one list, with a part for each system.

## Consequences

- No MSIX and no installer: a folder to copy.
- Whoever loses the key can no longer update existing copies; whoever steals it can. It belongs away from the working computer.
