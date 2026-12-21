---
status: approved
issue: 190
tiers:
  1: "light — one interval in one file plus the matching test times; the speakers scenario checks it"
reviewers:
  - codex-diff  # agent-team diff review by a fresh run, given only this plan, git diff and the reviewer contract
files:
  - plan/2026-12-21-190-speaker-times-refresh.md
  - shell/Library.qml
  - shell/tests/harness-live.qml
dependencies: []
---

# Plan: live speaker times refresh on every tick (#190)

## Why

In a live meeting the speaker times should refresh about every 10 s. The timer runs
every 10.2 s, and `fetchSpeakerStats` drops a request made less than 10 s after the
last one. QML timers can run about 4% fast: in three failing runs the timer fired after
9.79 to 9.81 real seconds. The request is then dropped and the times refresh after 20 s.
The `speakers` shell test fails on such a machine.

## Proposed outcome

- **O1.** The speaker times of a live meeting refresh on every timer tick, also when the
  timer runs 4% fast, and never more often than every 10 s.

## Design

Raise the interval from 10.2 s to 11 s. At 4% fast that is still 10.5 s, above the 10 s
guard. The guard stays: it also limits requests when the user reopens a meeting.

Rejected: lowering the guard to 9 s (the test and #182 promise at least 10 s between
requests); removing the guard (reopening a meeting would then ask again each time).

Risk: none beyond a refresh 0.8 s later than planned.

## Done when

| Outcome | Proven by | When |
|---|---|---|
| O1 refresh on every tick, at least 10 s apart | `SCENARIO=speakers live-shots.sh` at 100% and 150%, five runs in a row | pre-merge |

## Steps

1. `shell/Library.qml:696`: `interval: 11000`, with the reason in a comment.
   `shell/tests/harness-live.qml:176` and `:196`: the comments name 11 s, and the end moves
   from 24 s to 25 s, so a full interval still fits after the past meeting opens at 12.8 s
   → verify by the speakers scenario.
   Deps: none
   Traps: start quickshell only through `shell/tests`; no load loops on p620
   Skills: none

## Tests

`SCENARIO=speakers SCALE=100 bash shell/tests/live-shots.sh <dir>` and the same at 150:
exit 0. `bash shell/tests/lint.sh`: exit 0.

## Rollback

Revert the commit.

## Deviations

None yet.

## Evidence

- 1: 2227c8e
- 1: `bash shell/tests/lint.sh` → rc 0
- O1: `SCENARIO=speakers live-shots.sh` at 100% and 150%, five runs each → rc 0 ten times; the unchanged code failed three runs in a row (tick after 9.79 to 9.81 s)

## Review triage

- codex-diff r1: 0 findings
