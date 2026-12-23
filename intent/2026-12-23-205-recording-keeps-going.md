---
status: approved
issue: 205
author: olafkfreund
---

# Intent: a recording keeps going, keeps both sides, and shows its real state

## Problem

A code review found six ways in which a recording ends, loses audio or misleads the user
without good reason. All were re-read on `3a8f124`; none has been reproduced yet.

**It ends by itself**

- The microphone queue holds about 2 seconds. While system audio is being opened, nobody
  empties it. On a slow or busy machine the open takes longer, the queue overflows, and
  the recording ends with "Audio capture lost data". This can happen at the start, and
  when system audio is switched on during a meeting.
- Speech errors end a recording when they go on for 60 seconds. The time is counted from
  the first error to the latest, also when nobody spoke in between. So two failed
  utterances a minute apart are enough.

**It records the wrong thing**

- With excluded apps, capture can fall back to recording the whole output. From then on it
  does not notice when the user switches to another output, such as a headset. The old one
  stays open and silent, so the other side is missing for the rest of the meeting. A change
  of output during a pause can be missed in the same way.
- A chosen microphone that gives no sound within half a second is replaced by the default
  one. Only the log says so.
- `record.tap`, a diagnostic command that writes audio to a file, is accepted while a
  recording is still starting. If the start fails, the tap stays open and writes the next
  recording's audio.

**It looks as if it is running**

- When a recording fails to start, the last state sent to the bar and the overlay can say
  that it is running. Stop then answers "Not recording", and automatic recording and the
  offer to take notes can be skipped until something else changes the state.

## Proposed outcome

- **O1.** A slow start of system audio never ends a recording, at the start or during a meeting. If microphone audio was lost meanwhile, the user gets a notice.
- **O2.** Separate speech errors with silence between them do not end a recording. Errors that keep coming while people speak still do.
- **O3.** After the fallback to whole-output capture, a change of output is followed, also when it happens during a pause.
- **O4.** When the chosen microphone is replaced by the default one, the user gets a notice.
- **O5.** After a failed start, every shell shows that nothing is recording.
- **O6.** A tap never outlives the recording it was started for, and is refused until audio capture has opened.

## Affected users and systems

Everyone who records, on every host; O3 only with excluded apps. The capture code
(`src/audio/capture/`), the listening session (`src/speech/session/listen.rs`), the speech
client (`src/speech/stt/transcription.rs`) and the daemon
(`src/daemon/session/recording.rs`).

## Constraints

- A real loss of microphone audio outside the opening of system audio still ends the recording, as today.
- A paused recording captures nothing.
- An output that the user named stays in use; only the default output is followed.
- Local-only never becomes weaker, and excluded apps are not recorded by a change made here.
- No change to the socket protocol or the database schema, and no new dependency.
- Each fix starts with a test that fails on today's code. No artificial load on p620.

## Open questions

1. F-5 is left out: with excluded apps, a new sound stream can make the other side's lines
   appear a fraction of a second late. Proposed: a separate task, because the fix changes
   how the two sides are aligned and needs measurements on real audio.
