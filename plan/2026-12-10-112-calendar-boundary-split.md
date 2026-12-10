---
status: approved
issue: 112
spec: spec/2026-12-10-112-calendar-boundary-split.md
tiers:
  1: "standard — pure calendar parsing with unit tests"
  2: "heavy — schema migration and a transaction that moves rows between meetings; data loss if wrong; red run required"
  3: "heavy — recording lifecycle and a timer task racing the call state, Keep and finish; red run required"
  4: "standard — shell notification and Library label with the fake daemon and smoke test"
  5: "light — README paragraph, checked by reading and the diff review"
reviewers:
  - claude      # plan reviewer in place of Codex (out of quota until 2026-12-10 23:52), as the owner chose for #168/#174
  - claude-diff # diff reviewer: a fresh Claude review given only the plan, the diff and the contract
files:
  - src/daemon/calendar.rs
  - src/db/mod.rs
  - src/db/repos/meetings.rs
  - src/daemon/session.rs
  - shell/Service.qml
  - shell/Library.qml
  - shell/tests/fake-daemon.py
  - shell/tests/smoke.sh
  - README.md
  - plan/2026-12-10-112-calendar-boundary-split.md
dependencies: []
---

# Plan: split back-to-back meetings in one app at the calendar boundary

Carried from the approved spec.

**How it works:**
- A call-owned recording that runs from one linked calendar event into
  the next is marked at the boundary while it runs.
- It is split into separate meeting records when it finishes.
- The recording never stops: one capture, no gap.

**The boundary rule.** The next event must:
- have a conference link (`calendar::linked`);
- not be declined by you;
- differ from the current event;
- start at T, after the recording started, while the recording is:
  - call-owned (`for_call`);
  - not kept;
  - not an interview;
  - not local-only;
  - still in the same call (no handoff).

**At T:**
- a notice says "‹next event› started. It will be saved as a separate
  meeting.", with **Keep as one**, which cancels that boundary;
- the split falls exactly at T: a line starting at or after T goes to the
  next meeting;
- three events give three records.

**Stored:** pending boundaries go on the meeting row
(`meetings.split_at`, JSON), with event and calendar IDs only, no title.

**At finish:** `meetings::split_at` runs in one transaction.
- **New row:** a new meeting from T onward, named, linked, given
  attendees and joined to a series from its event.
- **Moved by time:** lines, bookmarks, typed notes, screenshots and chat
  turns. Items follow their line.
- **Dropped:** note chunks; each part's `items_kept_through` keeps already-extracted items from repeating.
- **Ends:** the first meeting ends at T.
- **Notes:** a Finalize notes job runs for each meeting.

**Afterwards:**
- Transcribe again is refused on split meetings, with the label "Split
  from a longer recording". Kept audio stays with the first meeting.
- The first meeting's notes come when the call ends.
- Live help during the second meeting uses the first meeting's glossary
  and title (accepted in the spec).

## Decisions made while planning

These refine the spec. The plan review changed several of them (see
Review triage).

- **Time of the split.** At T, `t = g.meeting_offset + r.active().as_secs_f64()`:
  - this is the clock lines, screenshots and typed notes use
    (`session.rs:4028-4029`, `:3358`, `:4664`);
  - `active()` (`session.rs:425`) handles a pause that has ended and one
    still running;
  - `meeting_offset` covers a resumed meeting.

  `at_ms = now_ms()` is used for `messages.timestamp`. Like screenshots
  today, `t` runs late by the capture start-up delay (well under a
  second), so a line said right at T may stay with the first meeting.
- **Re-basing:** moved rows have `t` subtracted from line start and end,
  `taken_at` and typed `t`, so each record starts at 0.
- **Which next events count** (as in the spec): only events that start by
  the current event's end + 15 minutes. Near the current event's end, the
  task fetches `calendar::fetch_range(end − 5 min, end + 15 min)`.
  - A meeting that runs long past its slot, into an event much later, is
    not split.
- **The current event** is `calendar::pick(json, since_ms)`, the event on
  at the start or starting within 10 minutes (`calendar.rs:220-254`), so
  joining a few minutes early still splits. After a boundary, the current
  event is that boundary's event. With none, there is no boundary.
- **A stored boundary** holds `{t, at_ms, calendar_id, event_id,
  recurring_id, ambiguous}`, taken from the list fetched at T. It holds
  IDs only, never the title.
- **Applied once.** `split_at` lists pending boundaries only. Applying
  them:
  - clears `split_at`;
  - marks every part with `split_from`: the first meeting's ID on the new
    parts, and `''` on the first meeting;
  - `is_split` = `split_from IS NOT NULL`.

  After a split, `g.resume_meeting` names the last part, so Play
  continues the meeting that was actually still going.
- **Items are never extracted twice.** The split deletes
  `meeting_note_chunks`. Before that, it reads the covered rowid
  `c = max(last_line)` of those chunks (and the existing
  `items_kept_through`). Each part's `items_kept_through` becomes the
  highest rowid of its own lines that is ≤ c, as #174 does
  (`recap.rs:856-916`). So Finalize does not extract the items the
  rolling passes already made.
- **Moved items** take the new meeting's `series_id`. `origin_item` is
  kept.
- **Rows of a resumed meeting are left alone:** `meeting_recaps` (it may
  hold your edits), `meeting_exports`, `notes_fts`. Finalize updates them
  as for any resumed meeting. The new parts start without them.
  `cached_summaries` and `saved_notes` are unused in `src` and left
  alone. `candidates` is out of scope (interviews never split).
- **Copying the row:** the new meeting copies every `meetings` column from
  the first, read through `pragma_table_info`, except the overrides:
  - `id`, `title`, `started_at`, `ended_at`, `duration_seconds`;
  - attendees, attendee emails, recurrence, `series_id`;
  - `items_kept_through` (above);
  - `split_at` = NULL, and `split_from`.

  If the first meeting's `signal` is still NULL (a deferred lookup), new
  parts get `signal = 1`: a linked event overlaps them by definition.
- **The new meeting's series and name:**
  - **Recurrence:** stamped as `record_start` does (`session.rs:5121-5141`):
    only in team-meeting mode, with no candidate, and `''` when the stored
    boundary is `ambiguous`.
  - **Series:** auto-joined by recurrence through
    `items::series_by_recurrence`. With no recurrence or no match,
    `series_id` is NULL. The first meeting's series is not inherited.
  - **Title:** from `calendar::fetch_raw`. On failure it is
    "Session · HH:MM" at T.
  - **`named`** for `write_meeting_artifacts` is true when named from the
    event and false for the fallback, so the model may title it.
- **Speaker names** (`meeting_speakers`) are copied to the new meeting.
- **Chat:** for each conversation of the first meeting that has messages
  with `timestamp ≥ at_ms`, a new conversation (same title) is linked to
  the new meeting and those messages move to it.
- **Race with the rolling notes job:** the split runs while holding
  `self.notes.lock().await` (`session.rs:722`, `:4184-4230`). It is taken
  outside the parking_lot `inner` guard, so no rolling job reads or
  writes meeting 1 mid-split.
- **Finish order:** in `finish_recording`, after `finish_with_signal`
  succeeds (`session.rs:6020-6031`):
  1. read the boundaries;
  2. outside `inner`, `fetch_raw` each event (up to 15 s each), then take
     `self.notes`;
  3. re-read the boundaries under `inner`, in case Keep as one removed one;
  4. `split_at`;
  5. register Finalize for the first meeting, then each new part.

  `record.keep_together` refuses once `finishing_meeting` is set.
- **Test seam:** a synchronous
  `mark_boundary(&self, g: &mut Inner, meeting, &Event, at_ms) -> bool`
  applies the rule and stores the boundary. Tests call it directly with
  explicit times. The task is a thin loop (fetch, sleep, call
  `mark_boundary`) with no logic of its own.

## Steps

1. **`src/daemon/calendar.rs`: declined events and candidates.**
   - Add `declined: bool` to `Event` (`calendar.rs:18-33`). Set it in
     `event_of` (`calendar.rs:170`): true when an attendee with
     `"self": true` has `"responseStatus": "declined"`.
   - Add a pure function:
     ```rust
     pub fn next_boundary(json: &str, current: &Event) -> Option<Event>
     ```
     It returns the earliest event that is linked, not declined, has a
     different `event_id`, and starts after `current.start` and by
     `current.end + 15 min`.
   - Tests with JSON fixtures:
     - declined, unlinked, same-ID and too-late events are skipped;
     - the earliest wins;
     - none gives None;
     - joining early: `pick(json, since)` 5 minutes before the start
       returns the event.
   - **Check:**
     ```bash
     timeout 1800 nix develop -c cargo test --lib calendar
     ```
   - **Traps:** invented titles and names only.

2. **Database: `split_at`, `split_from`, `meetings::split_at`.**
   - `src/db/mod.rs`: add `("meetings", "split_at", "TEXT")` and
     `("meetings", "split_from", "TEXT")` to the guarded column list
     (`db/mod.rs:~160-185`).
   - `src/db/repos/meetings.rs`: add
     - `Boundary` (serde JSON, fields as in "Decisions");
     - `add_boundary` and `remove_boundary(c, meeting, event_id)`;
     - `boundaries`, `is_split`.
   - Add
     ```rust
     split_at(c, meeting, parts: &[(Boundary, NewMeeting)]) -> Result<Vec<String>>
     ```
     `NewMeeting` holds title, attendees, emails, recurrence and
     `series_id`. In one transaction, with boundaries in time order, each
     working on the remainder:
     1. insert the new row;
     2. move and re-base `meeting_lines` with `start_time ≥ t` (an
        UPDATE, so rowids are kept);
     3. move `line_bookmarks` by `line_id`;
     4. move and re-base typed notes (`t ≥ t_b`; a NULL `t` stays) and
        screenshots (`taken_at ≥ t_b`);
     5. move `meeting_items` whose `source_line` moved, setting the new
        `series_id`;
     6. copy `meeting_speakers`;
     7. split chat messages by `at_ms`;
     8. compute and set `items_kept_through` per part, then delete the
        chunks;
     9. set the remainder's `ended_at` and `duration_seconds` to T.

     Finally clear `split_at` and set `split_from` on every part. It
     returns the new IDs.
   - Keep a `FAIL_AFTER_SPLIT` hook, as `FAIL_AFTER_DELETE`
     (`meetings.rs:670`, `:762`).
   - Tests:
     - `split_at_moves_each_table_by_time`: a line at `t − 0.001` and one
       at `t`; a bookmark; a typed note with NULL `t`; items on each
       side and one unanchored; a chat message on each side; speakers.
       It asserts chunks gone, the new series on moved items, and recaps
       and exports of the first meeting untouched.
     - `split_at_sets_items_kept_through_per_part`.
     - `split_at_rebases_times_and_ends_the_first_meeting`.
     - `split_at_three_parts`.
     - `split_at_rollback_keeps_everything` (hook).
     - `split_at_clears_pending_and_marks_parts`.
   - **Check:**
     ```bash
     timeout 1800 nix develop -c cargo test --lib meetings
     ```
   - **Red run:** remove the `items_kept_through` step, and
     `split_at_sets_items_kept_through_per_part` fails.
   - **Traps:**
     - `meeting_lines` rowids can be reused, and `items.source_line` is a
       rowid: move with UPDATE, never reinsert.
     - Every `meeting_id` table in `schema.sql` is handled or listed in
       "Decisions".

3. **Daemon** (`src/daemon/session.rs`).
   - **`mark_boundary` (the seam).** It checks:
     - same meeting, not stopped, `for_call`, not `kept`;
     - `!Self::guarded(g)` (`session.rs:2879`: candidate or interviewer
       mode);
     - not local;
     - no `g.handoff`;
     - the event is not already stored.

     If the rule holds, it computes `t` and `at_ms` as in "Decisions",
     calls `meetings::add_boundary`, sets
     `g.split_pending = Some(SplitPending { gen, title, event_id })`
     (title in memory only) and emits state `split: {gen, title}`.
   - **`boundary_task(self: Arc<Self>, meeting, gen)`.** The loop:
     1. fetch `[since − 10 min, since + 10 min]` and take the current event
        with `pick`;
     2. sleep until the current event's end − 5 min;
     3. `fetch_range(end − 5 min, end + 15 min)`, then `next_boundary`;
     4. sleep until 60 s before its start, refetch to confirm, sleep to T;
     5. `mark_boundary`; the new current event is that boundary's event;
        repeat.

     It never holds `inner` across `.await` (snapshot, then release). It
     exits when the recording stops, `g.boundary_gen != gen`, or the
     calendar is off.
   - **Spawning:**
     - from `record_start` (`session.rs:4820`) when `for_call`;
     - from `on_call_reading` after `Self::adopt_call` (`session.rs:2638`)
       and after the call at `:5197`, when `for_call` changes from false
       to true.

     A new spawn bumps `g.boundary_gen`.
   - **`record.keep_together {gen}`** (next to `record.keep`,
     `session.rs:5274`): refuses once `finishing_meeting` is set.
     Otherwise it calls `meetings::remove_boundary`, clears
     `split_pending` and `split`, and logs `event = "split_kept"`. The
     `split` state field is cleared after 10 minutes; the boundary stays.
   - **Finish:** in `finish_recording`, follow the order in "Decisions"
     and set `g.resume_meeting` to the last part. A `split_at` error logs
     `event = "split_failed"`, leaves the meeting whole and still writes
     its notes.
   - **Retranscribe** (`session.rs:10248`): refuse with "This meeting was
     split from a longer recording, so it cannot be transcribed again."
     when `is_split`.
   - **Meeting detail** (`notes.get` and the Library meeting payload):
     `split: true`.
   - **`fake_gog`** (`session.rs:20547`) gains `calendar events` and
     `calendar raw` answers from sidecar files.
   - Tests:
     - `mark_boundary_holds_only_for_an_owned_unkept_call`: not for a
       hand-started recording, a kept call, interviewer mode, a candidate,
       local, after a handoff, or an event already stored.
     - `a_call_across_two_events_finishes_into_two_meetings`:
       `mark_boundary` at an explicit time, synthetic lines on both
       sides, finish. Each Finalize's stub request holds only its own
       lines; the second meeting's name, attendees and series come from
       the fake raw event; `resume_meeting` is the second.
     - `three_events_give_three_meetings`.
     - `keep_together_cancels_the_split` and
       `keep_together_refused_while_finishing`.
     - `resuming_a_split_meeting_does_not_split_again`.
     - `no_duplicate_items_after_a_split` (rolling chunks with items
       before the split).
     - `split_fails_safe` (hook: one meeting, notes written).
     - `no_split_without_gog`.
     - `retranscribe_refuses_a_split_meeting`.
   - **Check:**
     ```bash
     timeout 1800 nix develop -c cargo test --lib split
     timeout 1800 nix develop -c cargo test --lib boundary
     timeout 1800 nix develop -c cargo clippy --all-targets -- -D warnings
     ```
   - **Red runs:**
     - with `kept` removed from `mark_boundary`,
       `mark_boundary_holds_only_…` fails;
     - with the `split_at` clear removed,
       `resuming_a_split_meeting_does_not_split_again` fails.
   - **Traps:**
     - no lock across `.await`;
     - no real waits over 1 s in tests;
     - set `settings.chat_provider` directly;
     - never log titles or names.

4. **Shell.**
   - **Service.qml:** when `client.state.split.gen` changes, call
     `offer(body, "keep_together", "Keep as one", …)` (`Service.qml:193`).
     It keeps the "Not now" button that `offer` adds. Add a
     `keep_together` branch to `act()` (`Service.qml:139-168`) that sends
     `record.keep_together {gen}`. Notify once per `gen`.
   - **Library.qml:** for a meeting with `split: true`, show "Split from a
     longer recording" and hide **Transcribe again…**.
   - **Fake daemon:** `split` state, a split meeting,
     `record.keep_together`.
   - **Smoke test:** the notice appears once; Keep as one sends the
     command; the label shows and Transcribe again is hidden.
   - **Check:**
     ```bash
     nix develop .#shell -c bash shell/tests/smoke.sh
     ```
   - **Traps:** probes through `headless.sh` only.

5. **Docs:** add a README paragraph under "After the meeting":
   - the split at the calendar boundary, and only to an event starting by
     the current one's end + 15 minutes;
   - Keep as one;
   - no split without the calendar, for interviews or for hand-started
     recordings;
   - Transcribe again is not offered on split meetings.
   - **Check:** read it through, and `nix flake check`.

## Post-merge

1. Bump `nixarchy-meetingai` in nixos_config through a worktree and a PR.
   Merge it when it is CLEAN.
2. Announce on the agent bus, then deploy with `just p620`.
3. Check `ctl state.get` shows nothing recording, then restart the daemon
   with `AGENT_BUS_ANNOUNCED=1`.
4. Update the vault project note.
5. #112 stays open until your next real back-to-back meetings have split
   correctly. Check them with `ctl meetings.list`.

## Tests

- `cargo test --no-fail-fast`: all pass. Known load flakes are rerun
  alone.
- clippy `-D warnings` clean.
- `nix flake check` passes.
- The shell smoke test passes.
- No real recordings, and no real calendar data in fixtures.

## Rollback

Revert the merge and redeploy. `split_at` and `split_from` stay as unused
nullable columns. Meetings that were already split stay split: there is
no merge back.

## Deviations

- Step 3: the `calendar raw` answers come from a new test-only `raw_gog` script, not from `fake_gog`, because `fake_gog` records every call for the Gmail-draft tests.
- Step 3: `a_call_across_two_events_finishes_into_two_meetings` checks the lines, name and attendees of each part and that Finalize is registered for the new part. It does not check the stub provider's requests. `no_duplicate_items_after_a_split` checks the new part's `items_kept_through` and that the chunks are dropped, which is what stops a second extraction.
- Step 3: `split: true` is in the `notes.get` payload, which the Library detail view reads. There is no separate Library meeting payload.
- Step 3: an extra test, `split_without_gog_names_the_part_by_time`, covers the "Session · HH:MM" fallback.

- Step 3: the first meeting's Finalize is registered before the split, as before, not after it. While it is registered, `record.start` cannot reopen the first meeting during the calendar fetch. The new parts' Finalize jobs are registered inside `apply_splits`, under the same lock as the split.
- Step 3 (diff review): `conversation_state` is copied with each chat that moves to a new part, so the chat keeps its saved profile, sources and language. Transcribe again also refuses a meeting whose boundaries are still pending after a failed split.
- Step 4: the smoke steps live in `shell/tests/harness-desktop.qml` and `shell/tests/harness-lines.qml`, which the frontmatter's `files:` list does not name.

## Evidence

- 1: src/daemon/calendar.rs
- 1: `timeout 1800 nix develop -c cargo test --lib calendar` → 24 passed (next_boundary skips declined, unlinked, same-id and too-late events; joining early picks the event)

- 2: src/db/repos/meetings.rs, src/db/mod.rs
- 2: `timeout 1800 nix develop -c cargo test --lib split_at` → 6 passed (each table by time, items_kept_through per part, re-based times and ends, three parts, rollback, pending cleared and parts marked); `cargo test --lib meetings` → 50 passed; clippy clean
- 2 red: `cargo test --lib split_at_sets_items_kept_through` with the per-part items_kept_through neutralised → failed (left: 0, right: 1)

- 3: src/daemon/session.rs
- 3: `timeout 1800 nix develop -c cargo test --lib -- split boundary keep_together` → 20 passed (11 new daemon tests, 6 db, 1 calendar, 2 unrelated name matches); clippy clean
- 3 red: `cargo test --lib mark_boundary_holds` with `kept` removed from `mark_boundary` → failed ("kept")
- 3 red: `cargo test --lib resuming_a_split` with the final `split_at=NULL` clear removed → failed (left: 3, right: 2)

- 4: shell/Service.qml, shell/Library.qml, shell/tests/fake-daemon.py, shell/tests/smoke.sh
- 4: `nix develop .#shell -c bash shell/tests/smoke.sh` → smoke ok (desktop: one Keep as one notice for gen 7 although the state is sent again, and `record.keep_together gen=7` sent once; lines: `splitShown` with Transcribe again hidden); `bash shell/tests/lint.sh` → exit 0

- 3: after the diff review: `cargo test --lib -- split boundary keep_together` → 20 passed; clippy clean
- 4: after the diff review: `nix develop .#shell -c bash shell/tests/smoke.sh` → smoke ok

- 5: README.md
- 5: `nix flake check` → all checks passed (x86_64-linux)

## Review triage

- claude r1: 16 findings
- claude r1 F1 [blocker] the split time omitted meeting_offset and a running pause, so lines before T would move => fixed (t = meeting_offset + active(), "Decisions › Time of the split")
- claude r1 F2 [blocker] the kept split_at list would re-apply on a resumed meeting, and resume_meeting named the first part => fixed (split_at cleared when applied, split_from marks parts, resume_meeting = last part, test resuming_a_split_meeting_does_not_split_again)
- claude r1 F3 [blocker] deleting chunks without items_kept_through duplicates items => fixed (per-part items_kept_through from the chunks' last_line, tests in steps 2 and 3)
- claude r1 F4 [blocker] a rolling notes job can write a chunk spanning both meetings during the split => fixed (split under self.notes lock)
- claude r1 F5 [blocker] deleting recaps and exports of a resumed meeting loses edits and export ownership => fixed (left alone; Finalize updates them)
- claude r1 F6 [blocker] finish order: the split must follow finish_with_signal, fetch_raw must be outside inner, and Keep as one races the finish => fixed (order in Decisions; keep_together refused while finishing; boundaries re-read under the lock)
- claude r1 F7 joining early gives no current event => fixed (current event from calendar::pick)
- claude r1 F8 the 4 h candidate window departs from the spec's end+15 min => fixed (spec window kept: candidates start by current end + 15 min)
- claude r1 F9 moved items kept the first meeting's series_id => fixed (they take the new series_id)
- claude r1 F10 no test seam for the timer => fixed (synchronous mark_boundary; fake_gog gains calendar answers)
- claude r1 F11 adopt_call has no self, so it cannot spawn => fixed (spawn from on_call_reading after adopt_call and at :5197)
- claude r1 F12 recurrence stamping and ambiguity at finish, and series_id with no recurrence => fixed (recurring_id and ambiguous stored in the boundary; NULL series with no match)
- claude r1 F13 missing tests: hand-started, handoff, three events at daemon level, chunks-dropped assertion => fixed (step 3 and step 2 tests)
- claude r1 F14 the recheck missed interviewer mode => fixed (Self::guarded)
- claude r1 F15 offer() and act() need a keep_together branch => fixed (step 4)
- claude r1 F16 wrong declined site, the named flag unspecified, and a deferred signal on new parts => fixed (event_of; named rule; signal = 1 for new parts)
- claude-diff r1: 10 findings
- claude-diff r1 F1 shell splitGen is never reset, so a restarted daemon's gen 1 notice can be dropped => fixed (reset when `split` is null or recording stops; the fake daemon clears `split` when recording stops, as the daemon does)
- claude-diff r1 F2 mark_boundary test lacks the candidate and handoff cases => fixed (both cases added)
- claude-diff r1 F3 a self-comparing rowid assertion; exports not asserted untouched => fixed (assertion removed; exports asserted)
- claude-diff r1 F4 the once-per-gen smoke check depends on message order => fixed (gen 7 is dismissed and the state sent again; Keep as one is tested on gen 8)
- claude-diff r1 F5 the new parts' Finalize is registered after the lock is released, so record.start could reopen a part in between => fixed (registered inside apply_splits under the same lock; the first meeting's ordering recorded in Deviations)
- claude-diff r1 F6 apply_splits overwrites resume_meeting while a new meeting records => fixed (set only when nothing records and resume_meeting is still the split meeting)
- claude-diff r1 F7 pending boundaries after a skipped or failed split leave Transcribe again allowed => fixed (Transcribe again refuses while boundaries are pending; tested in split_fails_safe)
- claude-diff r1 F8 conversation_state is not copied to the new part's chat => fixed (copied in split_at; asserted in split_at_moves_each_table_by_time)
- claude-diff r1 F9 no retry after a calendar failure, and a tight loop after a failed confirmation => fixed (30 s sleep before looking again; no retry is kept on purpose: a failed lookup leaves one meeting, the safe outcome)
- claude-diff r1 F10 two harness files are not in the plan's files list => rejected: the frontmatter is part of the approved plan; recorded in Deviations instead
