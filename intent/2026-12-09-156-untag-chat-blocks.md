---
status: approved
issue: 156
author: olafkfreund
---

# Intent: meeting text cannot close the chat context's blocks

## Problem

The chat context wraps meeting data in blocks marked as untrusted, for
example `<meeting_transcript>…</meeting_transcript>` and
`<question_bank>…</question_bank>` (`system_prompt` in
`src/daemon/session.rs`). Text inside a block that contains the closing
tag ends the block early. Everything after it is then read as if it came
from the app rather than from the meeting.

- **Notes:** the `<meeting_notes>` block was fixed in #157. Its text goes
  through `recap::untag`, which removes `<` and `>`.
- **Transcript:** the `<meeting_transcript>` block takes transcript lines
  and speaker names as they are (`cite_window` and `plain_transcript`).
  A line is speech recognised from the call. A speaker name is typed by
  the owner, or comes from an agent once #133 lands.
- **Question bank:** the `<question_bank>` block takes the interviewer's
  question texts as they are. They can come from generated questions,
  which in turn can quote a CV.

So words spoken in a meeting, or text in a CV, can step outside the
"untrusted data" wrapper. Severity is low: it needs a closing tag spoken
or written exactly. The fix is small and matches the rule the other
blocks already follow.

## Proposed outcome

- **Each untrusted block holds exactly one opening and one closing tag,**
  whatever the meeting text or question bank contains. This covers
  `<meeting_transcript>` and `<question_bank>`, as `<meeting_notes>` does
  already.
- **What the model reads is otherwise the same:** the same lines, labels
  and citations, minus `<` and `>` inside meeting text.
- Nothing changes in what is stored, shown or exported. The transcript in
  the app keeps its exact text.

## Affected users and systems

- Daemon only: `system_prompt`, `cite_window` and `plain_transcript` in
  `src/daemon/session.rs`.
- p620 only; nixos_config gets the lock bump.

## Constraints

- Citations (`[3]`, `[N2]`) and their numbering do not change.
- The live answer path (live questions) and the app's own requests use the
  same blocks and get the same fix.
- Public repo: synthetic text only in tests.

## Open questions

None.
