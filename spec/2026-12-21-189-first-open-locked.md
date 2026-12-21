---
status: approved
issue: 189
intent: intent/2026-12-21-189-first-open-locked.md
---

# Spec: opening a new database never fails because another process is opening it too

## Design

Hold the existing lock file (`history.db.open.lock`) until the database is ready, not
only until the key is checked.

- `encryption::open` (`src/db/encryption.rs:97`) returns the connection together with the
  lock it took.
- `Database::open` (`src/db/mod.rs:38`) keeps that lock while `prepare` switches to WAL
  mode and brings the schema up to date, then releases it.
- `Database::open_existing` (`src/db/mod.rs:43`) releases it at once, as today.

A second opener then waits at the lock. By the time it gets in, the database is in WAL
mode. That mode is stored in the file, so its own switch does nothing and cannot fail.

`prepare` never opens the database file again, so a process cannot wait on itself. The
system releases the lock when a process ends or crashes.

## Alternatives rejected

- **Retry the WAL switch when it reports "locked".** A loop with a guessed time limit,
  and it leaves the setup of two processes running at the same time.
- **Switch to WAL inside `encryption::open`.** Smaller, but the schema setup would stay
  outside the lock, and that function would then do more than unlock the file.
- **Retry in the test only.** Hides a real failure at the first start.

## Risks

- An opener now also waits for another one's schema upgrade. That is short, and it
  happens once per upgrade.
- If a third process keeps the database busy, each opener waits up to 5 s in turn instead
  of all at the same time. This needs a long write during a start; none is known.
- No host-specific risk. The key, the encryption and the plaintext conversion stay as
  they are.

## Verification

- O1: a new test takes the first opener's place: it opens a new file, starts a write
  before the switch to WAL, and lets a second thread call `Database::open`. Without the
  fix the second open fails at once with "database is locked"; with it, it waits and
  succeeds. `concurrent_first_opens_share_one_key` keeps passing.
- O2: the existing tests in `src/db/encryption.rs` (missing key, wrong key, plaintext
  reader blocks the conversion) pass unchanged, and so does the whole `cargo test` run.
