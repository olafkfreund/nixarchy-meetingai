---
status: approved
issue: 212
author: olafkfreund
---

# Intent: one meeting does not hold up another, edits are not lost, and failed lookups are tried again

## Problem

A code review found eight faults in the background service (the daemon). All were read again
on `9b03267` (main plus issue 207); none has been reproduced yet.

**One meeting holds up another**

- While notes are written for one meeting, **Export now** of an older, finished meeting is
  refused with "The notes are being written". That is not true for that meeting. With a slow
  local model this can last minutes.
- Deleting a candidate is refused for the same wrong reason.

**Transcribe again loses work**

- While a meeting is transcribed again, a corrected line is accepted and shown. Then the new
  transcript replaces it and the correction is gone, without a word. An edit of the notes is
  accepted too and then replaced; only Undo brings it back.
- When the keep time of the audio runs out during the run, the hourly clean-up deletes the
  audio that is being read. The run stops with a raw file error and cannot be tried again.

**One failed check counts as the answer**

- The app asks `gog` (the Google command-line tool) once an hour whether Gmail is signed in. If
  the network is down at that moment, for example just after login, **Draft in Gmail** is
  missing for an hour.
- The names and addresses of an event's attendees are asked for once. If that one lookup fails
  or is slow, the brief, the notes and the follow-up mail go without them as long as the same
  event is held.
- After one slow or failed check of the screen lock, the panel can go on saying that automatic
  screenshots are paused because the screen is locked, while they are being taken. This is a
  wrong privacy indicator.

**Action items can disappear**

- In a team meeting, a piece of the notes is saved first and its action items after it, one by
  one. If saving stops in between (a full disk, a crash), those items are never extracted
  again and nothing says so. This is very rare.

## Proposed outcome

- **O1.** Export now works for a meeting whose own notes are not being written, whatever other meetings are doing.
- **O2.** A candidate can be deleted while notes are written for another meeting, and is still refused while the interview's own notes are being written.
- **O3.** While a meeting is being transcribed again, a change to its transcript or notes that would be lost is refused with the reason.
- **O4.** Kept audio is not deleted because of its age while it is being transcribed.
- **O5.** When the Gmail check fails, it is tried again at the next calendar check, about 5 minutes later, instead of after an hour.
- **O6.** When the lookup of an event's attendees fails, it is tried again at the next calendar check.
- **O7.** The "screen is locked" pause goes away at the next check that finds the screen unlocked.
- **O8.** A piece of the notes and its action items are saved together or not at all.

## Affected users and systems

Everyone who exports, transcribes again or takes notes on every host; O2 for interviews, O5 and
O6 with the calendar or Gmail on, O7 with automatic screenshots. Only the daemon
(`src/daemon/`) and the notes code (`src/ai/recap.rs`) change.

## Constraints

- A meeting whose own notes are being written is never exported half done, except during
  Regenerate, which keeps the last saved notes, as today.
- An interview's data is never deleted while something still writes to it.
- Turning **Keep meeting audio** off still deletes all kept audio at once.
- No screenshot of a locked screen, and no picture when the lock state is unknown.
- No change to the socket protocol, the database structure or the dependencies.
- Each fix starts with a test that fails on today's code. No artificial load on p620.

## Open questions

All answered with the safest choice; the owner asked not to be asked.

1. Someone who has Gmail drafts on but never signed in to Gmail gets a check about every 5
   minutes instead of every hour. **Decided: accept.** It is one short, read-only call.
2. When a correction is refused, the text field has already closed and the typed text is gone.
   **Decided: not here.** The user sees the reason. Keeping the text needs a change in the
   shell.
3. Deleting a screenshot also waits for the notes of other meetings. **Decided: leave it.** It
   only finishes later, nothing is refused, and an existing test requires the wait.
