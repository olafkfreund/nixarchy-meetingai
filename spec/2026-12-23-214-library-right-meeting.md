---
status: approved
issue: 214
intent: intent/2026-12-23-214-library-right-meeting.md
---

# Spec: the Library opens, exports and deletes the right meeting, and old text stays gone

The code was read on `main` plus issue 207, together with the approved plans of 208 and 209.
Everything here comes from reading; the plan starts each step with a failing test.

## Design

### S1. The app knows its export folder again (O1, O2)

For every exported folder and file, `src/core/export.rs` stores an `Identity`: device number,
file number (inode) and time of creation. The device number follows the order in which the
system finds the disks, so it can change at a restart. Repository records on one of the owner's
hosts show unchanged files on one disk under three different device numbers.

- **Comparing:** when a time of creation is known, two identities are equal if the file number
  and that time are equal. Without one (some network and older file systems) the device number
  still counts, as today. The stored data does not change, so old records work.
- **The path above the folder:** today the identities of all parent folders, from `/` down, must
  match the stored ones. For stored records only the export folder itself will count, because
  some systems create `/` anew at each start. Checks within one running export still compare the
  whole path.
- **Every file** still needs its own identity and its checksum to match before it is removed. An
  edited file stays.
- **Screenshots:** `remove_tracked_shot` returns an error when the folder at the path is not one
  the app recognises. That includes an export from before issue 111 (it has no stored identities)
  whose notes were edited. The error has its own text, which names the folder and says that the
  picture may still be there. The daemon already shows that error and still deletes the screenshot
  from the database. A missing folder stays a success.

### S2. A failed export keeps the record of a renamed folder (O3)

`exports::begin_write` drops the stored record when the path changes. It will keep it when the
folder at the new path is the old one that was just recognised and renamed. A new folder, or one
found only by its text, still starts without a record.

### S3. No second profile (O4)

- `saveProfile` in `shell/Library.qml` stops copying the text into two old settings that nothing
  reads any more.
- `profiles::migrate_legacy` turns old settings text into "My profile" once. If a profile already
  exists, it will only write its "done" mark. This helps users whose settings already hold a copy.

### S4. Opening a saved meeting or chat (O5, O6, O7)

- **Full context:** the app adds a short summary of the meeting (the "snapshot", about 14,000
  characters) to its sources. The size limit will not apply to it, as issue 203 already decided
  for a snapshot that has grown. No document is dropped.
- **State:** `session_restore` sends the state after a chat, as it does after a meeting. For both
  it sends it also when loading fails, because the session was reset before.
- **Names:** `speakers_rename` refreshes the snapshot, as edits of notes and lines already do. Its
  transcript part then has the new name.

### S5. Deleting (O8, O9)

- `delete_session_rows` sends `session.reset` and the state when it resets the open session. This
  one place serves delete, discard and the confirmed delete with an export.
- `meetings::delete` also deletes the meeting's rows in `meeting_speakers`. Opening the database
  removes rows there whose meeting no longer exists.

### S6. The project index answers only for the folder that is set (O10, O11)

- `Index::search` and `Index::read` get the folder as a parameter. They return text only if the
  last finished scan of this profile was of this folder (table `scans`). Until a new folder has
  been read, a search finds nothing and a read says that the file is not in the index.
- `Index::read` does its two queries on one unchanging view of the file, so a scan that finishes
  in between cannot mix two folders.
- It also returns the line where its first piece starts. `project.read` gives that as
  `from_line`. When there is no text, it gives the number that was asked for.

### S7. Agents while a local-only interview is open (O12)

- **`items.list`** always needs a meeting or a series, so it no longer falls back to the open
  session. A named local-only meeting is still refused.
- **The filter after it** becomes the only guard for a series, so it gets stricter: if the list
  of local-only meetings cannot be read, the command fails instead of answering unfiltered. The
  same holds for `last_time.get`, which uses the same lines. While the open session is
  local-only, items of its meeting are removed too, even if the link to the candidate is missing.
- **`meeting_status`** (`src/mcp/mod.rs`) shows "Copilot status: unavailable." when `now.get` is
  refused. From the state it then passes on only `recording`: the rest holds the start time, the
  series and a hint that local-only is on. `now.get` itself stays refused.
- **`state.get`:** the daemon empties the interview's fields before it reads the list of
  local-only meetings. Today a failed read of that list leaves them filled.

## Alternatives rejected

- **S1, recognise a folder by the meeting id in `notes.md`:** anyone can edit or copy that text.
- **S1, store the disk's own id (UUID):** needs a new lookup and does nothing for old records.
- **S3, write the "done" mark in every new database:** the mark would then appear as a setting in
  `settings.get` and `settings.search`.
- **S4, drop a document to make room:** the user would lose a source without asking.
- **S4, send the state to every caller of `session.restore`:** a restore that is refused during a
  recording would then also cancel an automatic screenshot.
- **S5, a link in the table that deletes the names by itself:** needs the table to be rebuilt.
- **S6, ask `Index::stats` first and then search:** a scan can finish between the two.
- **S6, cut the text at the asked line:** would have to work together with 209's `skip`.
- **S7, let all commands with a fallback through:** the others really do read the open session.

## Accepted limits

- File systems without a time of creation keep today's fault.
- A folder that was replaced, or restored from a backup, is a new folder for the app: the next
  export makes `<name> (2)`.
- After a failed first export nothing was ever recognised, so that folder still stays behind.
- If the app is killed between renaming the folder and recording it, the record is lost.
- An open meeting can hold up to 9 sources, or up to one snapshot more than the limit. Adding
  another document is refused with today's message.
- Saved notes and earlier answers keep the speaker names they were written with.
- The old copy of the profile text stays in two settings of the encrypted database.
- A user who deleted every profile before this update can still see "My profile" once.

## Risks

- **S1 decides which files are deleted.** The rule gets slightly weaker: a block-for-block copy of
  the disk, mounted at the same path, would be accepted. File numbers, times and checksums must
  still match, and that copy holds the same export.
- **S5 deletes rows at every opening of the database.** Only names without a meeting are touched.
- **S6:** the compared folder text must have the same form in both places. Both come from
  `profiles::set_folder`.
- **S7 opens a refused command.** Tests cover both kinds of agent, a missing link and a failed
  lookup.

## Verification

Each test must fail before its fix, unless the plan calls it a guard.

- O1: change the stored device numbers and the identity of `/` in memory, then place, clean up
  and remove a screenshot. A replaced folder is still refused.
- O2: a replaced folder, and an early export with edited notes, give an error that names the
  folder; a missing folder does not.
- O3: export, rename, make the next export fail, export again: one folder.
- O4: save a profile, run the migration twice: one profile; delete it and run again: none.
- O5: a meeting with 8 sources, and one with four of 16,000 characters, opened twice.
- O6: the events after opening a chat while a meeting is open, and after a meeting and a chat
  that fail to load.
- O7: the snapshot's transcript after a rename and after a cleared name.
- O8: the events after deleting and after discarding the open meeting.
- O9: rows in `meeting_speakers` after a delete, and after reopening a database with old ones.
- O10: search, read, chat text and notes text after the folder setting changed.
- O11: a read from line 3 of a short file.
- O12: `items.list` for a series, `state.get` and `meeting_status` while a local-only interview is
  open, the first two also with a failed lookup.
- All: the full suite, clippy, fmt and the shell checks.
