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
    ahead (`WINDOW_MS`, `src/daemon/calendar.rs:16`);
  - it is set like `catch_up_minutes` (`src/core/models/settings.rs`),
    and validated for Nix in `nix_settings::valid`;
  - the Home Manager option is `settings.briefMinutes`
    (`nix/hm-module.nix`, beside `catchUpMinutes`).
- **The brief candidate is picked on its own**, not from the event the
  calendar keeps for naming a recording. That event can still be the
  meeting that is ending, while the next one starts between two polls.
  - From the same fetched list, each successful calendar poll takes the
    earliest event with a call link that has not started yet.
  - Its attendees are read once for that event (keyed by calendar and
    event id).
  - It becomes the pending brief, and a timer is set for
    `start - brief_minutes` (now, if that moment has passed).
  - A successful poll replaces the pending brief and its timer. A failed
    poll (no `gog`, logged out) leaves them as they are. Turning the
    calendar off drops them.
- **When the timer fires**, the brief is shown only if all of these still
  hold:
  - the calendar is on and `brief_minutes > 0`;
  - nothing is recording;
  - the pending brief is still this event;
  - the event has not started;
  - the event has not had a brief yet.

  The check is made under the daemon's lock, so a recording that starts
  meanwhile wins. Events already briefed are remembered in memory until
  their start passes, so a daemon restart may show one again.
- **The event `brief.ready`** carries the start time and an opaque `key`
  for that brief: a hash of the calendar id, event id and start time. It
  never carries the title or any names.

### What the brief holds (`brief.get`)

- **`brief.get { key }` is owner-only:** it is not in the `agent` or
  `mcp` allowlists.
- **The reply** is `{ event, series, last }`:
  - **`event`** is `{ key, title, start, attendees }`. It is null when
    the key is not the pending brief, for example after the event changed
    or once it has started.
  - **`series`** is `{ id, name }` when the event's `recurring_id`
    matches a series (`items::series_by_recurrence`) and the event is not
    `ambiguous`; otherwise it is null.
  - **`last`** is the previous meeting in that series, with its title,
    time and recap (cut to 3,000 characters), plus the series' open
    items, as `last_time.get` gives them. It is null without a series.
    Unlike `last_time.get`, it does not leave out the session's own
    meeting: the meeting that has just ended is the one the brief needs.
  - **Local-only meetings:** if that meeting's privacy is local-only or
    cannot be decided (`meeting_privacy != Some(false)`), `last.recap`
    is empty. Its open items stay.
- **No description, and no provider:** the event description is not
  read, and nothing is sent to a provider.

### Notification (`shell/Service.qml`)

- On `brief.ready`, a `notify-send` with the action **Open brief** says
  "A meeting starts at HH:MM". It names no title and no people, since it
  can appear on a shared screen.
- **Open brief** opens the overlay in the full view with the brief
  (`summon` with `{"view":"brief","key":…}`).
- **A late click shows nothing out of date:**
  - while recording, the brief view is not opened;
  - a key that is no longer the pending brief opens the overlay with
    "This meeting has changed" instead of the old event.

### The brief in the overlay (the Last time drawer)

- **Opening the brief:**
  - `Overlay.qml` gets `briefOpen`: set by `{"view":"brief"}`, cleared
    when recording starts or when the brief is closed;
  - while it is set, `brief.get` fills a `brief` property, and
    `lastTime` comes from `brief.last`;
  - a late reply to an earlier Last time request never replaces the
    brief's (privacy-filtered) one;
  - the brief takes the panel above NOW in every mode (team,
    interviewer, other) while it is open, with the drawer open; closing
    it gives the panel back.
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
  - **The candidate:** back-to-back meetings A then B: a poll while A
    is on still gives B as the candidate, so B gets its brief.
  - **Scheduling** (a pure function of event, now, minutes and the
    briefed keys):
    - fires at `start - minutes`;
    - fires now when past that point;
    - never for a started event, or with minutes 0;
    - never twice for the same key, including after A, then B, then A
      again.
  - **An armed timer** shows nothing after a newer poll replaced it,
    after the calendar is turned off, once recording has started, or
    once the event has started.
  - **`brief.ready`** is emitted once and carries only the start time.
    It is not emitted while recording.
  - **`brief.get`:**
    - no pending brief, or a stale key, gives `{event: null}`;
    - a one-off gives attendees and `series: null`;
    - a recurring event that matches a series gives `last` with recap
      and open items;
    - a local-only last meeting, or one whose privacy cannot be decided,
      gives an empty recap;
    - the meeting that just ended (still the session's) is the last
      meeting;
    - the full reply shape is checked;
    - agent and mcp origins are refused.
- **Shell (fake daemon):**
  - `brief.ready` sends one `notify-send` with **Open brief** and no
    title or names;
  - choosing it opens the brief; choosing it while recording, or for a
    stale key, does not show an old event;
  - the drawer shows the title, time and attendees;
  - "No earlier meeting" for a one-off;
  - the last recap and open items for a series;
  - **×** closes it;
  - starting to record clears it;
  - the drawer is visible with a usable height in team, interviewer and
    other modes;
  - a late Last time reply does not replace the brief's recap.
- **Nix:** the option `settings.briefMinutes` evaluates, and
  `docs-match` passes.
- **After deploy on p620**, the owner checks a real calendar meeting:
  - the notification about 5 minutes ahead;
  - the brief's content for a recurring standup and for a one-off.
