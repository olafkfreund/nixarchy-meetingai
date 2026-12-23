---
status: approved
issue: 57
author: olafkfreund
---

# Intent: the first database opens of a process never fail

## Problem

When several threads open a database for the first time in a new process, one of them can fail with
"An error occurred with PRAGMA key or rekey". The key is correct. It was seen once in CI in
November and twice on 2026-12-23 (once in a local test run, once in CI). It is rare and more likely
on a busy machine. It can stop a test run, and in the app it could make a start or a first request fail.

## Proposed outcome

- **O1.** The first opens of a process, at the same moment and from any number of threads, all work.

## Affected users and systems

The daemon, the MCP server, the command line and the tests: everything that opens the database or the
project index.

## Constraints

No change to the stored data, the key or the file format. No unsafe code.

## Open questions

None.
