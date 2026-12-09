---
status: approved
issue: 130
spec: spec/2026-12-08-130-premeeting-brief.md
tiers:
  1: "standard — a new numeric setting through Rust, Nix validation, the HM module, the flake example, the fixture and the generated docs; existing settings tests"
  2: "heavy — an owner-only command that returns attendee names and meeting notes, the local-only recap rule, and a timer racing polls and recording; red runs required"
  3: "standard — a notification with an action, the brief view in the overlay in every mode, fake-daemon and desktop smoke cases"
  4: "light — one README paragraph, docs-match check plus diff review of the text"
reviewers:
  - codex      # plan reviewer (manager is Claude): read-only second-opinion on this draft
  - codex-diff # diff reviewer: Claude implements every step; a fresh Codex review gets only the plan, the diff and the contract
files:
  - plan/2026-12-08-130-premeeting-brief.md
  - src/core/models/settings.rs
  - src/daemon/nix_settings.rs
  - src/daemon/calendar.rs
  - src/daemon/session.rs
  - src/daemon/protocol.rs
  - src/db/repos/items.rs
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
  lookup sees 10 minutes ahead, `calendar.rs:16`); validated in
  `nix_settings::valid`; Home Manager option `settings.briefMinutes`.
- **The candidate is separate from the held event** (`g.calendar` can
  still be the meeting that is ending, `calendar.rs:209`): each
  successful poll takes, from the same fetched list, the earliest linked
  event not yet started; its attendees are read once per (calendar id,
  event id); it becomes the pending brief and a timer is set for
  `start - brief_minutes` (now if past). A successful poll replaces the
  pending brief and its timer; a failed poll leaves them; turning the
  calendar off drops them.
- **When the timer fires**, under the lock: calendar on, minutes > 0,
  not recording, the pending brief is still this key, `now < start`, and
  the key is not in the briefed set. Briefed keys are kept until their
  start passes (in memory).
- **`brief.ready { start, key }`**, key = hash of calendar id + event id
  + start; never a title or names.
- **`brief.get { key }`** (owner-only, in neither allowlist) →
  `{ event: { key, title, start, attendees } | null, series, last }`.
  `event` is null when the key is not the pending brief. `series` from
  `items::series_by_recurrence(recurring_id)` unless ambiguous. `last` is
  the last meeting of that series with no session cutoff (the meeting
  that just ended counts), its recap (3,000 characters) emptied when
  `meeting_privacy != Some(false)`, and the series' open items. No
  description, no provider.
- **Notification:** "A meeting starts at HH:MM" with **Open brief**,
  which summons `{"view":"brief","key":…}`. While recording the view is
  not opened; a stale key shows "This meeting has changed".
- **Overlay:** `briefOpen` (set by the view, cleared on recording start
  and by **×**); `brief` from `brief.get`; `lastTime` from `brief.last`,
  and a late Last time reply never replaces it; the brief takes the
  panel above NOW in every mode while open, drawer open; closing gives
  the panel back. The drawer's top: title · time, "With: …" ("No
  attendees listed"), "No earlier meeting in this series" when `last` is
  null or has no meeting, **×**. Items list stays team-only.
- **Not changed:** recording, the series link at start, calendar naming,
  `calendar.json`.

## Plan-level decisions (the review should check them)

- **`calendar::next_linked(json, now) -> Option<Event>`** (new, in
  `calendar.rs`): the earliest linked, titled event with `start > now`
  from the fetched list; reuses the same parsing as `pick`.
- **Inner gets** `brief: Option<Event>` (the pending brief, attendees
  filled), `brief_timer: Option<JoinHandle<()>>`, `briefed:
  HashMap<String, i64>` (key → start; pruned when start passes).
- **`fn brief_key(e: &Event) -> String`** (sha256 hex of calendar id,
  event id and start) and **`fn brief_delay(start, now, minutes,
  briefed: bool) -> Option<i64>`** (pure; unit-tested).
- **The timer task** captures the key, sleeps, then checks every
  condition under the lock and emits there; `now` is read after waking.
- **`last_time_in(g, series, cutoff: Option<&str>)`** replaces the body
  of `last_time`; `last_time.get` passes the session's meeting (as
  today), `brief.get` passes `None`.
- **Shell staleness:** `loadLastTime()` bumps `lastSeq`; every reply
  (Last time or brief) checks its own sequence before assigning.
- **Panel:** `Overlay.qml`'s `panel` becomes `root.team || root.iv ||
  root.briefOpen`; `ItemsPanel` shows the brief header and drawer when
  `brief` is set, in any mode, and hides the question bank and items
  while the brief is open.
- **Shell test:** the desktop harness (notify-send stub records the args
  and returns the chosen action). The fake reuses `test.cast` for
  `brief.ready`, and `brief.get` answers from `test.brief_kind`
  (`series` | `oneoff` | `stale`).
- **Logging:** new code logs no title, attendee or recap (counts and
  booleans only); checked by reviewing every `tracing::` line in the
  diff, recorded in Evidence.

## Steps

1. Setting.
   - `src/core/models/settings.rs`: `brief_minutes: u32` beside
     `catch_up_minutes` (struct ~227, default 5 ~286, key `BRIEF_MINUTES`
     ~318, load ~427 with the same `number` parse and a clamp to 0–10, so
     an unparsable or negative value gives the default, save ~513, the
     test fixture ~684).
   - `src/daemon/session.rs:147`: `"brief_minutes"` in `NUMERIC_SETTINGS`
     (length +1).
   - `src/daemon/nix_settings.rs:66`: `"brief_minutes" =>
     value.parse::<u32>().is_ok_and(|n| n <= 10)`.
   - `nix/hm-module.nix`: `brief_minutes = briefMinutes;` (~57) and the
     option `briefMinutes = nullable (lib.types.ints.between 0 10)
     "Minutes before a calendar meeting with a call link that a brief is
     offered (default 5; 0 turns it off)."` (~301).
   - `flake.nix` (~178, the `full` example): `briefMinutes = 3;`;
     `tests/fixtures/nix-settings.json`: `"brief_minutes": "3"` (the
     fixture's value format).
   - README's generated options block: `nix build .#docs`, paste between
     the markers.
   → verify by `timeout 900 nix develop -c cargo test --lib settings`
   with new tests: `brief_minutes` default 5, clamp to 10, `-1` and text
   give 5, `settings.get` returns a number; `nix_settings` rejects `11`
   and `-1` for `brief_minutes`; and
   `timeout 900 nix build .#checks.x86_64-linux.docs-match
   .#checks.x86_64-linux.hm-settings-file`.
   Traps: `git stash` is denied (red runs edit with sed and revert);
   re-read after `cargo fmt` before scripted edits.

2. Daemon.
   - `src/daemon/calendar.rs`: `next_linked`, with tests (back-to-back
     A 9:30–10:00 and B 10:00: at 9:56 `pick` gives A and `next_linked`
     gives B; nothing when every linked event has started).
   - `src/daemon/session.rs`:
     - `brief_key`, `brief_delay` and their tests;
     - `Inner`: `brief`, `brief_timer`, `briefed`;
     - `calendar_refresh` (~1827–1880): on a successful fetch, compute the
       candidate; when its key differs from the pending one, read its
       attendees (`fetch_raw` + `attendees`, keyed by calendar and event
       id); under the lock abort the old timer, store it, and spawn the
       timer task when `brief_delay` allows. On calendar off, clear all
       three. A failed fetch leaves them;
     - `brief_get(key)` under one lock;
     - `last_time_in` as decided; `last_time.get` unchanged in effect;
     - `dispatch`: `"brief.get"`.
   - `src/daemon/protocol.rs`: `BriefGet { key: String }`.
   - `src/db/repos/items.rs`: only if `latest_meeting` / `open_for_series`
     need an explicit `None` cutoff they already take `Option<&str>`
     (check; change nothing otherwise).
   → verify by `timeout 900 nix develop -c cargo test --lib brief` and
   `cargo test --lib calendar`, with tests:
     - `brief.ready` once, payload exactly `{start, key}`; none while
       recording; none twice for the same key; A → B → A gives A once;
     - an armed timer (minutes so the delay is short) emits nothing
       after a newer poll replaced the candidate, after `calendar_enabled`
       is turned off, after `record.start`, or once `now >= start`;
     - `brief.get`: no pending brief → `{event:null}`; stale key →
       `{event:null}`; a one-off → event with attendees, `series:null`,
       `last:null`; a recurring event with a matched series → `last` with
       recap and open items; the meeting that just ended (in
       `resume_meeting`) is the one returned; a known local-only last
       meeting and a `None` privacy → empty recap, items kept; ambiguous
       or unmatched recurrence → `series:null`; the full JSON shape;
     - agent and mcp origins refused with "not allowed for agents".
   Red runs: drop the local-only recap rule; drop the briefed check; let
   the timer emit without re-checking the pending key.
   Traps: never log titles, names or recap; test data generic (public
   repo); tests that start a recording set any stub provider after
   `record.start`; the timer test must not depend on `gog` (feed the
   fetched JSON through the same functions `calendar_refresh` uses, or
   split the post-fetch part into a function the test calls).

3. Shell.
   - `shell/Client.qml`: `signal briefReady(var start, string key)`; the
     `brief.ready` case.
   - `shell/Service.qml`: on `briefReady`, the existing `notifier` with
     one action `brief` / "Open brief" and the text "A meeting starts at
     HH:MM"; the action summons `{"view":"brief","key":key}`, unless
     recording.
   - `shell/Overlay.qml`: `p.view === "brief"` → if recording, ignore;
     else `briefOpen`, full view, no Library, `brief.get {key}`; a null
     event shows "This meeting has changed" in the brief header; `panel`
     as decided; `lastSeq` staleness in `loadLastTime()` and the brief
     reply; `briefOpen` cleared on recording start and by **×**;
     `lastOpen` true while the brief is open.
   - `shell/ItemsPanel.qml`: `property var brief: null`; the header above
     the drawer; the drawer shows for a brief even without
     `lastTime.meeting`; the question bank and items list hidden while
     the brief is open; `signal briefClosed`.
   - `shell/tests/fake-daemon.py` (desktop mode): `test.brief_kind`;
     `brief.get` replies for `series`, `oneoff`, `stale`; a delayed
     `last_time.get` reply with a distinctive recap.
   - `shell/tests/harness-desktop.qml` and `smoke.sh`:
     - notification args: "Open brief", the time, no title, no attendee;
     - the chosen action opens the brief; the header shows title, time,
       attendees ("No attendees listed" when empty);
     - one-off and a matched series with no history: "No earlier
       meeting"; series with history: recap and open items;
     - stale key: "This meeting has changed"; while recording the view
       does not open;
     - the drawer's visible height > 0 in team, interviewer and other
       modes (checked on visible items only), and the team items list
       hidden while the brief is open and back after **×**;
     - a delayed Last time reply does not replace the brief's recap;
     - **×** closes; `record.start` clears.
   → verify by `nix develop .#shell -c bash shell/tests/smoke.sh`, then
   `lint.sh`, then `keys.sh`, each on its own.
   Traps: shell probes only through the suites (`headless.sh`); no
   `/tmp/nm.*` wildcards.

4. `README.md`: a **Before a meeting** paragraph near "During a meeting":
   the notification, **Open brief**, what the brief shows, and
   `settings.briefMinutes` (0 turns it off).
   → verify by `timeout 900 nix build .#checks.x86_64-linux.docs-match`
   (options block) and a diff review of the paragraph against the spec.

## Post-merge

1. nixos_config worktree from origin/main, `nix flake update
   nixarchy-meetingai`, PR, merge when green; `~/.config/nixos` clean on
   main, `git pull --ff-only`; announce on the agent bus; deploy p620;
   restart the shell. Restart the daemon only after checking no
   recording is on.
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

- Step 1: `Settings::pairs` returns a fixed-size array; its length went
  from 46 to 47.
- Step 2: `calendar.rs` gets `event_of` (the event parsing `pick` did
  inline), shared by `pick` and `next_linked`; `pick`'s existing tests
  are unchanged and pass.
- Step 2: `src/db/repos/items.rs` is unchanged: `latest_meeting` and
  `open_for_series` already take an optional cutoff.
- Step 3: the fake reuses `test.cast` for `brief.ready` (as planned) and
  adds `test.brief_kind` and `test.series`; its `last_time.get` replies
  0.6 s late with a distinctive recap, for the late-reply case. The
  harness gets a visible-only text helper (`shownTexts`): `texts()`
  also collects hidden items. With a brief open, the drawer shows only
  when there is an earlier meeting (the team rule showed an empty one).
- Diff review: `calendar::carry` (shared with the naming lookup) now
  copies attendees only when the calendar id also matches; `settings.set`
  of `calendar_enabled` or `brief_minutes` re-arms or drops the pending
  brief; `next_linked` returns `Option<Option<Event>>` so an unreadable
  answer is told apart from an empty list.
- Step 4: the paragraph is its own `## Before a meeting` section, just
  before "During a meeting".

## Evidence

- 1: f984b36
- 1: `timeout 900 nix develop -c cargo test --lib -- brief_minutes settings` → 30 passed, 0 failed
- 1: `timeout 900 nix build .#checks.x86_64-linux.docs-match .#checks.x86_64-linux.hm-settings-file` → exit 0

- 2: e0f7a4d
- 2: `nix develop -c cargo test --lib brief` → 7 passed (incl. calendar `the_brief_candidate_is_the_next_meeting_even_while_one_is_ending`)
- 2: `nix develop -c cargo test --lib` → 718 passed, 0 failed
- 2: `nix develop -c cargo clippy --all-targets -- -D warnings` → finished, no warnings
- 2: `git diff origin/main -- src | grep '^+.*tracing::'` → one line, `event = "brief_ready"`, no title, names or recap
- 2 red: `cargo test --lib brief_get_returns` with the local-only recap rule disabled → FAILED
- 2 red: `cargo test --lib a_brief_is_offered_once` with the briefed check disabled in `set_brief` and `fire_brief` → FAILED
- 2 red: `cargo test --lib an_armed_brief_yields` with the recording check in `fire_brief` disabled → FAILED

- 3: e1f954c
- 3: `nix develop .#shell -c bash shell/tests/smoke.sh` → rc 0 (desktop: briefSeries, briefInterviewer, briefTeam, briefClosed, lateReplyIgnored, briefOneOff, briefNoHistory, briefStale, recordingClosesBrief, noBriefWhileRecording all true; two brief notifications with only "A meeting starts at HH:MM" and Open brief; brief.get asked for k1, k1, k2, k3, k4)
- 3: `nix develop .#shell -c bash shell/tests/lint.sh` → rc 0
- 3: `nix develop .#shell -c bash shell/tests/keys.sh` → rc 0
- 3 red: the desktop run with the Last time reply's sequence check removed → FAIL (desktop): lateReplyIgnored: want True, got False

- 4: 38b86ac
- 4: `timeout 900 nix build .#checks.x86_64-linux.docs-match` → exit 0
- 4: the README checker against `origin/main:README.md` → no paragraph missing, anchors ok, keys ok (11)
- 2: 4b28d9a (review fixes)
- 2: `nix develop -c cargo test --lib -- brief calendar` after the review fixes → 27 passed
- 2: `nix develop -c cargo test --lib` → 719 passed, 1 failed (`cli::tests::database_daemon_lock_is_exclusive_until_released`, known flaky, unrelated); alone 3/3 passed
- 2: `nix develop -c cargo clippy --all-targets -- -D warnings` → finished
- 2 red: `cargo test --lib a_replaced_brief` with `fire_brief`'s pending-key check removed → FAILED
- 2 red: `cargo test --lib brief_get_returns` with the recap hidden only for `Some(true)` → FAILED (undecided privacy)
- 2 red: `cargo test --lib the_lead_time` with the settings.set re-arm disabled → FAILED
- 3: `smoke.sh`, `lint.sh`, `keys.sh` each on its own after the review fixes → rc 0, rc 0, rc 0
- 3 red: the desktop run with `openBrief` setting `lastOpen` again → FAIL (desktop): briefClosed: want True, got False

## Review triage

- codex r1: 9 findings
- codex r1 F1 [blocker] a back-to-back meeting can miss its brief: the held event is still the ending meeting while the next one starts between polls => fixed (spec and plan revised: the candidate is the earliest linked event not yet started, separate from the held event; back-to-back test)
- codex r1 F2 [blocker] last_time's session cutoff leaves out the meeting that just ended => fixed (plan revised: last_time_in with an explicit cutoff; brief.get passes none; test)
- codex r1 F3 [blocker] timer replacement and invalidation were underspecified (newer poll, failed fetch, calendar off, late wake) => fixed (spec and plan revised: successful polls replace, failed polls keep, calendar off drops; every condition re-checked under the lock on waking; armed-timer tests)
- codex r1 F4 [blocker] a late notification click can show another event or open during recording => fixed (spec and plan revised: an opaque key in brief.ready and brief.get; stale key shows "This meeting has changed"; no view while recording; tests)
- codex r1 F5 [blocker] a late Last time reply can overwrite the brief's privacy-filtered recap => fixed (plan revised: lastSeq staleness on every reply; delayed-reply test)
- codex r1 F6 remembering one key allows a repeat after A, B, A; attendees keyed by event id only => fixed (plan revised: briefed set until start; attendees keyed by calendar and event id; A-B-A test)
- codex r1 F7 the drawer can be hidden or mis-sized outside team mode => fixed (spec and plan revised: the brief takes the panel in every mode; visible-height checks in three modes)
- codex r1 F8 Nix validation and the fixture check were missing or conditional; negative input undefined => fixed (plan revised: nix_settings::valid, the flake example and fixture required, -1 and text give the default)
- codex r1 F9 the reply shape differed between spec and plan => fixed (spec and plan revised: {event:{key,title,start,attendees}|null, series, last}; full-shape test)
- codex-diff r1: 9 findings
- codex-diff r1 F1 [blocker] a replaced brief stayed pending while the attendee lookup waited, so its timer could still fire => fixed (4b28d9a; dropped under the lock before the lookup)
- codex-diff r1 F2 [blocker] attendees were carried over on the event id alone, across calendars => fixed (4b28d9a; carry checks the calendar id too; test)
- codex-diff r1 F3 turning the calendar off did not drop the pending brief until the next poll => fixed (4b28d9a; settings.set drops it; set_brief ignores candidates while off; test, red run)
- codex-diff r1 F4 a new brief_minutes did not re-arm the pending timer => fixed (4b28d9a; settings.set re-arms; test, red run)
- codex-diff r1 F5 an unreadable event list cancelled a valid pending brief => fixed (4b28d9a; next_linked tells no list from an empty one; test)
- codex-diff r1 F6 closing the brief left the user's Last time drawer forced open => fixed (4b28d9a; openBrief leaves lastOpen alone; harness check, red run)
- codex-diff r1 F7 no test reached the wake-up check for a replaced brief => fixed (4b28d9a; a_replaced_brief_never_fires_even_when_its_timer_wakes; red run)
- codex-diff r1 F8 undecided privacy was not tested => fixed (4b28d9a; active-meeting candidate mismatch hides the recap; red run)
- codex-diff r1 F9 an empty attendee result was fetched again => fixed (4b28d9a; reuse by event identity)
