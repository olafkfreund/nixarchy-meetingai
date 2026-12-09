---
status: approved
issue: 156
intent: intent/2026-12-09-156-untag-chat-blocks.md
---

# Spec: meeting text cannot close the chat context's blocks

## Design

Daemon only, in `src/daemon/session.rs`. Use the same rule `<meeting_notes>`
uses since #157: `recap::untag` (`src/ai/recap.rs:156`), which removes `<`
and `>`.

- **`<meeting_transcript>`:** in `system_prompt`, the transcript string is
  pushed as `recap::untag(transcript)` instead of `transcript`.
  - This one change covers every source of that string: `cite_window`
    (the quoted line, the last 20 lines, and speaker labels) and
    `plain_transcript` (the no-context path).
  - Citation labels (`[3]`) and `Speaker: ` prefixes contain no `<` or
    `>`, so they are unchanged.
- **`<question_bank>`:** each question's text goes through `recap::untag`
  before the line `- [status] text` is built. The status values are fixed
  words, so they need no change.
- **The 3,000-character cap** on the bank stays. It now applies to the
  untagged text.
- **Nothing else changes:** stored lines, the shown transcript, exports,
  and the `Source` snippets that the "Based on" chips show.

## Alternatives rejected

- **Escaping (`&lt;`) instead of removing:** the model would read entities
  inside a prose block. The notes block already removes the characters, so
  one rule for all blocks is simpler.
- **Untagging at storage time:** it would change what the user sees and
  exports. Only the prompt needs it.

## Risks

- Speech that really contains `<` or `>` (for example "a < b") loses those
  characters in the model's view only. That is acceptable, and it is
  already the case for notes.
- Hosts: p620 only; nixos_config gets the lock bump.

## Verification

- **Rust tests:**
  - a recording with a final line containing `</meeting_transcript>` and a
    speaker named `Eve </meeting_transcript>`, then an ask through the
    stub provider: the system text has exactly one `</meeting_transcript>`;
  - the same through the no-context path (`plain_transcript`);
  - an interview with a question containing `</question_bank>`: the system
    text has exactly one `</question_bank>`;
  - a red run for each, without the fix: more than one closing tag (two
    in a single-injection case, three when both a line and a speaker name
    carry the tag);
  - the existing citation tests still pass, so labels are unchanged.
- **Suites:** `cargo test`, then clippy.
