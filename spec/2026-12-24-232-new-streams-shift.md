---
status: approved
issue: 232
intent: intent/2026-12-24-232-new-streams-shift.md
---

# Spec: with excluded apps, a new sound does not make the other side late

## Design

All in `src/audio/capture/system_audio.rs`.

1. **The mix gets its own thread.** Today one thread watches the streams, starts recorders and mixes. The watcher
   keeps the first two; a second thread mixes every 20 ms. Starting a recorder or asking the audio server
   no longer holds it up. The shared state already has a lock that is not held while a recorder starts.
2. **Mixed audio is handed on under that lock.** One thread did both jobs until now, so nothing could be mixed after a
   pause or the fallback had begun. With two threads the lock has to guarantee that. The order is always shared
   state, then queue; the pause flag the queue reads needs no lock.
3. **A new stream joins the mix before its recorder has settled.** Its queue is entered first, without a recorder, and
   the recorder is added when the 200 ms are over. Otherwise what it recorded meanwhile is older than the 100 ms
   the mix allows, and the start of each new sound is dropped. Today it is kept.
   - It ended before its recorder settled: the entry is removed.
   - It cannot be recorded: fallback, as today.
   - Pause during the start: the pause takes the entry, and the late recorder is ended, as today.
4. An end of either thread counts as the end of system audio, and both are joined at the close.

## Alternatives rejected

- One thread per new recorder, with the mix left in the watcher: the mix would still wait for the audio server, and
  each start would need its own clean-up.
- No waiting time for stream recorders: a recorder that cannot start would then be noticed later, and the fallback
  would come later.
- Letting the session correct the delay: changes the timing of every recording (intent, open question 2).

## Risks

- A deadlock or audio after a pause, if the lock order is broken. The existing pause and fallback tests cover it.
- Ending a stream's recorder still happens under the lock, as today. It takes a few milliseconds.
- While the first stream starts, the mix delivers silence where it delivered nothing. Both sound the same.

## Verification

- O1: a test adds three streams at once and measures the longest pause of the mix: under 400 ms, today over 600 ms.
- O2: a test runs that mix through a listening session; its backlog of system audio stays under 300 ms, today over 600 ms.
- Kept: a test that the first block of a new stream reaches the mix, and all existing tests of the capture.
