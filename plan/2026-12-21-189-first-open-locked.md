---
status: approved
issue: 189
spec: spec/2026-12-21-189-first-open-locked.md
tiers:
  1: "heavy — concurrency: which process may set up the database, and when; small enough for the manager to do in one session"
reviewers:
  - codex       # agent-team plan review of this draft
  - codex-diff  # agent-team diff review by a fresh run, given only this plan, git diff and the reviewer contract
files:
  - intent/2026-12-21-189-first-open-locked.md
  - spec/2026-12-21-189-first-open-locked.md
  - plan/2026-12-21-189-first-open-locked.md
  - src/db/encryption.rs
  - src/db/mod.rs
dependencies: []
---

# Plan: opening a new database never fails because another process is opening it too (#189)

`encryption::open` holds `history.db.open.lock` only until the key is checked.
`Database::prepare` then switches the file to WAL mode without it. While another process
writes to a database that is not in WAL mode yet, SQLite refuses that switch at once and
ignores `busy_timeout`, so an opener fails with "database is locked".

Correction to the intent: this cannot happen in normal use. The MCP server talks to the
daemon over a socket and never opens the database, only one daemon can run
(`src/daemon/mod.rs:36`), and it prepares the database before anything else opens it. What
the fix ends is the random CI failure of `concurrent_first_opens_share_one_key`; it also
makes the code keep its promise that first opens at the same time are safe.

Approved decisions:

- `encryption::open` returns the connection and the lock it took.
- `Database::open` keeps the lock until `prepare` is done. `Database::open_existing`
  releases it at once, as today.
- No retry loop, no change to the key, the encryption, the plaintext conversion or the
  schema.
- `prepare` never opens the file again, so a process cannot wait on itself. The system
  releases the lock when a process ends.

## Done when

| Outcome | Proven by | When |
|---|---|---|
| O1 several processes that open a new database together all succeed | the new test `an_open_keeps_the_lock_until_the_database_is_ready` (fails without the fix) and `concurrent_first_opens_share_one_key` | pre-merge |
| O2 opening an existing database behaves as before | the other tests in `src/db/` unchanged, and the whole `cargo test` run | pre-merge |

## Steps

1. Test first, then the fix.
   - `src/db/encryption.rs:305` (after `concurrent_first_opens_share_one_key`): new test
     `an_open_keeps_the_lock_until_the_database_is_ready`. A reader holds a transaction on a
     prepared-key database that is not in WAL mode, so the real `Database::open` in a second
     thread stops inside `prepare`, at the WAL switch (a reader makes it wait up to 5 s, it
     does not fail). Meanwhile the test probes `.open.lock` with `try_lock` every 10 ms and
     needs 50 "held" answers in a row within 4 s. Then the reader commits, the open must
     succeed and the lock must be free.
     Tried in a scratch copy on 2026-12-21: fails on today's code, fails when the lock is
     dropped just before `prepare`, passes with the fix (116 `db::` tests pass).
   - `src/db/encryption.rs:97`: `open` returns `Result<(Connection, fs::File)>`; the
     doc comment says the lock is held until the caller drops it.
   - `src/db/mod.rs:38`: `let (connection, _lock) = encryption::open(...)?;` then
     `Self::prepare(connection)`, so the lock lives until `prepare` returns.
   - `src/db/mod.rs:43`: `open_existing` takes the connection and drops the lock.
   → verify by `cargo test --lib db::`
   Deps: none
   Traps: `let _ =` drops at once, `_lock` keeps the lock until the end of the scope; no
   repeated stress runs on p620
   Skills: none

## Tests

`cargo test --workspace --no-fail-fast`, `cargo clippy --workspace --all-targets -- -D
warnings` and `cargo fmt --all -- --check`, all in `nix develop`: exit 0.

## Rollback

Revert the commit. Nothing on disk changes.

## Deviations

- Step 1, after the diff review: the test no longer uses a reader, a second thread and
  timed probes, which could pass or fail by scheduling on a busy machine. `Database::open`
  now calls a small private `open_with(path, prepare)`, and the test passes its own
  `prepare` that checks the lock from inside, then runs the real one. No timing is left.

## Evidence

- 1 red: `cargo test --lib an_open_keeps` with the lock dropped before `prepare` → rc 101, "the lock was free during the setup"
- 1: `cargo clippy --workspace --all-targets -- -D warnings` and `cargo fmt --all -- --check` → rc 0
- O1: `cargo test --lib db::` → `an_open_keeps_the_lock_until_the_database_is_ready` and `concurrent_first_opens_share_one_key` ok
- O2: `RUST_TEST_THREADS=8 cargo test --workspace --no-fail-fast` → rc 0, 0 failed. With 128 threads, 2 to 4 tests outside `src/db/` fail on this branch and on unchanged main alike.

## Review triage

- codex r1: 3 findings
- codex r1 F1 [blocker] the test held the lock itself, so it passed even if `Database::open` dropped it too early => fixed (plan/2026-12-21-189-first-open-locked.md)
- codex r1 F2 [blocker] 300 ms of silence does not prove that the second opener waits => fixed (plan/2026-12-21-189-first-open-locked.md)
- codex r1 F3 the intent names the MCP server as an opener, but it uses the daemon's socket => fixed (plan/2026-12-21-189-first-open-locked.md)
- codex-diff r1: 1 finding
- codex-diff r1 F1 the timed lock probe can pass or fail by scheduling alone => fixed (src/db/encryption.rs)
