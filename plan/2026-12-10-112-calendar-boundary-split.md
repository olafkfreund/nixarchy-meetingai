---
status: draft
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
- **Dropped:** note chunks and live recap rows.
- **Ends:** the first meeting ends at T.
- **Notes:** a Finalize notes job runs for each meeting.

**Afterwards:**
- Transcribe again is refused on split meetings, with the label "Split
  from a longer recording". Kept audio stays with the first meeting.
- The first meeting's notes come when the call ends.
- Live help during the second meeting uses the first meeting's glossary
  and title (accepted in the spec).

## Decisions made while planning

These refine the spec without changing it:

- **Times:** each boundary stores both:
  - `t`: meeting seconds, the clock of `meeting_lines.start_time`,
    `meeting_screenshots.taken_at` and `meeting_typed_notes.t`. It is
    computed at T as `(T_ms − since_ms)/1000 − paused seconds so far`;
  - `at_ms`: wall clock, for `messages.timestamp`.
- **Moved rows are re-based** to the new meeting's start: `t` is
  subtracted from line start and end, `taken_at` and typed `t`. Each
  record therefore starts at 0, as a recording started at T would.
- **Naming the new meeting at finish:** the daemon refetches the event by
  its IDs with `calendar::fetch_raw`, for:
  - its title;
  - attendees and attendee emails (`calendar::attendees`,
    `attendee_emails`);
  - its recurrence, which auto-joins the series as `record_start` does at
    `session.rs:5136-5142`.

  If gog fails, the new meeting is called "Session · HH:MM" at T. It is
  still split.
- **Copying the row:** the new meeting copies every `meetings` column from
  the first (mode, language, signal, local flag and the rest), read with
  `pragma_table_info`, then overrides:
  - `id`;
  - `title`;
  - `started_at`, `ended_at`, `duration_seconds`;
  - attendees, attendee emails, recurrence, `series_id`;
  - `items_kept_through` = 0;
  - `split_at` = NULL;
  - a new `split_from` = the first meeting's ID.
- **Marking the first meeting:** it keeps its `split_at` list after the
  split, which marks it as split. Transcribe again refuses when
  `split_at IS NOT NULL OR split_from IS NOT NULL`.
- **Speaker names** (`meeting_speakers`) are copied to the new meeting,
  because the same `speaker_key` means the same person in one call.
- **`meeting_exports`, `cached_summaries` and `notes_fts`** need nothing:
  none exist for a meeting that has not been finalized. The split deletes
  any rows for the first meeting so the Finalize run writes them fresh.
- **Chat:** for each conversation in `meeting_conversations` of the first
  meeting that has messages with `timestamp ≥ at_ms`:
  - a new conversation (same title) is linked to the new meeting;
  - those messages move to it.
- **Finding the next event** is a task per call-owned recording, not the
  5-minute loop, which looks at the calendar only for the signal while
  recording (`daemon/mod.rs:85-95`). The task:
  - starts when the recording becomes call-owned (`record_start` with
    `for_call`, and `adopt_call`);
  - fetches `[now, now + 4 h]` with `calendar::fetch_range`;
  - waits until 60 s before the next candidate's start, refetches to
    confirm it is still there and its time;
  - at T, marks the boundary if the rule still holds, then looks for the
    next one;
  - ends when the recording stops.
- **The current event** is the linked event covering `since_ms` (or the
  previous boundary's event). With none, there is no boundary: the
  intent covers one event ending and the next beginning.

## Steps

1. **`src/daemon/calendar.rs`: declined events and the next boundary.**
   - Add `declined: bool` to `Event` (`calendar.rs:18-33`). It is true
     when an attendee with `"self": true` has
     `"responseStatus": "declined"`. Set it where events are built from
     `events()` (`calendar.rs:134`).
   - Add a pure function:
     ```rust
     pub fn next_boundary(json: &str, after_ms: i64, current_event: &str) -> Option<Event>
     ```
     It returns the earliest event that is linked, not declined, has an
     `event_id` other than `current_event`, and has `start > after_ms`.
   - Add a pure function `current_at(json, at_ms) -> Option<Event>`: the
     linked, non-declined event covering `at_ms`, the one that started
     latest.
   - Tests with JSON fixtures:
     - declined, unlinked and same-ID events are skipped;
     - the earliest qualifying event wins;
     - nothing qualifies gives None;
     - `current_at` returns the right event for overlapping events.
   - **Check:**
     ```bash
     timeout 1800 nix develop -c cargo test --lib calendar
     ```
   - **Traps:** fixtures use invented titles and names only (public
     repo).

2. **Database: `split_at`, `split_from` and `meetings::split_at`.**
   - `src/db/mod.rs`: add `("meetings", "split_at", "TEXT")` and
     `("meetings", "split_from", "TEXT")` to the guarded column list
     (`db/mod.rs:~160-185`).
   - `src/db/repos/meetings.rs`: add
     - `pub struct Boundary { t: f64, at_ms: i64, calendar_id: String, event_id: String }`,
       serialised as JSON;
     - `add_boundary(c, meeting, &Boundary)`;
     - `boundaries(c, meeting) -> Vec<Boundary>`;
     - `is_split(c, meeting) -> bool`.
   - Add
     ```rust
     pub fn split_at(c, meeting, parts: &[(Boundary, NewMeeting)]) -> Result<Vec<String>>
     ```
     where `NewMeeting` holds title, attendees, emails, recurrence and
     `series_id`. In one transaction, for the boundaries in time order
     (each split works on the remainder):
     1. insert the new meeting row by copying the remainder's row through
        `pragma_table_info`, with the overrides from "Decisions";
     2. update `meeting_id` and re-base `start_time` and `end_time` on
        `meeting_lines` where `start_time ≥ t`;
     3. update `line_bookmarks` whose `line_id` moved;
     4. move typed notes (`t ≥ t_b`, re-based; a NULL `t` stays) and
        screenshots (`taken_at ≥ t_b`, re-based);
     5. move `meeting_items` whose `source_line` rowid now belongs to the
        new meeting;
     6. copy `meeting_speakers`;
     7. split chat messages by `at_ms` as in "Decisions";
     8. delete `meeting_note_chunks`, `meeting_recaps`,
        `cached_summaries` (kind meeting) and `notes_fts` for the
        remainder;
     9. set the remainder's `ended_at` and `duration_seconds` to T.

     It returns the IDs of the new meetings.
   - Keep a `FAIL_AFTER_SPLIT` test hook, as `FAIL_AFTER_DELETE`
     (`meetings.rs:670`, `:762`).
   - Tests:
     - `split_at_moves_each_table_by_time`: one row per table on each
       side of `t`, including a line at `t − 0.001` and one at `t`; a
       bookmark; a typed note with NULL `t`; an item anchored on each
       side and one unanchored; a chat message on each side;
     - `split_at_rebases_times_and_ends_the_first_meeting`;
     - `split_at_three_parts` (two boundaries);
     - `split_at_rollback_keeps_everything` with the hook;
     - `split_meetings_refuse_retranscribe` (step 3 uses `is_split`).
   - **Check:**
     ```bash
     timeout 1800 nix develop -c cargo test --lib meetings
     ```
   - **Red run:** with step 2's item move removed,
     `split_at_moves_each_table_by_time` fails.
   - **Traps:**
     - `meeting_lines` has an implicit rowid that can be reused, and
       `items.source_line` is a rowid. Moving keeps rowids, because it
       updates rather than reinserts.
     - Every `meeting_id` table in `src/db/schema/schema.sql` must be
       handled or listed as not needing it. The test names each one.
     - Copying the `meetings` row must not copy `id` or `split_at`.

3. **Daemon: find, mark and apply boundaries** (`src/daemon/session.rs`).
   - **The boundary task.** A function `boundary_task(self: Arc<Self>, meeting: String, generation: u64)`,
     spawned:
     - from `record_start` (`session.rs:4820`) when `for_call`;
     - from `adopt_call` (`session.rs:2555`) when it makes the recording
       call-owned.

     It keeps `Inner.boundary_gen` so a later spawn replaces it. It runs
     the loop in "Decisions", using `calendar::fetch_range`,
     `current_at` and `next_boundary` from step 1 and `self.gog_program`.
     It returns when the recording stops, its generation changes or the
     calendar is turned off.
   - **At T,** under the lock, it re-checks the rule against
     `g.recording`:
     - same meeting;
     - not stopped;
     - `for_call`;
     - not `kept`;
     - no candidate;
     - not local;
     - no `g.handoff`.

     If it holds, it:
     1. computes `t` from `since_ms` and the pause time (`Recording.paused`
        and `paused_at`, `session.rs:411-414`);
     2. sets `g.split_pending = Some(SplitPending { gen, title, boundary })`;
     3. emits state field `split: {gen, title}` (title in memory only,
        never logged);
     4. calls `meetings::add_boundary` straight away.

     Keep as one removes it again.
   - **New command `record.keep_together {gen}`** (next to `record.keep`,
     `session.rs:5274`). It removes the pending boundary from memory and
     from `split_at` (`meetings::remove_boundary`, added in step 2's
     file), clears `split`, and logs `event = "split_kept"` only.
     - The notice stays actionable until the recording finishes or 10
       minutes pass. After that, `split` is cleared from state, but the
       boundary stays.
   - **Finish.** In `finish_recording` (`session.rs:5969`), after
     `finish_audio` and before `register_notes`:
     1. read `meetings::boundaries`;
     2. for each, fetch the event with `calendar::fetch_raw` (a failure
        gives the "Session · HH:MM" fallback);
     3. series by recurrence as at `session.rs:5136-5142`;
     4. call `meetings::split_at`;
     5. register a Finalize notes job for the first meeting and for each
        new ID, in order.

     A `split_at` error logs `event = "split_failed"`, leaves the meeting
     whole and still writes its notes.
   - **Retranscribe** (`session.rs:10248` → `retranscribe`): refuse with
     "This meeting was split from a longer recording, so it cannot be
     transcribed again." when `meetings::is_split`.
   - **Meeting detail** (`notes.get` and the Library's meeting payload):
     add `split: true` when split.
   - Tests (fake gog through `fake_gog`, `session.rs:20547`; fake
     readings through `call_reading` and `classed_call`,
     `session.rs:18605-18616`):
     - `a_call_across_two_events_finishes_into_two_meetings`: synthetic
       lines on both sides; each notes job's stub request holds only its
       own lines; names, attendees and series come from the second event;
     - `keep_together_cancels_the_split`;
     - `no_split_when_kept_interview_local_or_declined`;
     - `no_split_without_gog`;
     - `split_fails_safe`: with `FAIL_AFTER_SPLIT`, one meeting with
       notes;
     - `retranscribe_refuses_a_split_meeting`.
   - **Check:**
     ```bash
     timeout 1800 nix develop -c cargo test --lib split
     timeout 1800 nix develop -c cargo clippy --all-targets -- -D warnings
     ```
   - **Red run:** with the rule's `kept` check removed,
     `no_split_when_kept_…` fails.
   - **Traps:**
     - The timer must not hold the lock across `.await`.
     - A test's time must come from a fake clock or explicit timestamps,
       never real waits longer than a second.
     - Use `settings.chat_provider` directly in tests (`settings.set`
       sweeps kept audio).
     - Never log event titles or attendee names.
     - The notes jobs run in sequence, one meeting after the other.

4. **Shell** (`shell/Service.qml`, `shell/Library.qml`, fake daemon,
   smoke test).
   - **Service.qml:** when `client.state.split.gen` changes, offer a
     notification with the existing `offer(body, action, label, …)`
     (`Service.qml:193`). Its body is "‹title› started. It will be saved
     as a separate meeting." and its action is **Keep as one**, which
     sends `record.keep_together {gen}`. Notify once per `gen`.
   - **Library.qml:**
     - for a meeting with `split: true`, show "Split from a longer
       recording" under its header;
     - do not show **Transcribe again…**; Delete audio stays.
   - **Fake daemon:** a `split` state and a split meeting, plus
     `record.keep_together`.
   - **Smoke test:** the notice appears once and Keep as one sends the
     command; the split meeting shows the label and no Transcribe again.
   - **Check:**
     ```bash
     nix develop .#shell -c bash shell/tests/smoke.sh
     ```
     The shell lint stays at its warning count.
   - **Traps:** the probes use `headless.sh` only; never start quickshell
     directly.

5. **Docs:** add a README paragraph under "After the meeting":
   - back-to-back meetings in one app are saved separately at the
     calendar boundary;
   - Keep as one;
   - no split without the calendar or for interviews;
   - Transcribe again is not offered on split meetings.

   Copy the README to the vault after merge.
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

None yet.

## Evidence

## Review triage
