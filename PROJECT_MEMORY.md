# Project memory

State on 27 December 2026. Update this file with every larger change.

## Finished

Engine, both platform adapters, the four pages, settings, tests, benchmarks and CI files. Decisions are in `docs/adr`, measurements in `docs/benchmarks`.

## Verified

| Area | State |
|---|---|
| Windows 11 x64 | Unit and integration tests, window test with CPU and GPU renderer, real drive with 3.49 million entries |
| Linux x64 | Engine and platform tests (musl build, run in WSL). The released program starts and keeps running on Wayland in WSL, its pages were not checked. X11 stops without `libxkbcommon-x11` |
| Fast scan as administrator | Parser and pipe tested. Never run on a real volume, because that needs a consent prompt |
| Export | Report writing is unit-tested. The dialog part of `windows_app.py` passes in CI. It skips where another program replaces the Windows folder dialog, as on the development machine |
| CI | Windows and Linux builds, tests and the window test on Windows |

## Open

- Not tested: drag and drop with a real pointer, Windows 10, ARM64, rotational disks, battery mode, removal of a disk in use, screen readers beyond UI Automation, scaling other than 100 %.
- No package was started on a freshly installed Windows. Only its imports are checked.
- Release packages are not signed.
- A content search paused inside a large file keeps its governor slot until it continues, which holds up other work when the capacity is one.

## Lessons

- Never call `scan` or wait for other workers while holding a governor slot. With one slot this is a deadlock.
- The unprivileged USN journal returns no names. Hence folders are listed again (ADR 0003).
- cosmic-text ignores the alpha of text colors for glyph masks. Nativyra applies it itself.
- `NoDefaultCurrentDirectoryInExePath` breaks relative program paths, so tests resolve them.
- A system dialog needs the main window as owner, otherwise it can open behind it.
- Test machines and CI runners have the Visual C++ runtime, so a missing one goes unnoticed there. `.cargo/config.toml` links it statically and `tools/check_imports.py` checks the result.
- Local builds contain source paths with the user name in panic messages. Publish only packages built in CI.
- Everything in `%LOCALAPPDATA%` is redirected for programs started from a packaged app. Use `--data` for tests.
