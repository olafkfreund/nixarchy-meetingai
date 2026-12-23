---
status: approved
issue: 205
spec: spec/2026-12-23-205-recording-keeps-going.md
tiers:
  1: "heavy — capture path and timing; stubs prove it only partly"
  2: "standard — local logic with regression tests"
  3: "heavy — a recorder is replaced while pause and resume can run"
  4: "standard — one new notice across two files, with a test"
  5: "standard — state and tap order in the daemon, with regression tests"
  6: "light — runs checks and records them"
coders: # the owner asked for a parallel workflow; each group works in its own worktree
  1: claude # independent of 2, 3 and 5; same worker as step 4, which shares its files
  2: claude # independent
  3: claude # independent; touches another part of system_audio.rs than step 1
  4: claude # after step 1, same worker
  5: claude # independent
reviewers:
  - codex (plan) # agent-team is on and the plan has heavy steps
  - codex (diff) # another provider than the implementer
files:
  - intent/2026-12-23-205-recording-keeps-going.md
  - spec/2026-12-23-205-recording-keeps-going.md
  - plan/2026-12-23-205-recording-keeps-going.md
  - src/audio/capture/microphone.rs
  - src/audio/capture/system_audio.rs
  - src/speech/session/listen.rs
  - src/speech/stt/transcription.rs
  - src/daemon/session/recording.rs
  - src/daemon/session/command_tests.rs
dependencies: []
---

# Plan: a recording keeps going, keeps both sides, and shows its real state

Six bugs make a recording end, lose audio or look active without good reason. Four workers
run at the same time, each in its own worktree: steps 1 and 4, step 2, step 3, step 5. The
manager joins their changes, runs step 6 and makes the commits. Each step starts with a test
that fails on today's code; keep its output for `## Evidence`. Find code by function name,
line numbers move.

Fixed decisions:

- A real loss of microphone audio outside an open of system audio still ends the recording.
- A paused recording captures nothing. A named output stays in use.
- Not in scope: F-5 (late lines with excluded apps), a longer wait for a slow microphone, a
  delay before the second speech request, and any protocol, schema or dependency change.

## Done when

| Outcome | Proven by | When |
|---|---|---|
| O1 A slow start of system audio never ends a recording, and lost microphone audio gives a notice | tests of step 1 | pre-merge |
| O2 Separate speech errors with silence between them do not end a recording, and errors that keep coming while people speak still do | tests of step 2 | pre-merge |
| O3 After the fallback a change of output is followed, also during a pause | tests of step 3 | pre-merge |
| O4 A chosen microphone that is replaced gives a notice | tests of step 4 | pre-merge |
| O5 After a failed start every shell shows that nothing is recording | tests of step 5 | pre-merge |
| O6 A tap never outlives its recording and is refused until capture has opened | tests of step 5 | pre-merge |

## Steps

1. **System audio opens slowly** (`src/speech/session/listen.rs`,
   `src/audio/capture/system_audio.rs`, `src/audio/capture/microphone.rs`)
   - `SystemAudio::launch` takes the queue length in seconds: 30 from `start_input` (the
     microphone), 2 elsewhere. The CPAL microphone queue also gets 30.
   - `ListenSession` gets `mic_lost: u64`, the drops already accepted. `start` sets it to
     `dropped()` after it has emptied the queue, without a notice. `pump` ends the recording
     when `dropped()` is above it.
   - `set_system_audio(true)` reads `dropped()` right before `open_system` and right after
     it, whether the open worked or not. Only that difference is added to `mic_lost` and
     gives one notice. It then sets `catch_up_due` and `lost_in_open` for the next `pump`.
     It sends no frames itself.
   - `pump` calls the new `catch_up` after `drop_failed_system`, when `catch_up_due` is set
     or more than 2 seconds of microphone audio are waiting. It works in its own buffer,
     because the assembler takes at most 2 seconds:
     1. the microphone samples left in the assembler, silence for `lost_in_open`, then the
        whole microphone queue;
     2. the system samples left in the assembler at the front, those waiting in the system
        queue at the end, silence between them;
     3. whole frames go through `queue_audio`; an incomplete last one goes back to the
        assembler, with the same length on both sides;
     4. `emitted_samples` grows by what was sent, but never beyond the clock, and
        `last_mic_delivery` and `last_sys_delivery` are updated.
     Without a microphone or while paused it does nothing. The echo reference is cleared.
   - The daemon calls `sync_pause` after the second toggle (`system_pending`) too, so it
     always runs between a toggle and `pump`.
   - Test hooks: `open_system` is split, so a test can hand in the opened (or failed) system
     source and what happened meanwhile; the fake microphone gets the real 30-second queue;
     the accounting in `start` becomes a small function.
   → verify by new tests in `listen.rs`, with marked samples at known positions on both
   channels: an open of 1.5, 5 and 35 seconds, one that fails, and one of 5 seconds followed
   at once by `stop`. Check the exact position of each marker, one notice at 35 seconds, and
   no notice otherwise. A loss just before the open and one just after it end the recording;
   one before the end of `start` does not and gives no notice. A pause and resume that both
   happened before the toggle add no paused time. One test reads the real queue length.
   Deps: none
   Traps: `feed` fills more than 2 seconds of gap with silence, so `catch_up` runs before
   it. Pausing re-anchors the clock (`reanchor_at`). `open_system` runs under the pause
   gate's lock. The daemon already sends at most 32 frames per round (`owed`).
   Skills: none

2. **Speech errors count only while people speak** (`src/speech/stt/transcription.rs`)
   - `batch_task` keeps the end of the last failed piece and a list of the pieces
     `queue_chunks` threw away (start and end).
   - In `handle_chunk_result`, a failed piece first takes from that list every piece that
     starts before it, and moves the kept end forward to the latest of them. If it then
     starts 10 seconds or more after the kept end, it starts a new `failing_since`. A
     success clears `failing_since`, as today, and the older part of the list.
   → verify by unit tests of `handle_chunk_result` and `queue_chunks`. Must fail today: two
   failures with a silent minute between them go on; the same with a later piece thrown away
   before both answers arrive. Must keep passing: failures without a gap end after 60
   seconds, on one and on two channels; a success in between resets; pieces thrown away
   between two failures do not reset the count.
   Deps: none
   Traps: results arrive in the order of the pieces, but a piece can be thrown away long
   before earlier answers arrive, so one single latest end is not enough.
   The wall clock and the audio time restart together. Missing key and missing provider
   still end the recording at once.
   Skills: none

3. **The fallback follows the output** (`src/audio/capture/system_audio.rs`)
   - `MixCtx` gets the same `gate` slot as whole-output capture (`SystemAudio.gate`).
   - `tick`, after the fallback, on `due_list` or when the recorder has died: ask `ops.sink`
     without any lock. Then, under `gate.with_lock` as in `start_following`, decide:
     paused or held: store `sink` and `monitor`, start nothing; closed: do nothing;
     otherwise, when the output differs or the recorder is dead: take the old recorder out,
     stop it, start one on the new monitor, restart the echo reference there too, and set
     `swapped`, and `moved` when the output differs. Without a gate the `held` flag decides.
   - `tick` may no longer return early while paused after the fallback. In per-stream mode it
     still does.
   → verify by tests with `fake_streams`, which also appends every launch with its device to
   one log, and a switchable `ops.sink` that a test can hold: a change after the fallback;
   one during a pause, with the new output opened at resume; a held lookup while Pause
   finishes, and one while capture closes, each with **no** launch afterwards; a named output
   (stays); the echo reference on (both launches on the new output). Existing fallback tests
   stay green.
   Deps: none
   Traps: `spawn_recorder` starts `parec` before it returns, so checking `held` afterwards
   is too late. The reference queue has no pause gate of its own. Lock order: gate, then
   shared. Never hold the shared lock while `pactl` runs or a recorder starts. `Mix` joins
   its thread on drop, so it must not be dropped under the gate's lock.
   Skills: none

4. **A replaced microphone is announced** (`src/audio/capture/microphone.rs`,
   `src/speech/session/listen.rs`)
   - `pulse_source_names` returns the devices, so the readable name is known. `Microphone`
     keeps `replaced: Option<String>`: that name, only when the user chose this source and
     `open_with_fallback` returned another one.
   - `ListenSession::start` adds the notice "<name> gave no sound, so the default microphone
     is used". Move the events for an opened microphone to a small function, so a test needs
     no device.
   → verify by tests: a chosen silent source, a chosen working one, the automatic
   echo-cancel source, and the notice text.
   Deps: 1
   Traps: the automatic echo-cancel source must stay silent.
   Skills: none

5. **Failed starts and the tap** (`src/daemon/session/recording.rs`,
   `src/daemon/session/command_tests.rs`)
   - `RecordingSlot::drop` clears `recording` and calls `emit_state` under the same lock.
     The `emit_state` in the `Err(error)` arm of `record_start` goes.
   - `record_tap` also needs `g.meeting_id`; without it, it answers "The recording is still
     starting; try again in a moment".
   → verify by tests: the last `state` event says `recording: false` after an early return
   (`fail_open`), after capture that cannot open (a daemon with `capture: true` and an input
   device that does not exist, as in `missing_device_id_fails_cleanly_and_names_device`) and
   after a failed `meetings::reopen`. A tap with a reserved slot and no meeting is refused,
   creates no file and leaves no tap after the start has failed; one with a meeting works.
   Deps: none
   Traps: the lock is not re-entrant, so `guard` must be gone before the slot drops. The test
   `record_tap_needs_a_recording_and_refuses_local_only` builds a recording by hand and now
   needs a `meeting_id`; its local-only checks must stay.
   Skills: none

6. **Final checks** → verify by the commands under Tests; fill in Evidence; then the Codex
   diff review.
   Deps: 1, 2, 3, 4, 5
   Traps: no artificial load on p620; quickshell only through the scripts in `shell/tests/`.
   Skills: none

## Post-merge

1. The owner updates the flake, switches and restarts the shell.
2. The owner switches output during a real call, once normally and once with excluded apps.

## Tests

- `nix develop --command cargo test` (all), `cargo clippy --all-targets`, `cargo fmt --check`:
  no failures or warnings.
- `nix develop .#shell`: `shell/tests/smoke.sh`, `shell/tests/call-state.sh`: rc 0.

## Rollback

Revert the merge commit. Nothing stored changes.

## Deviations

- Step 3: the new recorder starts first, muted, and the old one stops only when the new one
  runs. The plan stopped the old one first; then an output that could not be opened at once
  ended system audio for the rest of the recording. Now the old one goes on and the next
  check tries again. Muted recorders write nothing, so the two never mix, which was the
  spec's reason against this order.
- Step 1: `pump` takes the queues and hands them to `catch_up`. The 2 seconds include what is
  still in the assembler. When more system than microphone audio waits, the microphone side
  gets silence at the end. A pause also clears `catch_up_due` and `lost_in_open`.
- Step 1: the `sync_pause` call after the second toggle has no test of its own; reaching it in
  the daemon would start real audio capture.

## Evidence

"Red" runs used the old behaviour with only the test hooks added, unless a line says otherwise.

- 1: 3e7dbc5
- 1: d294851
- 1 red: `cargo test --lib speech::session` → 7 failed, among them a_slow_open_of_system_audio_keeps_every_sample_in_its_place and audio_lost_during_an_open_becomes_silence_and_one_notice
- 1 red: `cargo test --lib a_microphone_queue_holds` → 448000 samples dropped, expected 0
- 1 red: `cargo test --lib an_open_between a_wait_of_just` → both failed on the first version of this branch
- 1 red: `cargo test --lib a_slow_open_of audio_lost_during` → the early system audio was missing on the first version of this branch
- 2: 0ee862c
- 2: d294851
- 2 red: `cargo test --lib speech::stt::transcription` → 2 failed: failures_with_silence_between_them_do_not_end_the_recording, a_later_thrown_away_piece_does_not_hide_the_silence
- 2 red: `cargo test --lib silence_before_a` → failed on the first version of this branch
- 3: 3e7dbc5
- 3: d294851
- 3 red: `cargo test --lib system_audio` → 4 of the 5 new tests failed; after_the_fallback_a_named_output_stays passed already and is a guard
- 3 red: `cargo test --lib an_output_that_cannot` → failed on the first version of this branch
- 4: 3e7dbc5
- 4 red: `cargo test --lib replaced` → 2 failed: no notice, and no replaced name
- 5: 7d8039d
- 5 red: `cargo test --lib announces record_tap capture_that_cannot_open` → 4 failed: the last state was missing or said recording, and the early tap was accepted
- 6: `suite.sh (all workspace tests, doc tests, clippy, fmt) on d294851` → library 1026 passed, 0 failed, 5 ignored; every other part exit 0
- 6: `shell/tests/smoke.sh, call-state.sh, lint.sh` → rc 0 each (they use a fake daemon; no shell file changed)
- O1: `cargo test --lib speech::session` → passed
- O2: `cargo test --lib speech::stt::transcription` → passed
- O3: `cargo test --lib system_audio` → 43 passed
- O4: `cargo test --lib replaced` → passed in the full run
- O5: `cargo test --lib announces` → passed in the full run
- O6: `cargo test --lib record_tap` → 2 passed

Not proven: nothing ran with real audio, a real change of output or a slow real microphone. The
pause that waits for a recorder started without a gate (d294851) and the `sync_pause` call after
the second toggle have no test.

## Review triage

- codex-plan r1: 6 findings
- codex-plan r1 F1 [blocker] a replacement recorder can start during a pause => fixed (plan/2026-12-23-205-recording-keeps-going.md)
- codex-plan r1 F2 a toggle can forgive a loss from before the open => fixed (plan/2026-12-23-205-recording-keeps-going.md)
- codex-plan r1 F3 catch-up can put paused time into the transcript => fixed (plan/2026-12-23-205-recording-keeps-going.md)
- codex-plan r1 F4 channel alignment and the assembler limit were not specified => fixed (plan/2026-12-23-205-recording-keeps-going.md)
- codex-plan r1 F5 a later thrown-away piece hides a silent interval => fixed (plan/2026-12-23-205-recording-keeps-going.md)
- codex-plan r1 F6 the fixtures cannot prove several checks => fixed (plan/2026-12-23-205-recording-keeps-going.md)
- codex-diff r1: 5 findings
- codex-diff r1 F1 [blocker] system audio that arrives during the open is lost => fixed (d294851)
- codex-diff r1 F2 [blocker] a silence before a thrown-away piece is not seen => fixed (d294851)
- codex-diff r1 F3 a recorder can start while a pause gate is being attached => fixed (d294851)
- codex-diff r1 F4 the success test passes without the success reset => fixed (d294851)
- codex-diff r1 F5 the evidence was missing => fixed (plan/2026-12-23-205-recording-keeps-going.md)
