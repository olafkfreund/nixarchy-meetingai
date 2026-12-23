---
status: draft
issue: 199
author: olafkfreund
---

# Intent: slow work never holds up Stop or replaces a newer session

## Problem

A code review found two ways in which slow work gets in the user's way. Both were
re-read on `438bd2d`; neither has been reproduced yet.

**A finished job replaces what the user moved on to**

"Transcribe again" replaces the lines of a meeting and then writes its notes, which can
take minutes. Whether that meeting is open is checked before the notes are written, not
after. If the user presses New or opens another meeting or chat in between, the old
meeting is loaded over it when the notes finish. A running answer stops, and attached
sources, a waiting screenshot, and the chosen series and candidate are lost. If that
candidate was local-only, the session stops being local-only.

**A slow command holds up the next one**

The daemon runs the commands of one connection in order, except those on a list of slow
ones. These wait on something outside the daemon but are not on the list:

- series suggestions and accepting a series: a calendar lookup, up to 30 seconds, again
  on every try while it fails;
- a screenshot of a region: until the user has picked one, without a limit;
- saving a Gmail draft, and provider status;
- catch up, ask about the last minutes, and recipes: up to 60 seconds of screenshot
  delay, when a screenshot is taken with each question.

The overlay and its Library share one connection, so Stop or Cancel pressed there waits
until the slow command is done, and the recording runs on. The bar has its own
connection. The calendar refresh before an automatic start, also in the review, is
already fixed.

## Proposed outcome

- **O1.** When "Transcribe again" finishes after the user has moved to another session, that session stays as it is: its answer, sources, screenshot, series, candidate and local-only state are unchanged.
- **O2.** When "Transcribe again" finishes and the user is still in that meeting, the new lines are shown, and an answer that is running, attached sources and a waiting screenshot are kept.
- **O3.** Stop, Pause and Cancel take effect while any of the slow commands listed above is still running on the same connection.
- **O4.** A screenshot that finishes after the user cleared it, or after the session changed, is dropped.
- **O5.** A question sent right after a screenshot was requested on the same connection still includes that screenshot, as today.

## Affected users and systems

Everyone who uses the overlay or the Library, on every host. The daemon
(`src/daemon/server.rs`, `src/daemon/session.rs`); the shell only if a reply that now
arrives later needs handling.

## Constraints

- Quick commands on one connection stay in order.
- Local-only never becomes weaker, and a paused recording still refuses a screenshot.
- Two slow commands at once must not write the same thing twice, such as a series.
- No change to the socket protocol or the database, and no new dependency.
- Each fix starts with a test that fails on today's code.
- No artificial load on p620, and no meeting content in tests, issues or commits.

## Out of scope

Edits made during "Transcribe again" that are then overwritten (C-4), the old transcript
in a reopened chat (D-3), the split of `session.rs`, and the other remaining findings.

## Open questions

1. O2 goes further than the review, which only covers moving to another session. Today
   the reload also stops an answer and drops attachments when the user stays in the
   meeting. Recommended: include it, because it is the same few lines.
2. Catch up, ask about the last minutes, recipes and accepting a series were not in the
   review either, but have the same cause. Recommended: include them.
