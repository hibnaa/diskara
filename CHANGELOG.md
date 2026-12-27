# Changelog

The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), versions follow [Semantic Versioning](https://semver.org).

## [Unreleased]

## [0.2.0] - 2026-12-27

### Added

- Columns change their width by dragging the line between two headers. A double click fits a column to its content. Wide tables scroll sideways, also with Shift and the wheel.
- The system theme follows the high contrast setting of Windows.
- Settings and indexes are saved when Windows signs out or shuts down while Diskara is open.
- A message appears when the clipboard cannot be used.

### Changed

- The setting for the graphics card uses it only while there is much to draw. `--gpu` always uses it.
- Drawing on the graphics card needs DirectX 12 or Vulkan. OpenGL was left out to keep the program small. Without them the processor draws.
- Screen readers get tables with rows, cells and column headers instead of lists.

### Security

- Linux: another program on D-Bus could end the accessibility connection (RUSTSEC-2026-0724). Diskara uses the patched zbus 5.19.0 of Nativyra.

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

[Unreleased]: https://github.com/hibnaa/diskara/compare/v0.2.0...HEAD
[0.2.0]: https://github.com/hibnaa/diskara/compare/v0.1.1...v0.2.0
[0.1.1]: https://github.com/hibnaa/diskara/compare/v0.1.0...v0.1.1
[0.1.0]: https://github.com/hibnaa/diskara/releases/tag/v0.1.0
