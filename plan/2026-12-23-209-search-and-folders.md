---
status: approved
issue: 209
spec: spec/2026-12-23-209-search-and-folders.md
tiers:
  1: "standard — one function on every connection, with regression tests; its cost is measured in step 7"
  2: "heavy — decides what agents may see of local-only interviews"
  3: "heavy — a new query decides which meetings agents may see"
  4: "heavy — deletes private text while scans can run"
  5: "heavy — starts the deletion from several places at once"
  6: "standard — local paging logic with regression tests"
  7: "standard — a temporary branch and one timed run, no product code"
  8: "light — runs checks and records them"
coders: # the owner asked for parallel work by several agents; each group has its own worktree
  1: claude # group A, independent of group B; first, because steps 3 and 7 need it
  2: claude # group A, same worker; independent of group B
  3: claude # group A, same worker, after steps 1 and 2
  4: claude # group B, independent of group A
  5: claude # group B, same worker, after step 4
  6: claude # group B, same worker; it edits the same files as steps 4 and 5
reviewers:
  - codex (plan) # agent-team is on and the plan has heavy steps
  - codex (diff) # another provider than the implementer
files:
  - intent/2026-12-23-209-search-and-folders.md
  - spec/2026-12-23-209-search-and-folders.md
  - plan/2026-12-23-209-search-and-folders.md
  - Cargo.toml # the `functions` feature of rusqlite
  - src/db/mod.rs
  - src/db/repos/meetings.rs
  - src/db/repos/profiles.rs
  - src/core/project.rs
  - src/ai/recap.rs
  - src/mcp/mod.rs
  - src/daemon/mod.rs
  - src/daemon/protocol.rs
  - src/daemon/session.rs
  - src/daemon/session/notes.rs
  - src/daemon/session/library.rs
  - src/daemon/session/dispatch.rs
  - src/daemon/session/command_tests.rs
  - src/daemon/session/autoshots_tests.rs # only the length of a wait
  - tests/mcp_flow.rs
  - tests/daemon_flow.rs
  - skills/meetingai/SKILL.md
  - README.md
dependencies: [] # the feature adds no package, so Cargo.lock does not change
---

# Plan: searches find everything they should, and a removed project folder leaves no text behind

Agents get incomplete answers from three commands, search knows upper and lower case only for
a to z, and text from a removed project folder stays in `project-index.sqlite`. Two workers
fix this at the same time. Find code by function name, line numbers move.

Words used here: an **agent** is a caller with origin `mcp` or `agent`. A **local-only**
interview is a meeting that agents may never see (`candidates.local_only = 1`). The **mark**
is `PRAGMA user_version` of the index file: 1 means clean, anything else means not clean.

Fixed decisions:

- The user's own searches and lists still include local-only interviews. Questions across
  meetings keep their own check (`askable`). The filters after the queries stay as a second guard.
- Every new field in a command or answer is optional. No new tool, permission or package, and
  no change to the main database's structure.
- "ase" does not find "åse" in titles and transcripts.
- The project index stays unencrypted; the README says so.
- Accepted: old text of a changed or deleted file inside a live folder can stay in the index
  file until the next full clean-up. Copies made by the disk, snapshots or backups are not
  reached. `meetings.search` for agents still stops after 500 matches.

## Who does what

| Group | Steps | Worktree | Main files |
|---|---|---|---|
| A: agents' searches, upper and lower case | 1, 2, 3 | `.worktrees/nixarchy-meetingai/209-search` | `src/db/`, `notes.rs`, `library.rs` |
| B: project index | 4, 5, 6 | `.worktrees/nixarchy-meetingai/209-index` | `src/core/project.rs`, `session.rs`, `recap.rs` |
| Manager | 7, 8 | the task's worktree | none |

Both worktrees start from the commit that approves this plan, each on its own branch
(`fix/209-search`, `fix/209-index`). Workers do not stage, commit or push. They run only the
tests of their step; the manager runs the full suite.

A worker stops at the end of each step and reports. The manager reads the diff, commits it in
that worktree and only then sends the worker the next step, so every commit holds one step.
Step 1 has two such stops: after `search_cost` and at its end. When step 1 is committed, the
manager sends worker A to step 2 and starts step 7 at once.

Five files are changed by both groups. To keep conflicts small, nobody moves, sorts or
reformats code there, and each group stays in its own place:

| File | Group A | Group B |
|---|---|---|
| `dispatch.rs` | the `session.list` lines in `handle` | the `profiles.*` arm in `dispatch` |
| `command_tests.rs` | beside `agent_transcript_search_and_around_hide_local_only_lines` | directly after `project_excerpts_reach_every_mode_and_recipes_only_with_a_folder` |
| `protocol.rs` | new `SessionList` after `TranscriptSearch` | one field in `ProjectRead` |
| `src/mcp/mod.rs` | `meetings_list` | `ProjectReadArgs`, `project_read` |
| `profiles.rs` | nothing | new `with_folder` after `folder` |

The manager brings the commits to the task branch in step order, group A first, with
`git cherry-pick -n`, and commits each one together with its line in `## Evidence`. That gives
one commit per step, and two for step 1.

## Done when

| Outcome | Proven by | When |
|---|---|---|
| O1 An agent's transcript search returns lines it may read, however many newer local-only lines match | tests of step 2 | pre-merge |
| O2 An agent finds any meeting it may see by title, and can list up to 100 | tests of step 3 | pre-merge |
| O3 Following the "continue here" information gives the whole indexed text of a file | tests of step 6 | pre-merge |
| O4 Search and questions ignore upper and lower case for all letters | tests of step 1, and the times of step 7 | pre-merge |
| O5 After a profile is deleted or its folder cleared, none of that text is in the index files | tests of steps 4 and 5 | pre-merge |
| O6 Copies from profiles deleted earlier are removed at the next start | tests of steps 4 and 5 | pre-merge |

## Steps

Every step starts with its test. Run it on the old behaviour and keep the output for
`## Evidence`. Where a test needs a new signature, add the signature with today's behaviour
first and run the test on that. "Red" marks what must fail before the fix, "guard" what passes
before and after. Checks without a mark test code that does not exist today. Use made-up text.

1. **Upper and lower case for all letters** (`Cargo.toml`, `src/db/mod.rs`,
   `src/db/repos/meetings.rs`, `src/mcp/mod.rs`, `src/daemon/session/command_tests.rs`)
   - First, on unchanged code, the timing test `search_cost` in the tests of `meetings.rs`,
     with `#[ignore = "timing for #209, run by hand"]`. It fills `Database::in_memory()`, in
     one transaction, with 500 meetings of 1,000 lines of about 80 characters, some with å,
     ø or ö. It then times, once each: one `search` for a word that does not occur; and the
     searches of an eight-word question as `meetings_ask` makes them, that is `search(c, word,
     500)` for eight words (four in 20 meetings each, four nowhere) and `search_lines` for
     every word in 12 of the meetings found. It prints `search_cost one word: <n> ms` and
     `search_cost eight words: <n> ms`. Stop here, so that
     the manager can commit this test alone.
   - `rusqlite` gets the feature `functions`.
   - New `pub fn lower(text: &str) -> String` in `src/db/mod.rs`: `to_lowercase`, then "ς"
     becomes "σ" if the result contains it.
   - Register it as SQL `lower` with one argument, in `Database::prepare` and in
     `Database::open_existing`. The search queries do not change.
   - `meetings_list` in `src/mcp/mod.rs` filters titles with `db::lower` on both sides.
   → verify by `cargo test --lib lower_case`, tests with that in their name:
   - `meetings.rs`: "Åse takes the ØSTERS task" is found by `search` and `search_lines` with
     "åse" and "østers" (red). "ase" does not find it (guard). A Greek word in capitals is
     found with small letters (red), and inside a longer word in capitals (guard).
   - `db/mod.rs`: `SELECT lower('ÅSE')` gives `åse` on connections from `in_memory`, `open`
     and `open_existing` (red); `lower(NULL)` is NULL (guard).
   - `command_tests.rs`: with `ask_meeting` and `reply_test_provider`, the question "Åse?"
     finds its meeting (red), and nothing from a local-only one is sent (guard).
   Deps: none
   Traps: set `SQLITE_DETERMINISTIC` (with `SQLITE_UTF8` and `SQLITE_INNOCUOUS`), or SQLite
   works out `lower(?1)` again for every row. Read the argument with `get_raw`: NULL stays
   NULL, and text that is not valid UTF-8 is read lossily, so one bad row cannot fail a
   search. The notes' word list already treats "å" as "a", so the test's notes must not
   contain the word. Rust turns a capital sigma at the end of a word into "ς", which is why
   "ς" is replaced. The order of the profile list may change for names with å, ø or ö; that
   is accepted.
   Skills: none

2. **Transcript search skips local-only lines before it counts** (`src/db/repos/meetings.rs`,
   `src/daemon/session/notes.rs`, `src/daemon/session/library.rs`,
   `src/daemon/session/command_tests.rs`)
   - `search_lines` gets a last parameter `for_agent: bool`. When it is set, the query also
     asks that no row in `candidates` has this `meeting_id` and `local_only=1`.
   - `transcript_search` passes `for_agent` and the plain `limit`; `limit * 4` goes. The
     refusal of a named local-only interview stays before the query, with the same message.
     The filter after the query stays.
   - `meetings_ask` in `library.rs` and the test `search_cost` pass `false`.
   → verify by `cargo test --lib agent_transcript_search`: extend
   `agent_transcript_search_and_around_hide_local_only_lines` from three to nine newer
   local-only lines, limit 2. Both agent origins get the two older lines (red: none today).
   Guards: the user's own search still returns local-only lines; naming the interview gives
   "This interview is local-only".
   Deps: none
   Traps: use `NOT EXISTS`. `NOT IN` finds nothing as soon as one candidate has no meeting
   (NULL). Test both origins, `mcp` and `agent`.
   Skills: none

3. **An agent's list of meetings searches all titles** (`src/db/repos/meetings.rs`,
   `src/daemon/protocol.rs`, `src/daemon/session/library.rs`,
   `src/daemon/session/dispatch.rs`, `src/mcp/mod.rs`,
   `src/daemon/session/command_tests.rs`, `tests/mcp_flow.rs`, `skills/meetingai/SKILL.md`)
   - New `protocol::SessionList { query: Option<String>, limit: Option<usize> }` with
     `#[serde(default)]`.
   - New `meetings::list_for_agents(c, query, limit)` after `list`. One query leaves out
     local-only interviews (`NOT EXISTS`, as in step 2), then compares
     `instr(lower(m.title),lower(?1))>0` unless the text is empty, then sorts
     (`started_at DESC, rowid DESC`) and limits. It returns `MeetingRecord`, like `search`.
   - `session_list` takes `Option<protocol::SessionList>`: `None` is the user and keeps
     `meetings::list(c, 40)`. For agents it uses `list_for_agents` with the trimmed text and
     the limit, held between 1 and 100, or 40 without one. Row fields, the chats (newest 40)
     and the filter after the query stay as they are.
   - In `handle`, the `session.list` line for agents parses the arguments. The arm in
     `dispatch` passes `None`.
   - `meetings_list` trims its text and sends it with its limit (default 20, at most 100). It
     keeps its own title filter: an older daemon that is still running ignores the fields.
   - `SKILL.md`, after "Recent meetings", one new example:

     ```text
     - **Find a meeting by its title** (of any age, up to 100):
       `nixarchy-meetingai ctl --agent session.list "$(jq -nc --arg q '<words>' '{query:$q,limit:100}')" | jq 'if .ok then [.data[] | select(.kind=="meeting")] else error(.error) end'`
     ```

   → verify by `cargo test --lib agent_meeting_list` and `cargo test --test mcp_flow`:
   - `command_tests.rs`: an old meeting "Økonomi review", 45 newer ones, a newer local-only
     interview "Økonomi interview", a chat. Both agent origins find only the old meeting with
     "økonomi" and limit 1 (red), and limit 100 lists all 46 but not the interview (red). The
     chat stays in both answers (guard). Without fields an agent gets 40 meetings (red: 39,
     because the interview takes a place). The user's list has 40 with the interview (guard).
   - `mcp_flow.rs`, a new test with its own daemon, so the counts in `mcp_flow` do not change:
     more than 40 meetings; `meetings_list` finds the oldest by title and lists 45 with limit
     45 (red).
   Deps: 1, 2
   Traps: trim the text in the daemon and in the MCP tool, or the two filters differ. The MCP
   server also calls `session.list` for its resources, without fields; that stays. The daemon
   answers agents early in `handle`, so `hide_interviews` never sees this list; the filter in
   `session_list` is the second guard.
   Skills: none

4. **The index removes text for good** (`src/core/project.rs`, `src/ai/recap.rs`,
   `src/db/repos/profiles.rs`, `src/daemon/session.rs`)
   - One lock: `static WORKING: parking_lot::Mutex<()>`. `refresh` waits for it up to 60
     seconds (`try_lock_for`) and then fails with "The project index is busy."; it holds it
     for the whole scan. `clean` waits without a limit and holds it for all its steps.
     `search`, `read` and `stats` do not use it.
   - `connection()` also sets `PRAGMA temp_store=MEMORY`, so `VACUUM` writes no second copy to
     the disk.
   - `refresh` gets a last parameter `still_set: impl FnOnce() -> Result<bool, String>`. It is
     called once `refresh` has the lock and before anything is written. On `false` or an error
     `refresh` returns an error and writes nothing.
   - When `refresh` removes rows because the folder is another one than before, it sets the
     mark to 0 in the same transaction.
   - New `Index::clean(&self, keep: impl FnOnce() -> Result<HashSet<String>, String>)`. (The old
     `forget` stays until step 5 removes it together with its caller.) Its steps:
     1. take the lock, then call `keep` for the profiles that have a folder. On an error, stop
        and remove nothing;
     2. find the other profiles in `scans` and `files`. If there are none and the mark is
        exactly 1, stop. Otherwise, in one immediate transaction: delete their rows from
        `files`, `chunks` and `scans`, run `INSERT INTO chunks(chunks) VALUES('rebuild')`, set
        the mark to 0;
     3. `VACUUM`;
     4. `PRAGMA wal_checkpoint(TRUNCATE)`, which waits at most 5 seconds (`busy_timeout`). Read
        the first column of its result: anything but 0 is an error;
     5. set the mark to 1.
   - New `profiles::with_folder(c) -> db::Result<HashSet<String>>`: the ids of the profiles
     whose `project_folder` is not empty.
   - Both callers of `refresh` pass a `still_set` that compares `profiles::folder` with the
     folder of this scan. `refresh_project` in `session.rs` reads it through `inner`; nothing
     else changes there in this step. `project_excerpts` in `recap.rs` uses a small function
     `folder_still_set(path, profile, folder)`, which opens the main database with
     `Database::open_existing`. A refused scan is logged and the last finished scan is used,
     as today.
   → verify by `cargo test --lib core::project` and `cargo test --lib notes_get_project_excerpts`.
   In the second, the existing test stays green and gets three checks of `folder_still_set`:
   true for the profile's folder, false after the profile has got another one, an error without
   a database. In the first, "the files" are the index file and its `-wal` file, read as bytes.
   Each test first checks that the rare word is there.
   - `clean` with the profile gone from `keep`: the word is in neither file, another profile's
     text is still found, the mark is 1 (red).
   - A file with mark 0 and remains of rows deleted by hand: `clean` with every profile kept
     removes the word (red).
   - `keep` returns an error: all rows stay.
   - `still_set` returns `false`, or an error: nothing is written (red).
   - `clean` starts while a scan is held inside `still_set`; the scan then ends, and its rows
     and its word are gone.
   - Two clean-ups; the second profile leaves `keep` while the first is held inside its
     `keep`. After both, both words are gone and the mark is 1.
   - A scan of folder one is held, the profile then gets folder two, and the next scan and
     `clean` run: no text of folder one is left (red).
   - A second connection holds an open read: `clean` fails after about 5 seconds and the mark
     is 0. After the reader has ended, the next `clean` succeeds and the mark is 1.
   Deps: none
   Traps: lock order is index first, then `inner`. Never wait for the index lock while holding
   `inner` or `project_scans`. `VACUUM` cannot run inside a transaction or with an open
   statement on the same connection. SQLite reports a blocked checkpoint as a result row, not
   as an error. Do not look for profiles in `chunks`: that reads the whole text after every
   scan, and every committed scan has a row in `scans`. The lock is shared by all indexes in
   the process, so tests wait for each other: never call `refresh` or `clean` on a thread that
   holds it, and use threads and channels in the closures instead of sleeps. Use short files,
   so that the word is not split over two database pages. About 16 existing test calls of
   `refresh` need the new parameter: give the tests a small helper.
   Skills: none

5. **The daemon starts the clean-up** (`src/daemon/session.rs`,
   `src/daemon/session/dispatch.rs`, `src/daemon/mod.rs`, `src/core/project.rs`,
   `src/daemon/session/command_tests.rs`, `src/daemon/session/autoshots_tests.rs`,
   `tests/daemon_flow.rs`, `README.md`)
   - New `clean_projects(self: &Arc<Self>) -> JoinHandle<()>`: runs `index.clean` in
     `spawn_blocking`. Its `keep` reads `profiles::with_folder` through `inner`. An error is
     logged as `project_clean_failed`. The daemon does not wait for the handle; tests do.
   - `refresh_project`: a folder setting that cannot be read becomes the scan's error (today
     it counts as "no folder"). An empty folder scans nothing. After the loop has ended, and
     before `profiles.indexed` is sent, the same task runs one clean-up. This also covers a
     cleared folder.
   - Remove `Index::forget`, which has no caller left. Its test in `project.rs` calls `clean`
     without that profile instead.
   - `dispatch`: after `profiles.delete` has worked, call `clean_projects`.
   - `run` in `src/daemon/mod.rs`: call `clean_projects` once, right after "daemon ready" is
     logged.
   - README, section "Project folder", first bullet, one sentence at the end: "The index is
     not encrypted."
   → verify by `cargo test --lib project_folder_text`, new tests with that in their name,
   `cargo test --lib core::project` and `cargo test --test daemon_flow cleans_the_project_index`:
   - Index a folder, delete the profile: within 30 seconds the word is in neither file, and
     another profile's text is still found (red). The same for a cleared folder (red).
   - Index two profiles, delete one with SQL in the main database, open a second `Daemon` on
     the same files as `a_failed_signal_write_never_leaves_a_discardable_meeting_on_disk` does,
     and await `clean_projects`: only the other profile's rows are left (red).
   - Rename the column `project_folder` with SQL, so it cannot be read. A scan ends with an
     error in `project_scans`, and after awaiting `clean_projects` all rows are still there
     (red: the index is dropped today).
   - `daemon_flow.rs`, new test `a_start_cleans_the_project_index`: start the real program with
     `recovery_command`, with the folders and the vault set up as in
     `interrupted_capture_recovers_saved_history`, and no profile. Within 30 seconds the mark in
     `project-index.sqlite` is 1 (red: it stays 0). Only the call in `run` can set it here.
   Deps: 4
   Traps: the lock order of step 4 holds here too. Do not start the clean-up in `Daemon::new`:
   that runs without a tokio runtime in some callers and would delay the start. The step 4 test
   with an open reader holds the shared lock for 5 seconds, so raise the 10-second waits for a
   scan in `command_tests.rs` and `autoshots_tests.rs` to 30.
   Skills: none

6. **Reading goes on inside a long line** (`src/core/project.rs`, `src/daemon/protocol.rs`,
   `src/daemon/session.rs`, `src/mcp/mod.rs`, `src/daemon/session/command_tests.rs`)
   - The index stores a file in pieces of at most 1,500 characters, and all pieces of a long
     line carry the same line number. `Index::read` gets a parameter `skip` after `from_line`
     and leaves out that many of the first rows of its query. It returns the next line together
     with the number of rows before the next piece whose `last` is at or after that line. Rows
     that were skipped count too.
   - `ProjectRead` gets `skip: Option<usize>`. `project_tool` passes it on (0 without it) and
     answers with `next_skip` beside `next_line`; both are null at the end of the file.
   - `ProjectReadArgs` gets `skip`: "Pieces at from_line to leave out; pass next_skip from the
     last result." The tool's description ends: "next_line and next_skip say where to
     continue: pass both, as from_line and skip."
   → verify by `cargo test --lib long_line`:
   - `project.rs`: a file with short lines, one line of 50,000 characters made of running
     numbers, and a last line. Following both numbers ends within 10 pages, and the joined
     pages are exactly the file (red: the second page points to itself).
   - `command_tests.rs`: the same through `project.read` for both agent origins (red). A call
     without `skip` gives the same first page as before (guard).
   - `read_returns_only_indexed_files_in_pages` stays green.
   Deps: 4
   Traps: count by the stored `last`, not by `first` or by the text: a piece that ends exactly
   at a line break carries the number of the next line. The count covers the whole file, not
   only this page. An agent that sends only the line number gets today's answers, also the
   repeated page in a long line; do not skip ahead for it.
   Skills: none

7. **Measure the cost of step 1 on GitHub** (the manager; no file of this branch)
   - Bring the two commits of step 1 to the task branch: `search_cost` alone, then the rest. Do
     not push the task branch yet.
   - Make the temporary branch in its own worktree and add one file as a third commit:

     ```bash
     git worktree add -b measure/209-search-cost ../209-measure <second commit>
     ```

     `.github/workflows/measure-209.yml`:

     ```yaml
     name: Measure 209
     on:
       push:
         branches: [measure/209-search-cost]
     permissions:
       contents: read
     jobs:
       measure:
         runs-on: ubuntu-latest
         timeout-minutes: 180
         env:
           CI: "1"
         steps:
           - uses: actions/checkout@3d3c42e5aac5ba805825da76410c181273ba90b1 # v7.0.1
             with:
               fetch-depth: 0
           - uses: DeterminateSystems/nix-installer-action@3138316df39ed29be04236d7ffc686fa525866aa # v23
           - uses: DeterminateSystems/magic-nix-cache-action@84c0677f58dcedf3b91f8223ce36a9ea5b3c84b7 # v15
           - name: Build both versions
             run: |
               echo "CARGO_TARGET_DIR=$RUNNER_TEMP/target" >> "$GITHUB_ENV"
               export CARGO_TARGET_DIR="$RUNNER_TEMP/target"
               git worktree add ../before HEAD~2
               (cd ../before && nix develop --command cargo test --release --lib --no-run)
               nix develop --command cargo test --release --lib --no-run
           - name: Before
             run: cd ../before && nix develop --command cargo test --release --lib search_cost -- --ignored --nocapture --test-threads=1
           - name: After
             run: nix develop --command cargo test --release --lib search_cost -- --ignored --nocapture --test-threads=1
     ```

   - Push only this branch and open no pull request. The push starts the workflow, and `ci.yml`
     does not run for it. Watch it with `gh run watch`.
   - Copy the four times, the run's link and both commit ids into `## Evidence`. Work out
     after divided by before, for one word and for eight words.
   - Clean up, whatever the result: `git push origin --delete measure/209-search-cost`,
     `git worktree remove ../209-measure`, `git branch -D measure/209-search-cost`. Check that
     `git log --oneline -- .github` on the task branch shows no new commit.
   - **Both at most 2.0:** go on.
   - **One of them above 2.0:** nothing is merged and no pull request is opened. The manager
     gives the owner the four times and stops there. Steps 2 to 6 may be finished on the
     branch, but the test of step 3 needs step 1. The owner chooses: accept the cost, merge
     the rest without O4, or go back to the spec for another design. Each needs a new
     approval. Do not repeat the run in the hope of a better number, and do not tune the test.
   → verify by the finished run, with both `search_cost` lines from "Before" and "After".
   Deps: 1
   Traps: never run `search_cost` on p620, and never in a loop. Both versions run on the same
   machine, one after the other, because two GitHub machines can differ in speed. The workflow
   must start by `push`: a manual start needs the file on `main`. Repeat a run only if it ended
   without all four times. If it cannot finish on GitHub, ask the owner.
   Skills: ci-cd-pipelines

8. **Join and check** (the manager)
   - Join the groups as described above, remove their worktrees and branches, merge `main` in if
     #207 or #208 have landed (#208 also changes `library.rs` and `meetings.rs`), and run the
     commands under Tests.
   - Fill in Evidence, then the Codex diff review, then the pull request. It says who did which
     step.
   → verify by the commands under Tests.
   Deps: 1, 2, 3, 4, 5, 6, 7
   Traps: no artificial load on p620. The repository is public: no real names or meeting text in
   tests, commits or the pull request.
   Skills: second-opinion

## Post-merge

For the owner; no agent opens the owner's own data.

1. Update the flake, switch, and restart the app and the AI tools, so that they start the new
   MCP server. The first start writes the project index again once; with a large folder this
   takes some memory for a short time.
2. After a few minutes, check the mark: `PRAGMA user_version` on `project-index.sqlite` in the
   data directory gives 1. If it does not, look for `project_clean_failed` in the log.
3. Make a test profile with a folder that holds one made-up word. Delete the profile, wait
   half a minute, and search for the word with `grep -c` in `project-index.sqlite` and, if it
   exists, `project-index.sqlite-wal`: 0 in each.
4. Search for a word with å, ø or ö that is written with a capital in a transcript. Ask an AI
   tool for a meeting older than the newest 40, by its title.

## Tests

- `nix develop --command cargo test --workspace --no-fail-fast`: no failures; `search_cost` is
  listed as ignored.
- `nix develop --command cargo clippy --workspace --all-targets -- -D warnings`: no warnings.
- `nix develop --command cargo fmt --all -- --check`: no differences.
- `git diff --stat main -- Cargo.lock`: empty.
- CI on the pull request, including the shell suite: green.

## Rollback

Revert the merge commit. The main database has not changed, and the older app reads the index
file as it is. Text that was removed stays removed; the folders themselves were never touched.

The mark needs care. The older app deletes rows without rewriting the file, but leaves the mark
at 1. If this change comes back later, it would trust that mark and leave those remains. So:

- When the change is landed again, use 2 as the clean mark. Every file marked 1 then counts as
  not clean and is written again once, on all hosts.
- To remove remains while the older app is in use: stop the app, delete
  `project-index.sqlite` with its `-wal` and `-shm` files, and start it again. Each folder is
  indexed again when its profile is next used, and the new file has no mark.

If only the speed of search is the problem, revert the second commit of step 1 alone. The test
for "økonomi" in step 3 and the tests of step 1 then have to go too, and O4 is open again. Step
3 changed `meetings_list` after that commit: there, put the title filter back to
`to_lowercase()` on both sides by hand, and keep the query and limit that step 3 sends.

## Deviations

- Step 1: one more test, for text that is not valid UTF-8, because the plan names that trap.
- Step 2: the condition is `NOT (?4 AND EXISTS(...))`, so one query serves both callers.
- Step 3: the MCP test also finds a title with capital letters outside a to z.
- Step 4: the mark goes to 0 whenever an earlier scan used another folder, also when no rows are
  left to remove; otherwise text of files deleted earlier could stay. Two tests wait 300 ms to show
  that the second caller is blocked.
- Step 5: a private function `clean_index` is shared by the two callers. One more test: a waiting
  scan of a folder that was replaced adds nothing.
- Step 6: the return type of `Index::read` has a name, `Page`, because clippy asked for it. The test
  also reads a second file and small pages.
- README.md gets four sentences instead of one (case in searches, the clean-up, finding a meeting by
  title), because the owner asked on 2026-12-23 to document every change.
- Step 8: the evidence is written in one commit at the end, not with each step. Codex is out of
  quota, so a fresh Claude agent did the diff review with only the plan, the diff and the reviewer
  contract.

## Evidence

- 1: ae07a80, 149f568
- 1 red: `cargo test --lib lower_case, old behaviour` → 0 passed, 4 failed; "åse", "østers" and "οδος" found nothing
- 2: 803363a
- 2 red: `cargo test --lib agent_transcript_search, old behaviour` → left 0, right 2, for mcp and for agent
- 3: 8837c92
- 3 red: `cargo test, old behaviour` → agent_meeting_list: [39, 39, 39] instead of [1, 46, 40]; meetings_list_reaches_the_oldest_of_many_meetings: [0, 40, 20] instead of [1, 45, 20]
- 4: 2dbbb51
- 4 red: `cargo test --lib core::project, clean as a loop over forget` → 13 passed, 7 failed; the rare word was still in the index files
- 5: 0dcaabf
- 5 red: `cargo test --lib project_folder_text, clean_projects empty` → 1 passed, 4 failed; "numbat is still in the index files"
- 5 red: `cargo test --test daemon_flow cleans_the_project_index` → the index was never marked clean: Elapsed
- 6: 7843f83
- 6 red: `cargo test --lib long_line, skip ignored` → 0 passed, 2 failed; "a.md: still at line 3, skip 0"
- 7: `search_cost on one GitHub machine, ae07a80 against 149f568` → one word 197 ms before, 228 ms after (1.16); eight words 17078 ms before, 20997 ms after (1.23); both under 2.0. https://github.com/olafkfreund/nixarchy-meetingai/actions/runs/51441405684
- 8: `the full suite (all workspace tests, doc tests, clippy, fmt)` → on 7b7182f: library 1069 passed, 0 failed, 6 ignored; every other part exit 0. Again on 3153491 with main and #208 merged: library 1091 passed, 0 failed, 6 ignored; every other part exit 0
- O1: `cargo test --lib agent_transcript_search` → 1 passed
- O2: `cargo test --lib agent_meeting_list; cargo test --test mcp_flow` → passed
- O3: `cargo test --lib long_line` → 2 passed
- O4: `cargo test --lib lower_case` → 4 passed; the times under 7
- O5: `cargo test --lib core::project; cargo test --lib project_folder_text` → passed
- O6: `cargo test --lib core::project; cargo test --test daemon_flow cleans_the_project_index` → passed

Not proven here: how long a clean-up takes on a large index, an old daemon with a new MCP tool, and
the cost of the local-only condition in an agent's search (the timing test does not use it).

## Review triage

- codex-plan r1: not obtained (not started: the Codex subscription was out of quota minutes earlier, see the plan of #208)
- codex-diff r1: not obtained (Codex is out of quota; the owner said to continue without it)
- claude-diff r1: 2 findings
- claude-diff r1 F1 a folder replaced by one that cannot be read leaves the old text in the index until a scan succeeds => deferred: #214
- claude-diff r1 F2 the replaced-folder test sleeps 300 ms, so on a slow machine it may not test the check => rejected: it cannot fail wrongly, and core::project tests the check directly
