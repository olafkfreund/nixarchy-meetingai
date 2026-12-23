---
status: approved
issue: 218
intent: intent/2026-12-23-218-agent-keeps-interviewer-mode.md
---

# Spec: an agent cannot switch Interviewer mode off

## Design

`Daemon::handle` (`src/daemon/session/dispatch.rs`) already refuses what agents may not do. It gets one
more rule: a `settings.set` of `meeting_mode` with origin `mcp` is refused when the mode is Interviewer and
the new value is another one. The error is "Only the user can switch Interviewer mode off." The check runs
before the command, so nothing is saved.

The rule holds at all times, not only while a recording runs: right after a recording its chat and items
are still open, and the mode may be all that marks them as an interview.

## Alternatives rejected

- **Only while a recording runs,** as the issue suggests: leaves the time after the recording open.
- **Take `meeting_mode` from the settings an agent may change:** also stops harmless changes.
- **Mark the meeting as an interview once the mode was Interviewer:** changes stored data and what the
  user's own switch back means.

## Risks

An agent that switched the mode back after an interview now gets an error; the user switches it in the app.

## Verification

- O1: a daemon test with origin `mcp`: refused, mode unchanged.
- O2: the same test: to Interviewer and between other modes is allowed; the user can switch back.
