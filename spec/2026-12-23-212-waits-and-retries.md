---
status: approved
issue: 212
intent: intent/2026-12-23-212-waits-and-retries.md
---

# Spec: one meeting does not hold up another, edits are not lost, and failed lookups are tried again

Code was read on `9b03267` (main plus issue 207). Everything here comes from reading; the plan
starts each step with a failing test. Issues 208 and 209 will be on `main` first. Their plans
do not change the functions named here.

## Design

### S1. Export and delete look at their own meeting (O1, O2)

One lock, `Daemon.notes`, is held while a model writes notes for any meeting. Export and
candidate delete try to take it and refuse when they cannot. But the daemon also keeps a list of
which meeting has a notes job: `artifacts` (final notes and Regenerate) and `rolling` (notes
during the meeting). A job is entered there before it waits for the lock and leaves the list
when it ends. So the list answers the real question.

- **Export** (`meetings.export` in `dispatch.rs`) no longer takes the lock. It is refused, with
  today's text, when this meeting
  - has a job for its final notes, or
  - has no such job and either has a rolling job or is just being stopped
    (`finishing_meeting`). The last case is new: it closes the short gap between Stop and the
    job for the final notes.
  Regenerate stays allowed, as today.
- **Candidate delete** (`candidate_delete_in` in `interview.rs`) no longer takes the lock. It
  already calls `check_meeting_delete`, which refuses for a meeting that is being stopped or has
  any notes job. Session delete works this way today, without the lock.
- Both still use the `exporting` lock, so two exports, or an export and a delete, never overlap.

Who else takes the `notes` lock was checked: the rolling notes, the final notes, the split of a
back-to-back recording and the deletion of a screenshot. The first three run only while their
meeting is in the list. Each new part of a split enters the list under the same lock that
creates it. The deletion of a screenshot holds `exporting` while it changes files; if the
interview is deleted before that, it answers "Screenshot not found."

### S2. Edits are refused while they would be lost (O3)

The daemon knows which meetings are being transcribed again (`retranscribing`). Regenerate,
delete, resume and a second run are already refused with "This meeting is being transcribed
again."

- `notes_change` (`library.rs`), which serves both `notes.edit` and `notes.restore`, refuses in
  the same way.
- `transcript_edit` (`notes.rs`) looks up the line's meeting first and refuses before it writes,
  but only until the new transcript is stored. After that the meeting is still in
  `retranscribing` while its notes are written, but it also has a job in `artifacts`. Both change
  under one lock, so a correction is accepted again exactly when it can no longer be lost.

### S3. The clean-up leaves audio in use alone (O4)

`sweep_audio` (`recording.rs`) keeps a list of meetings it must not touch. The meetings in
`retranscribing` join it. The next hourly clean-up after the run deletes the audio. An entry
also goes away when the run crashes, so audio is never kept for good by this.

### S4. A failed Gmail check is repeated soon (O5)

`calendar_lookup` (`calls.rs`) waits an hour between checks. It waits an hour only when the last
answer was "ready", otherwise 240 seconds. The calendar check runs every 300 seconds, so the
next one always repeats a failed Gmail check. This covers a timeout, an error and an account
reported as not valid alike.

### S5. Empty attendee lists are asked for again (O6)

An event with no names and no addresses can mean "nobody else" or "the lookup failed". Both are
now treated as not known:

- `carry` (`calendar.rs`) copies the held lists only when one of them is not empty.
- `calendar_lookup` does the same when it reuses the lists for the brief.

A recording that already started without names is not repaired; later starts and the brief are.

### S6. The lock pause ends when the screen is unlocked (O7)

`auto_poll_lock` (`autoshots.rs`) runs every second but removes the pause only when its own
reading changes. The capture code sets the same pause after its own failed check, which the poll
never notices. The poll now removes a "locked" pause whenever it reads "unlocked". Setting the
pause, and the counter that throws away captures in progress, stay tied to a change.

### S7. Notes piece and action items in one save (O8)

The last database step of `chunk_pending` (`recap.rs`) runs in one transaction: all of it is
saved or none. After a failure the next pass asks for the whole piece again.

## Alternatives rejected

- **Let go of the `notes` lock during model calls.** It keeps the order between rolling notes,
  final notes and splits. Changing that is a much larger risk for the same result.
- **Keep Gmail "ready" when a check gives no answer.** It misses the case where `gog` answers
  that the account is not valid, and an existing test expects "not ready" when `gog` cannot run.
- **Remember "lookup failed" apart from "no attendees".** Cleaner, but it needs a new field
  through every place that builds an event, to save one short call every 5 minutes.
- **Refuse corrections during the whole of Transcribe again.** It would also block them while
  only the notes are rewritten, which works today and loses nothing.
- **Clear the lock pause by raising the counter on every poll.** That would throw away every
  capture in progress.

## Accepted limits

- An export pressed during a recording shows the meeting as it was at that moment. If the
  recording is split into parts right afterwards, the exported file still holds the whole. With
  automatic export on, the final notes write it again.
- An event that really has no other attendees is looked up again at each calendar check, twice
  when it is also the event of the brief. A `gog` that hangs can delay that check by 15 seconds
  each time, and by 30 for the Gmail check.
- A poll that read "unlocked" just before the screen locks can remove a pause that a capture has
  just set. The next poll, a second later, sets it again. Each capture makes its own lock check,
  so no locked screen is stored.
- Expired audio can stay up to an hour after the run ends.

## Risks

- **S1 is the only heavy part.** It removes a lock in front of a deletion of private data. If a
  writer were missing from the list, it could write after the delete. The four users of the lock
  were checked (above); the review of the diff checks them again on the final code.
- Local-only, the socket protocol, the database structure and the dependencies do not change.

## Verification

Each test must fail before its fix, unless it is named a guard (a test that passes before and
after).

- O1: with the `notes` lock held, export of a finished meeting gives a path. With the lock free,
  it is refused for its own rolling job and while the meeting is being stopped. Guards: refused
  for its own final job, allowed during Regenerate.
- O2: with the lock held, a candidate without a notes job is deleted. Guard: refused with one.
- O3: with recognition held, `transcript.edit`, `notes.edit` and `notes.restore` are refused and
  the line is unchanged. Guard: a correction is accepted while only the notes are being written.
- O4: with recognition held and the keep time over, the clean-up leaves the audio; after the run
  it deletes it.
- O5: a failed check 301 seconds ago is repeated. Guard: a successful one is not.
- O6: a failed lookup is repeated at the next refresh, for the held event and for the brief. The
  brief is tested with a second event, because one event alone is both.
- O7: a failed lock check in a capture, then a poll that reads "unlocked": no pause.
- O8: the save of an item fails: no notes piece is stored, and the next pass stores both.
- All: the full suite, clippy, fmt and `smoke.sh`.
