# Measurements

27 December 2026. Raw output is in [raw](raw).

**Machine:** Ryzen 5 5600 (6 cores, 12 threads), 32 GB, NVMe with NTFS, RTX 4060, Windows 11 build 26300, Rust 1.100.1. Not elevated, Windows Defender active, a normal desktop session with other programs open. One machine and few runs, so read small differences as noise.

## Real system drive

C: with 3.49 million entries in 494,000 folders.

| Operation | Result |
|---|---|
| First scan, metadata cached by Windows | 18.3 s (engine), 17.0 s (application) |
| First scan, little cached | 76.5 s |
| Memory of the index | 225 MiB, 68 bytes per entry |
| Snapshot | 223 MiB, saved in 0.3 s, loaded in 0.12 to 0.17 s |
| Application start until the index is usable | 0.25 s |
| Application, resident and idle | 250 MiB, 0.2 % of one core, no disk access |
| Usage analysis of the whole drive | 1.1 s |

The space on disk was 638 GiB while Windows reported 673 GiB in use. 550 folders could not be read without administrator rights. The analysis shows their number.

Name search with six threads in milliseconds, without sorting:

| Query | Hits | P50 | P95 | P99 |
|---|---:|---:|---:|---:|
| `main` | 7,945 | 2.7 | 3.0 | 3.2 |
| `kernel32` | 176 | 2.9 | 3.6 | 3.9 |
| `ext:rs` | 78,083 | 3.7 | 4.5 | 4.8 |
| `*test*.js` | 6,006 | 5.6 | 6.4 | 7.4 |
| `size:>100mb` | 1,214 | 4.1 | 5.6 | 6.5 |
| `windows\system32 dll` | 8,298 | 67 | 70 | 70 |
| `regex:^[a-f0-9]{32}\.` | 24,605 | 109 | 146 | 146 |
| `e` | 2,502,609 | 29 | 31 | 31 |

Sorting by name adds 0.3 s for 2.5 million hits and less than 10 ms for 78,000.

## Synthetic indexes

| | 100,000 | 1 million | 10 million |
|---|---:|---:|---:|
| Memory | 5.4 MiB | 54 MiB | 537 MiB |
| Load snapshot | 7 ms | 30 ms | 264 ms |
| `main`, P50 / P99 | 0.36 / 0.55 ms | 1.2 / 1.6 ms | 12 / 20 ms |
| No hit, P50 / P99 | 0.32 / 0.45 ms | 0.35 / 0.55 ms | 4.5 / 5.2 ms |
| `*test*.js`, P50 / P99 | 0.43 / 0.58 ms | 1.8 / 2.5 ms | 22 / 22 ms |
| Usage analysis | 13 ms | 128 ms | 1 s |

These indexes are created in memory. They show how search scales, not how long ten million real files take to scan.

## Content search

`unsafe_op_in_unsafe_fn`, ignoring case, in the sources of 1,538 Rust packages (97,559 entries, 1.67 GB).

| | Time |
|---|---|
| Diskara, first run after a long idle time | 45.1 s |
| Diskara, cached, CPU limit 50 % (default) | 1.7 to 1.9 s |
| Diskara, cached, CPU limit 100 % | 1.3 to 1.6 s |
| ripgrep 15.0.0, cached, `-j6` | 5.0 to 5.4 s |
| ripgrep 15.0.0, cached, `-j12` | 3.7 to 4.3 s |

All runs found the same 317 lines. The comparison is not exactly equal: ripgrep also walks the folders, for which Diskara needs another 0.4 s when no index exists, and it was started as a new process each time. The first run mostly waits for the disk and for Defender. Peak memory was 24 to 32 MiB.

## Renderer

| | CPU | GPU |
|---|---:|---:|
| Window visible | 0.20 s | 0.84 s |
| Resident with the same index | 250 MiB | 359 MiB |
| Binary without / with support | 5.6 MB | 11.0 MB |

(Binary sizes: fat LTO, `opt-level = 3`.) The CPU renderer is the default. The GPU renderer is a setting for large high-resolution windows.

## Release profile

| Profile | Size | Clean build |
|---|---:|---:|
| Cargo default | 12.26 MB | 118 s |
| Thin LTO, one codegen unit | 11.61 MB | 139 s |
| Fat LTO, one codegen unit | 10.98 MB | 209 s |
| the same with `opt-level = "s"` | 8.37 MB | 190 s |
| **`"s"`, but 3 for engine and drawing** | **8.80 MB** | 187 s |

Since 0.1.1 the C runtime is linked statically, which makes the program 9.02 MB. With the Nativyra of 27 December 2026 it is 9.17 MB without and 9.60 MB with OpenGL, which was left out for that reason. The table was measured before.

Search times of the chosen profile and of `opt-level = 3` were equal within noise. Debug symbols are in a separate file. For quick optimized builds while developing:

```sh
CARGO_PROFILE_RELEASE_LTO=off CARGO_PROFILE_RELEASE_CODEGEN_UNITS=16 cargo build --release -p diskara
```

`tools/check_budget.py` compares binary size and number of packages with `tools/budget.json` in CI.

## Not measured

Rotational and SATA drives, network shares, notebooks on battery, systems with little memory, frame times, and the administrator fast scan on a real volume.

## Repeat

```sh
cargo run --release --example measure -p diskara-engine -- 'C:\'
cargo run --release --example content -p diskara-engine -- FOLDER TEXT
cargo run --release --manifest-path tools/bench/Cargo.toml -- index 1000000
cargo run --release --manifest-path tools/bench/Cargo.toml -- sqlite 1000000
python tests/perf_app.py --cpu --data EMPTY_FOLDER
```
