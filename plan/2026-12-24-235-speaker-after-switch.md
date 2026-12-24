---
status: approved
issue: 235
tiers:
  1: "standard — one line of display logic with a regression check, in three files"
reviewers:
  - codex (plan) # default plan review
  - claude (diff) # Codex is out of quota; a fresh agent with only the plan, the diff and the reviewer contract
files:
  - plan/2026-12-24-235-speaker-after-switch.md
  - shell/Client.qml
  - shell/tests/harness-lines.qml
  - shell/tests/smoke.sh
dependencies: []
---

# Plan: "X asked" does not name someone from the previous meeting

## Why

`resetSession` in `shell/Client.qml` clears what the session owns, but not `lastSpeaker`. After a switch to a
meeting without a named remote line, "X asked" on an automatic answer still shows the last speaker of the
meeting before.

## Proposed outcome

- **O1.** After the session is reset, the last speaker of the previous meeting is forgotten.

## Design

`resetSession` also sets `lastSpeaker` to the empty string. The panel then says "Them asked", as at the start,
until a named remote line arrives. A lost connection resets the session as well; the reload after it finds the
name again in the stored lines (#233).

Rejected: clearing it when the meeting id changes, because a split changes the id while the call goes on.

Risk: none known.

## Done when

| Outcome | Proven by | When |
|---|---|---|
| O1 After the session is reset, the last speaker of the previous meeting is forgotten | resetForgetsSpeaker in the lines part of `smoke.sh` | pre-merge |

## Steps

1. `shell/Client.qml`, `resetSession` (line 300), as in Design. Check at the last phase of `harness-lines.qml`, and its
   key in the lines part of `smoke.sh` → verify by that part of `smoke.sh`, red without the change
   Deps: none
   Traps: start quickshell only through the scripts in `shell/tests/`; no load on p620
   Skills: none

## Tests

`lint.sh` and the lines part of `smoke.sh` here; the whole `smoke.sh` in CI.

## Rollback

Revert the commit; nothing stored changes.

## Deviations

- Design, a correction and no change to the code: a split is applied after the recording has ended, not while the call
  goes on. The rejected option stays rejected: the last part belongs to the same call, so the name should stay.

## Evidence

- 1 red: the lines part of `smoke.sh` → FAIL: resetForgetsSpeaker
- 1: the lines part of `smoke.sh` → rc 0
- 1: `lint.sh` → rc 0
- O1: the lines part of `smoke.sh`, resetForgetsSpeaker → rc 0

## Review triage

- codex-plan r1: not obtained (quota_exhausted)
- claude-diff r1: 1 finding
- claude-diff r1 F1 the reason for the rejected option is wrong: a split changes the id after the recording, not during it => fixed (plan, Deviations)
