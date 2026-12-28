---
status: draft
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
   - `LiveEvent::Covered { channel, until }`: sent for each final result with `start + duration`, also an empty one, after its lines.
   - `SttError::Refused(String)` from `open_socket` (978) for `tungstenite::Error::Http` with status 400, 401, 402, 403, 404. A method
     `SttError::lasting()` is true for it and for a missing key, a wrong address and not configured.
   - `KEEPALIVE_EVERY`: also send `Message::Ping`. Remember when anything last arrived; after 10 s without, `Dropped`. The limits get
     a test value.
   - Texts no longer say "start recording again" where the app does it itself.

   → verify by `cargo test --lib transcription` and `cargo test --test live_speech --test provider_flow --test network_resilience`
   Deps: none
   Traps: a refused connection's text must not hold the key or the address with its query; every `match` on `LiveEvent` needs the new cases
   Skills: none
2. `src/daemon/session/backlog.rs`: `Backlog`, no locks and no tasks. Positions count sample pairs since the start of the recording.
   - `push(&[f32])`, `cover(channel, until_s)`, `next_block()` for what the current connection still has to get, `end()`.
   - `reconnect()` returns the missed part as `Missed { start_s, pcm }`, with covered audio of each side silenced, and starts the new
     connection at the end.
   - `trim(waiting)`: keep at most 5 minutes minus what waits in pieces. Returns what was dropped, as a gap only while there is no
     connection. While there is one, sound without an answer for 5 minutes counts as covered.
   - `Retry`: the waits 1, 2, 4, 8, 15 s, and the reset after 30 s.

   → verify by `cargo test --lib backlog`
   Deps: none
   Traps: a time from the service can be wrong (negative, beyond the end, NaN): clamp it
   Skills: none
3. `src/daemon/session/recording.rs`, `recording_task` (640-850), with `Backlog` in place of `owed`:
   - The first connection gets all audio from the start, as today. `Dropped`, an ended event channel and a failed `push` all lead to one
     place: forget the connection, set `speech_away`, one message, plan the next attempt. No attempt is awaited in the loop: it is polled
     as `connecting` is today.
   - When a new connection opens: `reconnect()`, clear `speech_away`, one message. The missed part goes through `BatchChunks` and
     `recognise` in tasks, two at a time. Each piece is tried 3 times with the waits above, then it is a gap. Neighbouring gaps become one notice.
   - Before `handle_live_event`, add the connection's start to `start`, `end` and `last_word_end`, and the speaker base to `speaker`.
   - A final error: as decided above. "Audio is kept" uses the same check as `drain_is_over` (`recoverable`), moved to a helper.
   - Stop: as decided above. The progress that `drain` looks at counts finished pieces too. When the limit is reached, the open
     pieces are cancelled and reported as gaps.
   - On a drop, `live_interim` and `live_active` are cleared and open turns are finished, so a pending answer does not wait for a dead connection.

   Tests in `command_tests.rs`: extend `Connecting`/`Peer` (15512-15640) to a fake service that takes several connections and file requests. Cases: those under
   "Done when", plus a pause during a drop, stop during a drop, a failure while finishing, quit, and the next meeting waiting.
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
   `speech_away` turns on, unfinished rows are removed. `shell/Overlay.qml` and `shell/BarWidget.qml` show "Speech recognition is away,
   recording goes on". Harness: late line in its place, not twice after a reload, sign on and off → verify by `lint.sh` and `smoke.sh`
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

None yet.

## Evidence

## Review triage
