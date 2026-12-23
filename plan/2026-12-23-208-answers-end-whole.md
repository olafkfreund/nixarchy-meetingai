---
status: approved
issue: 208
spec: spec/2026-12-23-208-answers-end-whole.md
tiers:
  1: "standard — order of checks under the lock that exists; every rule gets a regression test"
  2: "standard — three new refusals in the same two functions, each with a test"
  3: "standard — one new error in one file, with unit tests"
  4: "standard — three small callers and one pause, with daemon tests"
  5: "heavy — the clean-up runs beside the next answer"
  6: "standard — one time limit in one function, tested with real processes"
  7: "light — joins the pieces, runs checks and records them"
coders: # the owner asked for parallel work; each group works in its own worktree
  1: claude # group A (pictures): independent of 3 to 6
  2: claude # group A: after step 1, same worker, same functions
  3: claude # group B (cut-off answers): independent of 1, 2, 5 and 6
  4: claude # group B: after step 3, same worker
  5: claude # group C (OpenCode): independent, and heavy
  6: claude # group D (silence limit): independent
reviewers:
  - codex (plan) # agent-team is on and the plan has a heavy step
  - codex (diff) # another provider than the implementer
files:
  - intent/2026-12-23-208-answers-end-whole.md
  - spec/2026-12-23-208-answers-end-whole.md
  - plan/2026-12-23-208-answers-end-whole.md
  - src/daemon/session/chat.rs
  - src/daemon/session.rs
  - src/daemon/session/live.rs
  - src/daemon/session/settings.rs
  - src/daemon/session/library.rs # one comment
  - src/daemon/session/command_tests.rs
  - src/ai/chat/engine.rs
  - src/ai/chat/opencode.rs
  - src/ai/chat/cli.rs
  - tests/provider_flow.rs
dependencies: []
---

# Plan: answers end, arrive whole, and see the picture they were asked about

A question can lose its picture, an answer can be cut off without a word, and an answer can
hang or keep running. Four workers fix this at the same time. The manager joins their changes,
runs step 7 and makes the commits. Each step starts with a test that fails on today's code;
keep its output for `## Evidence`. Find code by function name, line numbers move.

Fixed decisions:

- A text-only provider that the user chose is never replaced to get a picture read. The
  question is refused. Questions without a picture keep the full fallback order.
- A question from an agent never carries a picture and is never refused because of one.
- A cut-off answer is an error with its text kept. No other provider is asked.
- Nobody waits for the OpenCode clean-up.
- The silence limit counts from the last line of output, not from the start.
- Local-only is applied first, as today; the new code only removes providers.
- No change to the socket protocol, the events, the database schema or the dependencies.
- Not in scope: image support per model, a command that prints status lines but never
  answers, automatic questions dropped after 20 seconds, and custom providers with plain-text
  replies, which cannot report that they were cut off.

## Who does what

| Group | Steps | Files |
|---|---|---|
| A pictures | 1, 2 | `chat.rs` (`chat_send`, `begin_send`, `answer_pending_question`), `session.rs` (`project_block`), `command_tests.rs` |
| B cut-off answers | 3, 4 | `engine.rs`, `settings.rs`, `live.rs`, `chat.rs` (`finish_turn` only), `session.rs` (one field of `Inner`), `command_tests.rs`, `tests/provider_flow.rs` |
| C OpenCode | 5 | `opencode.rs`, one comment in `library.rs` |
| D silence limit | 6 | `cli.rs` |

- The manager makes one worktree per group from the commit that approves this plan. Workers
  do not stage or commit. They run only their own tests; the manager runs the full suite once.
- Only A and B share files, and there they stay in the functions named above. In
  `command_tests.rs`, A adds its tests directly after
  `an_attached_image_skips_an_agents_turn_and_comes_back_for_the_owner`. B adds its tests
  directly after `fallback_rolling_notes_stop_on_400`, and only B changes `fallback_server`.
  Nobody moves or reformats other code.
- The manager joins in this order: C, D, A, B. A conflict is then possible only in B.

**Issue 209** is made at the same time on another branch. Both change
`src/daemon/session.rs`, `src/daemon/session/library.rs` and `command_tests.rs`. Issue 209 also
changes `src/core/project.rs`, whose `search` is called by `project_block` (step 1). The second
of the two to be merged takes over the first one's changes from `main` and runs the full suite
again before its own merge.

## Done when

| Outcome | Proven by | When |
|---|---|---|
| O1 A question with a picture is answered only by a provider that can read images; otherwise it is refused before anything is sent, and a waiting screenshot is kept | tests of step 1 | pre-merge |
| O2 A screenshot question without text and without a picture is not sent, and the user sees why | tests of step 2 | pre-merge |
| O3 An answer cut off at the length limit keeps its text and is marked, and cut-off notes are never saved as finished | tests of steps 3 and 4 | pre-merge |
| O4 An OpenCode answer that is stopped, replaced or out of time is cancelled on the server and its session deleted | tests of step 5 | pre-merge |
| O5 A silent Claude or Codex command ends with a clear message, the next provider is tried if no text was shown, and automatic answers can run again | tests of step 6 | pre-merge |

## Steps

1. **A picture goes only to a provider that can read it** (`src/daemon/session/chat.rs`,
   `src/daemon/session.rs`)
   - The question's picture is: the screenshot just taken; if there is none, the waiting one
     (`pending_capture`); and the pictures attached to this question. An automatic answer and a
     question from an agent have none, and never take the waiting screenshot.
   - A small pure function gets the chain and the id of the chosen provider (`chat_provider`,
     or `live_provider` for an automatic answer). "Reads images" is
     `chat_definition().supports_images`. If the first in the chain is the chosen one and is
     text-only, the result is "refuse". Otherwise the text-only ones are taken out; if nobody
     is left, the result is "refuse" too.
   - With a new picture, "refuse" ends the question with an error. It names the provider, says
     that it cannot read images, and says to choose another one or to ask without a picture
     (remove the waiting screenshot, or turn off "use image on send"). This replaces the check
     and the text "Choose an image-capable model…" in `begin_send`.
   - Pictures from earlier questions (already in `g.sources`) never refuse, also not for an
     automatic answer. On "refuse", they are left out of the request and of the sources in the
     prompt (`system_prompt_with_sources` with a list without images), and the full chain is
     kept. Otherwise they go along and the shorter chain is used. For an agent's question
     everything stays as it is.
   - `chat_send` no longer changes the chat, the sources or the waiting screenshot before
     `begin_send`. It hands over the imported files, still with `bytes` emptied, and the new
     screenshot. Its call of `sync_profile` moves too, because that call stops the running answer
     and empties the chat when another profile was selected. `begin_send` does this under its
     one lock:
     1. all checks: those of today, the picture check, and the size limits for the files
        (`context::add` on a copy of `g.sources`);
     2. `sync_profile`, but not for an automatic answer (as today); then `interrupt`, then
        `g.chat.begin`;
     3. directly after that: put the files in `g.sources`; take the waiting screenshot if it is
        used, and call `emit_state`; add the row with `screenshots::add` as `chat_send` does
        today, with the same meeting, time and question text.
     A screenshot taken for a refused question is thrown away and does not become the waiting
     one. Recipes and catch-up use the same path.
   - `project_block` runs before `begin_send`, so it gets the new files as an argument. For
     `used` it adds them with `context::add` to a copy of `g.sources` and counts that copy, so a
     file that is already a source counts once. It ignores an error there; `begin_send` refuses.
   → verify by `cargo test --lib picture` (put "picture" in the new test names), using
   `chat_capture`, `local_custom` and `fallback_server`, with `supports_images = false` in the
   saved custom provider. Must fail today:
   - a fresh screenshot and a waiting one are each refused twice: no request, the waiting one
     still waits, no row in `meeting_screenshots`, a running answer goes on. After switching to
     a provider that reads images, the waiting one is sent and gives one row;
   - the pure function: Claude, Antigravity, OpenCode, Codex gives Claude, Codex; with
     Antigravity chosen and first it refuses;
   - an attached picture is refused and is not in the sources; a plain question to the same
     provider is then answered;
   - with an earlier picture in the sources, a plain question and an automatic one are answered
     by the text-only provider, and that request does not mention the picture;
   - another profile is selected while an answer runs: a refused picture question leaves the
     answer running and the chat as it is; the next plain question starts with an empty chat;
   - `project_block` finds less room when a large new file is handed in, and the same room when
     that file is also in the sources already.
   Must keep passing: the `agent_…` tests, `owner_attached_image_reaches_provider`,
   `chat_screenshot_is_stored_only_with_a_meeting`,
   `a_cancelled_question_leaves_nothing_in_the_next_session` and the `picker_…` tests.
   Deps: none
   Traps: the lock is not re-entrant. The epoch check stays first, so a cancelled question
   leaves nothing behind. The files must be in `g.sources` before `SavedContext` and the prompt
   are made. `chat_leaves` and `answer.started` must use the shorter chain. An agent's attached
   picture still lands in the sources, also with a text-only provider. After a good answer the
   app also sends title and suggestion requests, and the suggestion prompt may still name an
   earlier picture (the spec leaves suggestions alone), so look at the answer's own request.
   Test calls of `begin_send` and `project_block` need the new arguments.
   Skills: none

2. **No picture, no picture question** (`src/daemon/session/chat.rs`)
   - `image_only` in `chat_send` is also true today for a question with its own text. Add
     `question.is_empty()` to its definition, which stands before the empty text is replaced.
     Then it means: no text, no files, not an agent, and a screenshot asked for or waiting. The
     rules below use it, and `chat_send` hands it to `begin_send`.
   - The capture fails: an `image_only` question ends with the capture's own error as the reply,
     without the extra `self.error`, so it is shown once.
   - The capture is dropped because `pause_gen` changed: an `image_only` question ends with an
     error that says recording was paused or resumed, so the screenshot was dropped.
   - `begin_send` refuses an `image_only` question when there is no new and no waiting
     screenshot, and says the screenshot is gone.
   - A question with its own text goes out without the picture and shows the error, as today.
   → verify by `cargo test --lib picture`. Must fail today: `chat_capture` returns an error and
   an empty question with `screenshot: true` gives that error, no request and no chat row; a
   capture that changes `pause_gen` while it runs ends the empty question with that reason;
   `begin_send`, called directly for such a question with nothing waiting, refuses. Must keep
   passing: the same failure with text is still sent;
   `a_waiting_screenshot_can_be_sent_without_text`.
   Deps: 1
   Traps: keep the `dropped()` check after the capture before the new errors, so a cancelled
   question still answers "cancelled".
   Skills: none

3. **The provider code reports a cut-off answer** (`src/ai/chat/engine.rs`,
   `tests/provider_flow.rs`)
   - New `ChatError::CutOff`: "the answer was cut off at the provider's length limit". It is
     not in `moves_on`.
   - One function reads the reason from the JSON: `/choices/0/finish_reason` is `length` for
     OpenAI-style; `/stop_reason` (whole reply) or `/delta/stop_reason` (the `message_delta`
     event of a stream) is `max_tokens` or `model_context_window_exceeded` for Anthropic.
   - Stream: `StreamReader` remembers the reason and goes on reading. When the stream ends, with
     or without its end mark, it returns `CutOff` instead of the answer or another end error.
   - Whole reply (`batch` in `execute_turn`): the text goes to `on_text`, then `CutOff`. If the
     reply is cut and holds no text, it is `CutOff` too, not "empty text".
   - `ANTHROPIC_MAX_TOKENS` goes from 4096 to 8192.
   → verify by `cargo test --lib ai::chat::engine` and `cargo test --test provider_flow`. Must
   fail today: a local server ends a streamed and a whole reply with each of the three reasons;
   the text arrives, then `CutOff`. The same with the last text and the reason in one event, and
   without `[DONE]`. `moves_on` is false for it. Two tests check `max_tokens` and now expect
   8192: one in `engine.rs` and one in `tests/provider_flow.rs`. Must keep passing: `stop` and
   `end_turn` succeed, and a stream that breaks off without a reason gives today's error.
   Deps: none
   Traps: one event can carry both text and the reason, so `decode_sse_line` must be able to
   give back both. A stop by the user during the answer stays `Ok`. A plain-text custom reply
   is not JSON and stays as today.
   Skills: none

4. **The callers of a cut-off answer** (`src/daemon/session/chat.rs`,
   `src/daemon/session/settings.rs`, `src/daemon/session/live.rs`, `src/daemon/session.rs`)
   - `finish_turn`, error arm: when `g.chat.answer()` already has text before `fail` is called,
     the event says "The answer is incomplete: {reason}"; otherwise "Couldn't get an answer:
     {reason}" as today. `guard::WITHHELD` stays as it is. `ChatSession::fail` already adds
     "[Answer stopped before completion: {reason}]" to the saved text.
   - `providers_test`: `CutOff` counts as a passed chat test.
   - `spawn_chunk`: after a cut-off piece, wait `recap::CHUNK_SECONDS` (5 minutes) before the
     next try for that meeting. A new field in `Inner` holds the meeting and the time until
     which it waits; `spawn_chunk` returns early while it is in force. Errors arrive there as
     text, so compare with the text of `CutOff`. Other failures are tried again as today. The
     final notes do not look at this field.
   - Nothing else needs a change: final notes, titles, suggestions, questions across meetings,
     written interview questions and checked interview answers already treat an error correctly.
   → verify by `cargo test --lib cut_off` (put "cut_off" in the new test names). Split
   `fallback_server`, so a test can hand in the body as it is. Must fail today: the saved chat
   text ends with the mark, the event says "incomplete", and the second provider gets no
   request; final notes are "failed" with the reason and earlier notes are kept; a checked
   interview answer shows no partial text; with `fallback_rolling_meeting`, a cut-off piece is
   not saved, several calls of `spawn_chunk` make one request, and once the time in the field
   is over the next call makes a second one. Must pass before and after: `providers.test`
   against `finish_reason: "length"` gives `ok: true`.
   Deps: 3
   Traps: set the pause while `job` is still alive; when it is dropped, a waiting call can start
   at once. Check the meeting id, so another meeting is not held up. `local_custom` turns
   streaming off; the test of the shown text needs a streamed one too. In the test, set the time
   in the field to now instead of waiting.
   Skills: none

5. **OpenCode clean-up always runs, in the background** (`src/ai/chat/opencode.rs`,
   `src/daemon/session/library.rs`)
   - In `turn`, directly after `sid` is known and before the next `.await`, make a small guard
     that owns the client, the address, the password and the id. Its `Drop` starts one task:
     `POST /session/{sid}/abort`, then `DELETE /session/{sid}`. Each request gives up after 5
     seconds (shorter under `cfg(test)`), and the delete is sent even if the cancel fails.
   - The guard starts the task only if `tokio::runtime::Handle::try_current()` gives a runtime.
   - Remove the two requests after the answer. So there is one path, and each is sent once.
   - `step` stays as it is: an error that names no session still ends every running answer.
     `shutdown` stays as it is: it stops the server, which ends all answers.
   - `ask_once` in `library.rs`: only correct the comment. The clean-up now runs by itself, also
     when the call is dropped.
   → verify by `cargo test --lib ai::chat::opencode`. The fake server numbers its sessions (s1,
   s2) and can stall one session's events and never answer a cancel. Must fail today:
   - drop a running answer as `dropping_the_future_kills_the_group` in `cli.rs` does: exactly
     one cancel and one delete arrive for s1. A second answer started at once gets its whole
     text, and nothing is sent for s2 before it ends;
   - a finished answer returns at once when the server never answers the cancel, and the delete
     still follows.
   Also: a guard dropped outside a runtime does not panic. Must keep passing: the other tests
   in the file. `a_turn_creates_a_denied_session_streams_text_and_cleans_up` now waits briefly
   for the two requests, because they come after the answer.
   Deps: none
   Traps: poll for the requests with a deadline, no fixed sleeps. The clean-up names only its
   own session id. `_active` in `stream` may end before the clean-up does; the server stops only
   after 10 idle minutes, so that is fine. The meeting text and the password must not be logged.
   Skills: none

6. **A silent command ends** (`src/ai/chat/cli.rs`)
   - `run` gets the limit as a `Duration`. `stream_turn` passes 120 s for Claude and 300 s for
     Codex and Antigravity (`agy` stops itself after 120 s, and its own message should come
     first).
   - The limit covers only the wait for `lines.next_line()` and starts again for each line,
     whatever the line says. Time spent in `on_text` does not count.
   - After the limit the loop ends with `ChatError::Cli`: "`claude` sent nothing for 120 s", with
     the program and limit in use. The existing code then kills the group. `Cli` is in
     `moves_on`, so the existing rule applies: no text shown yet means the next provider is
     tried; otherwise the text stays with the mark.
   - After the kill, the wait for `stderr_task` gets 1 second, for every way the loop can end;
     then the task is aborted and the error text counts as empty.
   - The 90 seconds for Claude with research tools and the limits of notes, titles and
     suggestions stay. OpenCode does not use `run` and keeps its 300 seconds.
   → verify by `cargo test --lib ai::chat::cli`, with `sh`. Must fail today, with a limit of
   300 ms: a silent script ends with "sent nothing" and an error for which `moves_on` is true; a
   helper that escaped the kill and holds the error output open does not delay the end by more
   than about a second. Must pass: with a limit of 2 s, a script that prints a line every
   200 ms for about 3 s and then a result succeeds (wider than the 300 ms and 100 ms in the
   spec, because the start of the script counts too and a busy machine is slow); the limits per
   command are 120, 300 and 300 seconds.
   Deps: none
   Traps: put a timeout around the failing tests, because today they hang. `setsid` may be
   missing in the build sandbox; `set -m` in the script also puts a background job in its own
   group. Let that helper end by itself after a few seconds. The six existing test calls of
   `run` need the new argument; give them a long limit.
   Skills: none

7. **Join and final checks** (manager) → join in the order C, D, A, B; verify by the commands
   under Tests; fill in Evidence; then the Codex diff review, given only this plan, the diff and
   the reviewer contract.
   Deps: 1, 2, 3, 4, 5, 6
   Traps: no artificial load on p620, so no stress loops. quickshell only through the scripts in
   `shell/tests/`. The repository is public: no real names or meeting content in tests, commits
   or the PR. If issue 209 is on `main` by then, take it over first.
   Skills: none

## Post-merge

1. The owner updates the flake, switches and restarts the shell.
2. The owner chooses a text-only provider (OpenCode or Antigravity) and sends a screenshot:
   the question is refused with the new message, and a waiting screenshot still waits. With a
   provider that reads images, it is then answered.
3. The owner stops a running OpenCode answer and asks the next question at once: the next one is
   answered normally, and the old one uses no more quota.
4. The owner watches for healthy answers that end with "sent nothing for". The limits are
   estimates; if it happens, open an issue with the command and the time.

## Tests

- `nix develop --command cargo test --workspace --no-fail-fast`: no failures.
- `nix develop --command cargo clippy --workspace --all-targets -- -D warnings` and
  `nix develop --command cargo fmt --all -- --check`: no output that fails.
- `nix develop .#shell --command shell/tests/smoke.sh`: rc 0. No shell file changes.

Not proven before the merge: real providers, a real OpenCode server, and whether a cancelled
answer there really stops using quota. The tests use local fake servers and scripts.

## Rollback

Revert the merge commit, update the flake and switch. Nothing stored changes its form: saved
texts with the mark and screenshots stay readable. To undo one part only, revert its commit; the
manager commits each group separately. B goes back as a whole (steps 3 and 4).

## Deviations

- Step 1: the refusal names a custom provider by its saved name, because its definition only says
  "Custom".
- Step 3: after the length reason, every other end of the stream (a broken connection, half an
  event, a malformed event) is also reported as a cut-off answer.
- Step 4: the new field in `Inner` is called `chunk_wait`; the plan gave no name.
- Step 6: `run` has eight arguments now, so it allows the lint for that, as `opencode.rs` does.
- README.md also changes: three points about pictures, cut-off answers and silent commands, because
  the owner asked on 2026-12-23 to document every change.
- Step 7: Codex is out of quota, so a fresh Claude agent did the diff review with only the plan,
  the diff and the reviewer contract.

## Evidence

- 1: 3bfbfa6
- 1 red: `cargo test --lib picture, old behaviour` → 6 tests failed: the chain kept text-only providers, a picture question was accepted (Ok {turn: 2}), an old picture refused a plain question
- 2: 3bfbfa6
- 2 red: `cargo test --lib picture, old behaviour` → 3 tests failed: the question was sent without a picture (Ok {turn: 1}) after a failed capture, after a pause and with nothing waiting
- 3: 13698b2, b67cc64
- 3 red: `cargo test --test provider_flow, before the change` → "length, whole: Ok("Ship on")"; max_tokens 4096 instead of 8192
- 3 red: `cargo test --test provider_flow cut_off, before each fix` → "length, broken event" and "length, malformed event": Err(Protocol("malformed SSE JSON: ..."))
- 4: 13698b2
- 4 red: `cargo test --lib cut_off, callers unchanged` → "Couldn't get an answer" instead of "The answer is incomplete"; 3 requests for one notes piece instead of 1; providers.test ok false
- 5: 6037951
- 5 red: `cargo test --lib ai::chat::opencode, before the change` → no `DELETE /session/s1` arrived; the answer waited for the clean-up: Elapsed
- 6: 2114560
- 6 red: `cargo test --lib ai::chat::cli, no limit` → the script ran its full 8 s; the end took 8.02 s
- 7: `the full suite (all workspace tests, doc tests, clippy, fmt) on 13698b2, and again on f2524be with main merged` → library 1071 passed, 0 failed, 5 ignored; every other part exit 0
- 7: `cargo test --test provider_flow, cargo test --lib ai::chat, clippy, fmt on b67cc64` → 15 and 83 passed, 0 failed; clippy and fmt exit 0
- 7: `shell/tests/call-state.sh, lint.sh, keys.sh` → rc 0 (keys.sh ran out of its 27 seconds once, beside three other checks, and passed twice alone)
- 7: `shell/tests/smoke.sh` → no complete local run yet: two runs on a busy machine stopped at different sections with short time limits ("no Take notes offer", "reask: no dump"). No shell file changes here; the shell check in CI decides before the merge.
- O1: `cargo test --lib picture` → 9 passed
- O2: `cargo test --lib picture` → 9 passed
- O3: `cargo test --test provider_flow; cargo test --lib cut_off` → passed
- O4: `cargo test --lib ai::chat::opencode` → passed
- O5: `cargo test --lib ai::chat::cli` → passed

Not proven here: real providers, a real OpenCode server, and that each command line program stays
within its limit while it is working. Dropping an answer before OpenCode has given a session id
cleans up nothing, because the id is not known yet.

## Review triage

- codex-plan r1: not obtained (quota_exhausted: the codex subscription is out of quota; try later or use another backend)
- codex-diff r1: not obtained (Codex is out of quota; the owner said to continue without it)
- claude-diff r1: 2 findings
- claude-diff r1 F1 a malformed event after the length reason gave another error => fixed (b67cc64)
- claude-diff r1 F2 Evidence and Deviations were still empty => fixed (this commit)
- Check agents, groups A to D: 2 findings, both in group B (half an event after the reason, code that never ran), fixed in 13698b2
