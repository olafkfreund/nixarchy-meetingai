---
status: approved
issue: 223
tiers:
  1: "light — one line removed, with an existing check extended"
files:
  - plan/2026-12-23-223-refusal-keeps-answering.md
  - shell/Client.qml
  - shell/tests/harness-lines.qml
  - shell/tests/smoke.sh
dependencies: []
---

# Plan: a refused change leaves a running question alone

## Why

When the app refuses a changed item, note or setting while a question is being answered, the overlay
stops showing that an answer is on its way. The question itself goes on.

## Proposed outcome

- **O1.** A refused change shows its error and leaves the state of a running question alone.

## Design

`failed()` in `shell/Client.qml` no longer clears `answering`. Questions do not need it: they report
their own failures through `answerFailed`, and a lost connection clears the state itself. The issue's
second point is not a bug: a headless run showed that an evidence note is sent once.

## Done when

| Outcome | Proven by | When |
|---|---|---|
| O1 A refused change leaves the state of a running question alone | the lines check of `smoke.sh` | pre-merge |

## Steps

1. `shell/Client.qml`, `failed()`: remove `root.answering = false`. `harness-lines.qml`, last phase: a
   refused change between a question and its answer; the new name in `smoke.sh`'s list → verify by
   `smoke.sh`, red without the change
   Deps: none
   Traps: start quickshell only through the scripts in `shell/tests/`
   Skills: none

## Tests

`shell/tests/lint.sh` and `smoke.sh`. No Rust file changes.

## Rollback

Revert the commit.

## Deviations

None yet.

## Evidence

## Review triage
