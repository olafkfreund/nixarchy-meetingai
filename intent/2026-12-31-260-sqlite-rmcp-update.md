---
status: approved
issue: 260
author: olafkfreund
---

# Intent: a fixed SQLite under the encrypted meeting database

## Problem

Two crates with published vulnerabilities cannot be updated by the lock file alone, because `Cargo.toml` holds them back:

- **SQLite (RUSTSEC-2026-0459, medium).** All meetings are stored in an encrypted SQLite database. The SQLite we bundle is
  3.51.3, inside SQLCipher 4.14. Versions before 3.54.0 can return leftover process memory when they open a crafted
  database together with a crafted `-wal` file. An attacker must be able to write those files on this computer, so the
  risk to a normal user is low.
- **`rmcp` (RUSTSEC-2026-0462, medium).** The fault is in its HTTP client. We build only the server over stdio, so the app is
  not affected, but the weekly audit (#259) stays red until it is updated.

A green audit does not prove the SQLite part. `rusqlite` 0.41 satisfies the audit, but its SQLCipher still carries SQLite
3.53.4. The first fixed SQLCipher build comes with `rusqlite` 0.42.

This is heavy work because the database holds recordings of meetings that cannot be made again.

## Proposed outcome

- **O1.** The app runs a SQLite of 3.54.0 or later, shown by the running library itself and not only by the audit.
- **O2.** A database written by an earlier version opens with all its content, both encrypted and not yet encrypted.
- **O3.** A database used by the new version still opens in the version before it, so the update can be undone without losing meetings.
- **O4.** The audit reports no known vulnerability in `Cargo.lock`, together with the `serde_json` and `url` update.
- **O5.** AI tools can still read meetings through the MCP server.

## Affected users and systems

Everyone who updates: the daemon and the MCP server open this database. p620 runs the app every day.

## Constraints

- Must not change the database key, the encryption settings or the tables.
- Must not raise the Rust version the project needs (1.99).
- Back up the real database on p620 before the first start of the new version there. That deploy needs the owner's OK.

## What a trial showed

In a throwaway copy with `rusqlite` 0.44.0 and `rmcp` 3.9.0: one line of code had to change, the 124 database tests, the
old-data tests and the MCP tests passed, the library reported SQLite 3.54.1 and SQLCipher 4.21.0, and the audit found no
vulnerability. O3 has not been tried.

## Open questions

None.
