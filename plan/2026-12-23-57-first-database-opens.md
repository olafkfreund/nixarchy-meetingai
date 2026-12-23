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

None yet.

## Evidence

## Review triage
