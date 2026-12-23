---
status: approved
issue: 205
intent: intent/2026-12-23-205-recording-keeps-going.md
---

# Spec: a recording keeps going, keeps both sides, and shows its real state

Code was read on `3a8f124`. Everything here comes from reading; the plan starts each step
with a failing test.

## Design

### S1. Opening system audio cannot end the recording (O1)

The microphone queue holds 2 seconds (`src/audio/capture/microphone.rs`,
`system_audio.rs` `launch`). `ListenSession::pump` (`src/speech/session/listen.rs`) ends
the recording as soon as the queue has ever dropped a sample. Nothing empties the queue
while `SystemAudio::start` runs, which can take several `pactl` calls of up to 2 seconds.

- **More room:** the microphone queue holds 30 seconds instead of 2 (about 2 MB). The
  system audio queue keeps its 2 seconds. An open takes less than that even when every
  `pactl` call times out, so normally nothing is lost.
- **At the start:** the queue is emptied when both sources are open, as today. The recording
  begins at that moment, so what came before is not part of it: it does not count as lost
  and gives no notice.
- **During a meeting:** the audio that waited is kept and transcribed at its own time. A
  larger queue alone does not do that: `pump` takes at most 2 seconds at a time, and `feed`
  first fills a gap of more than 2 seconds with silence, so the late audio would come after
  the silence. So one new step sends the whole microphone backlog on before
  `feed` looks at the clock. It runs in the first `pump` after an open during a meeting, and
  whenever more than 2 seconds are waiting. The daemon brings the session up to date with
  any pause before that `pump`, so time from a pause cannot get in. The system side gets
  silence; system audio that did arrive meanwhile goes to the end of the stretch.
- **If audio is lost all the same** during such an open, silence takes its place, the user
  gets a notice and the recording goes on. Only what was dropped during the open is
  accepted. A loss just before or after it still ends the recording, as today.

### S2. Speech errors count only while people speak (O2)

`handle_chunk_result` (`src/speech/stt/transcription.rs`) keeps the first error since the
last success and ends the recording 60 seconds later. It will also keep the end of the last
failed piece of audio. A piece thrown away because more than 120 seconds are waiting
(`queue_chunks`) counts as failed audio too, at its place between the others: otherwise a
service that hangs could restart the count during a conversation. When the next failed piece
starts 10 seconds or more after the last failed or thrown-away audio before it, the count
starts again from this piece. Pieces are at most 15 seconds long and follow each
other directly while people speak, so a service that stays down during a conversation still
ends the recording after 60 seconds. Every lost piece still gives its own notice.

### S3. The fallback follows the default output (O3)

`MixCtx::tick` (`src/audio/capture/system_audio.rs`) asks for the output only when the
fallback recorder has died.

- After the fallback, `tick` also asks at each scheduled check. When the output has changed,
  it stops the old recorder, starts one on the new output, and sets the same `moved` and
  `swapped` marks as normal whole-output capture, so the user is told and the two sides are
  aligned again.
- While paused, it asks at the same interval and only remembers the new output. Resume
  already opens the remembered one.
- The change is made under the recording's pause lock, as normal whole-output capture does.
  So a pause or a stop cannot finish while a new recorder is starting, and nothing is
  started during a pause.
- The existing query returns the output the user named, if any, so a named one stays.

### S4. A replaced microphone is announced (O4)

`Microphone::start` knows when `open_with_fallback` had to use the default source. For a
microphone the user chose, it keeps that fact, and `ListenSession::start` adds a notice that
names the chosen microphone and says the default one is used. The automatic choice of the
echo-cancel source stays silent, as today. The waiting time does not change.

### S5. A failed start sends the real state (O5)

`RecordingSlot::drop` (`src/daemon/session/recording.rs`) clears the reservation; it will
also send the state, under the same lock. This covers every early return. The state sent
just before it, which still says "recording", goes.

### S6. A tap needs an open recording (O6)

`record_tap` accepts a tap as soon as the slot is reserved. It will also need
`g.meeting_id`, which is set only when capture has opened and the meeting exists, and
cleared when the recording finishes. Until then it answers that the recording is still
starting. A tap can then not exist when a start fails.

## Alternatives rejected

- **S1, only ignore the loss:** the recording goes on, but seconds of the user's own speech
  are missing.
- **S1, open system audio on another thread while the microphone is read:** the best result,
  but the session would need a third state between off and on, and pausing depends on both
  sources being registered under one lock.
- **S2, need four failures in a row:** four single errors spread over an hour would then end
  the recording.
- **S2, wait before the second try:** useful against a short outage, but not needed for O2.
- **S3, start the new recorder before stopping the old one:** both would write to the same
  queue for a moment.
- **S5, let the shell ask for the state after an error:** three clients would need it.

## Accepted limits

- When speech is rare and the service is down, the recording goes on and each lost piece
  gives a notice.
- After the fallback, a change of output is noticed at the next scheduled check, not at once.
  What the other side says until then is missing.
- After the app has hung for more than 2 seconds, the other side's words from that stretch can
  be placed up to 2 seconds off, because the queue does not know when they were said.
- After a fallback, excluded apps are recorded too, also on the new output. The existing
  fallback notice says so.

## Risks

- **S1 and S3 change the capture path**, which can be proven only partly without real audio.
  The tests use the existing stubs for `parec` and `pactl`.
- **S1:** a daemon that hangs for 2 to 30 seconds for another reason no longer ends the
  recording. The new step keeps the microphone audio at its own time. System audio still
  overflows after 2 seconds and switches off with its usual notice.
- Local-only, the socket protocol, the database schema and the dependencies do not change.

## Verification

Each test must fail before its fix.

- O1: a stub that opens system audio slowly, at the start and during a meeting; check that
  the recording runs, that the waiting speech is kept at its own time (also when more than
  2 seconds waited), and that both sides are aligned. A
  loss during the open gives one notice; a later loss still ends the recording.
- O2: two failures with a silent minute between them; failures without a gap for 60 seconds;
  a success in between; failures on both channels; pieces thrown away
  from the queue between two failures.
- O3: with the `pactl` stub, change the output after a fallback, during a pause, and with a
  named output.
- O4: a chosen source that gives nothing, one that works, and the automatic echo-cancel one.
- O5: the last `state` event after each kind of failed start.
- O6: a tap during a start, after it, and after one that failed.
- All: the full suite, clippy, fmt, `smoke.sh` and `call-state.sh`. After the merge, the
  owner switches output during a real call.
