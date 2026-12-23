---
status: approved
issue: 214
spec: spec/2026-12-23-214-library-right-meeting.md
tiers:
  1: "heavy — decides which files on the user's disk the app may delete"
  2: "standard — one condition in one query, with a regression test"
  3: "heavy — changes what the upgrade of old settings writes in every database"
  4: "standard — three small changes in the open session, each with a test"
  5: "heavy — deletes stored rows at every opening of the database"
  6: "heavy — decides which private text reaches AI providers and agents"
  7: "heavy — lets agents use a command that was refused during a local-only interview"
  8: "light — runs checks and records them"
coders: # the owner asked for parallel work; each group works in its own worktree
  1: claude # group A, independent of groups B and C
  2: claude # group A, same worker, after step 1; it changes the same files
  3: claude # group A, same worker; independent of groups B and C
  4: claude # group B, independent of groups A and C
  5: claude # group B, same worker, after step 4; both change library.rs
  6: claude # group C, independent of groups A and B
  7: claude # group C, same worker, after step 6; both change src/mcp/mod.rs
reviewers:
  - claude (diff) # Codex is out of quota; a fresh agent with only the plan, the diff and the reviewer contract
files:
  - intent/2026-12-23-214-library-right-meeting.md
  - spec/2026-12-23-214-library-right-meeting.md
  - plan/2026-12-23-214-library-right-meeting.md
  - src/core/export.rs
  - src/core/project.rs
  - src/ai/recap.rs
  - src/db/mod.rs
  - src/db/repos/exports.rs
  - src/db/repos/meetings.rs
  - src/db/repos/profiles.rs
  - src/daemon/session.rs
  - src/daemon/session/artifacts.rs
  - src/daemon/session/config.rs # one function becomes visible to its neighbours
  - src/daemon/session/dispatch.rs
  - src/daemon/session/library.rs
  - src/daemon/session/notes.rs
  - src/daemon/session/command_tests.rs
  - src/mcp/mod.rs
  - tests/mcp_flow.rs
  - shell/Library.qml
  - shell/tests/harness-library.qml
  - README.md
dependencies: []
---

# Plan: the Library opens, exports and deletes the right meeting, and old text stays gone

Twelve small faults around exports, saved meetings, deleting, profiles and project folders. Three
workers fix them at the same time. The manager joins their changes, runs step 8 and makes the
commits. Find code by function name; the line numbers are from before 208 and 209.

**Start only when issues 208 and 209 are on `main`.** Both change `session.rs`, `library.rs` and
`command_tests.rs`. Issue 209 also changes `project.rs`, `recap.rs`, `dispatch.rs`, `mcp/mod.rs`
and `profiles.rs`.

Words used here: an **agent** is a caller with origin `mcp` or `agent`. A **local-only**
interview is a meeting that agents may never see. The **snapshot** is the source
`restored-meeting:<id>`, a summary of a reopened meeting that goes to the assistant.

Fixed decisions:

- The app recognises its export folder by file number and time of creation, never by the text in
  `notes.md`. Every file still needs its own identity and checksum to match before it is removed.
- Folders that already exist twice are not merged. An existing "My profile" is not removed.
- The size limit never applies to the snapshot. No document is dropped.
- During a local-only interview, only `items.list` and the MCP tool `meeting_status` give agents
  more than today. `meeting_status` then says only whether a recording is running. `now.get` and a
  named local-only meeting stay refused.
- `project.read` says where its text starts; it does not cut the text.
- No new table, column, command or dependency.

## Who does what

| Group | Steps | Product files |
|---|---|---|
| A: exports and profiles | 1, 2, 3 | `export.rs`, `exports.rs`, `artifacts.rs`, `profiles.rs`, `Library.qml` |
| B: open and delete | 4, 5 | `library.rs`, `notes.rs`, `meetings.rs`, `db/mod.rs` |
| C: project folder and agents | 6, 7 | `project.rs`, `session.rs`, `recap.rs`, `dispatch.rs`, `config.rs`, `mcp/mod.rs` |

- Each group has its own worktree and branch, made from the commit that approves this plan.
  Workers do not stage, commit or push. They run only the tests of their step.
- A worker stops at the end of each step and reports. The manager reads the diff, commits it
  there and sends the next step, so every commit holds one step.
- Only `command_tests.rs` and `README.md` are shared. Nobody moves or reformats code there. Each
  step below names its place in the tests. In the README each group changes only its own section.
- The manager brings the commits to the task branch in step order with `git cherry-pick -n` and
  commits each one with its lines in `## Evidence`.

## Done when

| Outcome | Proven by | When |
|---|---|---|
| O1 After a restart that numbers the disks differently, the next export uses the same folder and "delete with export" removes the app's files | tests of step 1 | pre-merge |
| O2 Deleting a screenshot removes its picture from the export folder, or the user is told that it may still be there | tests of step 1 | pre-merge |
| O3 One failed export after a rename does not lead to a second folder | test of step 2 | pre-merge |
| O4 A profile text written in the app never comes back as an extra profile "My profile" | tests of step 3 | pre-merge |
| O5 A meeting recorded with a full set of documents can be opened and continued, with all documents | tests of step 4 | pre-merge |
| O6 After an old chat is opened, or a meeting or chat fails to load, the previous meeting can be opened from the Library at once | tests of step 4 | pre-merge |
| O7 After a speaker is renamed in a reopened meeting, the transcript that the assistant gets uses the new name | test of step 4 | pre-merge |
| O8 Deleting or discarding the open meeting empties the panel | tests of step 5 | pre-merge |
| O9 Deleting a meeting also deletes the names of its speakers, and names left by earlier deletes are removed | tests of step 5 | pre-merge |
| O10 Text from a profile's former project folder is never used once another folder is set | tests of step 6 | pre-merge |
| O11 `project.read` gives the number of the line where its text starts | test of step 6 | pre-merge |
| O12 While a local-only interview is open, agents can read the items of a series and use the status check, which then says only whether a recording is running | tests of step 7 | pre-merge |

## Steps

Every step starts with its test. Run it on the old behaviour and keep the output for
`## Evidence`. Where a test needs a new parameter, add the parameter with today's behaviour first.
"Red" marks what must fail before the fix, "guard" what passes before and after. Use made-up text.

1. **The app knows its export folder after a restart** (`src/core/export.rs`, `README.md`)
   - `Identity` (device number, file number, time of creation) gets its own `PartialEq` instead of
     the derived one: file number and time must be equal, and the device number too when there is
     no time. The three stored values stay, and so does `Eq`.
   - New small function on `Ownership` that says whether a `PinnedFolder` is the stored export
     folder: it compares only the last entry of both `ancestry` lists. Use it in the three places
     that compare a stored list: `verified_prior`, `fill_pinned` and `prepare_cleanup`.
     `PinnedFolder::check` goes on comparing the whole list.
   - `remove_tracked_shot`: `FolderEntry::Missing` gives `Ok(())` as today. Four other exits give
     one new error: `FolderEntry::Other`, the two places where `verified_prior` is false (one is
     for records without `ownership`, from before issue 111), and the `changed_export()` for a
     replaced `screenshots` folder. Its text, with `tracked.dir` as the folder: "The picture may
     still be in <folder>, because the app no longer recognises it." `delete_screenshot` in
     `artifacts.rs` already passes the text on to the Library and still deletes the row.
   - README, section on exports, new sentence after "A renamed meeting's folder is renamed with
     it.": "If you replace the folder or restore it from a backup, the app treats it as yours: the
     next export makes a new one, such as `… (2)`, and deleting the meeting leaves the old one."
   - README, the sentence about deleting a screenshot gets: "If the app no longer recognises the
     folder, the picture stays there and the app tells you which folder it is."
   → verify by `cargo test --lib core::export`, new test
   `an_export_is_recognised_after_the_disks_are_renumbered`, built like
   `ownership_reexport_keeps_old_verified_files_and_removes_shots_by_digest`. Place and fill an
   export. In the returned `Ownership`, add 1 to the device number of every `Identity` (folder,
   notes, both subfolders and their files) and replace the first entry of `ancestry` completely.
   - `place_tracked` gives the same path (red: `… (2)`).
   - `remove_tracked_shot` removes `screenshots/shot-01.png` (red: `Ok`, but the file is there).
   - `prepare_cleanup(..).run()` lists `notes.md` as removed (red: only "." is retained).
   - An edited `notes.md` stays (guard).
   - A new folder with the same files at the same path is not accepted for cleaning up (guard),
     and `remove_tracked_shot` gives an error for it (red). A missing folder gives `Ok` (guard).
   - A record like the one in `export_cleanup_retains_ambiguous_legacy_assets_and_rejects_a_replaced_root`
     (`ownership` and `write_id` are `None`), with one `notes.md` that was edited: an error, and the
     picture is still there (red: `Ok`). With the notes unchanged the picture goes (guard).
   - Each of these errors holds the folder's path and "may still be in".
   - Two identities without a time and with other device numbers differ (guard).
   Deps: none
   Traps: the identity is saved as JSON in `meeting_exports.ownership`, so its shape must not
   change. A folder left by a failed first export has no record and is `Other`; deleting a
   screenshot of that meeting now shows the message, which is intended. The app cannot always tell
   whether the picture was ever exported, so the text says "may". Run the existing tests for
   replaced and moved folders: they make new folders, so they must stay green. Do not use the
   meeting id in `notes.md` as proof.
   Skills: none

2. **A failed export keeps the record of a renamed folder** (`src/db/repos/exports.rs`,
   `src/core/export.rs`, `src/daemon/session/artifacts.rs`,
   `src/daemon/session/command_tests.rs`)
   - `begin_write` gets a last parameter `verified: bool`. Both `CASE` conditions become
     `meeting_exports.dir = excluded.dir OR ?4`.
   - New `PlacedExport::verified(&self) -> bool`, which is `self.previous.is_some()`:
     `place_tracked` sets `previous` only for a folder it has recognised.
   - `export_meeting` passes `placed.verified()`. The three calls in the tests of `export.rs` pass
     `false`.
   → verify by `cargo test --lib failed_export`, new test
   `a_failed_export_after_a_rename_keeps_the_folder` directly after
   `export_writes_meeting_data_and_remembers_folder`: export a meeting with one screenshot; rename
   the meeting; replace the exported `screenshots` folder by a plain file of that name; export
   again and get an error; `exports::tracked` still has its `ownership` (red: none). Remove the
   plain file and export a third time: the path ends in the new name without " (2)" (red), and the
   export root holds one folder (red). `cargo test --lib core::export` stays green.
   Deps: 1
   Traps: `place_tracked` renames the folder before `begin_write` runs, so the record must move to
   the new path even though filling fails. A new folder and one adopted by its text have
   `previous = None` and must still start without a record.
   Skills: none

3. **No second profile** (`src/db/repos/profiles.rs`, `shell/Library.qml`,
   `shell/tests/harness-library.qml`)
   - `migrate_legacy`: when there is old text and no mark, and `context_profiles` already has a
     row, write only the mark (`context_profiles_migrated`), in the same transaction. Insert no
     profile and select none. Without a profile it works as today.
   - `saveProfile` in `Library.qml`: remove the line with the two `setSetting` calls.
   - `harness-library.qml`, `saveRefused` and `typedOnKept` look at
     `client.settings.personal_context`. Let them look at `root.lib.cur.personal_context`, with the
     same expected texts. `typedOnKept` also checks that the setting is not "saved about".
   → verify by `cargo test --lib profiles`, new test beside
   `migration_respects_explicit_selection`: save and select a profile, set the setting
   `personal_context` to the same text, run `migrate_legacy` twice: one profile, still selected
   (red: two). Delete it and run again: none (red). `migration_respects_explicit_selection` and
   `cargo test --test old_data` stay green (guards for real old databases). The manager runs
   `shell/tests/smoke.sh`; `typedOnKept` is red with the old line in `saveProfile`.
   Deps: none
   Traps: do not write the mark when there is no old text: it would show up in `settings.get` and
   break the key lists in `settings.rs` and `tests/old_data.rs`. Start quickshell only through the
   scripts in `shell/tests/`. If the harness reads `cur` before the list has been loaded again,
   move the check to the next step of the harness; do not add a wait.
   Skills: none

4. **Opening a saved meeting or chat** (`src/daemon/session/library.rs`,
   `src/daemon/session/notes.rs`, `src/daemon/session/command_tests.rs`)
   - `session_restore`, meeting: when `replace_restored_source` gives the snapshot back, put it in
     with `g.sources.insert(0, source)` instead of `context::add`. `restore_chat` does the same
     with saved snapshots.
   - `session_restore`, meeting and chat: move what follows `session.reset` into one inner function
     that returns the answer or the error. Then call `emit_state` once and return that result. So
     the state is sent after a chat too, and also when loading fails.
   - `speakers_rename`: after `g.speaker_names` has changed, call
     `Self::refresh_restored_source(g, &meeting)`. It does nothing when that meeting has no
     snapshot.
   → verify by `cargo test --lib reopened`, new tests with "reopened" in their names, directly
   after `reopened_meeting_with_a_grown_snapshot_opens_twice`:
   - Without opening the meeting first, fill `sources` through `context::add`: once with 8 short
     sources, once with four of 16,000 characters. `save_chat_of`, reset, then open, save, reset
     and open again. Each time `resume_meeting` is the meeting, there is one snapshot and all own
     sources are there (red at the first opening).
   - With `left_meeting_with_chat`: open the meeting, subscribe, open the chat with
     `session.restore`. After `history` comes `state`, and its `meeting` is null (red: no `state`).
   - With a meeting open, rename the table `meeting_speakers` with SQL and open another meeting: an
     error, and after `session.reset` comes `state` with `meeting` null (red: no `state`). Rename it
     back. The same for a chat with the table `candidate_conversations` (red). An id that does not
     exist gives an error and no event (guard).
   - `ask_meeting` (its lines have speaker 0), open it, `speakers.rename` with key "0" and "Ada":
     the snapshot's transcript has "Ada: " and not the old label (red). With an empty name the old
     label is back.
   Deps: none
   Traps: do not remove `if agent` around `emit_state` in `dispatch.rs`: a restore refused during a
   recording would then cancel an automatic screenshot. An agent's restore sends the state twice,
   as it does for meetings today. The lock is not re-entrant; `emit_state` takes the `g` you hold. The
   checks before the reset return as today, without a state.
   `context` is still used in `restore_chat`.
   Skills: none

5. **Deleting takes the panel and the names along** (`src/daemon/session/library.rs`,
   `src/db/repos/meetings.rs`, `src/db/mod.rs`, `src/daemon/session/command_tests.rs`,
   `README.md`)
   - `delete_session_rows`: directly after `self.reset_session(g)`, send `session.reset` and call
     `emit_state(g)`, as `delete_candidate_rows` does.
   - `meetings::delete`: in the same transaction, delete the rows of `meeting_speakers` with this
     `meeting_id`.
   - `Database::prepare`: at the end of the upgrade transaction, delete the rows of
     `meeting_speakers` for which `NOT EXISTS` a meeting with that id.
   - README, "Delete a meeting from Settings, Restore": add "The names you gave its speakers go
     with it."
   → verify by `cargo test --lib deleting`, new tests with "deleting" in their names:
   - `command_tests.rs`, directly after `deleting_the_current_chat_waits_for_the_recording`: with
     `short_meeting`, subscribe, then `session.delete`: `session.reset`, then `state` with `meeting`
     null (red). The same with `session.discard` (red). Deleting a meeting that is not open sends
     no `session.reset` (guard).
   - `meetings.rs`: name a speaker in two meetings, delete one: its row is gone (red) and the other
     name is still there (guard).
   - `db/mod.rs`: a database file with a name for a meeting that does not exist: after opening it
     again the row is gone (red), and the name of an existing meeting stays (guard).
   Deps: 4
   Traps: keep the reset before the deletes, because it can write an unfinished answer to the
   database. Send nothing when the session was not reset. Use `NOT EXISTS`, not `NOT IN`. The test
   `speaker_updated_at_column_is_added_to_an_old_database` names a speaker of "m1" without a
   meeting and must now insert that meeting too. The database is opened often while the app runs,
   also during a recording, so the clean-up must be this one statement and nothing slower. The
   confirmed delete with an export uses the same function and gets no test of its own.
   Skills: none

6. **The project index answers only for the folder that is set** (`src/core/project.rs`,
   `src/daemon/session.rs`, `src/ai/recap.rs`, `src/mcp/mod.rs`,
   `src/daemon/session/command_tests.rs`, `README.md`)
   - `Index::search` and `Index::read` get `folder: &str` after `profile`. Search adds
     `EXISTS (SELECT 1 FROM scans WHERE profile=… AND folder=…)` to its query. Read adds it to the
     query that checks whether the file is known, and runs both queries in one transaction.
   - `Index::read` also returns the first line of the first piece it returns. Put its results in a
     small struct, because with 209's `skip` the tuple gets too long.
   - Callers: `project_tool` hands over the folder it already reads, for search and read, and
     answers with that first line as `from_line`, or the asked number when there is no text.
     `project_block` (`session.rs`) and `project_excerpts` (`recap.rs`) hand over their `folder`.
     The direct calls in the tests of `project.rs` get the parameter.
   - The description of `project_read` in `mcp/mod.rs` gets: "from_line in the result is the line
     the text really starts at."
   - README, section "Project folder", first bullet, one sentence at the end: "After you choose
     another folder, nothing from the old one is used; the new one is used once it has been read."
   → verify by `cargo test --lib folder_that_is_set`, `cargo test --lib core::project` and
   `cargo test --lib notes_get_project_excerpts`:
   - `command_tests.rs`, new test `only_the_folder_that_is_set_is_used`, after 209's tests for
     `project.read`: index a folder with a rare word and wait for the scan. Then set
     `project_folder` with SQL to a path that does not exist. For both agent origins and the user,
     `project.search` finds nothing and `project.read` of the old path fails (red).
     `project_block` is `None` (red).
   - In the same test, before the setting changes: a file of three lines, `project.read` with
     `from_line` 3 for both agent origins. The text starts with line 1 and `from_line` is 1
     (red: 3). From a line after the end of the file, the text is empty and `from_line` is the
     asked number (guard).
   - `recap.rs`, in `notes_get_project_excerpts_from_the_selected_profiles_folder`: after the same
     change of the setting, `project_excerpts` is empty (red).
   - 209's tests for long lines and for the clean-up stay green (guards).
   Deps: none
   Traps: compare the folder text exactly as `profiles::set_folder` stored it. A scan of the same
   folder keeps its row in `scans`, so searches go on during a rescan. `search` and `read` must not
   take 209's lock `WORKING`: a scan can hold it for a long time. `project_block` got a new
   parameter in 208.
   Skills: none

7. **Agents while a local-only interview is open** (`src/daemon/session/dispatch.rs`,
   `src/daemon/session/config.rs`, `src/mcp/mod.rs`, `src/daemon/session/command_tests.rs`,
   `tests/mcp_flow.rs`, `README.md`)
   - `handle`: `use_current` is false for `items.list`, and the open session's meeting is looked up
     only when `use_current` is true. The other commands in that list stay as they are.
   - `hide_interviews`: empty the fields of `state.get` before `local_only_ids` is called. They need
     only `local_now`; today a failed `local_only_ids` leaves them filled.
   - `hide_interviews` returns `Result<(), String>`. When `local_only_ids` fails, it returns an
     error for `items.list` and `last_time.get`, and `Ok` for all others. `handle` gives that error
     to the caller instead of the answer.
   - In its `items.list` arm, while `local_now` is true, also remove items of
     `context_meeting(&g)`. That function in `config.rs` becomes `pub(super)`.
   - `meeting_status` in `mcp/mod.rs`: when `now.get` fails, `now` is `{"status": "unavailable"}` and
     `state` is a new object with only `recording`. `state.get` keeps its `?`, so a stopped daemon
     still gives an error.
   - README, "Local-only interviews are invisible to agents.": add "While one is open,
     `meeting_status` says only whether a recording is running."
   → verify by `cargo test --lib agent_origin_is_read_only`, extended after the part with the
   series "Weekly", and `cargo test --test mcp_flow`:
   - With `local_only` on, `items.list` with only the series gives "team item" and not "secret
     item", for `agent` and `mcp` (red: refused).
   - The same with `resume_meeting` set to the interview and its link to the candidate removed with
     SQL: "secret item" is still not there (red until the last rule is in).
   - `items.list` with the interview's id is refused (guard, with the link in place). `now.get`
     and `transcript.get` without a meeting are refused (guard). `items.list` without meeting and
     series says "Give a meeting or a series." (red: refused as local-only).
   - Rename the table `candidate_conversations` with SQL: `items.list` and `last_time.get` for the
     series give an error (red: an unfiltered answer). With the interview open, `state.get` has
     null `meeting`, `candidate`, `consent` and `calendar_title` for both agent origins (red: the
     first three are filled). Rename it back.
   - `mcp_flow.rs`, a new test with its own daemon: make a candidate, `session.new` with it, switch
     its `local_only` on, then the tool `meeting_status`: no error, `state` is exactly
     `{"recording": false}` and `now` exactly `{"status": "unavailable"}` (red: an error). The check
     without a daemon stays, and so does the one of the full answer without an interview.
   Deps: 6
   Traps: this is a privacy gate; change nothing for the other commands. Do not pass on the text
   of the refusal in `meeting_status`, and pick the state's fields by name: a list of fields to
   remove would miss the next new one. `candidates::for_meeting` treats a failed read as "not
   local-only", which is why the filter after the answer must be strict. Put the lookups that need
   the lock before the point where it is released.
   Skills: none

8. **Final checks** (the manager) → verify by the commands under Tests; fill in Evidence; then the
   diff review by a fresh Claude agent that gets only this plan, the diff and the reviewer contract.
   Deps: 1, 2, 3, 4, 5, 6, 7
   Traps: no artificial load on p620; quickshell only through the scripts in `shell/tests/`.
   Skills: none

## Not in this task

- **Merging folders that already exist twice, and removing an existing "My profile":** the app
  cannot know which one the user works in.
- **File systems without a time of creation:** the disk's number is the only other mark there.
- **A folder left by a failed first export:** nothing in it was ever recognised, so the app must
  not delete there. This is the rule of issue 111.
- **A crash between renaming a folder and recording it, and exports from before issue 111 after a
  failed export:** rare, and they need a new kind of record.
- **The old copy of the profile text in the settings:** nothing reads it, and it is encrypted.
- **Speaker names inside saved notes and earlier answers:** they are finished text. After a rename
  the assistant can still read the old name there.
- **The other fields of `state.get` for agents that use `ctl`:** the start time, the series and the
  hint that local-only is on stay visible there, as today. The shell reads the same command.

## Post-merge

1. The owner updates the flake, switches, and restarts the daemon and the shell.
2. The owner exports a meeting, restarts the computer and exports it again: still one folder. This
   shows the fix only if the disks got other numbers, so it is no proof on its own.
3. The owner opens a meeting, deletes it in the Library and sees an empty panel.

## Tests

- `nix develop --command cargo test` (all), `cargo clippy --all-targets`, `cargo fmt --check`: no
  failures or warnings.
- `nix develop .#shell`: `shell/tests/smoke.sh`, `shell/tests/lint.sh`: rc 0.

## Rollback

Revert the merge commit. No stored format changes, so the older version reads everything. Names of
speakers that were removed with their meetings do not come back.

## Deviations

- The branch holds #57, #211, #213 and #212, which are merged before it, so that all are tested
  together. One commit per group; a rollback of one step reverts its neighbours too.
- Step 1: two tests instead of one, and one more assertion (no "notes (updated).md" in a renumbered
  folder).
- Step 2: no command renames a meeting, so the test renames it in the database.
- Step 3: the plan contradicts itself. It says that nothing but the mark is written when a profile
  exists, and that `tests/old_data.rs` stays green, but that test expected a selected profile. The
  manager followed the approved spec: the test no longer expects `selected_context_profile`, and the
  file is not in `files:`. The old text stays in the settings.
- Step 4: the meeting counts as open only after the lookup of its candidate, the last one that can
  fail; found by a check agent.
- Step 4: when loading fails, the session is reset again (ae5e082), so that no text of a half-loaded
  meeting stays. Without this, the change above could leave a local-only interview's text unmarked.
- Step 5: the README sentence is split into three.
- Step 6: two test helpers also take a folder.
- Step 7: the list of local-only meetings is read only for the two commands that use it. The answers
  are the same.

## Evidence

- 1: 8427945, 662c9e4
- 1 red: `cargo test --lib core::export, old behaviour` → 0 passed, 2 failed; left ".../2026-10-30 Renumbered (2)", right ".../2026-10-30 Renumbered"
- 1 red: `cargo test --lib deleting_tells_when, before 662c9e4` → "a link: {}"
- 2: 8427945
- 2 red: `cargo test --lib failed_export, new parameter ignored` → left ".../2026-12-23 New (2)", right ".../2026-12-23 New"
- 3: 8427945
- 3 red: `cargo test --lib migration_adds_no_profile, old behaviour` → an extra profile "My profile"
- 3 red: `smoke.sh, old line in saveProfile` → "FAIL (library): typedOnKept: want True, got False"
- 4: 35fad8e, ae5e082
- 4 red: `cargo test --lib reopened_, old behaviour` → "8 sources, first opening: You can add up to 8 sources."; no `state` after a failed load; the old speaker name in the transcript
- 4 red: `cargo test --lib reopened_meeting_is_left_when_the_next, old order of the lookups` → no state: ["candidates"]
- 4 red: `cargo test --lib reopened_meeting_is_left_when_the_next, before ae5e082` → text left: ["candidates"]
- 5: 35fad8e
- 5 red: `cargo test --lib delet, old behaviour` → "the panel keeps the meeting"; the speaker names were still there
- 6: 4bbf0db
- 6 red: `cargo test --lib only_the_folder_that_is_set_is_used, old behaviour` → the text of the former folder was found and read; from_line 3 instead of 1
- 7: 4bbf0db
- 7 red: `cargo test --lib agent_origin_is_read_only, old behaviour` → left Err("This interview is local-only"), right Ok(["team item"])
- 7 red: `cargo test --test mcp_flow meeting_status, old behaviour` → "This interview is local-only"
- 8: `the full suite on c88cb6a, which has the same Rust code` → library 1133 passed, 0 failed, 6 ignored; every other part exit 0
- 8: `the full suite on ae5e082` → library 1134 passed, 0 failed, 6 ignored; every other part exit 0
- 8: `lint.sh and smoke.sh on c88cb6a, with #216` → both exit 0; call-state.sh and keys.sh run in CI
- O1: `cargo test --lib core::export` → 34 passed
- O2: `cargo test --lib a_picture_in_an_unrecognised_export` → passed
- O3: `cargo test --lib failed_export` → passed
- O4: `cargo test --lib profiles; smoke.sh` → passed
- O5: `cargo test --lib reopened_` → 7 passed
- O6: `cargo test --lib reopened_` → 7 passed
- O7: `cargo test --lib reopened_` → 7 passed
- O8: `cargo test --lib deleting_the_open_meeting` → passed
- O9: `cargo test --lib speaker` → passed
- O10: `cargo test --lib folder_that_is_set notes_get_project_excerpts` → passed
- O11: `cargo test --lib folder_that_is_set` → passed
- O12: `cargo test --lib agent_origin; cargo test --test mcp_flow` → passed

Not proven here: a real restart that numbers the disks differently (the tests change the stored
numbers), and a scan that ends exactly between the two queries of one read.

## Review triage

- codex-diff r1: not obtained (Codex is out of quota; the owner said to continue without it)
- Check agent, group A: 1 finding: no message when the export folder was replaced by a link; fixed (662c9e4)
- Check agent, group B: 2 findings, both fixed (35fad8e)
- Check agent, group C: 0 findings
- claude-diff r1: 3 findings
- claude-diff r1 F1 [blocker] after a failed candidate lookup a local-only interview's text stays without its mark => fixed (ae5e082)
- claude-diff r1 F2 tests/old_data.rs is not in files: => fixed (recorded under Deviations)
- claude-diff r1 F3 no message when a link or file replaced the export folder => fixed (662c9e4)
- claude-diff r2 (the fixes of F1 and F3): 2 findings, none blocking; verdict READY
- claude-diff r2 F1 a failed reopen can leave the profile of the meeting's chat selected => rejected: older than this change, and not meeting text
- claude-diff r2 F2 no message when the export folder is on a disk that is not connected => fixed (README says so; the spec accepts a missing folder without a message)
