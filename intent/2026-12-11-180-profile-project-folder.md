---
status: draft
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
  meeting notes, summary and action items are written without them, so a
  task cannot be checked against or linked to the project's own files.

The user wants to point a profile at a project folder, have the notes and
tasks draw on what is in it, and look things up in it during a meeting
(technical issues, documentation).

## Proposed outcome

- **O1.** In the Profiles page of the UI, each profile has a Project
  folder field: the user picks a folder, sees it named, and can change or
  clear it. Every profile has it.
- **O2.** When the notes of a meeting held under that profile are
  written, they draw on files from the folder that match the meeting:
  facts are checked against them, and action items name the file or
  document they relate to where one fits.
- **O3.** During a meeting, an Ask question about the project (an error,
  a component, a doc) is answered from the matching files in the folder,
  and the answer names the files it used.
- **O4.** Edits to files in the folder are picked up without
  re-attaching anything: a file changed before the meeting is read in its
  new form.
- **O5.** Only the relevant parts of the folder go to the AI provider,
  within the existing prompt size limit; a large folder (a full code
  repository) does not stall the daemon or the UI.

## Affected users and systems

- Daemon: profiles repo and schema (`src/db/repos/profiles.rs`,
  `schema.sql`), the profiles protocol, prompt building
  (`src/core/context.rs`, `src/daemon/session.rs`), notes generation
  (`src/ai/recap.rs`).
- Shell: the Profiles page in `shell/Library.qml`, its folder picker.
- Every AI provider in use (API and CLI), since folder content reaches
  their prompts.

## Constraints

- Folder content is untrusted data: it reaches prompts with the same
  "data, not instructions" framing the attached documents use today.
- Read-only: the app never writes to, moves or deletes anything in the
  folder.
- Secrets in the folder (`.env`, keys, credential files) and ignored or
  build output (`.git`, `target`, `node_modules`, files the folder's
  `.gitignore` excludes) are never sent to a provider.
- Existing attached documents keep working unchanged; the folder is an
  addition, not a replacement.
- Public repository: no meeting content in tests, fixtures or docs.

## Open questions

1. Lookup during a meeting: automatic (each Ask pulls matching files)
   only, or also an explicit "search the project" action in the overlay?
2. CLI providers (Claude Code, Codex) could read the folder themselves
   with file tools in read-only mode, instead of the daemon choosing the
   files. Allow that for CLI providers, or keep one daemon-side path for
   all providers?
3. One folder per profile, or several?
4. Should the notes also get a "Related files" section listing what was
   used, or is naming files inside action items enough?
