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
  dropped because the session changed must leave the rows alone; three earlier checks failed otherwise.
  Spoken lines stored since the request are kept. Rows without an id (notices, errors, questions) are
  cleared, as before.
- Step 2, after the review: each page is shown as it arrives, before the lines spoken meanwhile, instead of
  all pages at the end. Otherwise a correction made during the fetch is lost. A line whose event arrives
  after the fetch already brought it is not added again.

## Evidence

- 1 red: `cargo test --lib server::` with the loop ending at the first error → 1 failed: the client was never served
- 1: `cargo test --lib server::` → 1 passed
- 2 red: the lines part of `smoke.sh` → FAIL: reloadShowsEachLineOnce
- 2 red: the lines part of `smoke.sh` on 3629533, with the checks added after the review → FAIL: reloadShowsEachLineOnce, reloadKeepsCorrection
- 2: the lines part of `smoke.sh` → rc 0
- O1: the full Rust suite, clippy and fmt on 3629533 → rc 0, 1142 library tests listed
- O2: `lint.sh` and the whole `smoke.sh`, lines and drop parts included, on aaf6a56 → rc 0

## Review triage

- codex-diff: not obtained (out of quota)
- claude-diff r1: 4 findings
- claude-diff r1 F1 a line can still be shown twice when its event follows the reply that has it => fixed (shell/Client.qml)
- claude-diff r1 F2 a correction, bookmark or rename during a fetch of several pages is lost => fixed (shell/Client.qml)
- claude-diff r1 F3 the comment and the deviation claim too much for rows without an id => fixed (wording)
- claude-diff r1 F4 a lasting error logs about 10 warnings per second => rejected: it stops with the cause, and it shows how long the daemon was unreachable
- claude-diff r2: 2 findings
- claude-diff r2 F1 the evidence lacks the whole smoke and lint results => fixed (plan)
- claude-diff r2 F2 the name for "who asked" can be an older speaker after a reload in which someone speaks => rejected: older than this change and outside O2
