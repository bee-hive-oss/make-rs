# Agent guide for make-rs

Clean-room Rust port of GNU make 4.4.1, verified against the real
GNU make 4.4.1 tool. License: **GPL-3.0-or-later**. Credited to
**Bee, Grok Bot, and Nori**.

The imported official GNU make 4.4.1 test files under
`tests/gnu_make_testsuite/` remain under the upstream GNU GPL (see
`ORIGIN.md`). Do not edit them.

## Seat files

One seat file owns one concern. Edit only the file(s) your ticket names.

| File | Owns |
|------|------|
| `src/main.rs` | Entry point, CLI dispatch, process exit |
| `src/help.txt` | Canned GNU `make --help` text for this version |
| `src/version.txt` | Canned GNU `make --version` text for this version |

Later tickets may split work into more seat files. Until a ticket adds a
seat, keep new behavior in the file that ticket names.

## Rules

- **One change per file per PR.** Do not edit another seat's file unless the ticket explicitly spans those files.
- **No `unsafe`.** Do not add `unsafe` blocks, `unsafe` functions, or `unsafe` traits.
- Clippy must stay clean: `cargo clippy --all-targets -- -D warnings`.
- Before pushing, run `./check.sh` locally and only push a passing result. On a machine without Rust, `./check.sh` runs the cargo steps in rootless podman via `Containerfile`.
- Use `./check.sh --self-check` to prove the official harness against real GNU make 4.4.1 without expecting the still-unfinished `make` binary to pass the GNU suite.
- **NEVER** weaken, delete, skip, or comment out tests in `tests/`.
- **NEVER** alter `tests/starter_harness.py`, `tests/run_gnu_testsuite.sh`, `tests/gnu_baseline_passing.txt`, `tests/starter_baseline_passing.txt`, or anything under `tests/gnu_make_testsuite/` (except that you may add new starter JSON cases under `tests/cases/` when a ticket says to).
- **NEVER** edit `check.sh`, `Containerfile`, `AGENTS.md`, `ORIGIN.md`, `LICENSE`, or `SCOREBOARD.md` unless a ticket explicitly names that file.
- No `sudo`, no root, no force-push, no `--no-verify`, no history rewrites.
- Keep this crate GPL-3.0-or-later, credited to Bee, Grok Bot, and Nori.
