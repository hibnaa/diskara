<img src="assets/diskara.png" width="72" alt="">

# Diskara

Fast file search, content search and disk usage analysis in one small desktop program. Written in Rust with the [Nativyra](https://github.com/hibnaa/Nativyra) interface library. Everything stays on your computer.

*Türkçe: [README.tr.md](README.tr.md)*

![File search](docs/images/files.png)

**[Download 0.1.0](https://github.com/hibnaa/diskara/releases/latest)** for Windows and Linux. This is the first release. It is tested on Windows 11, the Linux build is experimental. See [platforms](#platforms).

## Features

**File search.** Results while you type, over all indexed disks. Words, `"phrases"`, wildcards and regular expressions, with filters that can be combined:

| Example | Finds |
|---|---|
| `report ext:pdf;docx` | PDF and Word files with "report" in the name |
| `*.log size:>100mb` | Large log files |
| `dm:week !backup` | Changed in the last seven days, without "backup" |
| `dc:2026-01..2026-03 file:` | Files created in the first quarter |
| `projects\ main` | "main" below a folder ending with "projects" |
| `regex:^img_\d{4}` | Names that match a regular expression |

**Content search.** Text or regular expression, whole words, extensions, `.gitignore`, own exclusions. Detects UTF-8, UTF-16 and Windows-1254 or 1252, skips binary files and shows matches with line numbers, highlights and context while the search is running.

**Disk analysis.** Folder tree, map, largest files and folders, and totals by type. Shows logical size and space on disk. Hard links count once, links to other places are not followed. Filters work here as well (`ext:mp4`). Export as CSV or JSON.

**Light on resources.** The index follows changes and survives restarts. CPU share, memory and read speed have limits you can change. Scans can be paused, run at low priority and step back on battery.

![Disk analysis](docs/images/map.png)

## Measurements

One machine: Ryzen 5 5600, 32 GB, NVMe, Windows 11, system drive with about 3.5 million entries.

| | |
|---|---|
| Search a common word in all names | 2.7 ms (P50), 3.2 ms (P99) |
| Start with a stored index | 0.25 s |
| First scan | 17 to 77 s, depending on the Windows cache |
| Memory while idle | 250 MiB, 0.2 % of one CPU core |
| Analyze the whole drive | 1.1 s |
| Program size | 8.8 MB, one file |

Conditions, commands, percentiles and synthetic tests up to ten million entries are in [docs/benchmarks](docs/benchmarks/README.md).

## Installation

1. Download the package for your system from the [latest release](https://github.com/hibnaa/diskara/releases/latest).
2. Extract it anywhere and start `diskara.exe` (Windows) or `./diskara` (Linux).

It needs no installation and no administrator rights. The files are not signed, so Windows SmartScreen may warn about an unknown publisher. Compare the package with `SHA256SUMS` from the release page:

```powershell
Get-FileHash diskara-0.1.0-windows-x64.zip
```

To uninstall, delete the folder and `%LOCALAPPDATA%\Diskara` (Linux: `~/.local/share/diskara`).

### Build from source

Rust 1.98 or newer:

```sh
git clone https://github.com/hibnaa/diskara
git clone https://github.com/hibnaa/Nativyra
git -C Nativyra checkout "$(cat diskara/nativyra.rev)"
cd diskara
cargo build --release -p diskara
```

The program is `target/release/diskara`. Add `--no-default-features` for a smaller build without GPU support.

```
diskara [--files | --content | --analyze] [FOLDER] [--cpu | --gpu] [--data DIR]
```

## Keyboard

| Key | Action |
|---|---|
| Ctrl+1 … Ctrl+4 | Switch page |
| Ctrl+F, Ctrl+O | Search field, choose folder |
| ↑ ↓ PgUp PgDn | Move in results, also while typing |
| Enter, Ctrl+Enter | Open, open location |
| Ctrl+C | Copy path |
| ← → | Collapse and expand folders |
| Esc | Clear, cancel, or go up in the map |
| F5 | Search or analyze again |
| Menu, Shift+F10 | Context menu |

You can drop a folder on the window to search or analyze it.

## Platforms

| System | State |
|---|---|
| Windows 11 x64 | Developed and tested here |
| Windows 10 x64 | Expected to work, not tested |
| Windows ARM64 | Type-checked in CI, no package |
| Linux x64 | Experimental. Tests pass and the program starts on Wayland (WSL). X11 needs `libxkbcommon-x11` and was not tried |
| macOS | No adapter |

Known limits: network drives are not indexed but can be searched and analyzed by choosing a folder. Files that are only in the cloud are listed and never downloaded for a content search.

## Privacy

No telemetry and no network code. File names of indexed disks are stored in your user profile and can be deleted in the settings. See [SECURITY.md](SECURITY.md).

## Development

[Contributing](CONTRIBUTING.md) · [Architecture](ARCHITECTURE.md) · [Decisions](docs/adr) · [Roadmap](ROADMAP.md) · [Changelog](CHANGELOG.md)

Licensed under [Apache-2.0](LICENSE). The licenses of the libraries are in [THIRD-PARTY-LICENSES.txt](THIRD-PARTY-LICENSES.txt).
