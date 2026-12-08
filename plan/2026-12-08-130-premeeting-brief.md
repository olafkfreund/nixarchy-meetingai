---
status: draft
issue: 130
spec: spec/2026-12-08-130-premeeting-brief.md
tiers:
  1: "standard — a new numeric setting through Rust, the HM module, the generated docs and the settings fixture; existing settings tests"
  2: "heavy — an owner-only command that returns attendee names and meeting notes, with the local-only recap rule and a timer; red runs required"
  3: "standard — a notification with an action, the brief view in the overlay, fake-daemon and desktop smoke cases"
  4: "light — one README paragraph, docs-match check"
reviewers:
  - codex      # plan reviewer (manager is Claude): read-only second-opinion on this draft
  - codex-diff # diff reviewer: Claude implements every step; a fresh Codex review gets only the plan, the diff and the contract
files:
  - plan/2026-12-08-130-premeeting-brief.md
  - src/core/models/settings.rs
  - src/daemon/session.rs
  - src/daemon/protocol.rs
  - nix/hm-module.nix
  - tests/fixtures/nix-settings.json
  - flake.nix
  - shell/Client.qml
  - shell/Service.qml
  - shell/Overlay.qml
  - shell/ItemsPanel.qml
  - shell/tests/fake-daemon.py
  - shell/tests/harness-desktop.qml
  - shell/tests/smoke.sh
  - README.md
dependencies: []
---

# Plan: a short brief before a calendar meeting

All steps stay with the manager (sequential; each builds on the last), so
`coders:` is empty.

## Approved decisions (from the spec)

- **Setting `brief_minutes`:** default 5, 0 = off, range 0–10 (the
  calendar lookup sees 10 minutes ahead, `calendar.rs:16`). Home Manager
  option `settings.briefMinutes`, beside `catchUpMinutes`.
- **Firing:** each calendar poll (`calendar_refresh`, every 5 minutes and
  on a call change) that holds a linked event not yet started schedules a
  one-shot timer for `start - brief_minutes`; now if already past. A newer
  poll replaces the timer. When it fires: calendar on, minutes > 0, not
  recording, and this event (`calendar_id` + `event_id` + start) not
  briefed yet (in memory). Then the event `brief.ready { start }`: no
  title, no names.
- **`brief.get`** (no arguments, owner-only, in neither allowlist) returns
  `{ event: { title, start, attendees }, series, last }`, or
  `{ event: null }`. `series` is `{id, name}` from
  `items::series_by_recurrence(recurring_id)` when the event is not
  `ambiguous`; `last` is the `last_time` reply for that series (null
  without one). If the last meeting's privacy is not `Some(false)`, its
  recap is emptied; open items stay. No description, no provider.
- **Notification** (`Service.qml`): `notify-send` "A meeting starts at
  HH:MM" with the action **Open brief**, which summons the overlay with
  `{"view":"brief"}`.
- **Overlay:** `briefOpen` (set by the view, cleared when recording
  starts or by **×**). While set, `brief.get` fills `brief`, `lastTime`
  is `brief.last`, `ItemsPanel` shows when `panel || briefOpen` with the
  drawer open. The drawer's top gets the title and start time, "With: …"
  ("No attendees listed"), "No earlier meeting in this series" when
  `last` is null or has no meeting, and **×**. The items list below the
  drawer stays team-only.
- **Not changed:** recording, the series link at start, calendar naming,
  `calendar.json`.

## Plan-level decisions (the review should check them)

- **The due time is a pure function** `brief_delay(event, now, minutes,
  briefed) -> Option<i64>` (milliseconds to wait; `None` = no brief): the
  tests drive it without a timer.
- **Inner gets `briefed: Option<String>`** (the last briefed key) and
  `brief_timer: Option<JoinHandle<()>>` (aborted and replaced by each
  poll). The timer task re-checks everything under the lock when it
  wakes (event still held and the same key, not recording, setting still
  > 0), then sets `briefed` and emits, so a late poll or a start of
  recording during the wait wins.
- **`brief.get` reads under one lock** (`notes_summary` pattern):
  `g.calendar`, the series lookup, `last_time` data and `meeting_privacy`.
  `last_time` is split so its body takes `&Inner` (`last_time_in`),
  reused by `last_time.get`.
- **The overlay's `lastTime` source:** `loadLastTime()` uses the brief's
  `last` while `briefOpen`, else today's series path.
- **The shell test** uses the desktop harness (it already has the
  notify-send stub that records arguments and returns a chosen action):
  the fake gets `test.brief_ready` (casts `brief.ready`) and a `brief.get`
  reply switchable between a series and a one-off.

## Steps

1. Setting.
   - `src/core/models/settings.rs`: `brief_minutes: u32` beside
     `catch_up_minutes` (struct ~227, default 5 ~286, key `BRIEF_MINUTES`
     ~318, load with clamp 0–10 ~427, save ~513, the test fixture ~684).
   - `src/daemon/session.rs:147`: add `"brief_minutes"` to
     `NUMERIC_SETTINGS` (array length +1).
   - `nix/hm-module.nix`: `brief_minutes = briefMinutes;` (~57) and
     `briefMinutes = nullable (lib.types.ints.between 0 10) "Minutes
     before a calendar meeting with a call link that a brief is offered
     (default 5; 0 turns it off)."` (~301).
   - `tests/fixtures/nix-settings.json` and the full test config in
     `flake.nix` (`hm-settings-file`), if it sets every option: add
     `brief_minutes`.
   - README's generated options block: `nix build .#docs` and paste
     between the markers.
   → verify by `timeout 900 nix develop -c cargo test --lib settings`,
   a new test `brief_minutes_is_a_numeric_setting_from_0_to_10` (clamp,
   default, `settings.get` number), and
   `timeout 900 nix build .#checks.x86_64-linux.docs-match
   .#checks.x86_64-linux.hm-settings-file`.
   Traps: `git stash` is denied (red runs edit with sed and revert);
   re-read after `cargo fmt` before scripted edits.

2. Daemon.
   - `src/daemon/session.rs`:
     - `fn brief_delay` (free function) and its unit tests: due at
       `start - minutes`; now when past; `None` when started, minutes 0,
       or already briefed.
     - `Inner`: `briefed`, `brief_timer`.
     - In `calendar_refresh` after `g.calendar` is set (~1877): abort the
       old timer; if `brief_delay` gives a delay, spawn the timer task.
     - `fn brief_get(&self)`: under one lock as decided.
     - `last_time` → `last_time_in(&Inner, series)`.
     - `dispatch`: `"brief.get" => self.brief_get()`.
   → verify by `timeout 900 nix develop -c cargo test --lib brief` with:
     - `brief_delay` cases;
     - `brief.ready` once with only `start` (and no title or names in
       the event), none while recording, none twice for the same key
       (drive the timer with `minutes` so the delay is 0);
     - `brief.get`: no event; a one-off (attendees, `series: null`,
       `last: null`); a recurring event matched to a series (last
       meeting, recap, open items); a local-only last meeting (empty
       recap, items kept);
     - agent and mcp origins refused with "not allowed for agents".
   Red runs: drop the local-only recap rule → that test fails; drop the
   `briefed` check → the "not twice" test fails.
   Traps: never log titles or names (`tracing` fields: counts only);
   test meetings use generic text (public repo); tests that start a
   recording must set any stub provider after `record.start`.

3. Shell.
   - `shell/Client.qml`: `signal briefReady(var start)`; the
     `brief.ready` case.
   - `shell/Service.qml`: on `briefReady`, the existing `notifier`
     component with one action `brief` / "Open brief" and the text "A
     meeting starts at HH:MM"; the action summons
     `{"view":"brief"}`.
   - `shell/Overlay.qml`: `p.view === "brief"` sets `briefOpen`, full
     view, no Library; `brief` property loaded by `brief.get`;
     `loadLastTime()` as decided; `briefOpen` cleared on recording start
     and by the header's **×**; `ItemsPanel` visible on
     `panel || briefOpen`, `lastOpen` true while the brief is open.
   - `shell/ItemsPanel.qml`: `property var brief: null`; a header above
     the drawer (title · time, "With: …", the no-earlier line, **×** →
     `signal briefClosed`); the "Last time" toggle and drawer show for a
     brief even without `lastTime.meeting`; the items list stays team-only.
   - `shell/tests/fake-daemon.py` (desktop mode): `test.brief_ready`,
     `test.brief_kind` (`series` | `oneoff`), `brief.get`.
   - `shell/tests/harness-desktop.qml` and `smoke.sh`: the notification
     args have "Open brief" and no title or attendee; the chosen action
     opens the brief; the header shows title, time and attendees; one-off
     shows the no-earlier line; series shows recap and open items; **×**
     closes; a recording start clears it.
   → verify by `nix develop .#shell -c bash shell/tests/smoke.sh`, then
   `lint.sh`, then `keys.sh`, each on its own.
   Traps: shell probes only through the suites (`headless.sh`); no
   `/tmp/nm.*` wildcards.

4. `README.md`: a **Before a meeting** paragraph (in "During a meeting"
   or just before it): the notification, **Open brief**, what the brief
   shows, `settings.briefMinutes` and 0 to turn it off.
   → verify by `timeout 900 nix build .#checks.x86_64-linux.docs-match`.

## Post-merge

1. nixos_config worktree from origin/main, `nix flake update
   nixarchy-meetingai`, PR, merge when green; `~/.config/nixos` clean on
   main, `git pull --ff-only`; announce on the agent bus; deploy p620;
   restart the shell. Restart the daemon only when no recording is on.
2. The owner checks a real calendar meeting: the notification about
   5 minutes ahead, and the brief for a recurring standup and a one-off.

## Tests

- `timeout 900 nix develop -c cargo test --lib` → all pass.
- `nix develop -c cargo clippy --all-targets -- -D warnings` → clean.
- `smoke.sh`, `lint.sh`, `keys.sh` each on its own → pass.
- `nix build .#checks.x86_64-linux.docs-match` and
  `.#checks.x86_64-linux.hm-settings-file` → build.
- CI green.

## Rollback

Revert the merge and bump the lock back. `brief_minutes` stays in the
settings table unused.

## Deviations

None yet.

## Evidence

## Review triage
