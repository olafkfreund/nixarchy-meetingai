---
status: approved
issue: 180
spec: spec/2026-12-11-180-profile-project-folder.md
coders:
  2: codex   # independent: needs no other step, passes its own unit tests alone; small tricky logic goes to Codex
  5: coder   # independent once step 1 is done: the shell smoke test checks it alone
tiers:
  1: "standard — schema column, validation and protocol command, with unit tests"
  2: "heavy — the secret denylist is a security boundary for what leaves the machine"
  3: "heavy — scans run off the session lock (concurrency) and touch every mode's prompt"
  4: "heavy — opens the CLI tool lockdown and adds folder reads for agents, a security boundary"
  5: "standard — new QML rows and fake-daemon commands, checked by the smoke test"
  6: "light — README section, no code"
reviewers:
  - codex          # plan review: agent-team default, the plan has heavy steps
  - codex (diff)   # diff review: a provider other than the Claude steps' implementer; step 2 is Codex's, so the review is told to weigh it fresh
files:
  - plan/2026-12-11-180-profile-project-folder.md
  - Cargo.toml                       # ignore crate
  - Cargo.lock
  - src/core/project.rs              # new: scan, filter, chunk, index, search
  - src/core/mod.rs                  # module export
  - src/core/context.rs              # append_project
  - src/core/models/settings.rs      # research_tools, research_allowed
  - src/db/mod.rs                    # project_folder column
  - src/db/schema/schema.sql
  - src/db/repos/profiles.rs
  - src/daemon/protocol.rs           # ProfileFolder
  - src/daemon/session.rs            # commands, refresh triggers, prompt block, research context
  - src/ai/recap.rs                  # notes prompt block
  - src/ai/chat/engine.rs            # TurnContext.research
  - src/ai/chat/cli.rs               # claude_args research flags, MCP config, 90 s bound
  - src/mcp/mod.rs                   # project_search and project_read tools
  - shell/Library.qml                # folder row, research tools settings
  - shell/tests/fake-daemon.py
  - shell/tests/smoke.sh
  - README.md
dependencies:
  - Cargo.toml
  - Cargo.lock
---

# Plan: a project folder on every profile

## Summary of the approved decisions

- Each profile has one project folder: the `project_folder` column on
  `context_profiles`, set with `profiles.folder {name, path}`; an empty
  path clears it. The path must be absolute, a directory, and not `/` or
  the home folder itself.
- The folder is indexed into its own SQLite file, `project-index.sqlite`,
  beside the main database (`Options::vault_dir`):
  - tables `files(profile, path, mtime, size)` and FTS5
    `chunks(profile UNINDEXED, path UNINDEXED, body)`;
  - scanned with the `ignore` crate, which honours `.gitignore`,
    `.ignore` and hidden files;
  - always skipped: `.git`, `target`, `node_modules`, `dist`, `build`,
    `.venv` and `__pycache__`;
  - secrets never read: `.env*`, `*.pem`, `*.key`, `*.p12`, `*.pfx`,
    `*.kdbx`, `id_rsa*`, `id_ed25519*`, `.netrc`, `.npmrc`, `.pypirc`,
    `*credential*`, `*secret*`, and anything under `.ssh`, `.gnupg` or
    `.aws`;
  - text files by extension up to 1 MB, PDFs up to 10 MB through
    `pdf-extract`; a file with a NUL byte in its first 8 KB is skipped;
  - caps per folder: 5,000 files and 50 MB of text, past which the scan
    stops and the folder is reported as partial;
  - chunks of about 1,500 characters, cut on line breaks, labelled with
    path and line range.
- Refresh is incremental (by mtime and size, dropping deleted files). It
  runs when the folder is set, when the profile is selected, at meeting
  start, before notes, and on an Ask when the last scan is over 60 s old.
  It runs on a blocking thread, never under the session lock, and lookups
  never wait for it.
- Search: FTS5 `bm25` over `ask::key_words`, returning chunks until the
  budget is spent:
  - live answers and Ask: 12,000 characters, words from the question;
  - recipes: 16,000, words from the recipe prompt plus the meeting title;
  - notes: 16,000, words from the meeting title plus the most frequent
    words of the partial notes.
  Every budget comes out of `MAX_TOTAL_CHARS` (64,000), after the profile
  text and attached documents.
- One prompt block, `context::append_project`, framed as untrusted data
  and asking the AI to cite files as `[path]`. It is added in code, never
  written into editable prompt text:
  - after `system_prompt` in the chat send path, which covers all four
    modes, live answers, Ask and recipes;
  - to the mode's recap prompt in `recap.rs`, which covers notes and
    items.
  In Interviewer mode it adds that the files are never evidence about the
  candidate. With no folder or no match, prompts are byte-identical to
  today's.
- Research tools (spec amended 2026-12-11: `Read(<folder>/**)` does not
  confine reads in Claude Code 2.1.341, so Claude gets no built-in file
  tools):
  - daemon commands `project.search {query, limit}` (at most 10 chunks)
    and `project.read {path, from_line?}` (that file's indexed chunks in
    line order, at most 20,000 characters, plus `next_line`), on the
    selected profile's folder, allowed for the `agent` and `mcp` origins;
    lookup is by indexed relative path only, and `..` or absolute paths
    are rejected first;
  - MCP tools `project_search` and `project_read` in `src/mcp/mod.rs`;
  - the settings `research_tools` (default off) and `research_allowed`
    (`server/tool` entries), for the Claude Code provider and
    user-initiated turns only (Ask and recipes);
  - `claude_args` then swaps `--tools ""` for `--tools Skill`, writes an
    MCP config with the server `nixarchy_project` (`current_exe()` with
    `mcp`) into the turn's temp dir and passes it with `--mcp-config`,
    adds `--allowedTools` with `Skill`,
    `mcp__nixarchy_project__project_search`,
    `mcp__nixarchy_project__project_read` and `mcp__<server>__<tool>` per
    allowed entry, drops `--strict-mcp-config`, and keeps hooks disabled;
  - a research turn is bounded at 90 s and then shows `TIMED_OUT`.
- UI: a Project folder row in the profile pane (name, path tooltip,
  index state, Choose… with a `FolderDialog`, Clear). The AI settings get
  a "Research tools (Claude Code only)" switch and an allowed-tools list,
  with a note to allow read-only tools only.
- Accepted in the spec: the app enforces read-only for built-in tools
  only; for MCP tools it relies on the user's list. The `ignore` crate is
  a new dependency.

## Done when

| Outcome | Proven by | When |
|---|---|---|
| O1 Profiles page sets, shows and clears a project folder on any profile | profiles unit tests; `shell/tests/smoke.sh` folder case; live pick | pre-merge |
| O2 Every mode and recipe prompt carries the folder block; none without a folder | `system_prompt` tests for 4 modes + recipe; byte-equal test without folder | pre-merge |
| O3 Ask about the project answers from matching files and cites them | project search test with a made-up error string; live Ask on this repo | pre-merge |
| O4 Notes and recipes draw on matching files; items name the file | recap test with a fixture folder; live notes of a test meeting | pre-merge |
| O5 Opt-in research tools with Claude Code: app folder tools, no built-in file tools, allowed MCP tools only | `project.read`/`project.search` tests; `claude_args` tests; live CLI check | pre-merge |
| O6 File edits are picked up without re-attaching | rescan test: edited, deleted files | pre-merge |
| O7 Only relevant, non-secret parts within budget; large folders do not stall | denylist, gitignore, caps, budget tests; lookup-during-scan test | pre-merge |

## Steps

1. Storage and protocol:
   - `src/db/schema/schema.sql` (the `context_profiles` table):
     `project_folder TEXT NOT NULL DEFAULT ''`;
   - `src/db/mod.rs` `prepare`: an upgrade block after the
     `candidate_documents.mime` check, following the `pragma_table_info`
     pattern;
   - `src/db/repos/profiles.rs`: the `Profile.project_folder` field in
     `list`, `selected` and `save`, plus
     `set_folder(c, id, path) -> Result<(), String>` with the path
     checks;
   - `src/daemon/protocol.rs`: `ProfileFolder {name, path}`;
   - `src/daemon/session.rs`: the `profiles.list` arm (around line 8779)
     returns `project_folder`, and a new `profiles.folder` arm sits beside
     `profiles.attach` (around line 10496).
   → verify by `cargo test profiles` (new tests: round trip; `/`, home,
   relative path and missing directory rejected; empty clears).
   Deps: none
   Traps: every `Profile { .. }` literal (in `recap.rs` tests and
   `session.rs` tests) needs the new field, so grep `Profile {` before
   building. The migration must stay inside the `BEGIN IMMEDIATE` block.

2. `src/core/project.rs` (new) and the `ignore` dependency:
   - `Index::open(path)` creates both tables;
   - `refresh(&Index, profile, folder) -> Result<Stats, String>` does
     the walk, filters, caps, chunks and incremental upsert/delete in one
     transaction;
   - `search(&Index, profile, words, budget) -> Vec<Chunk{path, lines, text}>`;
   - `Stats {files, partial, indexed_at}`.
   Reuse `context::import`'s PDF path through a small shared
   `extract_pdf(bytes)`, without copying it. Add `ignore` to `Cargo.toml`
   and update `Cargo.lock`.
   → verify by `cargo test project::` with tests for:
   - the denylist (each pattern listed above);
   - `.gitignore` and the fixed skip list;
   - the binary skip, the size caps and the file cap (`partial`);
   - an edit, then a rescan finding the new text and not the old;
   - a deleted file dropped;
   - search staying within the budget;
   - a made-up error string found with its path.
   All fixtures are temp folders with made-up text.
   Deps: none
   Traps: no meeting content in fixtures (public repo). `rusqlite` FTS5
   is already enabled (`notes_fts`). The `nix/package.nix` build uses
   `cargoLock.lockFile`, so the lockfile is enough and there is no hash to
   bump.

3. Wiring the daemon and prompts:
   - `src/core/context.rs`: add `append_project(prompt, folder_name, chunks, interviewer)`
     beside `append_documents`, writing nothing when `chunks` is empty.
   - `src/daemon/session.rs`:
     - hold `Arc<project::Index>`, opened at `vault_dir/project-index.sqlite`;
     - add `fn refresh_project(self: &Arc<Self>, profile)`, which
       spawns `spawn_blocking` and keeps the profile id, last-scan time
       and stats in a `parking_lot::Mutex<HashMap>` outside `Inner`;
     - call it from `profiles.folder`, `profiles.select`,
       `start_meeting` and the Ask path (when the last scan is over
       60 s old);
     - in the chat send path, right after `self.system_prompt(...)`
       (around line 3860) and before `extra`, search with the question's
       key words (or, for a recipe turn, the recipe prompt plus the
       meeting title) and call `append_project` with a budget of
       `min(12_000 or 16_000, MAX_TOTAL_CHARS - used)`;
     - `profiles.list` reports `files`, `partial`, `indexed_at` and
       `error`.
   - `src/ai/recap.rs` (around line 1174, where the mode's recap prompt
     is chosen): open the index beside `path`, build the block from the
     meeting title plus the top words of the partial notes, and append it
     to `prompt`, so every `consolidate_prompts` caller gets it.
   → verify by `cargo test`, with new tests for:
   - each of the 4 modes and a recipe send carrying the block when a
     folder is set;
   - the prompt being byte-equal to today's without a folder;
   - Interviewer mode carrying the extra line;
   - the recap prompt carrying the block;
   - a search returning while a refresh holds a long scan, using a test
     hook in the walk.
   Deps: 1, 2
   Traps:
   - never hold `self.inner` across the scan or the search;
   - search with a short-lived read of the index only;
   - `system_prompt` has 10 callers, so do not change its signature (the
     block goes after it);
   - follow-up questions (around line 4101) do not get the block.

4. Research tools for Claude Code (amended):
   - `src/core/project.rs`: `Index::read(profile, path, from_line, max_chars)
     -> Option<(String, Option<usize>)>`, built from that path's chunks in
     line order (`ORDER BY first`), only for a path in `files`;
   - `src/daemon/protocol.rs` and `src/daemon/session.rs`:
     `project.search {query, limit}` (via `ask::key_words`, `limit`
     clamped to 1..=10, budget 20,000) and
     `project.read {path, from_line}`, which reject an empty path, a
     leading `/`, a `..` component or a backslash before the lookup.
     Both go in the agent-read list beside `"meetings.search"` (around
     line 10134) and run off the session lock;
   - `src/mcp/mod.rs`: `project_search` and `project_read` tools that
     follow the existing `#[tool]` pattern and call the two commands;
   - `src/core/models/settings.rs`: the `research_tools` (bool) and
     `research_allowed` (`Vec<String>`) keys, loaded and saved like the
     neighbouring settings;
   - `src/ai/chat/engine.rs`: `TurnContext.research: Option<Research{allowed: Vec<String>}>`,
     `None` at the other `TurnContext` sites;
   - `src/ai/chat/cli.rs`:
     `claude_args(model, system_file, research: Option<(&Research, &Path)>)`,
     where the path is the MCP config written to the turn's temp dir; with
     `None` the argv is unchanged. Validate each allowed entry as
     `^[A-Za-z0-9_-]+/[A-Za-z0-9_-]+$` and drop the rest. Apply the 90 s
     bound on a research turn;
   - `src/daemon/session.rs`: set `research` only for a user-initiated
     turn (not `automatic`), with the Claude Code provider, the setting
     on and a folder set, and add the "project tools first, name the
     tool" sentence to the system prompt.
   → verify by:
   - `cargo test` with new tests: `project.read` returns an indexed file
     and refuses a secret file, an ignored file, `../x`, `/etc/hostname`
     and an unindexed path; `project.search` returns paths;
     `claude_args` with `None` equals today's argv, with research it
     has the expected flags and no Read/Grep/Glob/Bash, and bad entries
     are dropped;
   - a live check in a scratch dir with the final argv against the
     installed `claude` (a few small Haiku turns): `project_read` returns
     a folder file; Read of `/etc/hostname`, Bash and an unlisted MCP tool
     are unavailable or refused.
   Deps: 1, 3
   Traps:
   - Codex, agy and OpenCode argv must not change;
   - `current_exe()` in tests is the test binary, so the live check runs
     the built `target/debug/nixarchy-meetingai`;
   - no `/tmp/nm.*` wildcards in probes;
   - no load on p620.

5. UI:
   - `shell/Library.qml` profile pane, after the Documents block (around
     line 1656): a Project folder row with the name, a path tooltip, the
     index state, Choose… (a `FolderDialog` with
     `root.pickerShown("profileFolder", visible)`, decoding `file://`
     like `attachDialog`) and Clear, both sending `profiles.folder`;
   - in the provider settings section (around line 1827): a "Research
     tools (Claude Code only)" switch and an allowed-tools text list via
     `root.client.setSetting`, with the read-only note;
   - `shell/tests/fake-daemon.py` `profiles_cmd`: handle `profiles.folder`
     and add `project_folder`, `files` and `partial` to profiles;
   - `shell/tests/smoke.sh`: a case that sets and clears a folder.
   → verify by `shell/tests/smoke.sh` passing.
   Deps: 1
   Traps:
   - run shell probes through `headless.sh`, never quickshell directly;
   - no `/tmp/nm.*` wildcards;
   - PlainText for user-supplied paths.

6. `README.md`: a "Project folder" part in the Profiles section (around
   line 465) and in Providers, covering:
   - what is indexed and skipped;
   - that folder text goes to the chosen provider;
   - research tools (opt-in, Claude Code only, allow read-only tools).
   → verify by a read-through; no meeting content.
   Deps: 3, 4
   Traps: none

## Post-merge

None: the daemon picks the change up on the next package update.

## Tests

```bash
cargo test
cargo clippy --all-targets -- -D warnings
shell/tests/smoke.sh
```

All must pass. Then the live checks: the step 4 CLI refusal check, and
an Ask about this repository with a folder set.

## Rollback

Revert the merge commit:
- the `project_folder` column stays, unused, with a harmless default;
- `project-index.sqlite` can be deleted;
- research tools are off by default, so the CLI argv returns to today's.

## Deviations

- Step 1: the folder is not a `Profile` field. `profiles::folder` and
  `profiles::set_folder` read and write the column alone, so a plain
  `profiles.save` or rename can never clear it and the six `Profile {}`
  literals stay unchanged. The migration uses the existing additive-columns
  loop in `src/db/mod.rs`. `set_folder` stores the canonical path.
- Handoffs: agent-mcp could not start Codex in this session (`backend_failed`,
  `backend_error`, `stale_server: true`, for both the step 2 scout and the
  plan review), so per the handoff skill steps 2 and 5 return to the manager.
- Step 2: no shared `extract_pdf` helper. The index calls
  `pdf_extract::extract_text_from_mem` directly (one line, as `context::import`
  does), wrapped in `catch_unwind` because that crate panics on some malformed
  PDFs. Search words are sent as FTS5 phrases of their alphanumeric parts,
  because the tokenizer splits `err_x_42` into separate tokens.
- Step 3: the block is built by `Daemon::project_block` before `begin_send`
  (which holds the session lock) and passed in through its existing `extra`
  argument, so the index search never runs under the lock; the budget subtracts
  sources, profile text and attached documents the same way. A forced scan asked
  for while one runs is queued (`ProjectScan.again`) and runs right after it,
  reading the folder fresh: without it, selecting a profile (drop) then setting
  its folder (scan) could leave the index empty. Scans take SQLite's write lock
  up front (`BEGIN IMMEDIATE`), so a notes scan and a daemon scan wait for each
  other instead of failing with "database is locked". The notes path rescans
  inline before searching (it already runs in the background).
- Step 4: `research_allowed` is stored as one comma-separated string, like
  `capture_exclude_apps`, and `Settings::research_allowed()` returns the
  validated `(server, tool)` pairs; `TurnContext.research` carries those pairs.
  With research off, `--strict-mcp-config` is still passed, now at the end of the
  argv. The 90 s cutoff applies to the Claude Code CLI only (Codex, agy and
  OpenCode keep their own limits). The notes path picks its title words itself
  (4+ letters) instead of `ask::key_words`, so `ai` gains no dependency on
  `daemon`, and the cutoff message is inline for the same reason. The live
  check used a fake daemon socket in the scratch dir, because the installed
  daemon was recording a meeting and a second real daemon could have picked up
  the call.
- Step 5: the research settings need no new QML: the Settings page lists every
  daemon setting, so they only get `labelOverrides` entries. `shell/Client.qml`
  (not in the plan's file list) refreshes the profiles on the new
  `profiles.indexed` event, so the indexed count appears when a scan ends; the
  smoke case lives in `shell/tests/harness-lines.qml` (also not listed), which
  drives the Library, and the smoke script's picker check now expects 5 pickers.
- Files outside the plan's list: `src/ai/titling.rs` and
  `tests/provider_flow.rs` only add `research: None` to their `TurnContext`;
  `src/daemon/nix_settings.rs` validates the two new keys for Nix-fixed
  settings (a bool and at most 500 characters).
- CI fixes: `src/db/schema/schema.sql` is left unchanged, like every other
  migrated column; the additive-columns loop in `src/db/mod.rs` adds
  `project_folder` to new and old databases alike (`tests/old_data.rs` compares
  their schemas). `tests/mcp_flow.rs` counts the MCP tools: now 21, and checks
  the two project tools are read-only.

## Evidence

- 1: `cargo test --lib profiles` → 6 passed, 0 failed (includes project_folder_is_checked_kept_and_cleared and the profiles.folder round trip)
- 2: `cargo test --lib project::` → 7 passed, 0 failed (secrets, ignore rules, caps, edits and deletions, error string with path and budget, search during a write, chunking)
- 2 red: `cargo test --lib project::` before the phrase fix → 1 failed: search_finds_an_error_with_its_path_within_budget (no hit for err_flux_capacitor_42)
- 2: `cargo clippy --all-targets -- -D warnings` → no warnings
- 3: `cargo test --lib -- two_scans project_excerpts project::` → 11 passed, 0 failed (4 modes + recipe + no folder/no context/no match, Interviewer line, notes block, scans waiting for each other)
- 3 red: `cargo test --lib two_scans` before BEGIN IMMEDIATE → 1 failed: "database is locked"
- 3 red: `cargo test` before the queued rescan → project_excerpts_reach_every_mode_and_recipes_only_with_a_folder failed (late "drop" scan emptied the index)
- 3: `cargo test` → 861 passed, 4 failed: dropping_the_future_kills_the_group, discovery_reuses_fresh_cache…, refresh_failure_preserves_the_saved_row, concurrent_first_opens_share_one_key; each passes alone, and `cargo test --lib` on main fails the same way under load (refresh_failure_preserves_the_saved_row, database_daemon_lock_is_exclusive_until_released): pre-existing timing flakes on p620
- 3: `cargo clippy --all-targets -- -D warnings` → no warnings
- 4 red: live probe with the first planned argv (`--tools Read,Grep,Glob,Skill --add-dir <proj> --allowedTools "Read(<proj>/**)" …`, claude 2.1.341, haiku) → Read of a scratch file outside the folder returned its contents and Read of /etc/hostname returned "p620"; Bash absent; unlisted mcp__llm-index__status refused. Read is not confined, so the spec was amended.
- 4: `cargo test --lib -- project research argv_follows settings profiles` → 0 failed (project.read/search from app, agent and mcp origins, refusals of .env, ../, /etc/hostname, docs/../.env, missing and empty paths, no-profile error; claude_args off/on; research_allowed parsing)
- 4: live check, claude 2.1.341 haiku, final argv (`--tools Skill --mcp-config <nixarchy_project = target/debug/nixarchy-meetingai mcp> --allowedTools Skill mcp__nixarchy_project__project_search mcp__nixarchy_project__project_read`) against a fake daemon socket → project_read returned the folder file ("MANGO-913", daemon saw project.read notes.md); Read of /etc/hostname: no Read tool; Bash: no Bash tool; unlisted mcp__llm-index__status: refused
- 4: `cargo clippy --all-targets -- -D warnings` → no warnings
- 5: `nix develop .#shell --command bash shell/tests/smoke.sh` → "smoke ok" (pickers: 5 dialogs; lines: researchListed, folderShown, folderCleared; one profiles.folder payload with an empty path)
- 5 red: the same smoke run with the first folderCleared check → "FAIL (lines): folderCleared: want True, got False" (the harness's find() skips hidden items; the check, not the UI, was wrong)
- 5: `nix develop .#shell --command bash shell/tests/lint.sh` → exit 0, no finding in Library.qml or Client.qml
- 6: README.md "Project folder" and "Research tools" sections, read through: no meeting content
- 1 red: PR #181 CI `rust` → tests/old_data.rs a_new_database_has_the_same_schema_as_the_old_one failed (column in schema.sql and in the migration)
- 4 red: PR #181 CI `rust` → tests/mcp_flow.rs failed: left 21, right 19 tools
- 1, 4: `cargo test --no-fail-fast` with every `--test` file → all pass (daemon_flow, live_speech, mcp_flow, network_resilience, old_data, parakeet_decode, provider_flow, recap_rolling, voice_model)

## Review triage
- codex r1: not obtained (agent-mcp run 220630e4 failed after 1 s: reason backend_failed, error backend_error, stale_server true; doctor --probe --backend codex all ok)
- codex r2: not obtained (amended plan; agent-mcp run 1166968a failed: reason backend_failed, error backend_error, stale_server true)
- codex-diff r1: not obtained (agent-mcp run 16cfa382 failed: reason backend_failed, error backend_error, stale_server true)
