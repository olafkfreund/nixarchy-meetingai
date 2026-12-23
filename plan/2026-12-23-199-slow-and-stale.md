---
status: approved
issue: 199
spec: spec/2026-12-23-199-slow-and-stale.md
tiers:
  1: "heavy — concurrency: a background job changes the session the user is in"
  2: "standard — new shell logic with a harness test"
  3: "heavy — concurrency: decides whether a question or screenshot is still wanted"
  4: "heavy — concurrency: changes which commands run at the same time"
reviewers:
  - codex       # agent-team plan review of this draft
  - codex-diff  # agent-team diff review by a fresh run, given only this plan, git diff and the reviewer contract
files:
  - intent/2026-12-23-199-slow-and-stale.md
  - spec/2026-12-23-199-slow-and-stale.md
  - plan/2026-12-23-199-slow-and-stale.md
  - src/daemon/session.rs
  - src/daemon/server.rs
  - shell/Client.qml
  - shell/Library.qml
  - shell/Overlay.qml
  - shell/tests/fake-daemon.py
  - shell/tests/harness-lines.qml
  - shell/tests/smoke.sh
dependencies: []
---

# Plan: slow work never holds up Stop or replaces a newer session (#199)

Two fixes from a code review. "Transcribe again" no longer reopens the meeting when its
notes are done; it swaps the lines when it saves them. Slow commands start in order, up to
their first wait, and then run alongside later ones on the same connection. Line numbers
are for `438bd2d`; `session.rs` and `server.rs` are in `src/daemon/`. The manager does all
steps in one session, because each builds on the one before or shares its files.

## Done when

| Outcome | Proven by | When |
|---|---|---|
| O1 "Transcribe again" leaves a session the user moved to as it is | step 1 tests | pre-merge |
| O2 In the same meeting, the new lines are shown and the answer, sources and screenshot are kept | step 1 tests and step 2 shell test | pre-merge |
| O3 Stop, Pause and Cancel take effect while a slow command runs on the same connection | step 4 tests | pre-merge |
| O4 A screenshot that finishes after Clear or a session change is dropped | step 3 tests | pre-merge |
| O5 A question sent after a screenshot request still includes that screenshot | step 3 and step 4 tests | pre-merge |

## Rules for every step

- Write the test first, run it on the old code, and note the failure as `- <n> red:` in Evidence. Tests marked "guard" pass before and after.
- A check counts only when its output shows that the named tests ran (not "0 passed").
- `<test>` below means `RUST_TEST_THREADS=8 nix develop --command cargo test --lib <name>`.
- Before each commit: the whole library suite and clippy. Run the test binary in parts (`daemon::session` in two halves, the rest apart).
- If the build says "Permission denied" on a sherpa-onnx library, run `chmod u+w` on `target/debug/**/lib*.so*`.
- Tests wait for events, replies, state or a released hook, never for a fixed time to pass. Every such wait has a deadline of 10 seconds, so that a test on the old code fails and does not hang.
- The repository is public: invented names and text only. No artificial load on p620.
- Local-only never becomes weaker: no test that expects a refusal may be loosened.

## Steps

1. **New lines go in when they are saved (O1, O2).**
   - Split from `session_restore` (`session.rs:8490-8527`) a helper `load_lines(g, id, duration)`: it reads the last 500 lines, sets `transcript`, `speaker_names`, `meeting_offset`, `last_elapsed` and `speaker_offset`, and emits the lines as `transcript.final`. It does all its reading before it changes or emits anything.
   - `retranscribe_run` (`:6796-6815`): emit `transcript.replaced` inside the block that calls `replace_lines`. Then, when `resume_meeting` is this meeting, call `load_lines` and `refresh_restored_source` (`:8612`). If `load_lines` fails, log it and go on: the lines are saved.
   - Remove `open` and the `session_restore` call after the notes.
   → verify by `<test> retranscribe`. The notes stub answers only when the test releases it.
     - Moved away, with the notes held: open another meeting; press New with a local-only candidate; open a chat. Then give each a source, a waiting screenshot and a streaming answer, and start watching events. After `retranscribe.done`, all of these, `series`, `candidate`, `consent`, `local_only` and `resume_meeting` are as before, and there was no `session.reset`.
     - Stayed, with the notes held: `transcript` and the restored source hold the new text and not the old; `transcript.replaced` came before the new lines. After the release, the streaming answer finishes, an extra source and the screenshot are still there, and the restored source has the new recap.
     - Guard: transcribing a meeting that is not open changes nothing in the session and sends no `transcript.final`.
   Deps: none
   Traps: no condition on `recording`: a start on this meeting is refused while it is transcribed again (`:5904`), and a start of a new one resets the session itself. Interviews cannot be transcribed again (`:6646`), so the local-only candidate is always in the other session. `refresh_restored_source` adds nothing when the user removed that source; keep that. Do not touch `cite`: it belongs to the running answer.
   Skills: none

2. **The shell shows the new lines (O2).**
   - `Client.qml` `onEvent` (`:396`): on `transcript.replaced` for `currentMeeting`, remove every row whose `who` is not `asked`, `answer`, `notice` or `error`; set `viewingPast` to false and `pastNew` to 0; clear `quote`, `lastAsk.line` and `earlierItem`; mark answers `changedAfter` as `transcript.edited` does (`:456`); call `refreshItems`.
   - A counter raised there and in `resetSession`; the replies in `rebuild` (`:301`) and `openLine` (`:332`) do nothing when it has changed.
   → verify by `bash shell/tests/smoke.sh` and `bash shell/tests/lint.sh` in `nix develop .#shell`. `harness-lines.qml` with new `fake-daemon.py` test commands: after `transcript.replaced` and three `transcript.final`, the old lines, a partial and a line without an id are gone, the new ones are there once and in order, the asked and answer rows and the current answer are still there, and the quote chip is gone. For another meeting nothing changes. An `openLine` reply held until after the replacement adds nothing.
   Deps: 1
   Traps: start quickshell only through `headless.sh`. Rows for unsaved lines have no `lineId`, so choose rows by `who`.
   Skills: none

3. **One picker, and questions that start in line (O4, O5).**
   - `session.rs` `Inner`: `picking: Option<Picking { wanted: bool, pause_gen }>`. `Daemon`: `picker_changed: Notify` and `question_gate: tokio::sync::Mutex<()>`.
   - `screenshot.capture` (`:11580`): before its first wait and in one lock, refuse when paused; if a picker is open, set `wanted` and the current `pause_gen` and wait for that picker; otherwise set `picking`. A guard clears `picking` and wakes the waiters on every exit, also after a panic. The image is stored only when it is still wanted and `pause_gen` is unchanged; a changed pause gives today's error, an unwanted one the reply `{"capture": false}`.
   - A helper `drop_capture(g)` clears the waiting screenshot, sets `wanted` to false and wakes the waiters. `capture.clear` and `reset_session` (`:8095`) use it. `reset_session` takes `keep_capture: bool`; `reset_session_keeping_capture` (`:8129`) passes `agent` and loses its own copy; the callers at `:9026` and `:10281` pass false. `chat.cancel` (`:11555`) wakes the waiters after it raises `send_epoch`.
   - `chat_send` (`:4190`), unless `agent`: read `epoch` first, as today, then take `question_gate` and hold it until `begin_send` returns. Then wait while a picker is open and wanted. The wait enables its `Notified` before it checks, and returns `cancelled()` as soon as `send_epoch` differs from `epoch`.
   - `chat_send`: check `send_epoch` in the lock that adds the attachments (`:4232`). Keep the image of `grab_screen(false)` in a local variable, used in place of `pending_capture.take()`; drop it when `pause_gen` changed (`:4266`).
   - Test hook: `picker: Mutex<Option<…>>` under `cfg(test)`, an async stand-in for `grab_screen` in `screenshot.capture` that tells the test it was entered and returns when released. Add it first, so the tests can run on the old code.
   → verify by `<test> picker`:
     - Picker entered, then `capture.clear`, `session.new` or `session.restore`, then released: no screenshot, reply `false`. Red on the old code.
     - Guards: an agent's `session.new` in between keeps it; an agent's refused `screenshot.capture` and a malformed one change nothing; a pause and resume in between refuses it.
     - Picker open and a second request: entered once, both replies `true`. After Clear and a second request, the result is kept.
     - Picker open and two questions with different texts: after the release the stub gets the first with the image, then the second without; the second is the current turn. Red on the old code, where the first leaves without an image.
     - Picker open and one question: `chat.cancel` and `session.new` each give a cancelled reply while the picker stays open, and `capture.clear` lets it go out without an image.
     - A question with an attachment whose session is replaced while the file is read: the new session has no source from it. Same for its own screenshot.
     - Guard: an agent's question does not wait and gets no image. A spoken question keeps the epoch from before the voice check (`:7750`).
   Deps: none
   Traps: never hold `inner` while waiting for the gate or the picker. `notify_waiters` wakes only those already registered, so check after `enable()`. Raise and change state first, then wake. `begin_send` checks the epoch and the meeting itself; keep both.
   Skills: none

4. **The slow list gets the missing commands, and each starts in order (O3, O5).**
   - `server.rs:97`: add `series.suggest`, `series.accept`, `screenshot.capture`, `gmail.draft`, `providers.status`, `chat.catch_up`, `chat.ask_recent` and `recipes.run`.
   - For the commands on the list: box and pin the future that handles the command and sends the reply, poll it once in the read loop with `std::future::poll_fn`, and `tokio::spawn` it when it is not finished. The epoch for `autoshots.start` and the calendar guard stay as they are.
   - `Library.qml:662` and `Overlay.qml:370`: a request counter as in `fetchSeries` (`Library.qml:344`), so only the latest provider status is used.
   - `Client.qml` `ask` (`:245`): handle a `cancelled` reply as `askCommand` does (`:270`).
   → verify by `<test> socket_order`, on a socket pair with `server::client`:
     - For each of the eight commands, held at its real wait: a fake `gog` for the two series commands and the draft, the open picker for the screenshot, catch up, ask about the last minutes and recipes, and a test hold in `providers_status`. Send `record.stop` on the same connection: its reply comes before the release and the recording is stopping. The same with `record.pause` and `chat.cancel` for one command. Red on the old code, by the deadline.
     - `chat.send` and `chat.cancel` written together, 200 times: no request reaches the stub. On the old code this may pass by luck; then record it as a guard.
     - `gmail.draft` and `session.new` together: the draft is still made. `recipes.run` and an edit of that recipe together: the old text is sent. Guards: both hold on the old code because it waits.
     - Guards: two `series.accept` give one series and one refusal; quick commands sent together are answered in order.
     - Shell, in `harness-lines.qml`: a late older provider status does not replace the newer one, in the Library and in the overlay; a typed question with a `cancelled` reply stops waiting.
     - Also `cargo test --test daemon_flow`, `smoke.sh` and `lint.sh`.
   Deps: 3
   Traps: the reply is part of the polled future, so a finished one replies in order; sending can itself wait when the client reads slowly, and then the task takes over. The future is polled again by its task, which registers the new waker. Nothing on the list may block a thread before its first wait. `server::client` becomes `pub(super)` for the tests, which sit in `session.rs` because its helpers are private there. `skip_chat_clis` keeps `providers.status` from starting real programs.
   Skills: none

## Post-merge

None for the manager. The owner updates the flake, switches, restarts the shell, and tries: Stop from the overlay while a region is being picked, and "Transcribe again" with a question asked while the notes are being written.

## Tests

The commands named in each step, then on the finished branch: the whole library suite, `cargo test --test daemon_flow`, clippy, `smoke.sh`, `call-state.sh` and `lint.sh`. CI runs all of it again.

## Rollback

Revert the merge commit. Nothing is stored in a new form and the protocol is unchanged.

## Accepted limits

- Accepting a series and removing it at once can leave it set, when the calendar lookup is still running. Accepting and then starting a recording can be refused with "Recording in progress."
- An answer that is running while its lines are replaced can cite lines that no longer exist.
- An old shell that is still running with a new daemon shows the old lines until the meeting is reopened.
- A region picker that is left open holds the owner's questions, from any connection, until it is used or closed, or Cancel, Clear or New is pressed.
- Two questions within the screenshot delay wait one after the other.
- Asking for a Gmail draft twice makes two drafts, as today.

## Deviations

- Step 2: the harness gives the events to `Client.onEvent` itself, so `fake-daemon.py` needs no new commands. `refreshItems` also ignores a reply for a meeting that is no longer open (review finding F5).
- Step 3: `reset_session` keeps its signature. `reset_session_keeping_capture` puts the waiting screenshot and the open picker back after it, in the same lock, as it did for the screenshot. The screenshot delay also ends at once on Cancel, because the next question now waits behind it.
- Step 4: the shell checks sit in `harness-lines.qml` with two new `fake-daemon.py` answers. Its time limit in `smoke.sh` goes from 50 to 60 seconds, because the added phases bring it to about 44.
- Step 3, after the diff review: a request for a region no longer shares a whole-screen capture that is still running, it replaces it. Every request that shares a picker gets that picker's own result. Cancel also ends the wait for an attached file.
- Step 4, after the diff review: `models.list` opens the database in its own task. The plan asked that no cancelled question reaches the provider; that cannot be promised, because the question may already be on its way when Cancel is read. The test checks what matters: Cancel never misses the question, so no answer keeps running.

## Evidence

- 1 red: `cargo test --lib -- retranscribe_leaves retranscribe_shows` → 0 passed, 2 failed: the old meeting replaced the opened one (no source, screenshot or running answer left), and the old lines stayed until the notes were done
- 1: `cargo test --lib retranscribe` → 10 passed
- 1: whole library suite → 981 passed, 0 failed, 5 ignored; clippy and fmt clean
- O1: `cargo test --lib retranscribe_leaves` → 1 passed (another meeting, a new local-only interview, a chat)
- 2 red: `smoke.sh` (lines section) on the old `Client.qml` → old and unsaved lines stayed next to the new ones, the quote stayed, and a late page changed the rows
- 2: `smoke.sh` (lines section) → "lines: correct, bookmark, ask, ... ok"; `lint.sh` → rc 0
- 3 red: `cargo test --lib -- picker a_cancelled` with only the test hook added → 6 of the new tests failed: a dropped screenshot came back, a second picker opened, questions left without the image, Cancel did not end the waits, and a cancelled question left its file in the next session; the 2 guards passed
- 3: `cargo test --lib -- picker a_cancelled agent_ capture chat_send screenshot pause` → 128 passed
- 3: whole library suite → 989 passed, 0 failed, 5 ignored; clippy and fmt clean
- O4: `cargo test --lib picker_result` → 2 passed
- 4 red: `cargo test --lib socket_order` on the old `server.rs` → all 8 commands held up the next one until the 10 s deadline, and Cancel missed the question sent just before it 200 times out of 200; the 3 guards passed
- 4 red: `smoke.sh` (lines section) on the old shell → a late older provider status won in the Library and in the overlay, and a cancelled typed question kept waiting
- 4: `cargo test --lib -- socket_order picker calendar` → 38 passed
- 4: `cargo test --test daemon_flow` → 13 passed, 3 ignored; `smoke.sh` (lines section) → ok; `lint.sh` → rc 0
- 4: whole library suite → 994 passed, 0 failed, 5 ignored; clippy and fmt clean
- O2: `cargo test --lib retranscribe_shows` → 1 passed, and step 2's shell test
- O3: `cargo test --lib socket_order_slow` → 1 passed (8 commands; Stop, Pause and Cancel)
- O5: `cargo test --lib -- picker_holds socket_order_a_question` → 2 passed
- 3 red: `cargo test --lib -- picker_ a_cancelled_question` before the review fixes → 3 failed: a region request got the whole screen, a failed picker was reported as a success, and a slow file held the next question
- 4 red: `cargo test --lib socket_order_model` before the review fixes → 1 failed: the database was opened on the connection's reader
- 4: whole library suite after the review fixes → 997 passed, 0 failed, 5 ignored; clippy and fmt clean
- 4: `smoke.sh` and `call-state.sh`, complete → rc 0 and rc 0
- O3: `socket_order_slow` run 30 times → Stop answered in 2 to 40 ms on average, 181 ms at most, with a slow command held

## Review triage

Codex (gpt-6.2-astra) reviewed the first draft (`8ddf570`): NOT READY. "Fixed" here means changed in the spec and this plan.

- codex r1: 10 findings
- codex r1 F1 [blocker] a cancelled question can still add its attachment or screenshot to the next session => fixed (step 3)
- codex r1 F2 [blocker] a refused request can discard the owner's screenshot, and an agent's question would wait for the picker => fixed (steps 3 and 4)
- codex r1 F3 [blocker] waiting for the last picker does not decide which question gets the image or the answer => fixed (step 3, one picker and one line)
- codex r1 F4 [blocker] a pause and resume can be missed, and the hold did not test an open picker => fixed (steps 3 and 4)
- codex r1 F5 [blocker] loading pages from the shell can mix rows of windows, live lines or meetings => fixed (steps 1 and 2, the daemon sends the lines)
- codex r1 F6 partial rows, rows without an id and other references to old lines stay => fixed (step 2)
- codex r1 F7 resuming a long meeting can reuse a speaker number, in today's code too => rejected: not caused by this change; reported to the owner for the batch of remaining bugs
- codex r1 F8 the overlay's provider status and a cancelled typed question are not covered => fixed (step 4)
- codex r1 F9 other commands lose the order of what they read => fixed (step 4, first part runs in order)
- codex r1 F10 some tests hang or pass on the old code, and one harness is never run => fixed (rules, steps 3 and 4)

Codex (gpt-6.2-astra) reviewed the diff up to `d3ce99f`: NOT READY. Each finding was checked against the code; F1 to F4 were reproduced by a failing test first.

- codex-diff r1: 7 findings
- codex-diff r1 F1 [blocker] a region request can be answered with a whole-screen capture => fixed (74aead9)
- codex-diff r1 F2 requests that share a picker do not get that picker's result => fixed (74aead9)
- codex-diff r1 F3 a cancelled file import holds later questions => fixed (74aead9)
- codex-diff r1 F4 the model list opens its database on the connection's reader => fixed (74aead9)
- codex-diff r1 F5 the cancel test does not prove that no request reaches the provider => rejected: that cannot be promised once the question has started; the plan's Deviations now say what is guaranteed and tested
- codex-diff r1 F6 the attachment test depends on timing => fixed (74aead9)
- codex-diff r1 F7 a recipe edited right after it was started is not tested => fixed (74aead9)
