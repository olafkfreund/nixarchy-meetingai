---
status: approved
issue: 251
author: olafkfreund
---

# Intent: a dropped speech connection does not end the recording

## Problem

With Deepgram, or an own streaming speech service, the recording depends on one connection. When it drops, even for a
moment, the app shows an error and ends the recording. Until someone notices and starts again, nothing is recorded:
no transcript, no kept audio, and no live answers. With audio not kept (the default), that speech cannot be recovered.

Audio already on its way to the service when the connection drops is lost too.

Local Parakeet and the services that get audio in pieces do not have this problem in the same way: they go on after an
error, and end the recording only after about a minute of errors.

Found by reading `LiveEvent::Failed` in `src/daemon/session/live.rs`, `recording_task` in
`src/daemon/session/recording.rs` and `socket_task` in `src/speech/stt/transcription.rs`, not from a report. How often
it happens on the owner's calls is not known.

## Proposed outcome

- **O1.** When the connection drops during a recording, the recording goes on, and speech recognition continues by itself once the service can be reached again.
- **O2.** What is said during a short drop is in the transcript afterwards, in order and with the right times.
- **O3.** If some speech could not be recognised, the user is told from when to when, and the app never suggests that the transcript is complete.
- **O4.** While the connection is away the user sees one message, not one for every attempt, and one when it is back.
- **O5.** An error that trying again cannot fix, such as a refused key or no credit, is not tried again and again, and the user sees the reason.
- **O6.** Stop, pause, a change of meeting and quitting work as usual while the connection is away, and none of them hangs.

## Affected users and systems

- Everyone who records with Deepgram or an own streaming service. Local Parakeet is not affected.
- Daemon: the speech client in `src/speech/stt/` and the recording loop in `src/daemon/session/`.
- Overlay: possibly a sign that recognition is paused. No change to the stored data is expected.

## Constraints

- Audio from a pause is never sent, also not after a reconnect.
- Audio that waits stays in memory, with a fixed limit, and is never written to disk because of this.
- It goes only to the service the user chose, never to another one.
- Speaker numbers start again with each connection. Two people must not become one because of that.
- Sending audio again may cost credit twice and may give a line twice. Lines must not be stored twice.
- The microphone never waits for the network.
- Tests use a fake service and invented text, and no real key.

## Open questions

All four recommendations were approved on 2026-12-28.

1. **How long may audio wait for the connection?** Recommended: up to 5 minutes, about 40 MB of memory at most. After that the
   oldest audio is dropped and reported as a gap. The recording itself goes on until the user stops it.
2. **What if the service refuses the key or the credit is gone during a recording?** Recommended: go on recording when audio
   is kept, because it can be transcribed again later. End the recording, as today, when audio is not kept, because then
   nothing would come of it.
3. **What if the first connection fails, at the start of a recording?** Recommended: treat a network problem like a drop, so
   the recording starts anyway. A refused key ends it at once, as today.
4. **Switch to local Parakeet while the service is away?** Recommended: no. It does not know every language, Norwegian for
   example, and mixing two engines in one transcript is a separate question.
