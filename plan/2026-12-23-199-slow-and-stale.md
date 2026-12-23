---
status: draft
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
  - shell/tests/fake-daemon.py
  - shell/tests/harness-lines.qml
  - shell/tests/harness-providers.qml
  - shell/tests/smoke.sh
dependencies: []
---

# Plan: slow work never holds up Stop or replaces a newer session (#199)

Two fixes from a code review. "Transcribe again" no longer reopens the meeting when its
notes are done; it swaps the lines when it saves them. Slow commands run alongside later
ones on the same connection, and each belongs to the moment it was received. Line numbers
are for `438bd2d`; `session.rs` and `server.rs` are in `src/daemon/`. The manager does all
steps in one session, because each builds on the one before or shares its files.

## Done when

| Outcome | Proven by | When |
|---|---|---|
| O1 "Transcribe again" leaves a session the user moved to as it is | step 1 tests | pre-merge |
| O2 In the same meeting, the new lines are shown and the answer, sources and screenshot are kept | step 1 tests and step 2 shell test | pre-merge |
| O3 Stop, Pause and Cancel take effect while a slow command runs on the same connection | step 4 tests | pre-merge |
| O4 A screenshot that finishes after Clear or a session change is dropped | step 3 tests | pre-merge |
| O5 A question sent after a screenshot request still includes that screenshot | step 4 tests | pre-merge |

## Rules for every step

- Write the test first, run it on the old code, and note the failure as `- <n> red:` in Evidence. Tests marked "guard" pass before and after.
- A check counts only when its output shows that the named tests ran (not "0 passed").
- `<test>` below means `RUST_TEST_THREADS=8 nix develop --command cargo test --lib <name>`.
- Before each commit: the whole library suite and clippy. Run the test binary in parts (`daemon::session` in two halves, the rest apart).
- If the build says "Permission denied" on a sherpa-onnx library, run `chmod u+w` on `target/debug/**/lib*.so*`.
- Tests wait for events, replies or a released hook, never for a fixed time to pass.
- The repository is public: invented names and text only. No artificial load on p620.
- Local-only never becomes weaker: no test that expects a refusal may be loosened.

## Steps

1. **New lines go in when they are saved (O1, O2).**
   - Split from `session_restore` (`session.rs:8490-8527`) a helper `load_lines(g, id, duration)`: it reads the last 500 lines, sets `transcript`, `speaker_names`, `meeting_offset`, `last_elapsed` and `speaker_offset`, and returns the rows. It reads everything from the database before it changes `g`. `session_restore` emits the rows as `transcript.final`, as today.
   - `retranscribe_run` (`:6796-6815`): in the block that calls `replace_lines`, when `resume_meeting` is this meeting, call `load_lines` and then `refresh_restored_source` (`:8612`). Emit nothing for the rows. If `load_lines` fails, log it and go on: the lines are saved.
   - Remove `open` and the `session_restore` call after the notes. `transcript.replaced` is sent as today, after the lock.
   → verify by `<test> retranscribe`. The notes stub answers only when the test releases it.
     - Moved away: with the notes held, open another meeting; press New with a local-only candidate; open a chat. Each has a source, a waiting screenshot and an answer still streaming. After `retranscribe.done`, all of these, `series`, `candidate`, `consent`, `local_only` and `resume_meeting` are as before, and no `session.reset` was sent.
     - Stayed: before the notes are released, `transcript` and the restored source hold the new text and not the old. After it, the streaming answer finishes, an extra source and the screenshot are still there, and the restored source has the new recap.
     - Guard: transcribing a meeting that is not open changes nothing in the session.
   Deps: none
   Traps: no condition on `recording`: a start on this meeting is refused while it is transcribed again (`:5904`), and a start of a new one resets the session itself. Interviews cannot be transcribed again (`:6646`), so the local-only candidate is always in the other session. `refresh_restored_source` adds nothing when the user removed that source; keep that.
   Skills: none

2. **The shell shows the new lines (O2).**
   - `Client.qml` `onEvent` (`:396`): on `transcript.replaced` for `currentMeeting`, call a new `reloadLines()`. It sets `quote` to null, `viewingPast` to false and `pastNew` to 0, marks answers `changedAfter` as `transcript.edited` does (`:456`), calls `refreshItems`, and loads the pages with `transcript.get`.
   - `rebuild` (`:301`) and `reloadLines` share the paging. `rebuild` clears every row on the first page; `reloadLines` removes only rows with a `lineId`.
   - A counter raised by each load and by `resetSession` makes a late page do nothing.
   → verify by `bash shell/tests/smoke.sh` and `bash shell/tests/lint.sh` in `nix develop .#shell`. `harness-lines.qml` with new `fake-daemon.py` test commands: after `transcript.replaced`, the old lines are gone, the new ones are there once and in order, the asked and answer rows and the current answer are still there, and the quote chip is gone. For another meeting nothing changes. A `transcript.get` reply held until after a `session.reset` adds nothing.
   Deps: 1
   Traps: start quickshell only through `headless.sh`. Without the counter, two loads at once would add lines twice. The row limit removes from the top, so in a long meeting the chat rows go first, as when reopening it.
   Skills: none

3. **A slow command belongs to the moment it was received (O4, part of O3).**
   - `session.rs`: `pub struct Receipt { send: u64, capture: u64 }`, a counter `capture_epoch: AtomicU64`, and `pub fn receive(&self, cmd: &str) -> Receipt`. For `screenshot.capture`, `receive` raises the counter and returns the new value; otherwise it reads both.
   - `handle` keeps its signature and calls a new `handle_at(receipt, …)` with `self.receive(cmd)`. The receipt goes on to `dispatch`. The refusals for agents stay in front, in one place.
   - `chat_send` gets the received `send` value and uses it at `:4198` when `bound` is not set. `catch_up` (`:2860`), `ask_recent` (`:2908`) and `recipes_run` (`:10570`) get it too: under their first lock, a changed `send_epoch` returns the existing `{"turn": null, "cancelled": true}`, before any other error.
   - `screenshot.capture` (`:11580`): return `{"capture": false}` before opening the picker when the counter has moved on. Check it again under the lock that stores the image. The pause check stays.
   - `reset_session` (`:8095`) takes `keep_capture: bool`. When false, it drops the waiting screenshot and raises the counter; when true, it does neither. `reset_session_keeping_capture` (`:8129`) passes `agent` and loses its own copy; the callers at `:9026` and `:10281` pass false. `capture.clear` raises the counter too.
   - `server.rs`: call `receive` when the command is read, and `handle_at` in both branches.
   - Test hook `hold: Mutex<HashMap<String, oneshot::Receiver<()>>>` under `cfg(test)`, awaited at the start of `handle_at` for the named command. In tests, `screenshot.capture` takes its image from `chat_capture` when that is set.
   → verify by `<test> receipt`:
     - `screenshot.capture` held, then `capture.clear`, `session.new`, `session.restore` or a second capture; after release the held one stores nothing and replies `false`, and the second capture is kept.
     - Guards: with an agent's `session.new` in between, the owner's screenshot is kept; with a pause in between, it is refused.
     - Over a socket, `chat.send` held, `chat.cancel` sent and answered, then released: the reply says cancelled and the provider stub gets no request. The same with `session.new`.
     - `handle` for catch up, ask about the last minutes and recipes: held, then cancelled, then released: cancelled, no request.
   Deps: none
   Traps: the server must take the receipt before it reads the next line, not inside the spawned task. `autoshots.start` keeps its own receipt. Raise the counter under the `inner` lock in `capture.clear` and the reset, so a finishing capture cannot slip between the check and the store. `chat.cancel` raises `send_epoch` already (`:11558`).
   Skills: none

4. **The slow list gets the missing commands, and a question waits for its screenshot (O3, O5).**
   - `server.rs:97`: add `series.suggest`, `series.accept`, `screenshot.capture`, `gmail.draft`, `providers.status`, `chat.catch_up`, `chat.ask_recent` and `recipes.run`.
   - The connection keeps `last_capture: Option<watch::Receiver<()>>`. The task of a `screenshot.capture` owns the sender, and dropping it means done, also after a panic. A question (`chat.send`, `chat.catch_up`, `chat.ask_recent`, `recipes.run`) and a further `screenshot.capture` copy the receiver when they are read and wait for it in their own task.
   - `Library.qml:662`: a request counter, as in `fetchSeries` (`:344`), so only the latest provider status is used.
   → verify by `<test> socket_order`, on a real socket pair with `server::client`:
     - For each of the eight commands: hold it and send `record.stop` on the same connection. The reply to Stop comes first and the recording has ended. The same with `record.pause` and `chat.cancel` for one command.
     - Hold `screenshot.capture`, send `chat.send`, release: one request at the stub, with the image. The same for `recipes.run`. With `chat.cancel` or `session.new` before the release: no request.
     - Two captures: the second picker does not open before the first is done, and the second image is the one kept.
     - Two `series.accept` at once with the calendar lookup held by a fake `gog`: one series, one refusal.
     - Guard: quick commands sent together are answered in order.
     - Shell: in `harness-providers.qml` a late older status does not replace the newer one.
     - Also `cargo test --test daemon_flow`, `smoke.sh` and `lint.sh`.
   Deps: 3
   Traps: the wait belongs in the spawned task; in the read loop it would hold up Stop again. A capture must copy the old receiver before it stores its own. `server::client` becomes `pub(super)` for the tests, which sit in `session.rs` because its helpers are private there. `skip_chat_clis` keeps `providers.status` from starting real programs.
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
- Asking for a Gmail draft twice makes two drafts, as today.

## Deviations

None yet.

## Evidence

None yet.

## Review triage

None yet.
