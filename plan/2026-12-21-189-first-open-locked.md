---
status: draft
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
| O1 several processes that open a new database together all succeed | the new test `an_open_waits_for_the_first_opener` (fails without the fix) and `concurrent_first_opens_share_one_key` | pre-merge |
| O2 opening an existing database behaves as before | the other tests in `src/db/` unchanged, and the whole `cargo test` run | pre-merge |

## Steps

1. Test first, then the fix.
   - `src/db/encryption.rs:305` (after `concurrent_first_opens_share_one_key`): new test
     `an_open_waits_for_the_first_opener`. It calls `open(&path)`, so it stands where the
     first opener stands before `prepare`. It runs `BEGIN IMMEDIATE` and creates a table
     on that connection, then starts a thread that calls `Database::open(path)` and sends
     the result over a channel. `recv_timeout(300 ms)` must time out: the second opener is
     waiting. Then `COMMIT`, drop the connection and the lock, and the thread's open must
     succeed (`recv_timeout(10 s)`). Against the old code the first `recv_timeout` returns
     "database is locked" at once; record that run as the red line.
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

None yet.

## Evidence

## Review triage
