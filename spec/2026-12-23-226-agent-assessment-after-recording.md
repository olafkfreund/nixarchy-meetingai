---
status: approved
issue: 226
intent: intent/2026-12-23-226-agent-assessment-after-recording.md
---

# Spec: no assessment by an agent after an interview either

## Design

`agent_write_gate` (`src/daemon/session/notes.rs`) checks an agent's text when the session is guarded
(Interviewer mode, or a linked candidate) and the meeting is the running one, or when the meeting is
stored as an interview. The condition "is the running one" goes away. As only the user can switch
Interviewer mode off (#218), an agent cannot get around the check.

This replaces a decision of #213, where the stored mode alone decided after the recording.

## Alternatives rejected

- **Store the switch with the meeting:** would also change how its notes are written and take it out of
  its series, and an agent could cause that by switching the mode on.
- **Keep the check for the open meeting only:** an agent can open another session and is past it.

## Risks

While Interviewer mode is on, a text such as "a strong candidate" is also refused for another meeting.
Once the user switches the mode off, a meeting that was started in another mode and has no candidate is
no longer protected; that is the user's own step.

## Verification

- O1: a daemon test: refused during and after the recording, and for another meeting.
- O2: the same test: an ordinary text is saved, and an assessment is saved once the user left the mode.
