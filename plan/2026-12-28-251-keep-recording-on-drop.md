---
status: approved
issue: 251
spec: spec/2026-12-28-251-keep-recording-on-drop.md
tiers:
  1: "standard — new events and error kinds in the speech client, with fake-service tests"
  2: "standard — a self-contained buffer with unit tests"
  3: "heavy — the recording loop: concurrency, and speech is lost if it is wrong"
  4: "heavy — lines stored late: order, right meeting, never twice"
  5: "standard — overlay display, with a harness"
  6: "light — documentation"
reviewers:
  - codex (plan) # default plan review
  - codex (diff) # another provider than the implementer
files:
  - intent/2026-12-28-251-keep-recording-on-drop.md
  - spec/2026-12-28-251-keep-recording-on-drop.md
  - plan/2026-12-28-251-keep-recording-on-drop.md
  - README.md
  - src/speech/stt/transcription.rs
  - src/daemon/session.rs
  - src/daemon/session/backlog.rs # new
  - src/daemon/session/recording.rs
  - src/daemon/session/live.rs
  - src/daemon/session/library.rs # clears the new state with the rest
  - src/daemon/session/command_tests.rs
  - tests/live_speech.rs
  - tests/provider_flow.rs
  - tests/network_resilience.rs
  - examples/accuracy_replay.rs # reads LiveEvent
  - shell/Client.qml
  - shell/Overlay.qml
  - shell/BarWidget.qml
  - shell/tests/fake-daemon.py
  - shell/tests/harness-lines.qml
  - shell/tests/smoke.sh
dependencies: []
---

# Plan: a dropped speech connection does not end the recording

Decisions from the approved spec:

- **After a drop,** the recording goes on. A new connection gets the audio of that moment. The missed part goes to the same service
  through its address for files, in pieces of at most 15 s (`BatchChunks`, `transcribe_chunk`), and its lines are added at the time
  they were spoken. An own service without a working address for files: the missed part is a gap.
- **Missed** is, for each side, everything after the last second with final text, up to the start of the new connection. The audio from there
  on is kept in memory as 16-bit samples, at most 5 minutes with the pieces that wait included. Beyond that the oldest goes
  and is a gap. Audio of one side that already has final text is silenced in the pieces.
- **Times:** the place in the recording where a connection began is added to all its times. **Speakers:** the numbers of a new connection
  continue after the highest one used. Lines from files have no speaker number.
- **Trying again** after 1, 2, 4, 8, then every 15 s while the recording runs; back to 1 s only after a connection worked for 30 s.
- **Final errors,** tried once: HTTP 400, 401, 402, 403, 404 on connecting, missing key, wrong address, close code 1008. Then
  the recording goes on if its audio is kept, with a hint at "transcribe again", and otherwise ends. At the start of a recording a
  final error always ends it, and a network error counts as a drop.
- **Dead connections:** a WebSocket ping every 3 s; 10 s without any sign from the service is a drop.
- **Stop during a drop:** no new live connection, the missed part goes as files at once, within today's `DrainLimits`. The rest is
  a gap. The same for a connection that fails while finishing. **Pause:** nothing from it is captured, so nothing from it is sent.
- **Late lines** go to the meeting of their own recording, start no automatic answer and no voice command, and are seen by the watch rules.
- **The user sees** one message at the drop, one when it is back, a sign in between (`speech_away` in the state), and for each gap a
  notice with from and to in meeting time. Gaps are not stored.
- Local Parakeet and services that get audio in pieces are unchanged.

## Done when

| Outcome | Proven by | When |
|---|---|---|
| O1 the recording goes on and recognition continues by itself | step 3 tests: hang-up, silent service, failed first connection | pre-merge |
| O2 speech during a short drop is in the transcript, in order, with the right times | step 3 and 4 tests with numbered sound blocks for both sides; step 5 harness for the order on screen | pre-merge |
| O3 lost speech is reported with from and to | step 3 tests: drop beyond the limit, file address that fails | pre-merge |
| O4 one message at the drop and one when it is back | step 3 test with ten failed attempts | pre-merge |
| O5 final errors are not tried again, and the reason is shown | step 1 test for each error, step 3 tests with and without kept audio | pre-merge |
| O6 stop, pause, next meeting and quitting work and do not hang | step 3 tests, each with a time limit | pre-merge |
| O1 and O2 with the real Deepgram | the owner makes one short call and switches the network off for a minute | post-merge |

## Steps

1. `src/speech/stt/transcription.rs`, the streaming client only:
   - `LiveEvent::Dropped(String)`: the connection is gone, trying again can help. `socket_task` (1149-1230) sends it where it sends
     `Failed` today, except for close code 1008, which stays `Failed`. The batch client keeps `Failed`.
   - `LiveEvent::Covered { channel, until }`: sent for each final result with `start + duration`, also an empty one. `deliver` first
     reserves room for all events of one result (`reserve_many`), so its lines and its `Covered` arrive together or not at all.
   - `LiveTranscriber::try_push`: hands over a block without waiting, or says that the queue is full. `push` stays for the batch client.
   - A close or the end of the stream while finishing stays quiet, as today: step 3 looks at what is still uncovered.
   - `SttError::Refused(String)` from `open_socket` (978) for `tungstenite::Error::Http` with status 400, 401, 402, 403, 404. A method
     `SttError::lasting()` is true for it and for a missing key, a wrong address and not configured.
   - `KEEPALIVE_EVERY`: also send `Message::Ping`. Remember when anything last arrived; after 10 s without, `Dropped`. The limits get
     a test value.
   - Texts no longer say "start recording again" where the app does it itself.

   → verify by `cargo test --lib transcription` and `cargo test --test live_speech --test provider_flow --test network_resilience`
   Deps: none
   Traps: a refused connection's text must not hold the key or the address with its query; every `match` on `LiveEvent` needs the new cases, `examples/accuracy_replay.rs`
   included, where a catch-all would hide a drop
   Skills: none
2. `src/daemon/session/backlog.rs`: `Backlog`, no locks and no tasks. Positions count sample pairs since the start of the recording.
   - `push(&[f32])`, `cover(channel, until_s)`, `next_block()` for what the current connection still has to get, `end()`.
   - `reconnect()` returns the missed part as `Missed { start_s, pcm }`, with covered audio of each side silenced, and starts the new
     connection at the end.
   - `trim(waiting)`: keep at most 5 minutes minus what waits in pieces. What goes without final text is remembered as lost, with or without
     a connection, and never counts as covered. It is reported when it holds speech by the measure of `BatchChunks`, so a silent side of a
     service that sends no empty results gives no false notice. While connected it is reported at once: a service that answers
     pings but returns no text for 5 minutes is not working.
   - `Retry`: the waits 1, 2, 4, 8, 15 s, and the reset after 30 s.

   → verify by `cargo test --lib backlog`
   Deps: none
   Traps: a time from the service can be wrong (negative, beyond the end, NaN): clamp it
   Skills: none
3. `src/daemon/session/recording.rs`, `recording_task` (640-850), with `Backlog` in place of `owed` for streaming services only
   (`speech_streaming()`). Parakeet and the services that get audio in pieces keep their path: `owed`, `push`, `Failed`.
   - The first connection gets all audio from the start, as today. `Dropped`, an ended event channel and a closed queue all lead to one
     place: first take every event the old connection still holds, so its last lines and a final error count, then forget it, set `speech_away`, one message, plan the next attempt. No attempt is awaited in the loop: it is polled
     as `connecting` is today.
   - Audio goes out with `try_push`. The place in the backlog moves only when a block was accepted, so a full queue never holds up the
     microphone. A queue that stays full for 10 s is a drop.
   - When a new connection opens: `reconnect()`, clear `speech_away`, one message. The missed part goes through `BatchChunks` and
     `recognise` in tasks, two at a time. Each piece is tried 3 times with the waits above, then it is a gap. Neighbouring gaps become one notice.
   - Before `handle_live_event`, add the connection's start to `start`, `end` and `last_word_end`, and the speaker base to `speaker`.
   - A final error: as decided above. "Audio is kept" means that an audio writer is open (`g.audio_writer`), interviews
     included. Only the hint at "transcribe again" uses the stricter check of `drain_is_over` (`recoverable`), moved to a helper.
   - Stop: as decided above. When the connection closes quietly after Stop and sound is still uncovered, that part goes as a file too. The progress that `drain` looks at counts finished pieces too. When the limit is reached, the open
     pieces are cancelled and reported as gaps. All tasks have ended before `finish_recording` runs.
   - Files use the `ProviderConfig` this recording was started with, nothing else. A local-only candidate can have no streaming
     service (`config.rs:284`), so none of this runs for one.
   - On a drop, `live_interim` and `live_active` are cleared and open turns are finished, so a pending answer does not wait for a dead connection.

   Tests in `command_tests.rs`. The fake service (`Connecting`, `Peer`, 15512-15640) today reads one side of one connection and has no real
   pause. It gets several connections, file requests, both sides, the real `PauseGate`, and numbered sounds long enough for `BatchChunks` (over
   200 ms). Cases, each checking the stored lines, their times, and every sound the service got, live and as a file:
   - hang-up; silent service; failed first connection; each side covered up to a different point; two drops in a row
   - a final result already waiting when the queue closes; a service that answers pings but sends no text for longer than the limit
   - a full queue while the microphone goes on and Stop arrives
   - Stop during a drop; a quiet close with the end uncovered; the limit reached with a retry waiting; quit; the next meeting waiting
   - a pause during a drop, and a pause and resume between two looks of the loop
   - a resumed meeting: start time not zero, speakers from zero again, and the voice check gets the right sound
   - final error with kept audio, in a kept interview, with audio kept for only part, and without kept audio
   - a file address that fails: the gap named is the gap in the lines
   - a local-only candidate: no request leaves
   Two tests that wait for the recording to end by itself after a hang-up or a refusal (15650-15735) now expect it to go on.

   → verify by `cargo test --lib dropped_connection`; red first with the hang-up test on today's code
   Deps: 1, 2
   Traps: `cfg(test)` limits short, but no test may depend on a busy computer being fast; the lock is never held across an await; the microphone
   is never awaited behind the network; `take_audio` and the kept audio must see every sample once
   Skills: none
4. `src/daemon/session/live.rs`: `push_transcript` (189) gets the meeting and whether the line is late. A late line is saved through
   `save_line` for the meeting of its recording, inserted into `g.transcript` by time, sent as `transcript.final` with `late: true`, and
   passed to `watch_line`. It skips `live_turns`, voice commands, automatic answers and question cover. If another meeting is open by
   then, it is only saved. → verify by `cargo test --lib late_line`; red first
   Deps: 3
   Traps: rolling notes read new lines by `rowid`, so late ones are included; `g.transcript` is cut at 500 lines
   Skills: none
5. `shell/Client.qml`: `pushLine` (435) puts a late line after the last row whose `t0` is not later, and leaves unfinished rows alone. When
   `speech_away` turns on, unfinished rows are removed. Stored lines come in the order they were saved, and unsaved ones after them, so a reload
   would show a late line at the end: after the last page (`rebuild`, 326) and in `openLine`, rows are put in order of time by the same helper. `shell/Overlay.qml` and `shell/BarWidget.qml` show "Speech recognition is away,
   recording goes on". Harness: late line in its place, live and
   after a reload over two pages, also one that is not saved yet and then is, never twice; sign on and off → verify by `lint.sh` and `smoke.sh`
   Deps: 4
   Traps: start quickshell only through the scripts in `shell/tests/`; rows of questions and answers have no time and must stay with their lines
   Skills: none
6. `README.md`: what happens when the connection drops, next to the Deepgram text (411-443): names have to be given again, the missed part
   may be billed twice, gaps are not in the notes → verify by reading
   Deps: 3, 5
   Traps: public text, invented examples only
   Skills: none

All steps are done by the manager, one after the other: each builds on the one before.

## Post-merge

1. The owner updates, starts a short call with Deepgram, switches the network off for a minute and on again, and checks that the recording
   ran on, the missed part appears in its place, and the messages are right.

## Tests

`cargo test --workspace`, clippy with `-D warnings`, `cargo fmt --check`, `lint.sh`, `smoke.sh`, and CI. The new tests also ten times in a row,
two at a time, to find unreliable timing.

## Rollback

Revert the merge. Nothing about the stored data changes.

## Deviations

- Steps 3 and 4: the reconnecting is in its own file, `src/daemon/session/stream.rs`, with its tests in `stream_tests.rs`. The recording
  loop is long already, and this way the path of Parakeet stays as it was. Both steps are in one commit, because step 3 cannot be tested without late lines.
- Step 5: the sign is in `shell/Header.qml`, where the other recording signs are, not in `Overlay.qml`. It reads "No transcript".
- Step 3: a third daemon test used a hang-up to end the recording (`a_failed_speech_stream_tears_capture_down_through_the_gate`). It now uses a final error.
- Step 3: a piece that fails while the connection is away waits for it and gets three new tries, at most three times over. The outage is no
  reason to give the speech up, and a broken file address cannot cost more than nine requests a piece.
- Step 5: after a reload of a view with more than 500 lines, which lines are shown still goes by when they were saved; only their order goes by time.
- Step 3: over the limit, pieces that wait go before audio of the present connection, because they are older.
- Step 3: when local-only is turned on during a recording, no new connection is opened and no file is sent.
- Step 3: a word that is spoken at the moment the new connection opens can be cut in two, one half in each part.
- Step 3: a queue that stays full is tested in the client only; a service that stops reading is tested with a real connection.
- Step 1: an error message that the service itself sends (`"type":"Error"`) is a drop, not a final error: what it means is not documented,
  and only close code 1008 is known to be final.

## Evidence

- 5 note: `shell/tests/smoke.sh` → "FAIL (locked): the free setting was not sent": a 6-second limit on a machine with load 75; the same code passed next time
- 5: `shell/tests/lint.sh` → exit 0; `shell/tests/smoke.sh` → "smoke ok"
- 6: `README.md` read again after the change → text as planned
- 3 red: `cargo test --lib connection_does_not_end` with the new path switched off → FAILED, "the recording ended"
- 3: `cargo test --lib dropped_connection` → 14 passed, three more times at once with no failure
- 4 red: `cargo test --lib late_line_takes` with the placing switched off → FAILED, the late line came last
- 4: `cargo test --lib late_line` → 2 passed
- 2: `cargo test --lib backlog::` → 5 passed
- 1: `cargo test --lib transcription::` → 42 passed; `live_speech` 7, `provider_flow` 15, `network_resilience` 3 passed

- O1: `cargo test --lib stream_tests` → 18 passed (hang-up, dead network, failed first connection)
- O2: `cargo test --lib stream_tests` and `shell/tests/smoke.sh` → 18 passed, "smoke ok" (late lines in place, live and after a reload)
- O3: `cargo test --lib dropped_connection` → passed (beyond the limit, no working file address, no answer after Stop)
- O4: `cargo test --lib at_the_start_is_tried_again` → passed, ten failed attempts and one message each
- O5: `cargo test --lib final_error` and `a_refused_connection` → passed, with and without kept audio
- O6: `cargo test --lib stream_tests` → passed (Stop, pause, limits); the next meeting and quitting use the unchanged `drain_is_over`, whose tests pass
- All: `cargo test` → 1195 library tests and all integration tests passed; clippy, fmt, `lint.sh` and `smoke.sh` clean

## Review triage

- codex-plan r1: 10 findings
- codex-plan r1 F1 [blocker] Audio dropped at the limit while connected counts as covered, so speech can vanish without a word => fixed (plan/2026-12-28-251-keep-recording-on-drop.md): it is reported
- codex-plan r1 F2 [blocker] A failed push can throw away waiting results, and a result can arrive without its coverage => fixed (plan/2026-12-28-251-keep-recording-on-drop.md): old events are taken first, one result arrives whole
- codex-plan r1 F3 [blocker] The microphone can wait up to a second for a full queue => fixed (plan/2026-12-28-251-keep-recording-on-drop.md): `try_push`
- codex-plan r1 F4 [blocker] A quiet close after Stop can hide missing speech => fixed (plan/2026-12-28-251-keep-recording-on-drop.md): what is uncovered goes as a file
- codex-plan r1 F5 [blocker] After a reload a late line is at the end => fixed (plan/2026-12-28-251-keep-recording-on-drop.md): ordered by time in the overlay
- codex-plan r1 F6 [blocker] The check for "audio is kept" is too strict for interviews => fixed (plan/2026-12-28-251-keep-recording-on-drop.md): two separate checks
- codex-plan r1 F7 [blocker] Batch services must keep their path, and file tasks need an end => fixed (plan/2026-12-28-251-keep-recording-on-drop.md)
- codex-plan r1 F8 The fake service cannot prove times, both sides or pause privacy => fixed (plan/2026-12-28-251-keep-recording-on-drop.md): it is extended
- codex-plan r1 F9 A resumed meeting is needed to check times and speakers => fixed (plan/2026-12-28-251-keep-recording-on-drop.md)
- codex-plan r1 F10 Two tests and the replay example expect a drop to end the recording => fixed (plan/2026-12-28-251-keep-recording-on-drop.md)
- codex-diff r1: 9 findings
- codex-diff r1 F1 [blocker] Giving up audio that was not sent yet moves the clock of the connection => fixed (src/daemon/session/stream.rs): it is dropped first
- codex-diff r1 F2 [blocker] After a final error nothing stops the recording when keeping audio ends too => fixed (src/daemon/session/stream.rs)
- codex-diff r1 F3 [blocker] An unreadable final answer counts as recognised => fixed (src/speech/stt/transcription.rs)
- codex-diff r1 F4 Text that comes after the limit is still called a gap => fixed (src/daemon/session/stream.rs)
- codex-diff r1 F5 Pieces are counted at half their size, and those on their way not at all => fixed (src/daemon/session/backlog.rs)
- codex-diff r1 F6 A piece that waits for the connection gets new tries without end => fixed (src/daemon/session/stream.rs): bounded
- codex-diff r1 F7 A full overlay drops a newer line for an older one => fixed (shell/Client.qml): not for the choice of lines after a reload, see Deviations
- codex-diff r1 F8 No test for the time limit after Stop in the real loop => fixed (src/daemon/session/stream_tests.rs)
- codex-diff r1 F9 The tests accept a line twice => fixed (src/daemon/session/stream_tests.rs): only where a connection began within the sound
