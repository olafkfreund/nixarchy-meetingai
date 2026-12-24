---
status: approved
issue: 233
tiers:
  1: "standard — local display logic with a regression check"
reviewers:
  - codex (plan) # default plan review
  - claude (diff) # Codex is out of quota; a fresh agent with only the plan, the diff and the reviewer contract
files:
  - plan/2026-12-24-233-who-asked-speaker.md
  - shell/Client.qml
  - shell/tests/harness-lines.qml
  - shell/tests/smoke.sh
dependencies: []
---

# Plan: "X asked" names the last person who spoke, also after a reload or a jump

## Why

On an automatic answer the panel says who asked. It takes the name from `lastSpeaker`. `addServerRows` sets
that from every stored line it adds, so it can name the wrong person until the next remote line:

1. The panel reloads while someone speaks: the stored lines replace the newer live speaker.
2. The user jumps to an old line that is not loaded: the speaker of the old lines becomes the last speaker.

## Proposed outcome

- **O1.** After a reload, the last speaker is that of the newest named remote line, stored or live.
- **O2.** A jump to an old line does not change the last speaker.

## Design

`addServerRows` no longer touches `lastSpeaker`. `showStored`, which only a reload uses, sets it at the end from
the newest finished remote line with a name in the list. Live lines stand after stored ones there, so they win.
If no such line is in the list, the name stays as it was.

Rejected: only skipping the assignment while live lines exist, because a jump would still change the name.

Risk: during a reload of several pages without a live line, the name is that of the page shown last, until the
last page is in. It was so before.

## Done when

| Outcome | Proven by | When |
|---|---|---|
| O1 After a reload, the last speaker is that of the newest named remote line, stored or live | reloadKeepsLiveSpeaker and reloadFindsStoredSpeaker in the lines part of `smoke.sh` | pre-merge |
| O2 A jump to an old line does not change the last speaker | jumpKeepsSpeaker in the lines part of `smoke.sh` | pre-merge |

## Steps

1. `shell/Client.qml`, `showStored` and `addServerRows` (lines 341 to 362), as in Design. Checks in
   `harness-lines.qml` from phase 94 on, and their keys in the lines part of `smoke.sh` → verify by that part of
   `smoke.sh`, red without the change
   Deps: none
   Traps: start quickshell only through the scripts in `shell/tests/`; no load on p620
   Skills: none

## Tests

`lint.sh` and the lines part of `smoke.sh` here; the whole `smoke.sh` in CI.

## Rollback

Revert the commit; nothing stored changes.

## Deviations

- Step 1, after the review: the lines part of `smoke.sh` may take 90 s instead of 60. The new checks bring it to 50 s.

## Evidence

- 1 red: the lines part of `smoke.sh` → FAIL: reloadKeepsLiveSpeaker, jumpKeepsSpeaker
- 1: the lines part of `smoke.sh` → rc 0
- 1: `lint.sh` → rc 0
- O1: the lines part of `smoke.sh`, reloadKeepsLiveSpeaker and reloadFindsStoredSpeaker → rc 0
- O2: the lines part of `smoke.sh`, jumpKeepsSpeaker → rc 0

## Review triage

- codex-plan r1: not obtained (quota_exhausted)
- claude-diff r1: 2 findings
- claude-diff r1 F1 the lines part needs 50 s under a limit of 60, too little slack on a slow host => fixed (shell/tests/smoke.sh)
- claude-diff r1 F2 after a switch to a meeting without a named remote line the name can be from the previous meeting => rejected: older than this change and outside O1 and O2
