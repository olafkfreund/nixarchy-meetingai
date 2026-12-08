---
status: approved
issue: 130
intent: intent/2026-12-08-130-premeeting-brief.md
---

# Spec: a short brief before a calendar meeting

## Design

### When the brief fires (daemon)

- **The setting `brief_minutes`:**
  - default 5;
  - 0 turns the brief off;
  - range 0–10, because the calendar lookup only sees events 10 minutes
    ahead (`WINDOW_MS`, `src/daemon/calendar.rs:16`).
  - It is set like `catch_up_minutes` (`src/core/models/settings.rs`).
  - The Home Manager option is `settings.briefMinutes`
    (`nix/hm-module.nix`, beside `catchUpMinutes`).
- **The calendar poll** (`calendar_refresh`, `src/daemon/session.rs`
  around line 1807; every 5 minutes, and on a call change) already picks
  the linked event that is on now or starts within 10 minutes. When that
  event has not started yet, the daemon schedules a one-shot timer for
  `start - brief_minutes`:
  - if that moment has already passed, it fires now;
  - a newer poll replaces the timer;
  - the timer does nothing if the event has changed or its brief has
    already been shown.
- **When the timer fires**, the brief is shown only if:
  - the calendar is on and `brief_minutes > 0`;
  - nothing is recording;
  - this event (`calendar_id` + `event_id` + start) has not had a brief
    yet (kept in memory; a daemon restart may show it again).
- **The event `brief.ready`** has the start time only, with no title or
  names.

### What the brief holds (`brief.get`)

- **The command `brief.get`** takes no arguments and is owner-only: it is
  not in the `agent` or `mcp` allowlists.
- **It returns the held calendar event:**
  `{ title, start, attendees, series, last }`, or `{ event: null }` when
  there is none. In the reply:
  - **`series`** is `{ id, name }` when the event's `recurring_id`
    matches a series (`items::series_by_recurrence`) and the event is not
    `ambiguous`; otherwise it is null.
  - **`last`** is the existing `last_time.get` reply for that series:
    the previous meeting's title, time and recap (cut to 3,000
    characters), and the open items. It is null without a series.
  - **Local-only meetings:** if that meeting's privacy is local-only or
    cannot be decided (`meeting_privacy != Some(false)`), `last.recap`
    is empty. Its open items stay, as the Last time drawer shows them
    today.
- **No description, and no provider:** the event description is not
  read, and nothing is sent to a provider.

### Notification (`shell/Service.qml`)

- On `brief.ready`, a `notify-send` with the action **Open brief** says
  "A meeting starts at HH:MM". It names no title and no people, since it
  can appear on a shared screen.
- **Open brief** opens the overlay in the full view with the brief
  (`summon` with `{"view":"brief"}`).

### The brief in the overlay (the Last time drawer)

- **Opening the brief:**
  - `Overlay.qml` gets `briefOpen`: set by `{"view":"brief"}`, cleared
    when recording starts or when the brief is closed;
  - while it is set, `brief.get` fills a `brief` property, and
    `lastTime` comes from `brief.last`;
  - `ItemsPanel` shows when `panel || briefOpen`, with the drawer open.
- **The top of the drawer** gets a brief header with:
  - the title and start time;
  - "With: …" (the attendees; "No attendees listed" if none);
  - for a one-off or a new series: "No earlier meeting in this series";
  - **×** to close the brief.
- **Below the header:** the existing drawer content (last meeting, recap,
  open items) is unchanged.
- **The items list below the drawer** shows only in team mode, as today.

### Not changed

- Recording, the series link at start, and the calendar's title naming.
- `calendar.json` (it keeps no attendees).

## Alternatives rejected

- **A separate brief card:** the owner chose to reuse the Last time
  drawer.
- **Briefs only for known series:** the owner chose every linked event;
  one-offs still show who is coming.
- **The calendar description:** left out; it is long and often holds
  dial-in numbers and passcodes.
- **A longer lookup window to allow a larger `brief_minutes`:** more
  `gog` calls for little gain. The limit is 10, the window already
  fetched.
- **Names or the title in the notification:** a notification can show on
  a shared screen.

## Risks

- **Late briefs:**
  - with `brief_minutes` near 10, a poll may first see the event later
    than that, and the brief then fires at once;
  - with the calendar off or `gog` logged out, there is no brief.
- **A daemon restart** can show a brief twice for the same event.
- **A wrong series:** a recurrence that matches no series gives
  attendees only; an ambiguous event has no series.
- **Notification text:** the start time is all it reveals.
- **Hosts:** p620 only; the nixos_config change is only the lock bump.

## Verification

- **Rust tests:**
  - **The setting:** `brief_minutes` defaults to 5, clamps to 0–10, and
    0 means off.
  - **Scheduling** (a pure function of event, now, minutes and the last
    briefed key):
    - fires at `start - minutes`;
    - fires now when past that point;
    - never for a started event, or with minutes 0;
    - never twice for the same key.
  - **`brief.ready`** is emitted once and carries only the start time.
    It is not emitted while recording.
  - **`brief.get`:**
    - no event gives `{event: null}`;
    - a one-off gives attendees and `series: null`;
    - a recurring event that matches a series gives `last` with recap
      and open items;
    - a local-only last meeting gives an empty recap;
    - agent and mcp origins are refused.
- **Shell (fake daemon):**
  - `brief.ready` sends one `notify-send` with **Open brief** and no
    title or names;
  - choosing it opens the brief;
  - the drawer shows the title, time and attendees;
  - "No earlier meeting" for a one-off;
  - the last recap and open items for a series;
  - **×** closes it;
  - starting to record clears it.
- **Nix:** the option `settings.briefMinutes` evaluates, and
  `docs-match` passes.
- **After deploy on p620**, the owner checks a real calendar meeting:
  - the notification about 5 minutes ahead;
  - the brief's content for a recurring standup and for a one-off.
