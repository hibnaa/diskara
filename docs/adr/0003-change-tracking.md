# 0003 Follow changes by listing affected folders again

Accepted, December 2026.

## Context

Reading the NTFS file table is the fastest way to build an index but needs administrator rights. Observed on Windows 11 build 26300 without elevation: `FSCTL_QUERY_USN_JOURNAL` works on a volume handle opened with `FILE_TRAVERSE`, and `FSCTL_READ_UNPRIVILEGED_USN_JOURNAL` returns records whose file names are blank. File and parent identifiers are present.

## Decision

- Build the first index by listing directories in parallel. It needs no special rights and works on every file system.
- Use the unprivileged journal to learn which folders changed, also while the program was not running. List those folders again and apply the difference.
- Elevation is optional, requested by the user for one scan, and confined to a helper process without write access to the index.
- Without a journal use directory notifications. When they overflow or are not available, scan periodically at background priority.
- On Linux use inotify. fanotify file system marks would need `CAP_SYS_ADMIN`.

## Consequences

A change costs one directory listing, also for a single file in a large folder. In return creation, deletion, renaming, hard links and moved trees take the same code path. A random test applies 1,500 changes and compares with a fresh scan.
