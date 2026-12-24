---
status: approved
issue: 230
tiers:
  1: "standard — a few lines of error handling with a regression test"
  2: "standard — local display logic with an extended check"
reviewers:
  - claude (diff) # Codex is out of quota; a fresh agent with only the plan, the diff and the reviewer contract
files:
  - plan/2026-12-24-230-connection-and-reconnect.md
  - src/daemon/server.rs
  - shell/Client.qml
  - shell/tests/harness-lines.qml
  - shell/tests/fake-daemon.py # the test client's stored lines
  - shell/tests/smoke.sh
dependencies: []
---

# Plan: a failed connection does not end the daemon, and a reconnect shows each line once

## Why

1. When `accept` fails once, `serve` returns and the daemon ends, with a running recording. Its last
   words and notes are lost.
2. After a reconnect the panel fetches the stored lines in pages of 500 and adds each page to the list
   at once. A line spoken meanwhile is shown twice, stands before older lines, or is cleared away.

## Proposed outcome

- **O1.** A failed connection leaves the daemon and a running recording alone, and new connections work again once the cause is gone.
- **O2.** After a reconnect each line is shown once, in order, also one spoken while the lines are fetched.

## Design

1. The accept loop logs the error, waits 100 ms and goes on. The wait keeps a lasting error from using a
   whole processor core. Only the daemon's shutdown ends the loop. Rejected: ending in an orderly way
   on an error, because the recording would still end.
2. `rebuild` clears the list first, collects all pages, and then shows them followed by the lines that
   came meanwhile and are not among them. If a page fails, what was fetched is shown. Rejected: only
   skipping lines already shown, because a new line would stay before older ones.

Risk: **Back to latest** shows an empty list for the short time of the fetch.

## Done when

| Outcome | Proven by | When |
|---|---|---|
| O1 A failed connection leaves the daemon and a running recording alone, and new connections work again once the cause is gone | the test of step 1 | pre-merge |
| O2 After a reconnect each line is shown once, in order, also one spoken while the lines are fetched | the lines and drop checks of `smoke.sh` | pre-merge |

## Steps

1. `src/daemon/server.rs`: the accept loop becomes its own function and goes on after an error. Test: a
   listener that always fails keeps the loop running until the shutdown → verify by `cargo test --lib server`, red
   without the change
   Deps: none
   Traps: none
   Skills: none
2. `shell/Client.qml`, `rebuild`, as in Design. Check in `harness-lines.qml` with small pages: one new line
   that is stored and one that is not → verify by `smoke.sh`, red without the change
   Deps: none
   Traps: start quickshell only through the scripts in `shell/tests/`
   Skills: none

## Tests

The full Rust suite, clippy and fmt; `lint.sh`, `smoke.sh`.

## Rollback

Revert the commits; nothing stored changes.

## Deviations

- Step 2: the list is not cleared at the start of the fetch, but when the first page arrives. A reply that is
  dropped because the session changed must leave the rows alone; three earlier checks failed otherwise. Lines
  that arrived since the request are kept. The risk named in Design (an empty list for a moment) is
  smaller: only between the first and the last page.

## Evidence

- 1 red: `cargo test --lib server::` with the loop ending at the first error → 1 failed: the client was never served
- 1: `cargo test --lib server::` → 1 passed
- 2 red: the lines part of `smoke.sh` → FAIL: reloadShowsEachLineOnce
- 2: the lines part of `smoke.sh` → rc 0

## Review triage
