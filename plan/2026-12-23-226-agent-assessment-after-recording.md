---
status: approved
issue: 226
spec: spec/2026-12-23-226-agent-assessment-after-recording.md
tiers:
  1: "heavy — a rule that protects interviews from an agent"
reviewers:
  - claude (diff) # Codex is out of quota; a fresh agent with only the plan, the diff and the reviewer contract
files:
  - intent/2026-12-23-226-agent-assessment-after-recording.md
  - spec/2026-12-23-226-agent-assessment-after-recording.md
  - plan/2026-12-23-226-agent-assessment-after-recording.md
  - src/daemon/session/notes.rs
  - src/daemon/session/command_tests.rs
  - README.md
dependencies: []
---

# Plan: no assessment by an agent after an interview either

While Interviewer mode is on or a candidate is linked to the session, the check of an agent's text holds
for every meeting, not only the running one. No stored data changes. This replaces a decision of #213.

## Done when

| Outcome | Proven by | When |
|---|---|---|
| O1 While Interviewer mode is on, an agent cannot write an assessment into any meeting | the test of step 1 | pre-merge |
| O2 Other texts from an agent, and everything the user writes, are saved as before | the tests named agent_writes | pre-merge |

## Steps

1. `src/daemon/session/notes.rs`, `agent_write_gate`: drop the comparison with `g.meeting_id`. Change the
   end of `agent_writes_pass_the_guard_after_a_switch_to_interviewer_mode`; one README sentence → verify by
   `cargo test --lib agent_writes`, red without the change
   Deps: none
   Traps: none
   Skills: none

## Tests

The full Rust suite, clippy and fmt. No shell file changes.

## Rollback

Revert the commit; nothing stored changes.

## Deviations

None yet.

## Evidence

## Review triage
