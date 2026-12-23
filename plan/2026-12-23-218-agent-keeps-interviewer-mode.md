---
status: approved
issue: 218
spec: spec/2026-12-23-218-agent-keeps-interviewer-mode.md
tiers:
  1: "heavy — a rule that protects interviews from an agent"
reviewers:
  - claude (diff) # Codex is out of quota; a fresh agent with only the plan, the diff and the reviewer contract
files:
  - intent/2026-12-23-218-agent-keeps-interviewer-mode.md
  - spec/2026-12-23-218-agent-keeps-interviewer-mode.md
  - plan/2026-12-23-218-agent-keeps-interviewer-mode.md
  - src/daemon/session/dispatch.rs
  - src/daemon/session/command_tests.rs
  - src/mcp/mod.rs # the tool's description
  - README.md
dependencies: []
---

# Plan: an agent cannot switch Interviewer mode off

The daemon refuses a `settings.set` of `meeting_mode` from MCP when the mode is Interviewer and the new
value is another one, at all times, with "Only the user can switch Interviewer mode off." Every other
change stays allowed. No stored data changes.

## Done when

| Outcome | Proven by | When |
|---|---|---|
| O1 An agent cannot change the mode away from Interviewer, and is told that only the user can | the test of step 1 | pre-merge |
| O2 An agent can still change the mode in every other case, and the user can always change it | the test of step 1 | pre-merge |

## Steps

1. `src/daemon/session/dispatch.rs`, after the list of what `mcp` may do: the rule above. The tool's
   description in `src/mcp/mod.rs` and the README's list of agent rules name it. Test in
   `command_tests.rs` → verify by `cargo test --lib agent_cannot_leave_interviewer`, red without the rule
   Deps: none
   Traps: the settings lock must be released before the command runs
   Skills: none

## Tests

The full Rust suite, clippy and fmt. No shell file changes.

## Rollback

Revert the commit; nothing stored changes.

## Deviations

None yet.

## Evidence

- 1: 9ab23a0
- 1 red: `cargo test --lib agent_cannot_leave, without the rule` → "general: Ok(Object {})"
- 1: `the full suite on 9ab23a0` → library 1135 passed, 0 failed, 6 ignored; every other part exit 0
- O1: `cargo test --lib agent_cannot_leave` → passed
- O2: `cargo test --lib agent_cannot_leave` → passed

## Review triage

- codex-diff r1: not obtained (Codex is out of quota; the owner said to continue without it)
- claude-diff r1: 2 findings, none blocking
- claude-diff r1 F1 after a recording the item check forgets a mode that was switched on during it => deferred: #226
- claude-diff r1 F2 an agent's change can still land if the user switches the mode in the same instant => rejected: the gap is a few instructions long, and the app shows the mode
