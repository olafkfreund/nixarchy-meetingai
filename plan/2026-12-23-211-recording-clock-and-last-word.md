---
status: approved
issue: 211
tiers:
  1: "standard — one time value set later under the same lock, with regression tests"
  2: "standard — local logic in the speech splitter, with regression tests"
  3: "light — runs checks and records them"
coders: # the owner asked for a parallel workflow; each group works in its own worktree
  1: claude # independent of step 2: no shared file, passes its own check alone
  2: claude # independent of step 1: no shared file, passes its own check alone
reviewers:
  - claude (diff) # Codex is out of quota; a fresh agent with only the plan, the diff and the reviewer contract
files:
  - plan/2026-12-23-211-recording-clock-and-last-word.md
  - src/daemon/session/recording.rs
  - src/daemon/session.rs # one test-only field
  - src/daemon/session/command_tests.rs
  - src/speech/stt/transcription.rs
dependencies: []
---

# Plan: the recording clock starts with the sound, and the word after a cut is kept

Two small, separate fixes. Two workers run at the same time, each in its own worktree. The
manager joins their changes, runs step 3 and makes the commits. Steps 1 and 2 each start with
a test that fails on today's code; keep its output for `## Evidence`. Find code by function
name, line numbers move. The issues 208 and 209 are on main before this work starts; they
also change `session.rs` and `command_tests.rs`, in other places.

## Why

- **The clock starts too early.** The daemon notes the start of a recording when it reserves
  the recording, before it loads the local speech model and opens the microphone. The times
  of the transcript lines count from the first sound after that. The source gives about
  2.5 seconds for loading the model, which happens in the first recording after the daemon
  starts. So in that recording screenshots are stamped a few seconds later than the speech
  they belong to, and the saved length is a few seconds too long. If it is split at a
  calendar event, the first seconds of the next meeting stay in the previous one. The delay
  was read from the code, not measured.
- **A short last word can vanish.** Speech without a pause is cut into pieces of at most 15
  seconds. What follows a cut is judged like a new sound: with less than 0.2 seconds of sound
  it is thrown away as a click. So one short word right after the cut, such as "no", is
  missing from the transcript, and nothing says so.

## Proposed outcome

- **O1.** Screenshot times, split times and the saved length count from the moment the sound
  sources are open, in a new and in a resumed meeting.
- **O2.** A short word (0.1 seconds of sound or more) right after the automatic 15-second cut
  reaches the speech engine, live and in **Transcribe again**.
- **O3.** A lone click is still not sent to the speech engine, and silence after a cut adds
  nothing.

## Design

**Clock.** `Recording.started` is set again when the open has finished. Everything that needs
the time in the recording already goes through `Recording::active()`, so no reader changes.

**Last word.** The splitter remembers that a piece continues speech that was cut. Such a piece
needs 0.1 seconds of sound instead of 0.2. After a cut at the length limit there is always
such a piece, also when the cut falls at the very end and the piece starts empty. The first
sound in a piece without sound is still announced as "someone speaks", as it is today. An
automatic answer waits for that sign.

Rejected:

- Loading the model before the recording is reserved: a second start could slip in between.
- Moving `since_ms` too: it decides which call and which calendar event the recording belongs
  to, and the shell uses it as the recording's id.
- No lower limit after a cut: every 15-second cut followed by silence would send silence to
  the engine, which answers with invented words.
- A lower limit for all sounds: the 0.2 seconds were added on purpose against invented words.

Risks:

- The clock on the bar still counts from the press of the button, so after a slow start it
  shows a few seconds more than the saved length.
- A screenshot sent to the chat while the sources of a resumed meeting are still opening
  keeps the old clock. Its time is too late by at most the length of that opening. That
  window is short, so it is left.
- A breath or click of 0.1 to 0.2 seconds right after a cut now reaches the engine and could
  give an invented word. The filter for such lines stays as the second guard.
- After a cut at the very end, a microphone line can wait up to 0.6 seconds longer for the
  echo check, because the other side still counts as speaking.

Not in this task:

- A lone, quiet, short word after a pause is still dropped. That is the deliberate limit
  above, not a fault.
- The clock on the bar (see Risks).
- Recordings already saved keep their times.

No README or docs sentence changes: neither describes these times or the 15-second cut.

## Done when

| Outcome | Proven by | When |
|---|---|---|
| O1 Screenshot times, split times and the saved length count from the moment the sound sources are open, in a new and in a resumed meeting | tests of step 1 | pre-merge |
| O2 A short word right after the automatic 15-second cut reaches the speech engine, live and in Transcribe again | tests of step 2; both use the same splitter | pre-merge |
| O3 A lone click is still not sent to the speech engine, and silence after a cut adds nothing | tests of step 2 | pre-merge |

## Steps

1. **The clock starts when the sources are open** (`src/daemon/session/recording.rs`,
   `src/daemon/session.rs`, `src/daemon/session/command_tests.rs`)
   - Test hook first: a `#[cfg(test)]` field `open_hold:
     Mutex<Option<tokio::sync::oneshot::Receiver<()>>>` next to `pause_hold` in the `Daemon`
     struct and in its constructor. `record_start` takes it and awaits it in the `else` branch
     of `if self.capture`, before the `fail_open` check, the way `pause_hold` is used in the
     pause code.
   - Failing test, new meeting: set the hold, spawn `record.start`, wait until
     `recording.is_some()`, take `released = Instant::now()`, release, await the start. Then
     `recording.started >= released`. Today it is earlier.
   - The same failing test for a resumed meeting: start, `finish_recording`, then start again
     with the hold. Again `recording.started >= released`. Today it is earlier.
   - Failing test, Stop during the open: with a slot reserved and the hold set, call
     `record.stop`, release, await the start and wait until `recording` is `None`.
     `last_elapsed` is exactly 0. Today it is a little more. Repeat it for a resumed meeting:
     `last_elapsed` is exactly the value from before the resume. Today it is a little more.
   - Fix in `record_start`: `let opened_at = Instant::now();` directly after
     `let (session, events) = opened;`, and `r.started = opened_at;` in the `Ok(id)` branch, in
     the `if let Some(r) = g.recording.as_mut()` block that is already there. Add a one-line
     comment: line times count from here too. Nothing else changes.
   → verify by `nix develop --command cargo test --lib daemon::session`
   Deps: none
   Traps: do not hold the lock of `open_hold` while waiting; take the receiver out in its own
   statement. Do not touch `since_ms` or `g.sound`. Pause cannot run before this point,
   because it needs `meeting_id`, so no paused time is lost. `active()` stops at zero when
   Stop came before the open ended. Tests that move `started` back do so after the start has
   returned and stay as they are. Compare moments, not durations: a time limit in a test
   fails on a busy machine. No meeting content or real names in tests.
   Skills: none

2. **The word after a cut is kept** (`src/speech/stt/transcription.rs`)
   - Failing tests first, next to `long_speech_is_cut_at_the_pause_before_the_limit`, with the
     same square-wave sound on the microphone channel:
     1. sound to 14.7 s, silence to 14.85 s, sound to 15.0 s, then 1 s of silence: two pieces,
        the second starts near 14.75 s. Today one.
     2. unbroken sound for 15.15 s, then 1 s of silence: two pieces, the second starts at
        15.0 s. Today one.
   - Guards that pass today and must keep passing: sound to 14.9 s, then silence: one piece.
     Unbroken sound for 15.0 s, 0.2 s of silence, a click of 0.05 s, then silence: one piece.
     In both, `finish()` adds nothing.
   - One more guard, for the sign that someone speaks: unbroken sound for 15.0 s, then
     `take_opened()` to clear the first sign. After 0.2 s of silence `take_opened()` is false
     for the channel; after the next sound it is true.
   - `OpenChunk` gets `continued: bool`, false by default. `close` asks for `SHORTEST` samples
     of sound when it is set (0.1 s, the constant exists) and for `MIN_SOUND_SAMPLES`
     otherwise. The check of the piece's length stays.
   - `BatchChunks::push`: when `chunk.quiet >= QUIET_CLOSE`, close the piece as today. In the
     other case (the length limit) always split at `quiet_cut`, also when that is the end and
     the rest is empty, mark the rest as `continued` and keep the channel in `Speaking`.
     When a `continued` piece with `sound == 0` gets its first sounding sample, set
     `opened[channel]`, before `add` counts the sample.
     `OpenChunk::from_samples` is only used here, so it can set the mark.
   → verify by `nix develop --command cargo test --lib speech::stt::transcription`
   Deps: none
   Traps: `a_click_in_silence_is_not_sent_but_speech_is`,
   `batch_splits_long_speech_and_closes_on_quiet` and
   `open_system_end_is_withheld_while_system_text_is_in_flight` stay green and unchanged. Do
   not set `opened` at the cut itself: it announces that someone speaks, and with only
   silence after it nothing would take that back. Do not leave it out for the first sound
   after the cut either: an automatic answer could then start while the other side talks.
   `chunk.sound -= next.sound` must stay before the first piece closes. The splitter is also
   used by `retranscribe_run`; it needs no change.
   Skills: none

3. **Final checks** → verify by the commands under Tests; fill in Evidence; then the diff
   review.
   Deps: 1, 2
   Traps: no artificial load on p620. Output longer than about 4 KB is cut, so filter it.
   Skills: second-opinion (only its reviewer contract)

## Post-merge

1. The owner updates the flake and switches, which restarts the daemon.
2. The owner records a short test right after the restart with the local speech engine: say a
   word, take a screenshot at once, stop. The screenshot's time fits the line's time.

## Tests

- `nix develop --command cargo test --workspace --no-fail-fast`: no failures.
- `nix develop --command cargo clippy --workspace --all-targets -- -D warnings`: no warnings.
- `nix develop --command cargo fmt --all -- --check`: no differences.
- CI on the pull request, including the shell suite: green. No shell file changes.

## Rollback

Revert the merge commit. The format of stored data does not change. Meetings recorded in
between keep their correct times.

## Deviations

- The branch holds #208 and #209 before they are on `main`, so that all three are tested together.
- Step 1: the tests end a recording with `record.stop` and wait for the notes too, because a resume is
  refused until those are done. The existing wait helper is split in two (`stop_and_settle`,
  `settle`).

## Evidence

- 1: aa42bbe
- 1 red: `cargo test --lib the_sources, without the new start time` → "new: the clock started 10.28 ms before the sources were open"; a stop during the open: left 0.0113, right 0.0. The resumed meeting failed in the same way (10.16 ms; 0.0203 instead of 0.0102)
- 2: 3b6aaf5
- 2 red: `cargo test --lib speech::stt::transcription, old behaviour` → 34 passed, 2 failed: left (1, 0), right (2, 0) in both new tests
- 3: `the full suite (all workspace tests, doc tests, clippy, fmt)` → on aa42bbe: library 1097 passed, 0 failed, 6 ignored; every other part exit 0
- O1: `cargo test --lib the_sources` → passed
- O2: `cargo test --lib speech::stt::transcription` → 36 passed, 0 failed
- O3: `cargo test --lib speech::stt::transcription` → 36 passed, 0 failed

Not proven here: the effect with a real model load, a real microphone and a real speech engine.

## Review triage

- codex-diff r1: not obtained (Codex is out of quota; the owner said to continue without it)
- Check agent, step 1: 2 findings about the tests, both fixed (aa42bbe)
- Check agent, step 2: 0 findings
- claude-diff r1: 3 findings
- claude-diff r1 F1 a click just after a cut inside a pause can leave the sign "someone speaks" on, so a waiting automatic question is dropped after 20 s => rejected: a lone click could do that before too, and the plan chose to announce the first sound because a real speaker would otherwise be missed
- claude-diff r1 F2 the clock test does not check that the second round resumes the meeting => fixed (794c3b7)
- claude-diff r1 F3 the announcement has no test for a cut inside a pause => rejected: both ways reach the same condition, and the tested one covers it
