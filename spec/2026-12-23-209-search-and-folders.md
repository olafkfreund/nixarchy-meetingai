---
status: approved
issue: 209
intent: intent/2026-12-23-209-search-and-folders.md
---

# Spec: searches find everything they should, and a removed project folder leaves no text behind

Code was read on `c4b7fef`. Nothing was run; the plan starts each step with a failing test.
SQLite's behaviour was checked in its documentation and in the source that rusqlite 0.40.2
bundles here: SQLite 3.51.3, inside SQLCipher 4.14.0.

## Design

### S1. An agent's transcript search skips local-only lines before it counts (O1)

- The database query itself leaves out lines from local-only interviews when an agent asks.
  The limit then counts only lines the agent may read (`meetings::search_lines`, called by
  `transcript_search` in `src/daemon/session/notes.rs`). Taking four times as many rows goes.
- An agent that names a local-only interview is refused before the query, with the same
  message as today. The existing filter after the query stays as a second guard.
- The user's own search and the question across meetings do not use the new condition. The
  question keeps its own check of what may go to a provider (`askable`).

### S2. An agent's list of meetings searches all titles (O2)

- `session.list` accepts two optional fields from agents: `query` (text in the title) and
  `limit` (1 to 100). Without a limit it returns up to 40 meetings, as today.
- For agents, one new query removes local-only interviews, then compares titles, then
  applies the limit (`list_for_agents`, next to `meetings::list`). The fields of each row
  stay the same. The existing filter stays; it also hides chats about such interviews.
- Both fields apply to meetings only. The chats in the same answer stay as they are today;
  each row says whether it is a chat or a meeting.
- The MCP tool `meetings_list` sends its title text and limit along. It keeps its own title
  filter, because an older daemon that is still running ignores the new fields.
- Agents on the command line learn it from `skills/meetingai/SKILL.md`: one new example calls
  `session.list` with both fields and keeps only the meetings.
- The user's own list does not change: the newest 40, local-only interviews included.

### S3. Reading a project file can continue inside a long line (O3)

The index stores a file in pieces of at most 1,500 characters. All pieces of one long line
carry the same line number, so a line number alone cannot say where to continue.

- The answer of `project.read` gets a second number, `next_skip`: how many pieces at
  `next_line` were already given. The agent sends it back as `skip`, together with
  `from_line`. Both are optional; without `skip`, reading starts at the first piece.
- The number counts every piece before the next one that reaches `next_line`
  (`Index::read`). Pages then follow each other without a gap and without repeated text.
- The description of the MCP tool `project_read` says to pass both numbers. The app's own
  research tools use the same MCP tool, so they get it too.
- An agent that sends only the line number gets the same answers as today. In a line longer
  than a page it still gets the same page again: the app cannot tell that from a deliberate
  second read, and skipping ahead would silently lose text.

### S4. Upper and lower case for all letters (O4)

- The app replaces SQLite's `lower()`, which knows only a to z, with its own function that
  knows all letters. SQLite allows this. The search queries stay as they are.
- The function is Rust's `to_lowercase`, with one addition: the two small forms of the Greek
  sigma count as one letter. Without that, a Greek word that is found today could be missed.
  The title filter in the MCP server uses the same function.
- SQLite needs it on every connection. The main database is opened for use in three ways:
  by the daemon, by background work, and in memory by tests. The first and last go through
  `Database::prepare`, the second through `Database::open_existing`; both register it. The
  separate connection that encrypts an old database does not use `lower()`, nor does the
  project index.
- Nothing stored depends on the old function. No index, constraint, trigger or generated
  column in `src/db/schema/schema.sql` or `src/db/mod.rs` uses `lower()`. Apart from the
  searches, only the order of the profile list does, so a name with å, ø or ö may move.
- This needs the `functions` feature of rusqlite, not a new dependency.

**Cost.** One test, left out of the normal run, fills an in-memory database with 500 made-up
meetings of 1,000 lines each. It times one search for a word that does not occur, and the
searches of an eight-word question. It runs once before and once after the change: release
build, one thread, no loop, and not on p620. The limit is twice today's time. If it is
higher, the change is not merged and the owner gets the numbers.

### S5. Removing a folder's text (O5)

One new function cleans the index file (`Index::clean`; it replaces `Index::forget`). It
runs in the background when a folder is cleared, when a profile is deleted, at start, and
after each scan that the daemon runs.

1. It waits for its turn (see below) and only then reads which profiles have a folder. If
   that cannot be read, it stops and removes nothing.
2. It deletes the rows of all other profiles, has SQLite build the word list again from the
   text that is left (`rebuild`), and marks the file as "not clean" (`user_version` 0). All
   of this is one transaction.
3. It writes the whole file again without old remains (`VACUUM`).
4. It copies the write-ahead file back and empties it (`wal_checkpoint(TRUNCATE)`). It waits
   at most 5 seconds for readers. SQLite reports in the result, not as an error, when a
   reader prevented this; the code checks it.
5. Only then does it mark the file as clean (`user_version` 1).

If there is nothing to delete and the file is marked clean, it stops after step 1.

Why this is enough, according to the SQLite documentation: `rebuild` first deletes the whole
word list. `VACUUM` removes all traces of deleted content and is a named alternative to
`secure_delete`. `TRUNCATE` cuts the write-ahead file to zero bytes. `VACUUM` works through a
temporary copy; the index connection keeps that in memory (`temp_store=MEMORY`), so no
second copy reaches the disk.

**One at a time.** Scans, recaps and clean-ups all write to the index, and all run in the
daemon. One lock in the app (a static mutex in `src/core/project.rs`) lets only one of them
work at a time. `Index::refresh` holds it for the whole scan and `Index::clean` for all five
steps. So nothing can delete text between the rewrite and the "clean" mark, and no other
write can disturb step 4. A clean-up waits for its turn without a limit. A scan or a recap
waits up to 60 seconds and then fails as a busy index does today, where the limit is 5
seconds. Searches and reads do not wait.

**A folder that is removed during a scan.** Once it has its turn, `refresh` checks that the
profile still has this folder. If not, or if that cannot be read, it writes nothing. The
profile is always changed first and the clean-up starts after that. So there are two cases:

- The scan had its turn before the change: the clean-up waits and then removes its rows.
- The scan gets its turn after the change: it sees the change and writes nothing.

**A folder that is replaced.** The user may clear a folder and pick another before the
clean-up gets its turn. The profile then has a folder again, and the next scan deletes the
old rows. That scan marks the file as "not clean" in the same transaction, and the clean-up
after it rewrites the file.

If the app stops or a clean-up fails, the leftover rows or the "not clean" mark make the next
clean-up do it again: after the next scan, or at the next start.

**One more fix in the same place.** Today, a folder setting that cannot be read counts as "no
folder", and the profile's index is dropped (`refresh_project`). It becomes a scan error.

### S6. Clean-up at start (O6)

- After the daemon has started, it runs the same function once in the background. This
  removes copies from profiles that were deleted earlier.
- Index files from before this change carry no mark, so they count as "not clean". They are
  written again once, also when no profile has to be removed. That clears text left behind
  by folders that were cleared earlier.
- Because the list is read when no scan is running, a folder that the user adds at that
  moment is safe. A list that cannot be read removes nothing. A profile that still has a
  folder keeps its rows. The user's own files are never opened by the clean-up.

The README gets one sentence: the project index is not encrypted.

## Alternatives rejected

- **S1, take more rows and filter later:** any fixed number can be used up.
- **S2, use `meetings.search`:** it also matches notes and transcripts, stops at 50, and
  returns fewer fields.
- **S3, continue at the next line:** the rest of the long line would be lost without notice.
- **S3, cut long lines into numbered lines:** line numbers would no longer match the file,
  and every index would have to be built again.
- **S4, a stored lower-case copy of the text:** faster, but it changes the main database.
- **S5, `secure_delete` with the word list's own `secure-delete` option:** it does nothing
  for text deleted earlier, so the rewrite is needed anyway. It also makes every scan
  slower, and app versions with SQLite before 3.42 could not read the file.
- **S5, delete the whole file and scan again:** other profiles would lose their index until
  their next scan.
- **S6, clean up before the daemon is ready:** a large index would delay the start.

## Accepted limits

- When a file in a folder changes or is deleted, its old text leaves the index as today, but
  pieces can stay readable in the index file until the next full clean-up. The intent asks
  only for deleted profiles and cleared folders.
- Old copies made by the disk, snapshots or backups are not reached (intent, question 4).
- If a file is indexed again between two pages, a page can repeat or miss a piece. Line
  numbers have the same limit today.
- Finished notes are searched through a word list that already treats "å" as "a". A search
  for "ase" can therefore still find a meeting whose notes contain "åse", as today.
- `meetings.search` for agents still stops after 500 matches. With several hundred matching
  local-only interviews it could return too few.

## Risks

- **S1 and S2 touch what agents may see.** A wrong condition could show a local-only
  interview. So the filters after the queries stay, and tests check both agent origins.
- **S5 deletes data.** A mistake could drop the index of a live profile. The original files
  are not affected, and the next scan builds the index again.
- **S5 uses resources:** during the rewrite, the index takes up to its own size again in
  memory and in the write-ahead file. This happens once after the update and then only when
  a folder or profile is removed or a folder is replaced, or to repeat a failed clean-up.
- **Two locks:** the clean-up and a scan hold the index's lock while they read the main
  database. No code may wait for the index's lock while it holds the daemon's lock.
- **S4:** other commands wait during a search, so a slow function would be noticed there. The
  measurement above decides.
- All hosts get the same change. The structure of the main database does not change, and an
  older app version can still read the index file.

## Verification

Each test must fail before its fix, except the checks that something stays as it is. All use
made-up text. Daemon tests use `daemon()` and `d.handle` in
`src/daemon/session/command_tests.rs`; index tests use `setup()` in `src/core/project.rs`.

- O1: extend `agent_transcript_search_and_around_hide_local_only_lines` to nine newer
  local-only lines with a limit of 2. Both agent origins get the two older lines; today they
  get none. The user's search still returns the local-only lines, and naming the interview
  is still refused with the same message.
- O2: one old meeting "Økonomi review", 45 newer ones, and a local-only interview with a
  similar title. Both agent origins find the old one with "økonomi" and a limit of 1, and a
  limit of 100 lists all but the interview. A chat stays in the answer. The user's list keeps
  40 rows with the interview. A test in `tests/mcp_flow.rs` checks that the MCP tool passes
  both fields on.
- O3: a file with short lines, one line of 50,000 numbered characters and a last line.
  Following both numbers ends within 10 pages, and the pages joined are exactly the file.
  Today the second page points to itself. The same through `project.read`; a call without
  `skip` still works.
- O4: a line "Åse takes the ØSTERS task" is found with "åse" and "østers", and "ase" does not
  find it. With `ask_meeting` and `reply_test_provider`, the question "Åse?" finds its
  meeting, and nothing from a local-only one is sent. `lower('ÅSE')` gives `åse` on a
  connection from `open_existing` too. A Greek word is found in capitals and inside a longer
  word. The cost is measured as described in S4.
- O5: index a folder that holds a rare word, and check that the word is in the bytes of the
  index file. Delete the profile, and in a second test clear the folder. Within 30 seconds
  the word is in neither the index file nor its write-ahead file, and another profile's text
  is still found. Further cases:
  - a `refresh` that starts after the change writes nothing, as a recap would;
  - a clean-up that starts during a scan removes that scan's rows;
  - with two clean-ups at once, where the second profile is deleted while the first runs,
    the file is marked clean only when both words are gone;
  - a folder that is cleared and replaced during a scan leaves no text after the next scan;
  - an open reader blocks step 4: after 5 seconds the file is still "not clean", and the next
    run finishes it;
  - a folder setting that cannot be read removes nothing.
- O6: index two profiles, delete one directly in the main database, and open a second
  `Daemon` on the same files, as an existing restart test does. After the clean-up only the
  other profile's rows are left. A file without the mark, with remains of a cleared folder,
  no longer holds the word. With a list that cannot be read, all rows stay.
- All: the full suite, clippy and fmt.
