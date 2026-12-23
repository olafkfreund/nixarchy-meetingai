---
status: approved
issue: 57
intent: intent/2026-12-23-57-first-database-opens.md
---

# Spec: the first database opens of a process never fail

## Design

**Cause.** `sqlite3_initialize` (libsqlite3-sys 0.38.2, SQLCipher 4.14.0) sets `isInit = 1` and leaves
its mutex before it calls `sqlcipher_extra_init`. A second thread that opens a database in between
sees SQLite as ready, and `sqlcipherCodecAttach` then refuses the key because `sqlcipher_init` is
still 0. The window is very short, unless the system pauses the first thread there. Proof: with that
thread held in a debugger at `sqlcipher_extra_init`, other threads fail in `Database::open` with the
error from the logs.

**Fix.** A function `ready()` in `src/db/mod.rs` opens and drops one in-memory connection inside a
`std::sync::Once`. That connection runs both start-ups to the end, and every other thread waits for it.
Each place that opens a connection calls `ready()` first: `encryption::open`, `Database::in_memory` and
`ProjectIndex`'s `connection`. Unit tests that open a plain connection themselves call it too, because
they could be the first in their process.

## Alternatives rejected

- **Try again after this error:** hides the cause, and a real key error would be tried again too.
- **Call `sqlite3_initialize` directly:** needs unsafe code for the same effect.
- **Open one database at the start of each program:** every program and test would have to remember it.
- **Wait for a fix in SQLite or SQLCipher:** not in our hands. It can be reported there later.

## Risks

- A place that opens a connection without `ready()` brings the window back. There are three in the app.
- If the in-memory connection fails, its error is ignored, and the open that follows reports its own.

## Verification

- O1: the debugger run above, before and after the change, and a test program whose only test opens 16
  databases at once. That test alone does not prove the fix: it also passes without it nearly always.
