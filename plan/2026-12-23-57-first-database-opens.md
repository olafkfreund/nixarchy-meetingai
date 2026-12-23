---
status: approved
issue: 57
spec: spec/2026-12-23-57-first-database-opens.md
tiers:
  1: "heavy — start-up shared between threads, and the normal test cannot show the fault reliably"
reviewers:
  - claude (diff) # Codex is out of quota; a fresh agent with only the plan, the diff and the reviewer contract
files:
  - intent/2026-12-23-57-first-database-opens.md
  - spec/2026-12-23-57-first-database-opens.md
  - plan/2026-12-23-57-first-database-opens.md
  - src/db/mod.rs
  - src/db/encryption.rs
  - src/db/repos/profiles.rs
  - src/core/project.rs
  - tests/first_open.rs
dependencies: []
---

# Plan: the first database opens of a process never fail

SQLite calls itself ready before SQLCipher's start-up has run, so a second thread can set its key too
early and is refused. One function, `db::ready()`, runs both start-ups inside a `std::sync::Once` by
opening and dropping an in-memory connection. Every open calls it first.

## Done when

| Outcome | Proven by | When |
|---|---|---|
| O1 The first opens of a process, at the same moment and from any number of threads, all work | the debugger run and the test of step 1 | pre-merge |

## Steps

1. `src/db/mod.rs`: add `ready()`; call it in `Database::in_memory`. `src/db/encryption.rs`: call it at
   the start of `open`. `src/core/project.rs`: call it in `connection`. Unit tests that open a plain
   `Connection` before any `Database` call it too. `tests/first_open.rs`: one test, 16 threads, 16
   files. → verify by the debugger run (the first thread held at `sqlcipher_extra_init`: other threads
   fail before the change and wait after it), the test, and the full suite.
   Deps: none
   Traps: `Once::call_once` must not be entered again from inside itself, so `ready()` uses
   `rusqlite::Connection` and not `Database`. #209 changes the same lines of `src/db/mod.rs` and
   `src/core/project.rs`; the branch merged second takes over `main`.
   Skills: none

## Post-merge

None.

## Tests

- `nix develop --command cargo test --test first_open`: passes.
- The full suite, clippy and fmt: pass.

## Rollback

Revert the commit. Nothing is stored.

## Deviations

- `tests/daemon_flow.rs` is not in `files:`. Its test `a_start_cleans_the_project_index` opens a plain
  connection, so it now opens a `Database` first (e54888a); found by the diff review.
- The branch holds #211, which is merged before it.

## Evidence

- 1: 907f472, e54888a
- 1 red: `gdb, first thread held at sqlcipher_extra_init, test program first_open, before the fix` → 3 other threads fail in `Database::open`: "An error occurred with PRAGMA key or rekey"
- 1: `the same debugger run after the fix` → the first thread held in the same place, no thread fails
- 1: `cargo test --test first_open` → 1 passed
- 1: `the full suite on 6f06202 (all workspace tests, doc tests, clippy, fmt)` → library 1097 passed, 0 failed, 6 ignored; every other part exit 0
- O1: `the debugger run and cargo test --test first_open` → passed

The test program alone passed 40 of 40 times without the fix too, so the debugger run is the proof.

## Review triage

- codex-diff r1: not obtained (Codex is out of quota; the owner said to continue without it)
- claude-diff r1: 1 finding
- claude-diff r1 F1 a test in daemon_flow opens a plain connection without the start-up => fixed (e54888a)
