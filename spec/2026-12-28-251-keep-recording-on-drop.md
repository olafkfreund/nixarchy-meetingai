---
status: approved
issue: 251
intent: intent/2026-12-28-251-keep-recording-on-drop.md
---

# Spec: a dropped speech connection does not end the recording

## Design

Today the first `LiveEvent::Failed` ends the recording. In future it ends only that connection. The recording loop keeps
the microphone open, keeps the audio that has no text yet, and opens a new connection.

### 1. After a drop: live goes on at once, the missed part follows as a file

- When the new connection opens, it gets the audio of that moment. Live text and live answers are current again at once.
- The missed part goes to the same service through its address for files, in pieces of at most 15 seconds. The app does this
  already in "transcribe again" (`BatchChunks` and `transcribe_chunk`).
- Its lines are then added at the time they were spoken.

The obvious other way is to send the waiting audio over the new connection. Deepgram takes live audio at no more than
1.25 times normal speed
(https://developers.deepgram.com/docs/recovering-from-connection-errors-and-timeouts-when-live-streaming-audio), so after a
drop of 5 minutes the live text would lag for 20 minutes.

### 2. What counts as missed

- The speech client also reports up to which second each side (you, the others) has final text, silence included. Today an empty
  result is thrown away without that information.
- The recording loop keeps the audio from that point on, as 16-bit samples: at most 5 minutes, about 20 MB. Normally that is a
  few seconds.
- After a drop, each side is missing from its own point up to the start of the new connection. Audio that already has final text
  is silenced in the pieces, so no line comes twice.
- Beyond 5 minutes the oldest audio is dropped and becomes a gap. Pieces that wait for an answer count towards the limit.

### 3. Times and speakers

- A new connection counts from zero. The loop adds the place in the recording where that connection began.
- A new connection also numbers speakers from zero. Its numbers continue after the highest one used in this meeting, so two people never
  share a number. The other way round, one person gets a new number after a drop, and a name given before has to be given again.
- Lines from files have no speaker number. They show as "them", as after "transcribe again".

### 4. Trying again

- Waits of 1, 2, 4, 8 and then 15 seconds, for as long as the recording runs. The wait starts again at 1 second only after a
  connection has worked for 30 seconds, so a service that hangs up each time is not flooded.
- **Final errors** are not tried again: HTTP 400, 401, 402, 403 and 404 on connecting, a missing key, a wrong address, and close code
  1008 (the audio cannot be read). Everything else is tried again, 429 (too many requests) included.
- After a final error the recording goes on if audio is kept, and the message says to use "transcribe again" later. If audio is not
  kept, the recording ends, as today.
- At the start of a recording a network error counts as a drop. A final error ends the recording at once, as today.
- **A dead connection must be noticed.** When the network vanishes without a goodbye, nothing reports an error for minutes. So
  the client also sends a WebSocket ping every 3 seconds, and 10 seconds without any sign from the service is a drop.

### 5. Stop, pause and quitting

- **Stop while the connection is away:** no new live connection. The missed part is sent as files at once, within the limits for
  the end of a recording that exist today (at most 2 minutes, 30 seconds without progress, 1 minute when quitting, 15 seconds when
  the next recording waits). What is not done by then is a gap. The same goes for a connection that fails while finishing.
- **Pause:** nothing from a pause is captured, so nothing from it waits. A new connection may open during a pause and gets no audio.
- **Next meeting:** late lines go to the meeting of their own recording, never to the one that is open now.

### 6. What the user sees

- One message when the connection drops: "Speech recognition lost its connection. Recording goes on, trying again." One when it is
  back. In between, a sign in the overlay's header, from a new field `speech_away` in the state.
- For each gap: "No transcript from 12:40 to 13:55: the speech service could not be reached." It is shown as a notice, as lost
  speech is today, and it is not stored with the meeting.
- A late line is put in its place by time, not at the end. The event `transcript.final` gets a field `late` for this.
- Late lines start no automatic answer and no voice command, because the moment has passed. Watch rules still see them.

### Scope

Deepgram and own streaming services. An own service without a working address for files gets the new connection, and the missed
part becomes a gap. Local Parakeet and the services that get audio in pieces are unchanged.

## Alternatives rejected

- **Send the waiting audio over the new connection:** see 1.
- **A second live connection for the missed part:** keeps speaker numbers, but it is no faster than 1.25 times either, and is more to go
  wrong.
- **Only reconnect, and report the drop as a gap:** much smaller, but loses speech although the audio is there. It fails O2.
- **Write waiting audio to disk:** ruled out by the intent.
- **Store gaps with the meeting,** so that notes know of them: useful, but it changes the stored data. Not in this task.

## Risks

- **Speech twice or missing around the drop.** The cut is where the service last gave final text. A word on that edge can be cut or
  come twice. Tests use a fake service that stops at chosen points.
- **The error list is partly a guess.** Deepgram does not document which status its live address returns for no credit, or what
  happens to an open connection when the credit runs out. If it hangs up without a reason, the app tries again every 15 seconds
  and the sign stays on.
- **Ping:** an own service that breaks the WebSocket standard and never answers a ping would be cut off every 10 seconds
  while it is silent. The gap notices would show it.
- **Cost:** the missed part, and up to a few seconds before it, may be billed twice.
- **Notes** made during a drop miss the late lines. The final notes are written after the missed part is done.
- The recording loop is code where several things happen at the same time, so the plan is `heavy`.

## Verification

With a fake service on this machine and invented text; no real key and no real call.

- O1: a daemon test cuts the connection in the middle of a recording; the recording runs on and later lines arrive. Also when the
  first connection fails, and when the service goes silent without closing.
- O2: numbered blocks of sound before, during and after the drop; each is stored exactly once, in order, with its time, for both sides.
  An overlay test shows a late line in its place.
- O3: a drop longer than the limit, and a file address that fails: the gap named is the gap in the lines.
- O4: ten failed attempts give one message, and one when it is back.
- O5: each final error is tried once; with kept audio the recording goes on, without it ends.
- O6: stop, pause, quit and the start of the next meeting during a drop, each within its time limit; no sound from the pause reaches the
  service, neither live nor as a file.
- Not covered by tests: the real Deepgram service. After the merge, one short call of the owner with the network switched off for
  a minute.
