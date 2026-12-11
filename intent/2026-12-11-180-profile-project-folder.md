---
status: approved
issue: 180
author: olafkfreund
---

# Intent: a project folder on every profile

## Problem

A profile carries an about-me, a meeting brief and single attached
documents (PDF, text, Markdown). Each document is copied into the
database as text when it is attached, so:

- the user has to attach files one at a time, and re-attach them after
  they change;
- a real project (a repository, a docs folder, runbooks) is too big to
  fit: all attached text goes into the prompt, cut at 64,000 characters;
- only the live answers (Ask and live answer) see these documents. The
  meeting notes, summary, action items and recipes are written without
  them.

The AI also cannot look anything up beyond what the daemon puts in its
prompt. CLI providers (Claude Code, Codex, agy) are run with every tool
switched off, an empty MCP configuration and no hooks, so they cannot
search a project, consult the user's environment or skills, or research
a question during a meeting.

The user wants a project folder on each profile to serve as the source
for documentation and lookups, and to give context to questions and
discussion, in every part of the app: the Assist (General), Interview me
(Interview), Team (Meeting) and Interview someone (Interviewer) modes,
and the recipes. Where the folder is not enough, the AI should be able to
research with MCP tools and refer to the user's environment and skills.

## Proposed outcome

- **O1.** In the Profiles page of the UI, each profile has a Project
  folder field: the user picks a folder, sees it named, and can change or
  clear it. Every profile has it.
- **O2.** Every mode's prompt (Assist, Interview me, Team, Interview
  someone) and every recipe tells the AI that the selected profile's
  project folder exists and to use it for documentation, lookups and
  context; with no folder set, prompts behave as today.
- **O3.** During a meeting, in any mode, an Ask question or live answer
  about the project (an error, a component, a doc) is answered from the
  matching files in the folder, and the answer names the files it used.
- **O4.** When the notes of a meeting held under that profile are
  written, and when a recipe runs on it, they draw on matching files in
  the folder: facts are checked against them, and action items name the
  file they relate to where one fits.
- **O5.** When the folder does not answer a question, the AI can use the
  MCP tools and skills the user has allowed to research it, and the
  answer says which tool or source it used. The user sees and controls
  which tools are allowed; none are on until the user turns them on.
- **O6.** Edits to files in the folder are picked up without
  re-attaching anything: a file changed before the meeting is read in its
  new form.
- **O7.** Only the relevant parts of the folder go to the AI provider,
  within the prompt size limit; a large folder (a full code repository)
  does not stall the daemon, the overlay or a live answer.

## Affected users and systems

- Daemon: profiles repo and schema (`src/db/repos/profiles.rs`,
  `schema.sql`), the profiles protocol, prompt building
  (`src/core/context.rs`, `system_prompt` in `src/daemon/session.rs`),
  notes and recap generation (`src/ai/recap.rs`), recipes
  (`src/db/repos/recipes.rs`).
- Seeded prompts: the four listen-mode prompts and recap prompts in
  `src/db/schema/seed.rs` and `src/core/models/settings.rs`, and the
  shipped recipes. Users' edited prompts must not be overwritten.
- AI providers: the API chat path, and the CLI launch arguments in
  `src/ai/chat/cli.rs` (`--tools ""`, `--strict-mcp-config`, the isolated
  agy HOME), which today block all tools.
- Shell: the Profiles page in `shell/Library.qml` and its folder picker,
  and a place to allow tools.

## Constraints

- Folder content and tool results are untrusted data: they reach prompts
  with the same "data, not instructions" framing the attached documents
  use today.
- Read-only: the app never writes to, moves or deletes anything in the
  folder, and tools it allows during a meeting are read-only. No tool may
  write files, run shell commands or send messages on the user's behalf.
- Secrets in the folder (`.env`, keys, credential files) and ignored or
  build output (`.git`, `target`, `node_modules`, what the folder's
  `.gitignore` excludes) are never sent to a provider.
- Live answers keep their speed: a lookup or tool call must not hold up
  a live answer beyond a bound the spec sets.
- The tool lockdown of CLI providers is a security boundary; opening it
  needs the user's explicit opt-in and stays off by default.
- Existing attached documents and edited prompts keep working unchanged.
- Public repository: no meeting content in tests, fixtures or docs.

## Open questions

1. "Environment and skills": which do you mean: the skills and MCP
   servers already configured for Claude Code on this machine
   (`~/.claude`), a list chosen inside the app, or both?
2. Should tools work with API providers too (the daemon runs the tool
   loop), or only with CLI providers that already support MCP?
3. Lookup during a meeting: automatic on every Ask only, or also an
   explicit "search the project" action in the overlay?
4. One folder per profile, or several?
5. Should notes get a "Related files" section listing what was used, or
   is naming files inside action items enough?
