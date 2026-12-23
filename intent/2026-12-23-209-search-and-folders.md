---
status: approved
issue: 209
author: olafkfreund
---

# Intent: searches find everything they should, and a removed project folder leaves no text behind

## Problem

A code review found four ways in which a search or a list gives an incomplete answer
without saying so, and one way in which text stays on disk after the user removed it. All
were re-read on `a4de27e`; none has been reproduced yet.

"Agents" below means AI tools that read the app's data, through its MCP server (the
connection for AI tools) or the command line. A "local-only" interview is one that agents
may never see.

**Agents get incomplete answers**

- **Transcript search.** The app first takes a fixed number of matching lines, newest
  first, and only then removes those from local-only interviews. If a recent local-only
  interview uses the word often, nothing is left. The agent is told "No transcript lines",
  although older meetings that it may read contain the word. Nothing private leaks.
- **The list of meetings.** Agents only ever get the newest 40, and local-only ones are
  removed after that count. The tool promises a search by title and up to 100 meetings, but
  it searches only within those 40. An agent can wrongly say that an older meeting does not
  exist.
- **Reading a project file.** A long file is read in pages, and each answer says on which
  line to continue. When one line is longer than a page (about 20,000 characters, such as
  data stored on a single line), the answer points back to the same line. The agent gets
  the same page again and again, and never the rest.

**Letters such as å, ø and ö**

- Search ignores upper and lower case only for the letters a to z. Searching for "østers"
  does not find "Østers". Asking a question across meetings is worse: the app makes the
  question lower case first, so a capital Å, Ø or Ö in a transcript is missed even when the
  user types the word exactly as it is written there. This affects the user's own searches
  too.

**Text that stays after it was removed**

- The app keeps its own copy of the text in a profile's project folder, up to 50 MB, in
  `project-index.sqlite`. Unlike the main database, this file is not encrypted. Deleting
  the profile does not remove the copy, and nothing in the app does so later, even if the
  original files are deleted.
- Clearing the folder does remove the copy from the index, but the file is not set to
  overwrite what it deletes. Parts of the text can stay readable inside it.

## Proposed outcome

- **O1.** An agent's transcript search returns matching lines from the meetings it may read, however many matching lines newer local-only interviews contain.
- **O2.** An agent can find any meeting it may see by its title, however old, and can list up to 100 meetings.
- **O3.** An agent that follows the "continue here" information gets the whole indexed text of a project file, also when one line is longer than a page.
- **O4.** Search and questions across meetings ignore upper and lower case for all letters, including å, ø and ö.
- **O5.** After a profile is deleted or its folder is cleared, none of that folder's text is left in the app's index files. If the folder was being read at that moment, this is true after the next start of the app at the latest.
- **O6.** Copies left behind by profiles that were deleted earlier are removed at the next start of the app.

## Affected users and systems

- Everyone who uses an AI tool with the app (O1, O2, O3), searches or asks in a language
  with letters outside a to z (O4), or uses project folders (O5, O6). All hosts.
- Meeting search and lists (`src/db/repos/meetings.rs`, `src/daemon/session/notes.rs`,
  `src/daemon/session/library.rs`), database setup (`src/db/mod.rs`), the project index
  (`src/core/project.rs`, `src/daemon/session.rs`), the daemon's commands
  (`src/daemon/session/dispatch.rs`, `src/daemon/protocol.rs`) and the MCP server
  (`src/mcp/mod.rs`).

This is heavy work for two reasons. O1 and O2 change the code that keeps local-only
interviews away from agents. O5 and O6 delete private text while another task may be
reading the same folder.

## Constraints

- Agents never see a local-only interview or a chat about one, in any list or search. An
  agent that names such an interview in a transcript search is still refused with the same
  message.
- The user's own searches and lists still include local-only interviews.
- Questions across meetings still send nothing from local-only interviews to a provider.
- The clean-up at start never removes the index of a profile that still has a folder. If the
  list of profiles cannot be read, it removes nothing. The user's own files are never
  touched.
- Overwriting deleted text must also cover the index's word list and its temporary
  write-ahead file. According to the SQLite documentation, the word list keeps removed
  words for a while unless a separate option is set.
- Existing calls keep working. New fields in commands and answers are optional. Agents get
  no new tool and no new permission.
- No new dependency and no change to the main database's structure. O4 may switch on an
  extra feature of the database library already in use.
- O4 makes each comparison slower, and other commands wait during a search. The spec says
  how this is measured, with made-up data and no artificial load on p620.
- Each fix starts with a test that fails on today's code.

## Open questions

1. **May agents see the titles of all older meetings, not only the newest 40?** Local-only
   interviews stay hidden. Recommended: yes. Agents can already reach these meetings
   through search, and the tool already promises it.
2. **Should copies left by earlier deleted profiles be removed at start without asking?**
   Recommended: yes. The profile is gone, so nothing in the app can use the text, and the
   original files are not touched.
3. **Should the project index be encrypted as well?** Recommended: not in this task. The
   original files are normally on the same disk, unencrypted. Encryption needs a key and a
   rebuild of every index. Instead, add one sentence to the README saying that this file is
   not encrypted.
4. **Is it fine that deleted text may still be recoverable with disk recovery tools?** The
   app can overwrite text inside its own files, but not older copies made by the disk, a
   snapshot or a backup. Recommended: accept this. The README already advises full-disk
   encryption for the same reason.
5. **Should a search for "ase" also find "åse"?** Recommended: no. They are different
   letters, and it would add wrong matches. A rare case also stays: the same letter can be
   stored in two technical forms, and these still do not match each other.
