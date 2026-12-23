---
status: approved
issue: 212
spec: spec/2026-12-23-212-waits-and-retries.md
tiers:
  1: "heavy — removes a lock in front of an export and a deletion of private data"
  2: "standard — two more refusals under the lock that exists, with regression tests"
  3: "standard — one more entry in a list of exceptions, with a regression test"
  4: "standard — the wait between two checks depends on the last answer, with a test"
  5: "standard — empty lists count as unknown in two places, with tests"
  6: "standard — one condition in a privacy indicator, with a regression test"
  7: "standard — one transaction around writes that exist, with a regression test"
  8: "light — a few sentences in the README"
  9: "light — joins the pieces, runs checks and records them"
coders: # the owner asked for parallel work; each group works in its own worktree
  1: claude # group A (own meeting): independent of 4 to 7, and heavy
  2: claude # group A: independent of 4 to 7; same worker, same files as steps 1 and 3
  3: claude # group A: independent of 4 to 7; same worker
  4: claude # group B (calendar and Gmail): independent of 1 to 3, 6 and 7
  5: claude # group B: after step 4, same worker, same function
  6: claude # group C (lock pause, action items): independent of 1 to 5
  7: claude # group C: independent of 1 to 5; same worker
reviewers:
  - claude (diff) # Codex is out of quota; a fresh agent with only the plan, the diff and the reviewer contract
files:
  - intent/2026-12-23-212-waits-and-retries.md
  - spec/2026-12-23-212-waits-and-retries.md
  - plan/2026-12-23-212-waits-and-retries.md
  - src/daemon/session/dispatch.rs
  - src/daemon/session/interview.rs
  - src/daemon/session/library.rs
  - src/daemon/session/notes.rs
  - src/daemon/session/recording.rs
  - src/daemon/session/calls.rs
  - src/daemon/calendar.rs
  - src/daemon/session/autoshots.rs
  - src/daemon/session/autoshots_tests.rs
  - src/daemon/session/command_tests.rs
  - src/ai/recap.rs
  - README.md
dependencies: []
---

# Plan: one meeting does not hold up another, edits are not lost, and failed lookups are tried again

Eight small faults in the background service. Three workers fix them at the same time. The
manager joins their changes, runs steps 8 and 9 and makes the commits. Each step starts with a
test that fails on today's code; keep its output for `## Evidence`. Find code by function name,
line numbers move.

Fixed decisions:

- A meeting is not exported while its final notes or its notes during the recording are being
  written, or while it is being stopped. Regenerate allows it, as today, because the last saved
  notes stay until the new ones are ready.
- The `notes` lock itself stays. Only export and candidate delete stop using it. Both still use
  the `exporting` lock.
- A correction is refused only while it would be lost, not for the whole of Transcribe again.
- An event without names and addresses is looked up again at each calendar check. No new field
  that says "the lookup failed".
- Turning **Keep meeting audio** off still deletes all kept audio at once, also during a run.
- No change to the socket protocol, the database structure, the shell or the dependencies.

Not in this task:

- **The typed text of a refused correction is not kept**, because the text field closes when it is
  accepted. That is a change in the shell (`shell/Transcript.qml`). The user sees the reason.
- **Deleting a screenshot still waits** for the notes of other meetings. It only finishes later,
  and the test `deleting_waits_for_notes_export_lock` requires the wait.
- **A recording that already started without attendees** is not repaired.

## Who does what

| Group | Steps | Files |
|---|---|---|
| A own meeting | 1, 2, 3 | `dispatch.rs` (`meetings.export`), `interview.rs`, `library.rs` (`notes_change`), `notes.rs` (`transcript_edit`), `recording.rs` (`sweep_audio`), `command_tests.rs` |
| B calendar and Gmail | 4, 5 | `calls.rs` (`calendar_lookup`), `calendar.rs`, `command_tests.rs` |
| C lock pause, action items | 6, 7 | `autoshots.rs`, `autoshots_tests.rs`, `recap.rs` (`chunk_pending`), `command_tests.rs` |

- The work starts when issues 208 and 209 are on `main`. The manager makes one worktree per group
  from the commit that approves this plan. Workers do not stage or commit. They run only their
  own tests; the manager runs the full suite once.
- The groups share only `command_tests.rs`. Each step names the place of its tests. Nobody moves
  or reformats other code.
- The manager joins in the order C, B, A and makes one commit per step.

## Done when

| Outcome | Proven by | When |
|---|---|---|
| O1 Export now works for a meeting whose own notes are not being written, whatever other meetings are doing | tests of step 1 | pre-merge |
| O2 A candidate can be deleted while notes are written for another meeting, and is still refused while the interview's own notes are being written | tests of step 1 | pre-merge |
| O3 While a meeting is being transcribed again, a change to its transcript or notes that would be lost is refused with the reason | tests of step 2 | pre-merge |
| O4 Kept audio is not deleted because of its age while it is being transcribed | test of step 3 | pre-merge |
| O5 When the Gmail check fails, it is tried again at the next calendar check instead of after an hour | test of step 4 | pre-merge |
| O6 When the lookup of an event's attendees fails, it is tried again at the next calendar check | tests of step 5 | pre-merge |
| O7 The "screen is locked" pause goes away at the next check that finds the screen unlocked | test of step 6 | pre-merge |
| O8 A piece of the notes and its action items are saved together or not at all | test of step 7 | pre-merge |

## Steps

1. **Export and delete look at their own meeting** (`src/daemon/session/dispatch.rs`,
   `src/daemon/session/interview.rs`)
   - Background: `Daemon.notes` is one lock, held while a model writes notes for any meeting.
     `Inner.artifacts` (final notes and Regenerate) and `Inner.rolling` (notes during the
     meeting) say which meeting has a job. `register_notes` enters a job before it waits for the
     lock; `NotesJob::drop` removes it.
   - `"meetings.export"`: remove `_serial` and the `try_lock`. In one short block under
     `self.inner.lock()`, look at this meeting's job in `artifacts`. `Finalize`: refuse.
     `Regenerate`: allow. No job: refuse when `rolling` contains the meeting or
     `finishing_meeting` is this meeting. The text stays "The notes are being written; try again
     in a moment." Then call `export_meeting` as today.
   - `candidate_delete_in`: remove the `notes.try_lock()` block and its error, and correct the
     comment above it. `check_meeting_delete` before it already refuses for the interview's own
     jobs. The `exporting.try_lock()` stays.
   → verify by tests in `command_tests.rs`, placed directly after
   `export_now_does_not_wait_for_the_notes_and_needs_an_absolute_folder` and
   `delete_waits_for_notes_and_resets_the_session`:
     - red: hold `d.notes.lock().await`, which stands for another meeting's model call. Export of
       an ended meeting, with an export folder set, returns a path.
     - red: with the lock held, `candidates.delete` of a candidate with an ended meeting and no
       job works.
     - red, with the lock free: `finishing_meeting` set to the meeting refuses the export, and so
       does a job from `register_notes(.., Rolling)` for it. Today's code looks only at the lock in
       both cases.
     - guards, with the lock free: a `Finalize` job for the same meeting refuses the export;
       `Regenerate` allows it; a `Finalize` job on the interview refuses the delete with "The
       meeting's notes are still processing. Try again shortly." and the rows stay.
     - The two tests named above expect the old refusal and must change: replace the held lock
       with a job of the same meeting. The second needs a meeting for its candidate
       (`candidates::link_meeting`). Keep their other checks (the folder errors, the reset).
   Deps: none
   Traps: the guard of `inner` must end before the `.await` of `export_meeting`. A `NotesJob`
   takes `inner` when it is dropped, so a test must not drop one while it holds `inner`.
   `candidate_delete_in` also serves `session.delete` for interviews. Before you remove the lock,
   list everyone who takes `self.notes` on the current `main` and check that each writer has its
   meeting in `artifacts`, `rolling` or `finishing_meeting` for as long as it writes. When this
   plan was written these were `spawn_chunk`, `write_meeting_artifacts`, `apply_splits` and
   `delete_screenshot`; the last one is covered by `exporting`. If there is another one, stop and
   report it.
   Skills: none

2. **Edits are refused while they would be lost** (`src/daemon/session/library.rs`,
   `src/daemon/session/notes.rs`)
   - `notes_change`: after the check of `artifacts`, return `Err(RETRANSCRIBING.into())` when
     `g.retranscribing` contains the meeting. This covers `notes.edit` and `notes.restore`.
   - `transcript_edit`: under the same lock and before `edit_line`, read `meeting_id` of the line
     from `meeting_lines`. No such line: today's "That line no longer exists." Refuse with
     `RETRANSCRIBING` when `retranscribing` contains the meeting and `artifacts` does not.
   → verify by tests in `command_tests.rs`: extend
   `while_it_runs_resume_delete_audio_delete_and_a_second_run_are_refused`. Store finished notes
   first (`meetings::begin_recap`, `finish_recap`), so that `notes.edit` works today. While
   recognition is held, `transcript.edit`, `notes.edit` and `notes.restore` give
   `RETRANSCRIBING` (red) and the line keeps its text. Guard, a new test directly after it with
   `retranscribe_held`: while only the notes are being written, `transcript.edit` of a new line is
   accepted.
   Deps: none
   Traps: checking after `edit_line` is too late, because it has written already. Do not leave out
   the `artifacts` part: `retranscribing` stays set until the notes are done, and corrections work
   in that stretch today. The new lines and the notes job are stored under one lock
   (`retranscribe_run`), so there is no gap between the two.
   Skills: none

3. **The clean-up leaves audio in use alone** (`src/daemon/session/recording.rs`)
   - `sweep_audio`: add the meetings in `g.retranscribing` to the set `live`. Leave
     `drop_all_audio` as it is.
   → verify by one test in `command_tests.rs`, directly after
   `sweep_deletes_all_audio_only_on_a_certain_off`: use `retake_meeting`; by SQL set `keep_audio`
   to `true` and `audio_keep_hours` to `1` in `app_settings`, and `ended_at` of the meeting to two
   days ago. Hold recognition with a semaphore as in the test of step 2, start
   `meetings.retranscribe`, call `sweep_audio()`: the audio is still there (red). Let it go on:
   `retranscribe.done` has no error. Call `sweep_audio()` again: the audio is gone.
   Deps: none
   Traps: `settings.set` for `keep_audio` starts its own clean-up, so set the values by SQL.
   Skills: none

4. **A failed Gmail check is repeated soon** (`src/daemon/session/calls.rs`)
   - `calendar_lookup`: the wait since `gmail_probed` is 3600 seconds when `g.gmail_ready`,
     otherwise 240. Say in one comment why 240: just under the 300 seconds between two calendar
     checks (`src/daemon/mod.rs`), so the next one always repeats it.
   → verify by one test in `command_tests.rs`, directly after
   `gmail_readiness_needs_a_valid_account_with_gmail`, with `fake_gog`: turn `gmail_drafts` on in
   memory and by SQL in `app_settings`. Write an account with `valid: false` and call
   `gmail_probe()`. Write the valid account back, set `gmail_probed` to 301 seconds ago and call
   `calendar_refresh(true)`: `gmail_drafts_ready` is true (red). Guard: ready and 301 seconds old,
   account file made invalid, refresh: still true, so nothing was asked.
   Deps: none
   Traps: `calendar_lookup` loads the settings from the database again, so the value in memory
   alone is lost. Do not use `settings.set` for `gmail_drafts`: it starts a check of its own.
   `gmail_probe` itself does not change; the existing test expects "not ready" when `gog` cannot
   run.
   Skills: none

5. **Empty attendee lists are asked for again** (`src/daemon/calendar.rs`,
   `src/daemon/session/calls.rs`)
   - `impl Event` gets a small function that says whether `attendees` or `attendee_emails` has an
     entry, with one comment: two empty lists can mean a failed lookup.
   - `carry`: the arm that copies also needs this of the held event. Otherwise the existing second
     arm answers, which asks for a lookup when both ids are set.
   - `calendar_lookup`: the closure `same`, used for `known`, needs it too. It must apply to each
     of the two sources (the held event, then `g.brief`), not to the result, so that a filled
     brief still helps when the event is empty.
   → verify by tests:
     - `calendar.rs`, in `carry_copies_the_addresses_with_the_names`: a held event with the same
       ids and two empty lists gives `true` (red). One with only addresses gives `false`.
     - `command_tests.rs`, directly after
       `a_meeting_started_during_a_lookup_waits_for_its_signal`, with `slow_calendar`: remove the
       `raw` file, `release`, `calendar_refresh(false)`: the held event has no attendees. Write the
       file back and refresh again: it has "Kiran Rao" and "kr@example.test" (red).
     - `command_tests.rs`, directly after that one, for the brief. It needs two events: the running
       one is held, the later one is the brief. After `slow_calendar`, call
       `write_events(&d, &gog, &[(-60.0, 1800.0), (300.0, 2100.0)])` and set `calendarId` to
       "primary" on both in the `json` file, as `slow_calendar` does for one. Remove the `raw`
       file, `release`, `calendar_refresh(false)`: `g.calendar` is `orbit-0`; `g.brief` is
       `orbit-1` without names and addresses. Write the `raw` file back and refresh again:
       `g.brief` is still `orbit-1` and has both (red until `same` is changed, even when `carry`
       is already fixed).
   Deps: 4 (same function)
   Traps: with a single event, the held event and the brief are the same one, and the fix in
   `carry` alone fills both. Do not write the event list again between the two refreshes: a new
   start time makes it a different brief. Run all calendar tests, because events without attendees
   now cause more calls of `gog`. A test that counts calls may need a filled list; do not weaken
   what it checks. `apply_splits` does its own lookup and does not change.
   Skills: none

6. **The lock pause ends when the screen is unlocked** (`src/daemon/session/autoshots.rs`)
   - `auto_poll_lock`: raising `elig_gen` and setting the pause "locked" stay inside
     `if changed`. When the state is `Unlocked`, call the existing `auto_clear_pause(&meeting,
     generation, "locked")` on every poll. It does nothing when the pause has another reason.
   → verify by one test in `autoshots_tests.rs`, directly after
   `lock_poll_changes_pause_and_generation`: start automatic screenshots, poll once with the
   screen unlocked. Set `auto_unlocked` to `None` (the test's "unknown"), clear `last_capture` if
   needed and run `auto_capture_once`: the pause is "locked". Set it back to unlocked and poll:
   no pause (red). Poll once more: `elig_gen` does not change.
   Deps: none
   Traps: removing the pause sends a `state` event, and `emit_state` raises `elig_gen` once. So the
   poll that removes it does change the number; compare only the poll after it. Never raise
   `elig_gen` on every poll: that throws away every capture in progress. Do not hold `lock_seen`
   while you take `inner`.
   Skills: none

7. **A piece of the notes and its action items are saved together** (`src/ai/recap.rs`)
   - `chunk_pending`, last `db(..)` closure: open `db.connection().unchecked_transaction()?`, give
     it to `meetings::add_chunk` and `items::insert`, and `commit()?` before `Ok(continued)`.
   → verify by one test in `command_tests.rs`, directly after
   `retranscribe_keeps_items_speakers_and_drops_old_chunks`, with `team_chat_stub`: a team meeting
   with one line that lasts 301 seconds. Add `CREATE TRIGGER no_items BEFORE INSERT ON
   meeting_items BEGIN SELECT RAISE(ABORT,'full'); END`. `recap::maybe_chunk_items` fails and
   `meetings::chunks` is empty (red: today it holds one). Drop the trigger and call it again: one
   piece and one item.
   Deps: none
   Traps: both functions only run one statement each, so no transaction opens inside another. Issue
   209 changes other parts of `recap.rs`. End the stub with a bare connection, as the tests beside
   it do.
   Skills: none

8. **README** (`README.md`, the manager), each sentence in its section:
   - **Draft in Gmail**: "If `gog` cannot be reached or is not signed in, the app checks again
     about every 5 minutes, so the button can appear a little later."
   - **Transcribe again**: "Until the new transcript is there, the old transcript and the notes
     cannot be changed, because the change would be lost."
   - **Export now**: "It also works while notes for another meeting are being written. While the
     meeting itself is being stopped or its own notes are being written, try again in a moment;
     **Regenerate** does not block it."
   - **Keep meeting audio**: "Audio whose keep time runs out while it is being transcribed again is
     kept until that is done; turning the setting off deletes it at once."
   - **Calendar**: "If the lookup of an event's attendees fails, it is tried again at the next
     check."
   → verify by reading them against the final code.
   Deps: 1, 2, 3, 4, 5
   Traps: the option lists further down in the README are generated; do not touch them.
   Skills: none

9. **Join and final checks** (the manager) → join in the order C, B, A; verify by the commands
   under Tests; fill in Evidence; then the diff review by a fresh Claude agent that gets only this
   plan, the diff and the reviewer contract. Ask it to check the list of `notes` lock users in
   step 1 on the final code.
   Deps: 1, 2, 3, 4, 5, 6, 7, 8
   Traps: other plans of this wave can change the same files; the later one takes over `main` and
   runs the full suite again before its merge. No artificial load on p620, so no stress loops.
   quickshell only through the scripts in `shell/tests/`. The repository is public: no real names
   or meeting content in tests, commits or the PR.
   Skills: none

## Post-merge

1. The owner updates the flake, switches and restarts the shell.
2. While notes are being written after a meeting, the owner presses **Export now** on an older one:
   it is exported.
3. With Gmail drafts on, the owner starts the daemon without a network and then connects: **Draft
   in Gmail** is offered after a finished follow-up email within about 5 to 10 minutes.

## Tests

- `nix develop --command cargo test --workspace --no-fail-fast`: no failures.
- `nix develop --command cargo clippy --workspace --all-targets -- -D warnings` and
  `nix develop --command cargo fmt --all -- --check`: no output that fails.
- `nix develop .#shell --command shell/tests/smoke.sh`: rc 0. No shell file changes.

Not proven before the merge: the real `gog` without a network, a real slow `hyprctl`, and a real
model that writes notes for minutes. The tests use scripts and local fake servers.

## Rollback

Revert the merge commit, update the flake and switch. Nothing stored changes its form. To undo one
part only, revert its commit; each step has its own.

## Deviations

- The branch holds #208 and #209 before they are on `main`, so that all are tested together.
- One commit per group (steps 1 to 3, 4 and 5, 6 and 7), because each group was built in one worktree. A
  rollback of one step therefore reverts its neighbours too.
- Step 1: the red cases and the guards of the export are in one list, so one failure shows all. The
  test of the deleted interview links its meeting after `session.new`, which refuses a candidate that
  already has an interview.
- Step 5: the comment above the reuse of known attendees is corrected (b41b6b0).

## Evidence

- 1: c776ba1
- 1 red: `cargo test --lib, old behaviour` → export and candidate delete refused for another meeting's notes ("The notes are being written; try again in a moment."); an export of a meeting that is stopping or has rolling notes was allowed
- 2: c776ba1
- 2 red: `cargo test --lib while_it_runs, old behaviour` → transcript.edit, notes.edit and notes.restore gave no error; expected "This meeting is being transcribed again."
- 3: c776ba1
- 3 red: `cargo test --lib sweep_leaves_expired_audio, old behaviour` → "still in use": the audio was deleted
- 4: c41a1b1
- 4 red: `cargo test --lib a_failed_gmail_check, old behaviour` → left false, right true
- 5: c41a1b1
- 5 red: `cargo test --lib, old behaviour` → 0 passed, 3 failed; left [], right ["Kiran Rao"] (an invented name)
- 6: cd3ee44
- 6 red: `cargo test --lib a_lock_pause_from_a_capture, old behaviour` → left Some("locked"), right None
- 7: cd3ee44
- 7 red: `cargo test --lib a_notes_piece_and_its, old behaviour` → "a piece without its items was stored"
- 8: b41b6b0
- 9: `the full suite (all workspace tests, doc tests, clippy, fmt)` → on b41b6b0: library 1101 passed, 0 failed, 6 ignored; every other part exit 0, except one test of recap_rolling, which could not open a new database (the known rare error of #57, reopened with the log)
- 9: `the test program recap_rolling, three more runs` → 9 passed, 0 failed, each time
- 9: `the full suite on bee741c, with #57, #211 and #213` → library 1121 passed, 0 failed, 6 ignored; every other part exit 0. The error of #57 also failed the first CI run; its cause is found and fixed there
- O1: `cargo test --lib export` → passed
- O2: `cargo test --lib a_candidate_is_deleted delete_waits_for_notes` → passed
- O3: `cargo test --lib while_it_runs a_new_line_can_be` → passed
- O4: `cargo test --lib sweep_` → passed
- O5: `cargo test --lib gmail` → 6 passed
- O6: `cargo test --lib, attendee and carry tests` → passed
- O7: `cargo test --lib autoshots` → passed
- O8: `cargo test --lib a_notes_piece_and_its` → passed

Not proven here: a real slow `hyprctl` or lock screen, the real `gog`, and a model that writes notes
for minutes.

## Review triage

- codex-diff r1: not obtained (Codex is out of quota; the owner said to continue without it)
- Check agents, groups A and C: 0 findings; group A's list of the `notes` lock users was confirmed
- Check agent, group B: 1 finding, an outdated comment, fixed (b41b6b0)
- claude-diff r1: 2 findings
- claude-diff r1 F1 an export that waits behind another export while its meeting is stopped can show unmerged action items => rejected: an accepted limit of the spec; no data is lost, and the next export is complete
- claude-diff r1 F2 Rollback speaks of one commit per step => rejected: Deviations names the one commit per group, and the approved text stays as it is
