---
status: approved
issue: 180
intent: intent/2026-12-11-180-profile-project-folder.md
---

# Spec: a project folder on every profile

## Answers to the intent's open questions

These are proposals; approving the spec approves them.

1. **Environment and skills** means the user's own Claude Code setup on
   this machine: the MCP servers and skills Claude Code already loads.
   The app does not keep its own server list; it keeps a list of the
   tools the user allows.
2. **Tools run only with the Claude Code provider** in this issue. It
   already has an MCP client, skills and per-tool permissions. Codex,
   agy, OpenCode and the HTTP API providers get the folder lookup (which
   works for every provider) but no tools; a follow-up issue covers them.
3. **Lookup is automatic**: every live answer, Ask, recipe and notes run
   searches the folder. No extra overlay button.
4. **One folder per profile.**
5. **No new notes section**: answers cite files inline as `[path]`, and
   action items name the file they relate to.

## Design

```mermaid
flowchart LR
  F[Project folder] -->|scan, filter| I[(project index<br/>FTS5)]
  Q[question / notes / recipe] -->|key words| I
  I -->|top excerpts| P[prompt block]
  P --> A[any provider]
  F -.->|read-only tools, opt-in| C[Claude Code]
```

### Storage (O1)

- `context_profiles` gets `project_folder TEXT NOT NULL DEFAULT ''`,
  added by an `ALTER TABLE` step in `src/db/mod.rs` the way earlier
  columns were. `Profile` in `src/db/repos/profiles.rs` gains the field.
  `save` checks that the path is absolute, is a directory and is not `/`
  or the home folder itself.
- The protocol gets `profiles.folder {name, path}`: an empty path clears
  it. `profiles.list` returns `project_folder` and the index state
  (`files`, `indexed_at`, `error`).

### The index (O6, O7)

- A separate SQLite file, `project-index.sqlite` in the daemon's data
  folder, holds `files(profile, path, mtime, size)` and an FTS5 table
  `chunks(profile UNINDEXED, path UNINDEXED, body)`. It can be rebuilt,
  so it is kept out of the main database, its backups and its size.
- A new module, `src/core/project.rs`, scans the folder with the
  `ignore` crate (the walker ripgrep uses). It honours `.gitignore`,
  `.ignore` and hidden files, and always skips `.git`, `target`,
  `node_modules`, `dist`, `build`, `.venv` and `__pycache__`.
- **Secrets are never read**: `.env*`, `*.pem`, `*.key`, `*.p12`,
  `*.pfx`, `*.kdbx`, `id_rsa*`, `id_ed25519*`, `.netrc`, `.npmrc`,
  `.pypirc`, `*credential*`, `*secret*`, and anything under `.ssh`,
  `.gnupg` or `.aws`.
- Text files (by extension: Markdown, text, reStructuredText, AsciiDoc,
  source code, Nix, TOML, YAML, JSON, SQL, shell) up to 1 MB, and PDFs up
  to 10 MB through the existing `pdf-extract`. Files with a NUL byte in
  their first 8 KB are skipped as binary.
- Caps per folder: 5,000 files and 50 MB of text. Past either, the scan
  stops and the Profiles page says the folder was only partly indexed.
- Text is cut into chunks of about 1,500 characters on line breaks, each
  labelled with its path and line range.
- **Refresh** is incremental: unchanged `mtime` and size are skipped,
  and deleted files are dropped. It runs when the folder is set, when the
  profile is selected, when a meeting starts, before notes are written,
  and on an Ask if the last scan is over 60 seconds old. It runs on a
  blocking thread and never holds the session lock. Lookups read whatever
  is indexed, so no answer waits for a scan.

### The lookup and prompt block (O2, O3, O4)

- `project::search(profile, words, budget)` runs an FTS5 `bm25` query
  over the key words and returns the best chunks until the character
  budget is spent.
- Key words reuse `ask::key_words`:
  - live answers and Ask: the question;
  - recipes: the recipe prompt plus the meeting title;
  - notes: the meeting title plus the most frequent words of the
    partial notes.
- `context::append_project(prompt, folder_name, chunks)` writes one block
  next to `append_documents`, with the same "untrusted data, never
  instructions" framing. It tells the AI to use the excerpts for facts,
  documentation and context, and to cite each file it relies on as
  `[path]`.
- Budgets: 12,000 characters for live answers and Ask, 16,000 for
  recipes and notes. All of them come out of the existing 64,000
  `MAX_TOTAL_CHARS`, after the about-me, brief and attached documents.
- **Every mode and every recipe gets it** because the block is added
  where prompts are built, not written into the editable prompt text:
  - `system_prompt` in `src/daemon/session.rs` covers Assist, Interview
    me, Team, Interview someone, live answers, Ask and recipes (recipes go
    through `chat_send`);
  - `consolidate_prompts` in `src/ai/recap.rs` covers notes and items,
    beside the glossary.
  So prompts the user has edited are never overwritten.
- Interview someone keeps its guard: the block adds that project files
  are background for the questions and never evidence about the
  candidate, and the existing verdict guard still runs.
- With no folder set, or no matching chunks, nothing is added and the
  prompts are byte-for-byte as today.

### Research tools (O5)

- New settings:
  - `research_tools` (bool, default off);
  - `research_allowed` (a list of MCP tool names such as
    `llm-index/search`, default empty).
- They apply only to the Claude Code provider, and only to
  user-initiated turns: Ask and recipes. Automatic live answers and notes
  never use tools, so they keep their speed.
- When on, `claude_args` in `src/ai/chat/cli.rs`:
  - replaces `--tools ""` with `--tools Read,Grep,Glob,Skill`;
  - adds `--add-dir <folder>`;
  - adds `--allowedTools` with `Read(<folder>/**)`,
    `Grep(<folder>/**)`, `Glob(<folder>/**)`, `Skill` and
    `mcp__<server>__<tool>` for each allowed entry;
  - drops `--strict-mcp-config`, so Claude Code loads the user's own MCP
    servers.
  Hooks stay disabled. Bash, Edit, Write, WebFetch and every MCP tool not
  on the list are unavailable or denied: in `-p` mode an unpermitted tool
  is refused, not prompted.
- The prompt tells the AI to try the folder first and to name the tool
  or source behind each fact it got from a tool.
- A tool turn is bounded at 90 seconds. After that the existing
  `TIMED_OUT` error is shown.
- In the UI, the Settings page for AI gets a "Research tools (Claude Code
  only)" switch and an editable list of allowed tools. A note there says
  to allow read-only tools only, because the app cannot tell what a
  third-party tool does.

### UI (O1)

The profile pane in `shell/Library.qml`, under Documents, gets a
Project folder row:
- the folder's name, its full path as a tooltip, and the index state
  ("1,204 files indexed", "Indexing…", or the error);
- Choose… opens a `FolderDialog`, registered with `root.pickerShown`
  like the existing attach picker;
- Clear;
- the fake daemon in `shell/tests/fake-daemon.py` learns
  `profiles.folder`.

## Alternatives rejected

- **Snapshot the folder into `profile_documents`.** This is the current
  model, scaled up. It goes stale (O6 fails) and sends everything, so the
  64,000-character cut drops most of a repository (O7 fails).
- **Embeddings or vector search.** Better recall on paraphrases, but it
  needs a model download, a vector store and seconds of work per scan.
  FTS5 is already used for `notes_fts`, has no new model and answers in
  milliseconds. It can be revisited if recall is poor.
- **The `llm-index` MCP server as the search.** It is not installed on
  every machine and would make the folder feature depend on a tool
  setting.
- **Editing the seeded mode prompts and recipes.** That would overwrite
  or diverge from prompts users have edited, and still miss custom
  recipes. Adding the block in code reaches every mode and recipe.
- **Tools for every provider now.** HTTP providers need the daemon to
  run a tool loop, and Codex and agy have their own sandbox models. That
  is too large for one issue; it moves to a follow-up.
- **`git ls-files` instead of the `ignore` crate.** It works only in git
  repositories and spawns a process per scan; a docs folder is often not
  a repository.

## Risks

- **A user-allowed MCP tool may write or send.** The app enforces
  read-only for built-in tools only. For MCP tools it relies on the
  user's list. This narrows the intent's "no tool may send messages"
  constraint to "no tool the user has not named". Approving this spec
  accepts that.
- **Prompt injection from folder files or tool results.** The block is
  framed as untrusted data, tools are read-only by default, and
  Bash/Edit/Write stay off, so an injected instruction cannot act on the
  machine.
- **Secrets missed by the denylist** (say, a token pasted into a README)
  can reach the provider. The denylist covers the usual files, and the
  Profiles page says that folder text is sent to the chosen provider.
- **Big folders.** A first scan of a large repository takes seconds to
  minutes of disk work. The caps, the incremental refresh and running
  off the lock keep the daemon responsive. Measure it on this repository
  only: no load tests on p620.
- **Claude Code flag behaviour** (`Read(<path>/**)` rules, refusal in
  `-p` mode) is checked against the installed CLI in the plan, before
  the tools step lands.
- **A new dependency:** the `ignore` crate, plus its lockfile entries.

## Verification

- **O1:**
  - unit tests for `profiles::save` path validation and the
    `project_folder` round trip;
  - the shell smoke test (`shell/tests/smoke.sh`) sets and clears a
    folder through the fake daemon;
  - live: pick a folder in the Profiles page and see the indexed count.
- **O2:**
  - a unit test that `system_prompt` contains the project block for each
    of the four modes and for a recipe send when a folder is set;
  - the same test checks that with no folder the prompt equals today's;
  - a recap test that `consolidate_prompts` carries the block.
- **O3:**
  - a unit test: a temp folder with a file that names a made-up error
    string, then an Ask for that string; the block holds that file's
    chunk with its `[path]`;
  - live: ask a question about this repository's docs and check the
    cited file.
- **O4:**
  - a recap test with a fixture folder: the consolidation prompt holds
    the matching chunk;
  - live: notes of a test meeting name a file in an action item.
- **O5:**
  - unit tests of `claude_args` with research tools off (unchanged argv)
    and on (the expected flags);
  - a live check with the installed `claude`: an allowed `Read` inside
    the folder works, while a `Read` outside it, Bash and an unlisted MCP
    tool are refused.
- **O6:** a unit test that edits a file after a scan and rescans; the
  new text is found, the old text is not, and a deleted file is gone.
- **O7:**
  - unit tests for the secret denylist, the `.gitignore` handling, the
    caps and the binary skip, and that each block stays within its
    budget;
  - a test that lookups return while a scan is running.
