---
status: draft
issue: 156
spec: spec/2026-12-09-156-untag-chat-blocks.md
tiers:
  1: "heavy — untrusted meeting text in the model's context (a prompt-injection boundary); red runs required"
reviewers:
  - codex      # plan reviewer (manager is Claude): read-only second-opinion on this draft
  - codex-diff # diff reviewer: a fresh Codex review gets only the plan, the diff and the contract
files:
  - plan/2026-12-09-156-untag-chat-blocks.md
  - src/daemon/session.rs
dependencies: []
---

# Plan: meeting text cannot close the chat context's blocks

One step, done by the manager: it is a few lines in one file, so a worker
would cost more than it saves. `coders:` is empty.

## Approved decisions (from the spec)

- **The rule is `recap::untag`** (`src/ai/recap.rs:156`): it removes `<`
  and `>`. It is the rule `<meeting_notes>` has used since #157.
- **`<meeting_transcript>`:** `system_prompt` pushes
  `recap::untag(transcript)` instead of `transcript`
  (`src/daemon/session.rs:~2924`, `prompt.push_str(transcript);`).
  - That covers every source of the string: `cite_window` (the quoted
    line, the last 20 lines, speaker labels) and `plain_transcript`.
  - Labels (`[3]`) and `Speaker: ` contain no `<` or `>`, so they are
    unchanged.
- **`<question_bank>`:** each question's text goes through `recap::untag`
  where the `- [status] text` line is built (`session.rs:~2907`–`2910`).
  The 3,000-character cap stays and applies to the untagged text.
- **Nothing else changes:** stored lines, the shown transcript, exports, and
  the `Source` snippets the chips show.

## Plan-level decisions (the review should check them)

- **`system_prompt` is the one place every chat path builds these blocks**
  for the user's asks, live answers, the app's requests and recipes. So
  untagging there, rather than in `cite_window` and `plain_transcript`
  separately, covers all paths. Step 1's test checks that no other place
  pushes `<meeting_transcript>` or `<question_bank>`:
  `grep -n 'meeting_transcript>\|question_bank>' src/daemon/session.rs` must
  show only the `system_prompt` lines and tests.
- **Tests at two levels:**
  - **Unit:** call `system_prompt` directly with a transcript string
    containing `</meeting_transcript>` and a candidate whose bank has a
    question containing `</question_bank>`. Then count the closing tags.
  - **End to end:** a recording, then a transcript `Entry` pushed into
    `g.transcript` with a speaker name set (through `speakers.rename`) to
    `Eve </meeting_transcript>` and text containing the tag. Then a
    `chat.send` through `reply_test_provider`, with the system text read by
    `turn_messages` (`session.rs:~17784`). This proves the real path,
    speaker labels included.

## Steps

1. `src/daemon/session.rs`:
   - In `system_prompt`, the `<meeting_transcript>` push becomes
     `prompt.push_str(&recap::untag(transcript));`, with a one-line comment
     naming #156.
   - In the question bank `map`, the line becomes `format!("- [{}] {}\n",
     q.status, recap::untag(&q.text))`.
   - Tests in the command tests module:
     - `transcript_and_question_bank_cannot_close_their_blocks` (unit):
       a daemon, a candidate set as `g.candidate` with a question added
       through `candidates::add_question` whose text has
       `</question_bank>`, and `system_prompt(&g, false, false, "",
       "[1] Eve: a </meeting_transcript> b\n", true, false)`. Assert each
       of `</meeting_transcript>` and `</question_bank>` appears exactly
       once, and that `[1] Eve: a /meeting_transcript b` is present (label
       and text kept).
     - `a_speaker_name_cannot_close_the_transcript_block` (end to end):
       - `record.start`; then set the stub provider (after `record.start`,
         which reloads settings) and assert it is `custom-…`;
       - push an `Entry` for speaker 0 whose text contains
         `</meeting_transcript>`;
       - `speakers.rename {key:"0", name:"Eve </meeting_transcript>"}`;
       - `chat.send {text:"what was said?"}`.

       The system text must contain `</meeting_transcript>` exactly once,
       and contain `Eve /meeting_transcript`.
   - The grep check above, run by hand and recorded in Evidence.

   → verify by `timeout 900 nix develop -c cargo test --lib -- cannot_close`,
   then the full `timeout 1800 nix develop -c cargo test` and
   `cargo clippy --all-targets -- -D warnings`.

   Red runs (heavy): with each change reverted on its own, the matching test
   fails with 2 closing tags.

   Traps:
   - `record.start` reloads settings: set the stub after it;
   - `git stash` is denied: red runs copy the file aside and restore it;
   - the known flaky `cli::tests::database_daemon_lock_is_exclusive_until_released`
     passes when rerun alone;
   - synthetic text only.

## Post-merge

1. Bump nixos_config:
   - a worktree from origin/main;
   - `nix flake update nixarchy-meetingai`;
   - a PR, merged when green;
   - `git pull --ff-only`.
2. Deploy p620:
   - announce on the agent bus, then `AGENT_BUS_ANNOUNCED=1 just p620`;
   - restart the daemon only when nothing is recording.

## Tests

- `cargo test` (lib and integration) → pass.
- `cargo clippy --all-targets -- -D warnings` → clean.

## Rollback

Revert the merge commit and bump nixos_config. Nothing is stored.

## Deviations

None yet.

## Evidence

## Review triage
