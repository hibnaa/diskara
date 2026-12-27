# Contributing

## Setup

Clone Diskara and Nativyra next to each other and check out the verified Nativyra commit:

```sh
git clone https://github.com/hibnaa/diskara
git clone https://github.com/hibnaa/Nativyra
git -C Nativyra checkout "$(cat diskara/nativyra.rev)"
cd diskara && cargo run --release -p diskara
```

Rust 1.98 or newer is required. On Linux install the development packages listed in `.github/workflows/ci.yml`.

## Checks

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo build --release -p diskara
python tests/windows_app.py          # Windows, needs pywinauto and Pillow
python tests/windows_app.py --gpu
python tools/check_budget.py
```

`windows_app.py` opens the real window on a temporary folder tree. It uses a separate data directory and replaces the clipboard content.

## Expectations

- Small commits in [Conventional Commits](https://www.conventionalcommits.org) form, in English.
- A bug fix comes with a test that fails without it. Failing tests are fixed, not disabled.
- Performance statements include command, hardware and conditions. See `docs/benchmarks`.
- A new dependency needs a reason in the commit message and must stay within `tools/budget.json`.
- Unsafe code belongs in `crates/platform`, with a `SAFETY` comment.
- General user interface parts go to Nativyra. Update `nativyra.rev` after its tests and the Diskara tests passed together.
- Every visible text exists in Turkish and English (`crates/app/src/lang.rs`).

## Branches

`main` always builds. Use `feature/…`, `fix/…` or `perf/…` branches for larger work and merge them when all checks pass.
