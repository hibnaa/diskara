# 0002 Index in memory with a binary snapshot

Accepted, December 2026.

## Options

1. SQLite, with and without a trigram full-text index
2. A memory-mapped file that is searched in place
3. Arrays in memory, saved as one checked file

## Measurements

One million synthetic entries, same machine and data (`tools/bench`, raw output in `docs/benchmarks/raw`):

| | Arrays | SQLite scan | SQLite trigram |
|---|---:|---:|---:|
| Common word, P50 | 1.2 ms | 62 ms | 61 ms |
| Rare name, P50 | 0.37 ms | not measured | 5.0 ms |
| No hit, P50 | 0.35 ms | 56 ms | 0.04 ms |
| File size | 53 MiB | 48 MiB | 80 MiB |
| Create or load | 0.03 s load | 1.0 s insert | 3.4 s insert |
| Process memory | 69 MiB | 202 MiB with a 256 MiB cache limit | same |

SQLite would need less memory with a smaller cache, at the price of disk reads. The trigram index is faster only when nothing matches, and does not help one or two letters.

## Decision

Option 3. Every keystroke searches all names, usually with many hits, and one thread per volume is the only writer. That fits arrays well and gains little from transactions and an SQL engine.

Option 2 was rejected without a measurement. Loading all of a real 223 MiB snapshot takes about 0.15 s, so there is little to gain. In return, damaged data would have to be checked on every access and the file could not be replaced on Windows while it is mapped.

## Consequences

- Memory grows with the number of entries, 56 to 68 bytes each. A configurable budget stops a scan before it uses more.
- Changes since the last snapshot are lost in a crash and read again from the change journal.
- The format has a version. Another version means a new scan, not a migration.
