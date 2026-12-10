---
status: approved
issue: 112
author: olafkfreund
supersedes: intent/2026-11-30-112-separate-same-app-calls.md
---

# Intent: split back-to-back meetings in one app at the calendar boundary

## Problem

Two meetings held one after the other in the same calling app (a Teams
call straight into the next Teams call) become one record:
- one transcript;
- one set of notes and items;
- one title.

The notes then mix two meetings, and the second meeting's attendees,
glossary and series are never linked.

The first #112 design waited for the meeting detector
(nixarchy-meeting-mode) to report a meeting identity. Checked on
2026-12-10, only Google Meet carries one: the code in its window title.
Teams, Zoom, Slack and Webex windows have no stable meeting identifier,
so that design cannot help in the apps where this happens. The
consumer-side work already merged (#118) stays.

## Proposed outcome

- **A new record at the boundary.** While one call continues in the same
  app, and one calendar event ends and the next one (which you have not
  declined) begins, the recording continues into a new meeting record:
  - the first meeting gets its notes and items as if it had been stopped;
  - the second is named, linked and given its glossary from its own event,
    as a recording started at that time would be.
- **Nothing is lost.** No audio is lost at the split. It is visible:
  - a notice says the meeting was split;
  - the first meeting shows in the Library as usual.
- **Same as today otherwise.** Without a calendar event, a single event,
  or an event that simply runs over with nothing after it, the record
  stays as one.
- **A brief reconnect or window replacement keeps the record,** as today.

## Affected users and systems

- **Daemon:** call state, recording lifecycle, calendar
  (`src/daemon/calendar.rs`, which reads the calendar through `gog`),
  notes and items generation, export.
- **Shell:** the notice, and the meeting view switching to the new
  record.
- The owner's real meetings on p620.

## Constraints

- **Never split** an interview, a local-only meeting, a recording started
  by hand with no call, or a call you chose to Keep against the calendar.
- **The calendar is read-only** through `gog`, as today. With the calendar
  off, nothing changes.
- **No meeting content in the public repo:** no event titles, attendee
  names or quotes in logs, tests or docs; synthetic data only.
- **Never make real recordings to test it.** Use synthetic audio and fake
  calendar JSON.

## Open questions

1. **Where exactly to split** when the first meeting runs over into the
   second's start time:
   - at the next event's start;
   - at the first quiet moment after it;
   - or only once the first event's attendees have left (not observable)?
2. **Split only when the next event is a call in the same app** (its
   location or link matches, e.g. a Teams link), or for any next event?
3. **Should the split be offered** ("New meeting started: split?") rather
   than automatic? Or automatic, with an Undo that merges the two records
   back?
