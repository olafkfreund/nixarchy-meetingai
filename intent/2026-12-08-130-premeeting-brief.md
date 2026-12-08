---
status: draft
issue: 130
author: olafkfreund
---

# Intent: a short brief before a calendar meeting

## Problem

When a meeting is about to start, the user goes in cold:
- who is invited;
- what was said and decided last time;
- which action items are still open.

The app already knows most of this, but only shows it once a meeting is
recording and a series is set:
- the calendar lookup (`src/daemon/calendar.rs`) finds the event with a
  Meet, Teams or Zoom link from 10 minutes before it starts, and reads its
  attendees once per event;
- a recurring invite is matched to its series (`series_by_recurrence`);
- `last_time.get` gives the previous meeting's recap and the series' open
  items, shown in the overlay's **Last time** drawer.

Nothing brings this together before the call, when it is most useful.

## Proposed outcome

A few minutes before a linked calendar meeting starts:
- a notification says the meeting is coming up, with **Open brief**;
- the brief (in the overlay) shows:
  - the event's title and start time;
  - who is attending;
  - for a meeting in a known series: when it last met, a short summary of
    those notes, and the open action items;
  - for a one-off or a new series: the attendees only, and says there is
    no earlier meeting.
- Starting to record from the brief records that meeting as usual; the
  brief does not change how recording or series linking works.

The brief only reads what the app has already stored. It sends nothing to
any provider.

## Affected users and systems

- Daemon: the calendar poll (`src/daemon/session.rs`, around the
  `calendar::pick` loop), a new read command for the brief.
- Shell: `Service.qml` (notification), the overlay (a brief view, or the
  existing Last time drawer reused).
- p620 only; nothing in nixos_config apart from the lock bump.

## Constraints

- **Privacy:**
  - event titles and attendee names are never logged (as today);
  - nothing in the brief goes to a model or another service;
  - a series whose meetings are local-only interviews shows no recap text;
  - agents and MCP cannot read the brief.
- **Screen sharing:** a notification can appear on a shared screen, so
  its text says only that a meeting is coming up, not names or notes.
- Calendar stays optional: with the calendar off or `gog` logged out,
  nothing happens and nothing fails.
- One brief per event, not repeated on every poll.
- Public repo: no meeting content in tests, docs or commits.

## Open questions

1. **When:** the calendar lookup reaches 10 minutes ahead today. Is a
   notification at about 5 minutes before the start right, or do you want
   it configurable (`settings.briefMinutes`, 0 = off)?
2. **Where:** a new brief view in the overlay, or reuse the **Last time**
   drawer with an attendees line added?
3. **Which events:** every linked event (attendees only for one-offs), or
   only events that belong to a known series?
4. **Calendar description:** the issue mentions it. Include the event's
   description (agenda) in the brief, or leave it out (it can be long and
   may hold dial-in details)?
