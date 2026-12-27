# Architecture

```
crates/app       window, pages, settings, languages            → engine, platform, Nativyra
crates/engine    index, scan, queries, content search, usage   → platform
crates/platform  Windows and Linux adapters, NTFS table reader
../Nativyra      window host, rendering, controls (own repository)
```

Three crates, because each boundary has a purpose. `platform` is the only crate with `unsafe` code. `engine` forbids it and has no idea of windows, so it is tested without a display. `app` contains no search or scanning logic. General controls live in Nativyra, never here.

## Data flow

Every indexed volume has one *follower* thread (`engine::catalog`). It loads the last snapshot, resumes the change journal or scans, and then applies changes. Name search, content search and usage analysis only read the resulting `Index` through a shared lock. Nothing scans the same volume twice: content search takes its candidate files from the index and disk analysis computes totals from it. A folder without index, such as a network share, is scanned once into the same structure and kept for 30 seconds.

```
volume → scan or snapshot → Index ← journal, directory notifications
                              ├─ query    (names)
                              ├─ content  (candidates, then file contents)
                              └─ usage    (totals, tree, map, export)
```

## Index

`engine::index` stores one array per property. Names are folded for search (case, Turkish dotted and dotless i) and lie back to back in one buffer, so a substring search is one `memmem` pass instead of millions of small comparisons. A bitmap and a small exception table restore the original spelling. Removed entries are marked and compacted later. Entry numbers stay valid within an *epoch*. A rebuild starts a new epoch, and results from an older one are never dereferenced.

See [ADR 0002](docs/adr/0002-index-storage.md) for the storage decision and measurements.

## Staying current

Windows: the USN journal is readable without administrator rights, but then without file names. It still names the parent folder of each change. The follower lists those folders again and applies the difference (`Context::refresh`). This makes the update independent of the kind of change, and it is verified by a random test against a fresh scan. Linux uses inotify, and falls back to periodic scans when watches run out. See [ADR 0003](docs/adr/0003-change-tracking.md).

Snapshots carry a checksum and the journal position. They are written to a temporary file and moved into place. A damaged, outdated or foreign snapshot leads to a new scan, never to wrong results.

## Work and limits

`engine::governor` is the only place that decides how much runs at once. Workers ask for a slot for every unit of work. Requests of the user come before background scans. The number of slots depends on the CPU limit, battery and saver mode, and free memory. Rotational disks get one worker. A token bucket limits content bytes per second. `Job` carries progress, pause and cancellation of one operation.

Memory is bounded: the index by a configurable budget, content results by 100,000 lines, reads by fixed blocks, the interface by the number of visible rows.

## Interface

The window thread never waits for disk access or a scan. Every operation is a `Task` on its own thread whose result is taken after a coalesced wake-up. For drawing, the index lock is tried for at most eight milliseconds; otherwise the last picture stays and is retried. Tables draw only visible rows. The page modules (`files`, `content`, `disk`, `prefs`) do not know each other and request everything else through `Action`.

## Security

- The program runs without administrator rights. An optional fast scan starts the same binary once with the `--read-file-table` argument after a consent prompt. It reads the NTFS file table, streams it through a random-named local pipe to the process that asked and exits. It writes nothing.
- File names and contents are untrusted input. The NTFS parser, snapshot reader and text decoders are bounds-checked and tested with damaged data.
- Files are not memory-mapped, because another process could shorten them and crash the program.
- There is no network code.
