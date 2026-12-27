# Project memory

State on 27 December 2026. Update this file with every larger change.

## Finished

Engine, both platform adapters, the four pages, settings, tests, benchmarks and CI files. Decisions are in `docs/adr`, measurements in `docs/benchmarks`.

## Verified

| Area | State |
|---|---|
| Windows 11 x64 | Unit and integration tests, window test with CPU and GPU renderer, real drive with 3.49 million entries |
| Linux x64 | Engine and platform tests (musl build, run in WSL). The window builds in CI but was not started |
| Fast scan as administrator | Parser and pipe tested. Never run on a real volume, because that needs a consent prompt |
| Export | Report writing is unit-tested. The dialog part of `windows_app.py` skips when another program replaces the Windows folder dialog, as on the development machine |
| CI | Windows and Linux builds, tests and the window test on Windows |

## Open

- `tools/budget.json` has no Linux limits until the first Linux build was measured.
- Not tested: drag and drop with a real pointer, Windows 10, ARM64, rotational disks, battery mode, removal of a disk in use, screen readers beyond UI Automation, scaling other than 100 %.
- Release packages are not signed.

## Lessons

- The unprivileged USN journal returns no names. Hence folders are listed again (ADR 0003).
- cosmic-text ignores the alpha of text colors for glyph masks. Nativyra applies it itself.
- `NoDefaultCurrentDirectoryInExePath` breaks relative program paths, so tests resolve them.
- A system dialog needs the main window as owner, otherwise it can open behind it.
- Local builds contain source paths with the user name in panic messages. Publish only packages built in CI.
- Everything in `%LOCALAPPDATA%` is redirected for programs started from a packaged app. Use `--data` for tests.
