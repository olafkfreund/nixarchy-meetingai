---
status: draft
issue: 205
spec: spec/2026-12-23-205-recording-keeps-going.md
tiers:
  1: "heavy — capture path and timing; stubs prove it only partly"
  2: "standard — local logic with regression tests"
  3: "heavy — a recorder is replaced while pause and resume can run"
  4: "standard — one new notice across two files, with a test"
  5: "standard — state and tap order in the daemon, with regression tests"
  6: "light — runs checks and records them"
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

Six bugs make a recording end, lose audio or look active without good reason. All steps
stay with the manager: they are sequential and share files. Each step starts with a test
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
   - `ListenSession` gets `mic_lost: u64`, the drop count already accounted for. `start`
     sets it after it has emptied the queue; `pump` ends the recording only when
     `dropped()` is above it.
   - New `catch_up(now)`: does nothing without a microphone or while paused. It takes the
     whole microphone queue and puts it in the assembler, after silence for samples lost
     since `mic_lost`. The waiting system audio goes to the end of the same stretch, with
     silence before it, because it is the newest. Then it sends frames through
     `queue_audio` while `emitted_samples` is behind the clock, and updates
     `last_mic_delivery` and `last_sys_delivery`.
   - `set_system_audio(true)` calls it after `open_system`, whether the open worked or not.
     If samples were lost, it adds one notice and raises `mic_lost`.
   - `pump` calls it, after `drop_failed_system`, when more than 2 seconds of microphone
     audio are waiting.
   → verify by new tests in `listen.rs`, with a fake microphone whose queue is filled as if
   the open took 1.5, 5 and 35 seconds: the recording runs, the speech keeps its time, both
   channels have the same length, 35 seconds gives one notice, a later loss still ends the
   recording. Also: loss before the end of `start` does not count.
   Deps: none
   Traps: `feed` fills more than 2 seconds of gap with silence, so `catch_up` runs before
   it. Pausing re-anchors the clock (`reanchor_at`). `open_system` runs under the pause
   gate's lock. The daemon already sends at most 32 frames per round (`owed`).
   Skills: none

2. **Speech errors count only while people speak** (`src/speech/stt/transcription.rs`)
   - `batch_task` keeps `lost_until: f64`, the latest end of a failed piece or of one that
     `queue_chunks` threw away. Both functions raise it, never lower it.
   - In `handle_chunk_result`, a failed piece that starts 10 seconds or more after
     `lost_until` starts a new `failing_since`. A success clears `failing_since`, as today.
   → verify by unit tests of `handle_chunk_result` and `queue_chunks`: two failures with a
   silent minute between them go on; failures without a gap end after 60 seconds, on one and
   on two channels; a success in between resets; pieces thrown away between two failures do
   not reset the count.
   Deps: none
   Traps: `lost_until` must also count pieces thrown away before the first failure arrives.
   The wall clock and the audio time restart together. Missing key and missing provider
   still end the recording at once.
   Skills: none

3. **The fallback follows the output** (`src/audio/capture/system_audio.rs`)
   - `MixShared.fallback` keeps the monitor it records together with the recorder.
   - `tick`, after the fallback: on `due_list`, or when the recorder has died, ask
     `ops.sink`. When the fallback's monitor differs from the current one, take the old
     recorder out under the lock and stop it outside the lock, start one on the new monitor,
     restart the echo reference there too, and set `moved` and `swapped`. Share the code
     that sets `moved`, `monitor` and the reference with the per-stream branch.
   - `tick` while paused, only after the fallback and only on `due_list`: ask `ops.sink` and
     store `sink` and `monitor`; start nothing.
   → verify by tests with `fake_streams` and a switchable `ops.sink`: a change after the
   fallback, one during a pause, one while resume is starting its recorder, one with a named
   output (stays), and one with the echo reference on. Existing fallback tests stay green.
   Deps: none
   Traps: never hold the shared lock while `pactl` runs or a recorder starts. Check `held`
   and `generation` again before storing a recorder. Resume can open the old monitor while
   `tick` stores a new one, which is why the recorder's own monitor is compared. The
   per-stream mode while paused stays as it is.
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
   → verify by tests: the last `state` event after an early return, after capture that
   cannot open and after a failed `meetings::reopen` says `recording: false`; a tap with a
   reserved slot and no meeting is refused; one with a meeting works.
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

None yet.

## Evidence

## Review triage
