# Roadmap

Done items are in [CHANGELOG.md](CHANGELOG.md). This list has no dates.

## Before 0.1.0

- Measure the administrator fast scan on real volumes. The table reader is tested on a synthetic NTFS image only.
- Run the complete interface on Linux (X11 and Wayland). Engine and platform tests pass there.
- Check Windows 10, a rotational disk and a laptop battery on real hardware.
- Test with Narrator and NVDA, and at 150 % and 200 % scaling.

## Later

- Highlight the matching part of file names
- Open a match at its line in a configurable editor
- Replace the fixed list of size and date filters by an editor for ranges
- Compare two analyses of the same folder
- Find duplicate files
- Optional text extraction for PDF, Office documents and archives, outside the main process, off by default
- Optional, size-limited content index for chosen folders
- Installer and signed binaries
- macOS adapter (FSEvents)

## Not planned

- Telemetry, accounts or any network feature
- Deleting files from the disk analysis without the system trash
