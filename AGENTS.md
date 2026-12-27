# Guide for coding agents

Read `PROJECT_MEMORY.md` and `ARCHITECTURE.md` first. `CONTRIBUTING.md` has the checks and rules.

- Work autonomously. Commit small, tested changes with Conventional Commits in English and push them.
- Never force-push, rewrite published history or commit secrets, indexes or build output.
- Nativyra lies in `../Nativyra` and is a separate repository. Interface controls that any application could use belong there, together with their tests. Commit there first, then update `nativyra.rev`.
- Never publish measured numbers without a measurement, and never call something tested that was not run. Record gaps in `PROJECT_MEMORY.md`.
- Tests must not touch real user data: use temporary folders and `--data`. Published screenshots come from `tools/make_screenshots.py`.
- Do not disable or weaken a failing test. Find the cause.
