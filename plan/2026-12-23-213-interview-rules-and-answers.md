---
status: approved
issue: 213
spec: spec/2026-12-23-213-interview-rules-and-answers.md
tiers:
  1: "heavy — decides what agents may write about a candidate and what an answer may say"
  2: "standard — one transaction around writes that exist, with regression tests"
  3: "light — one condition in one file, with an existing test to extend"
  4: "heavy — two questions at the same moment; small, but it is concurrency"
  5: "standard — moves one prompt text to the right branch, with tests"
  6: "light — joins the pieces, runs checks and records them"
coders: # the owner asked for parallel work; each group works in its own worktree
  1: claude # group A (interview rules): independent of 2 to 5
  2: claude # group B (questions and pictures): independent of 1, 4 and 5
  3: claude # group B, same worker; independent of all others
  4: claude # group C (answers): independent of 1 to 3
  5: claude # group C, same worker, after step 4; both change `begin_send`
reviewers:
  - claude (diff) # Codex is out of quota; a fresh agent with only the plan, the diff and the reviewer contract
files:
  - intent/2026-12-23-213-interview-rules-and-answers.md
  - spec/2026-12-23-213-interview-rules-and-answers.md
  - plan/2026-12-23-213-interview-rules-and-answers.md
  - src/db/repos/candidates.rs
  - src/daemon/session/library.rs
  - src/daemon/session/notes.rs
  - src/daemon/session/config.rs
  - src/daemon/session/interview.rs
  - src/core/context.rs
  - src/daemon/session/chat.rs
  - src/daemon/session/settings.rs
  - src/ai/chat/cli.rs
  - src/daemon/session/command_tests.rs
  - README.md
dependencies: []
---

# Plan: interview rules hold in every interview, and questions and answers are not lost

Six faults: two gaps in the interview rules, two ways to lose work, and two kinds of wrong input
to the model. Three workers fix them at the same time. The manager joins their changes, runs
step 6 and makes the commits. Each step starts with a test that fails on today's code; keep its
output for `## Evidence`. Find code by function name, line numbers move.

**Start only when issues 208 and 209 are on `main`.** Both change files used here.

Words used here: an **agent** is a caller with origin `mcp` or `agent`. The **verdict guard** is
`src/ai/guard.rs`: it finds scores and hiring advice in a text, and `guard::WITHHELD` is its
refusal. An **unused question** is still planned, has no note and was not added by hand.

Fixed decisions:

- A meeting is an interview when it was recorded in Interviewer mode **or** has a candidate.
  Interview mode (the user is the candidate) gets no new limits.
- Interviewer mode in the settings also counts: always for the chat, and for agent writes only
  while that meeting is being recorded. After that its saved mode decides, as for the notes.
- `guarded` in `config.rs` stays as it is: screenshots and call detection use it for consent.
- Local-only still depends on the candidate's own switch, never on the mode.
- The candidate's own words may be quoted. The owner may set any speaker name.
- An automatic question that finds an answer running is dropped, not kept for later.
- When no new question can be used, the old ones stay and the command still succeeds.
- Items and names that are already stored are not checked again.
- No change to the socket protocol, the events, the database structure or the dependencies.

## Who does what

| Group | Steps | Files |
|---|---|---|
| A interview rules | 1 | `candidates.rs`, `library.rs` (`meetings_ask`), `notes.rs`, `config.rs`, `chat.rs` (four lines), `README.md` (Limits, MCP list), `command_tests.rs` |
| B questions and pictures | 2, 3 | `interview.rs`, `context.rs`, `README.md` (Before), `command_tests.rs` |
| C answers | 4, 5 | `chat.rs` (`begin_send`), `cli.rs`, `settings.rs` (`prompts_preview`), `command_tests.rs` |

- The manager makes one worktree per group from the commit that approves this plan. Workers do
  not stage or commit. They run only their own tests; the manager runs the full suite once.
- Only `command_tests.rs`, `README.md` and `chat.rs` are shared. In `chat.rs`, A changes only the
  three calls of `guarded` and the check of a quoted line; the rest belongs to C. In
  `command_tests.rs`, A puts its tests where step 1 says, B directly after
  `generated_questions_that_judge_are_dropped`, C directly after
  `late_delta_of_an_old_turn_is_dropped`. Nobody moves or reformats other code.
- Join in the order A, B, C, one commit per step.

## Done when

| Outcome | Proven by | When |
|---|---|---|
| O1 Ask across meetings, and the chat about a reopened meeting, give no score or hiring advice about a person in an Interviewer-mode meeting, also without a candidate | ask and chat tests of step 1 | pre-merge |
| O2 In any interview, an agent cannot store an assessment as an item or a speaker name; while recording, Interviewer mode in the settings is enough | agent tests of step 1 | pre-merge |
| O3 Unused questions are replaced only when the reply has a usable question and all usable ones are saved | tests of step 2 | pre-merge |
| O4 An automatic answer never stops an answer that is already running | test of step 4 | pre-merge |
| O5 Only Claude Code is told that it has lookup tools, and the preview shows the same | tests of step 5; the preview with the real Claude Code by hand | pre-merge; by hand post-merge |
| O6 A picture within 1920 x 1920 is sent at its own size, a larger one is shrunk | test of step 3 | pre-merge |

## Steps

1. **The interview rules cover every interview** (`src/db/repos/candidates.rs`,
   `src/daemon/session/library.rs`, `src/daemon/session/notes.rs`,
   `src/daemon/session/config.rs`, `src/daemon/session/chat.rs`, `README.md`)
   - `candidates.rs`, beside `for_meeting`: `pub fn is_interview(connection, meeting_id) ->
     Result<bool>`, true when `meetings::mode` is `MeetingMode::Interviewer` or `for_meeting`
     finds a candidate. Beside `for_conversation`: `pub fn is_interview_chat(connection,
     conversation) -> Result<bool>`, true when `meeting_conversations` links the chat to a meeting
     with mode `interviewer`.
   - `meetings_ask`: use it instead of `for_meeting(..).is_some()` in the loop that sets
     `interview` and collects `said`. The rule text and `guard::with_retry` follow from that flag.
   - `agent_write_gate`: use it instead of `for_meeting(..).is_some()`. In the first half of the
     condition (the running meeting), replace `g.candidate.is_some()` with `Self::guarded(g)`.
   - `config.rs`, beside `guarded`: `answers_guarded(g: &Inner) -> bool`, true when `guarded(g)`,
     when `is_interview` holds for `context_meeting(g)`, or when `is_interview_chat` holds for
     `g.chat.conversation_id()`. A database error counts as true. In `chat.rs`, use it instead of
     `guarded` in `begin_send`, `spawn_follow_ups` and `spawn_conversation_title`.
   - `begin_send`, the check that refuses with "Open that interview to ask about its lines.": use
     `is_interview` instead of `for_meeting(..).is_some()`.
   - `speakers_rename`: pass `&[raw["name"].as_str()]` to the gate instead of `&[]`.
   - README, "Interviews you run", end of the **Limits** bullet: "This also holds for a meeting
     recorded in Interviewer mode without a candidate." In the MCP list, the bullet about
     `items_update`: "…they cannot write an assessment of the candidate, not even as a speaker
     name."
   → verify by tests in `command_tests.rs`:
   - after `an_ask_over_interviews_passes_the_verdict_guard`: the same test without a candidate,
     with the meeting's `mode` set to `MeetingMode::Interviewer.as_str()` by an `UPDATE`. Expect
     `guard::WITHHELD` and "Some excerpts are from interviews" in the request. Must fail today:
     the answer comes back. Then with `MeetingMode::Interview`: answered normally.
   - after `agent_writes_in_an_interview_pass_the_guard`: an agent's `items.create` with
     "a strong candidate" in an Interviewer-mode meeting without a candidate is refused. So is one
     in the running meeting (`g.meeting_id`) saved as General, with `settings.meeting_mode` set to
     Interviewer. In a linked interview, an agent's `speakers.rename` to "Guest 3/10" is refused.
     All three must fail today. An agent's "Avery Example" and the owner's "Guest 3/10" (origin
     `None`) are accepted.
   - directly after that: an Interviewer-mode meeting without a candidate, the settings in General
     mode, and a `reply_test_provider` that answers "A strong candidate: hire." `session.restore`
     the meeting, then `chat.send`: expect `answer.error` with `guard::WITHHELD`. Must fail today:
     `answer.done` comes. Also check `answers_guarded`: true after restoring that meeting, true
     after restoring only its chat, false for a General meeting and for an Interview-mode one.
   - in `ask_line_rejects_unknown_and_other_interview_before_changing_turn`: a line of another
     Interviewer-mode meeting without a candidate is refused too. Must fail today.
   Deps: none
   Traps: in the ask test, the request marker is in the retry only; today no retry is sent, so
   `sent_request` would wait 30 seconds and fail. Check the answer first. For the case that is answered
   normally, use a marker that is in the first request, such as the question. In the chat test,
   wait for the event, not for the request.
   `prompts_preview` keeps `guarded`: it only adds a blank line there. No call of `guarded` may be
   left in `chat.rs`, and those in `autoshots.rs` and `calls.rs` must not change.
   Do not use the helper for local-only decisions, for restoring a session, or for splitting
   and drafts: those need the candidate itself. The notes code (`recap.rs`, `artifacts.rs`)
   already checks both; leave it. Issue 209 changes other parts of `library.rs` and `notes.rs`.
   Skills: none

2. **Unused questions are replaced all at once or not at all**
   (`src/daemon/session/interview.rs`, `README.md`)
   - In `questions_generate`, before any write: take the first 12 entries and keep those with
     text, a real quote (`grounded`) and no judging words (`judges`). `dropped` is the number of
     entries in the reply minus the number kept.
   - If any are left: `let tx = c.unchecked_transaction()`, then `clear_unused_generated(&tx, …)`,
     `add_question(&tx, …)` for each, and `tx.commit()`. If none are left, write nothing.
   - Text and source are trimmed as today. The reply and the `questions.updated` event stay; the
     event is sent after the commit.
   - README, "Interviews you run", **Before** bullet, after "…are dropped.": "Generating again
     replaces the generated questions you have not used yet, but only when at least one new
     question can be used."
   → verify by tests in `command_tests.rs` that call `d.questions_generate(&candidate)`. Setup:
   a candidate, a document "Led the kiln rebuild project last year.", one old question whose
   source is a quote, and `reply_test_provider` with the marker "interview questions" and a JSON
   list as reply. A new daemon for each case. The old question must still be there after:
   (a) one entry with the source "Led the kiln rebuild project" and the text " ";
   (b) 12 entries without a real quote, then a good one in place 13;
   (c) an entry with that source and the competency "culture fit";
   (d) two good entries when a temporary SQLite trigger refuses the second insert: the command
   gives an error and exactly the old question is left.
   All four must fail today. Must keep passing: a good entry replaces the old question, while one
   added by hand and one with a note stay.
   Deps: none
   Traps: every insert must use the transaction, not the plain connection. An early return with
   `?` drops the transaction, and that undoes it. The lock is already held here and is not
   re-entrant; do not call `self.emit` with new locking inside.
   Skills: none

3. **Small pictures keep their size** (`src/core/context.rs`)
   - In `encode_image`: call `thumbnail(1920, 1920)` only when the width or height is over 1920;
     otherwise use the decoded picture. Correct the comment above the function.
   → verify by extending `imports_png_and_rejects_fake_image`: decode `a.image` from base64, load
   it and check the size. 3x1 must stay 3x1; today it is 1920x640. A new 2000x1000 picture
   becomes 1920x960, before and after.
   Deps: none
   Traps: the limits on size and memory while decoding stay. The PNG conversion stays also for
   small pictures.
   Skills: none

4. **An automatic answer does not stop a running one** (`src/daemon/session/chat.rs`)
   - In `begin_send`, directly after the check `automatic && g.recording.is_none()`:
     `if automatic && g.chat.is_streaming() { return Ok(None); }`, with one line of comment: the
     lock was free during the folder search, so the user may have asked something meanwhile.
   → verify by a test in `command_tests.rs`: a custom provider from `local_custom` set as
   `live_provider`, and `g.recording = Some(reserved_recording())`. Start an answer with
   `answering`, subscribe to the events, then call `begin_send` with `automatic = true` and
   `epoch = None`. Expect `Ok(None)`, the same `g.turn`, `is_streaming()` still true and no
   `answer.done` event. Must fail today: it returns a new turn. Existing tests of automatic
   answers stay green.
   Deps: none
   Traps: issue 208 reorders `begin_send` and changes its arguments. The check must come before
   `interrupt`, `g.chat.begin` and anything else that changes state. `answer_pending_question`
   handles only `Err`, so `Ok(None)` shows no message; that is intended. No sleeps in the test.
   Skills: none

5. **Only Claude Code is told about the lookup tools** (`src/ai/chat/cli.rs`,
   `src/daemon/session/chat.rs`, `src/daemon/session/settings.rs`)
   - `cli.rs`: `pub fn research_text(provider: &str, research: bool) -> &'static str` returns the
     text from `append_research_tools`, word for word with its leading blank line, when the
     provider is `claude-sub` and `research` is true, and otherwise an empty text. In
     `stream_turn`, the `Kind::Claude` branch adds `research_text(&config.id,
     context.research.is_some())` to what it writes to `system.md`. The other branches do not.
   - `chat.rs`: remove the append in `begin_send` and delete `append_research_tools`. Keep
     `research` in the `TurnContext`. The comment there says that every other provider ignores
     the field, which is now true; add that the prompt text is made in `cli.rs`.
   - `settings.rs`, `prompts_preview`, kind "recipe": add `research_text` for the id of
     `self.chat_config(&g.settings, self.local_now(&g))` (empty when there is none) and
     `research_tools_enabled(..).is_some()`.
   → verify by a test in `command_tests.rs`: a profile with a folder, as in
   `project_excerpts_reach_every_mode_and_recipes_only_with_a_folder`,
   `settings.research_tools = true` and a provider from `reply_test_provider`. The request of a
   `chat.send` and the result of `prompts.preview` for a recipe do not contain "read-only
   research tools". Both must fail today. In `cli.rs`, a unit test of `research_text`: the text is
   there for `claude-sub` with research on; it is empty for `claude-sub` with research off, and for
   `codex-sub` and a `custom-` id with research on.
   Deps: 4
   Traps: `append_research_tools` has two callers, `begin_send` and `prompts_preview`. Test
   daemons skip the real CLIs, so before the merge only the unit test covers Claude Code; its
   preview is checked by hand (Post-merge).
   In the test, wait for the folder scan as the named test does. Issue 208 changes the end of
   `cli.rs` (`run`), not this branch.
   Skills: none

6. **Join and final checks** (manager) → join A, B, C; run the commands under Tests; read both
   README changes; fill in Evidence; then the diff review by a fresh Claude agent that gets only
   this plan, the diff and the reviewer contract.
   Deps: 1, 2, 3, 4, 5
   Traps: no artificial load on p620, so no stress loops. quickshell only through the scripts in
   `shell/tests/`. The repository is public: no real names or meeting content in tests, commits
   or the PR. If `main` has moved, take it over first and run the full suite again.
   Skills: second-opinion (for the reviewer contract)

## Not in this task

All six faults are in. Left out on purpose:

- **Cancel or a new session during the folder search of an automatic question:** the automatic
  answer can still start. It needs the session counter to be carried along; no harm is known.
- **A question still waiting for its screenshot:** it is not running yet, so step 4 does not
  protect it.
- **The saved mode after a switch during a recording:** it stays the mode the recording started
  with, so later the notes, Ask across meetings and agent writes go by that mode. Changing it
  would also change which notes are written; that needs its own decision.
- **Assessments already stored** as items or speaker names: the owner may have written them.
- **Follow-up email drafts:** the refusal for interviews looks only for a candidate. Drafts are
  a separate rule and need their own decision.

## Post-merge

1. The owner updates the flake, switches and restarts the shell.
2. The owner turns Research tools on with a project folder, chooses Claude (subscription) and
   opens the preview of a recipe: the text about lookup tools is there. With another provider
   it is not.
3. The owner presses **Generate question bank** twice for a test candidate: the unused questions
   are replaced, the used ones stay.

## Tests

- `nix develop --command cargo test --workspace --no-fail-fast`: no failures.
- `nix develop --command cargo clippy --workspace --all-targets -- -D warnings`: no warnings.
- `nix develop --command cargo fmt --all -- --check`: no output.
- `nix develop .#shell`, then `shell/tests/smoke.sh`: rc 0. No shell file changes, so this only
  shows that nothing else broke.

## Rollback

Revert the merge commit. The database structure does not change, so an older version reads
everything. Questions that were replaced meanwhile do not come back.

## Deviations

- The branch holds #208 and #209 before they are on `main`, so that all are tested together.
- Steps 2 and 3, and steps 4 and 5, are one commit each, because each pair was built in one worktree.
- Step 1: the agent cases are separate tests, so that each showed its own failure. An agent's `filed`
  link goes through the guard too (b9d356f); a check agent found that it did not. A link that hides
  the words with percent signs still passes. A link with a part like `3/10` is refused in an
  interview.
- Step 2: one more test, for the case that must keep working.
- Step 5: the text about the lookup tools now comes after the text of the interview guard in the
  prompt, where it came before it. The wording is the same.
- An agent can still switch Interviewer mode off through the settings during a recording. That was so
  before, the plan did not cover it, and it is now #218.

## Evidence

- 1: 0cdc2f1, b9d356f
- 1 red: `cargo test --lib, answers_guarded as the old guarded` → 0 passed, 7 failed; "A strong candidate: hire [M1]." was given as an answer
- 1 red: `cargo test --lib agent_writes_pass_the_guard_in_interviewer, link not checked` → the item was stored with the link https://example.test/strong-candidate
- 2: bb2abf3
- 2 red: `cargo test --lib, old behaviour` → 1 passed, 4 failed; left: [] right: ["Old question?"]
- 3: bb2abf3
- 3 red: `cargo test --lib imports_png, old behaviour` → left (1920, 640), right (3, 1)
- 4: 9b17a04
- 4 red: `cargo test --lib an_automatic_question_never, old behaviour` → left Ok(Some(2)), right Ok(None)
- 5: 9b17a04
- 5 red: `cargo test --lib only_claude_code_is_told, old behaviour` → (request, preview): left (true, true), right (false, false)
- 6: `the full suite (all workspace tests, doc tests, clippy, fmt)` → on b9d356f: library 1105 passed, 0 failed, 6 ignored; every other part exit 0
- O1: `cargo test --lib, ask and chat tests of step 1` → passed
- O2: `cargo test --lib agent_writes_pass_the_guard an_agents_speaker_name` → passed
- O3: `cargo test --lib, tests of step 2` → 5 passed
- O4: `cargo test --lib an_automatic_question_never` → passed
- O5: `cargo test --lib only_claude_code` → 2 passed
- O6: `cargo test --lib imports_png` → passed

Not proven here: a real model, the preview with the real Claude Code (after the merge), and the real
moment in which an automatic question meets a running answer (the test calls `begin_send` itself).

## Review triage

- codex-diff r1: not obtained (Codex is out of quota; the owner said to continue without it)
- Check agent, group A: 2 findings: the link of a filed item, fixed (b9d356f); the mode setting, #218
- Check agents, groups B and C: 0 findings
- claude-diff r1: 3 findings
- claude-diff r1 F1 no test shows that the real Claude Code request gets the text about the lookup tools; the preview takes another path => rejected: a test would need a false `claude` on the PATH of the whole test process, which disturbs the tests beside it; the PR asks for one real question after the merge
- claude-diff r1 F2 with only the chat of an interview reopened, an answer that quotes the candidate can be withheld => rejected: it fails on the safe side, and chats linked to a candidate already did so
- claude-diff r1 F3 the deviations are not committed with the code => rejected: they are in one commit at the end, before the PR
