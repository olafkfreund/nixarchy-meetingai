---
status: approved
issue: 232
author: olafkfreund
---

# Intent: with excluded apps, a new sound does not make the other side late

## Problem

With excluded apps, each playing app is recorded by its own recorder. When a new sound starts, the thread that
mixes the apps also starts the new recorder and waits about 200 ms for it. Meanwhile it delivers nothing. After
250 ms without system audio the session fills in silence, and the audio that waited then comes after it. The
other side stays late from then on, until system audio is quiet long enough for the backlog to run out.

Measured on `e5c2f51` with the fake recorder of the tests, and with made-up audio in the session:

| New sounds at once | Longest pause of system audio | Other side late afterwards |
|---|---|---|
| 0 | 20 ms | no |
| 1 | 227 ms | no, but only 23 ms are left |
| 2 | 430 ms | 420 ms, for the rest of the test |
| 3 | 632 ms | 620 ms, for the rest of the test |

Later pauses of the same length add nothing: the longest pause so far decides. On a busy machine one new sound
can be enough. Lines of the other side get times that are too late, and can stand after an answer that was
spoken later. Without excluded apps nothing of this happens.

## Proposed outcome

- **O1.** With excluded apps, system audio keeps flowing while recorders for new sounds start, also for several at once.
- **O2.** After new sounds start, the other side's audio is still level with the microphone.

## Affected users and systems

Everyone who records with excluded apps, on every host. The capture code
(`src/audio/capture/system_audio.rs`).

## Constraints

- An excluded app is never recorded, also not for a moment.
- The fallback to whole-output capture, its notice, pause and resume, and a change of output work as today.
- Pausing never waits for the audio server.
- No change to the socket protocol, the settings or the database, and no new dependency.
- The fix starts with a test that fails on today's code. No artificial load on p620.

## Open questions

1. The start of a new sound, up to about the first 200 ms, can still be cut, as today. Proposed: leave that out.
2. The session could also correct a delay from any other cause. Proposed: leave that out, because it changes the
   timing of every recording, not only of those with excluded apps.
