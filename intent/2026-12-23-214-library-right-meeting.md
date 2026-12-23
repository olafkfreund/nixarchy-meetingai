---
status: approved
issue: 214
author: olafkfreund
---

# Intent: the Library opens, exports and deletes the right meeting, and old text stays gone

## Problem

A code review found twelve small faults around saved meetings, profiles and exports. All were
re-read in the code on `main` plus issue 207. None has been reproduced in the running app yet.

**Exports**

- The app remembers its export folder partly by the number the system gives the disk. That
  number can change at a restart. Then the app no longer knows its own folder: the next export
  makes a second one, `<name> (2)`, and "delete with export" leaves all exported files behind.
- Deleting a screenshot in that situation leaves the picture in the exported folder and says
  nothing. The same happens in an export of an early version whose notes the user has edited.
- When a meeting was renamed and the next export fails once, for example on a full disk, the app
  loses the folder in the same way.

**Opening a saved meeting or chat**

- A meeting recorded with 8 attached documents, or with about four long ones, cannot be opened
  again. The app says the context is full.
- After opening an old chat, the shell still believes the previous meeting is open. "Open
  transcript" on that meeting then only closes the Library.
- After a speaker gets a name in a reopened meeting, the assistant still gets the old name in
  the earlier transcript.

**Deleting**

- Deleting or discarding the meeting that is open leaves its transcript and answers on the panel.
- The names given to its speakers stay in the encrypted database for good.

**Profiles and project folders**

- A new user who writes a profile text finds a second profile, "My profile", with the same text
  after the next start. A deleted profile can come back this way.
- After a profile gets another project folder, answers, notes and agents can use text of the old
  folder under the new folder's name until the new one has been read.

**Agents** (AI programs that ask the app for data)

- `project.read` says "from line 120" when its text really starts at, say, line 95.
- While a local-only interview is open, an agent cannot get the action items of an unrelated
  series, and its first step, the status check, fails.

## Proposed outcome

- **O1.** After a restart that numbers the disks differently, the next export uses the same folder and "delete with export" removes the app's files.
- **O2.** Deleting a screenshot removes its picture from the export folder, or the user is told that it may still be there.
- **O3.** One failed export after a rename does not lead to a second folder.
- **O4.** A profile text written in the app never comes back as an extra profile "My profile".
- **O5.** A meeting recorded with a full set of documents can be opened and continued, with all documents.
- **O6.** After an old chat is opened, or a meeting or chat fails to load, the previous meeting can be opened from the Library at once.
- **O7.** After a speaker is renamed in a reopened meeting, the transcript that the assistant gets uses the new name.
- **O8.** Deleting or discarding the open meeting empties the panel.
- **O9.** Deleting a meeting also deletes the names of its speakers, and names left by earlier deletes are removed.
- **O10.** Text from a profile's former project folder is never used once another folder is set.
- **O11.** `project.read` gives the number of the line where its text starts.
- **O12.** While a local-only interview is open, agents can read the items of a series and use the status check, which then says only whether a recording is running.

## Affected users and systems

Everyone who exports, reopens or deletes meetings, uses profiles, or lets agents read. The code
is in `src/core/export.rs`, `src/core/project.rs`, `src/db/`, `src/daemon/session/`,
`src/mcp/mod.rs` and one function in `shell/Library.qml`.

## Constraints

- The app never deletes or changes a file in the export folder that it did not write or that the
  user has changed.
- Local-only never becomes weaker: apart from what O12 names, an agent learns nothing new about
  such an interview, also when a lookup in the database fails.
- Existing databases, export records and profiles keep working. No new table or column, no new
  dependency, no new command.
- Issues 208 and 209 are on `main` first; their behaviour does not change.
- Each fix starts with a test that fails on today's code. Tests use made-up text.

## Open questions

1. How should the app recognise its folder: by the file system's own marks, or by the meeting id
   written in `notes.md`? **Decided:** by the file system's marks (file number and time of
   creation). The text can be edited or copied, which is too weak for deleting files.
2. Should folders that already exist twice be merged? **Decided:** no. The app cannot know which
   copy the user works in.
3. Should an existing extra "My profile" be removed? **Decided:** no. It can hold text the user
   has edited since; the user can delete it.
4. Should `project.read` cut its text at the asked line, or say where the text starts?
   **Decided:** say where it starts. Nothing is lost, and it fits the paging of issue 209.
5. Should more agent commands than `items.list` work while a local-only interview is open?
   **Decided:** no. Only `items.list` with a series and the status check change.
6. What may the status check say during such an interview? **Decided:** only whether a recording
   is running. An agent that may start recordings already learns that from "Already recording."
