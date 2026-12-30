---
status: approved
issue: 242
intent: intent/2026-12-28-242-retry-unsaved-lines.md
---

# Spec: a transcript line that fails to save is saved later

## Design

**A queue of unsaved lines in `Inner`.** Each entry holds the line's id, meeting id, who, speaker, full text and times,
all fixed when the line was spoken. `push_transcript` works as today while the queue is empty. When saving fails, the
line goes into the queue. While the queue is not empty, new lines join its end and are not saved ahead of older ones.
So lines are stored in the order they were spoken, which the rolling notes rely on (they read on from the last row).

**Stored once.** The id is made before the first try and used in every try. `meeting_lines.id` is the primary key, so a
try that did work, though it reported an error, cannot add the line a second time: an id that is already there counts
as saved.

**When it tries again.**
- Every 5 seconds while the queue is not empty, by one background task that ends when the queue is empty.
- When a recording finishes, before its end is stored and its notes are requested.
- When the app quits, once, after the recording has finished.

A try saves from the front and stops at the first failure. It holds the session lock, so it waits at most 100 ms for a
busy database instead of the usual 5 seconds. Recording and live answers go on between tries.

**The right meeting, or none.** An entry keeps its own meeting id, so a meeting started later does not matter.
- The meeting no longer exists: its entries are dropped. The foreign key also refuses them.
- A delete removes the meeting's entries under the same lock.
- Transcribe again replaces a meeting's lines from kept audio: on success its entries are dropped, as the new lines
  cover them.
- Splitting a meeting moves lines by time. It does not run while that meeting has unsaved lines, and is offered again
  later as after any failed split.

**What the user sees.**
- `transcript.final` gets a field `unsaved`. An unsaved line shows a small "Not saved yet" mark and has no Correct,
  Bookmark or Ask, as a line without an id today. A new event `transcript.saved` with the ids removes the mark.
- The text for a shortened line says "the complete original is saved" only for a saved line. Otherwise it says "the
  complete original is not saved yet", and changes when it is.
- One error when the queue starts to fill, and one message when it is empty again. No error for each line.
- When a meeting ends with unsaved lines, an error on that meeting says how many are not in the notes. The background
  task goes on trying; the notes are not written again by themselves.
- When the app quits with unsaved lines, a desktop notification says how many are lost. The daemon sends it, because
  the overlay can already be gone. It holds the number only, no meeting text or title. The log gets the number too.

**Bound.** At most 2,000 lines and 8 MB of text. Beyond that new lines are not kept, are counted as lost, and the
number is in the messages above.

**Voice check.** A line saved late is not checked for whose voice it was. It keeps the label it had when spoken.

## Alternatives rejected

- **Writing unsaved lines to another file.** It would put meeting text outside the encrypted database, and the same full
  disk would usually refuse it.
- **Trying again only when the next line comes.** The last lines of a meeting would never be tried again.
- **Trying with every new line.** With a locked database each try can hold the session for up to 5 seconds.
- **Keeping the whole meeting in memory and saving it at the end.** A crash would lose everything, where today it loses
  nothing that was saved.

## Risks

- **Lines lost by a wrong drop.** Entries are dropped only when the meeting is gone or was replaced; both are tested.
- **A crash or power cut while lines are unsaved** still loses them. They are in memory only.
- **A lock held too long.** Bounded by the 100 ms wait; a queue that has grown long is saved in parts of 200 lines.
- **An older overlay with a new daemon,** or the other way round, during an update: the new field and event are ignored,
  and the line shows as it does today.

Both of the owner's machines are affected in the same way. No change to the database format.

## Verification

All with the daemon tests. A SQLite trigger refuses new rows in `meeting_lines` while it exists, as other tests do.

- O1: refuse one line, allow saving, run the retry: the full text is stored, also for a line over 32,000 bytes.
- O2: refuse lines, start another meeting, allow saving: each line is stored once, in the first meeting, in order and
  with its times. A second test stores the row and still reports an error: one row after the retry.
- O3: refuse lines, delete the meeting, allow saving: no meeting and no line. The same for Transcribe again: only the
  new lines.
- O4: the events for a refused line: `unsaved` is set, no text says "is saved", then `transcript.saved`. In the
  overlay, `smoke.sh` checks the mark, the missing buttons, and both after the event.
- O5: finish with saving refused: the meeting's error has the count. Quit with saving refused: the notification has the
  count and no text, and quitting does not take longer than one more try.
- O6: refuse ten lines: one error. Allow saving: one message.
- The bound: 2,001 refused lines keep 2,000 and count one as lost.
