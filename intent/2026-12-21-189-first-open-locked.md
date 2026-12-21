---
status: approved
issue: 189
author: olafkfreund
---

# Intent: opening a new database never fails because another process is opening it too

## Problem

When two processes open a brand-new database at the same moment, or one that was
just encrypted, one of them can fail with "database is locked". The daemon and the
MCP server are such a pair. CI on `main` failed this way on 2026-12-16.

The opener takes a lock file, but gives it up before it prepares the database.
Switching a new database to WAL mode happens in that unprotected part, and SQLite
refuses the switch at once, without its usual 5-second wait, while another process
is writing (measured: 0.00 s).

No data and no key is lost: the process that fails can simply be started again. It is
rare: 198 local repeats of the test did not hit it.

## Proposed outcome

- **O1.** Several processes that open a new database together all succeed.
- **O2.** Opening a database that already exists behaves as before, including the
  refusals for a missing or wrong key and for a plaintext database still in use.

## Affected users and systems

The daemon and the MCP server on every host, on their first start only. `src/db/`.

## Constraints

- The key file, the encryption and the plaintext conversion do not change.
- No new dependency, no schema change.
- A process waits for another one's setup; it must not wait on itself.

## Open questions

None.
