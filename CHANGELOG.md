# Changelog

The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), versions follow [Semantic Versioning](https://semver.org).

## [Unreleased]

## [0.1.1] - 2026-12-27

### Fixed

- The Windows program starts without the Visual C++ runtime. Version 0.1.0 needed `VCRUNTIME140.dll`, which a clean Windows does not have.

## [0.1.0] - 2026-12-27

First release. Tested on Windows 11. The Linux build is experimental.

### Added

- Name search over all indexed disks with words, phrases, wildcards, regular expressions and filters for extension, size, dates, type and folder
- Content search with encodings, `.gitignore`, exclusions, highlights and context
- Disk usage analysis with tree, map, largest files and folders, file types, filters and export as CSV or JSON
- Index that follows changes through the USN journal, directory notifications or inotify and survives restarts and damaged snapshots
- Limits for CPU, memory and read speed, lower priority for background work, battery and low-memory adaptation
- Optional administrator helper that reads the NTFS file table for a faster first scan
- Turkish and English interface, light and dark theme, keyboard and screen reader access, CPU and GPU rendering

[Unreleased]: https://github.com/hibnaa/diskara/compare/v0.1.1...HEAD
[0.1.1]: https://github.com/hibnaa/diskara/compare/v0.1.0...v0.1.1
[0.1.0]: https://github.com/hibnaa/diskara/releases/tag/v0.1.0
