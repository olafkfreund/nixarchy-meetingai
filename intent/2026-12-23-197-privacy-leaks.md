---
status: approved
issue: 197
author: olafkfreund
---

# Intent: text and audio go only where the user expects

## Problem

A code review found seven ways that text or audio can reach a provider, proxy or
server the user did not expect, and one gap in settings validation. All were re-read
on `7079f90`; none has been reproduced yet.

**What the user excluded is sent anyway**

- "No context" keeps the profile, its documents and the meeting notes out of the
  question. The request for follow-up suggestions, sent right after the answer,
  includes them again.
- Local-only turned on during dictation is checked when dictation stops, but every
  custom or OpenAI-compatible speech engine counts as local, even one on a remote
  server. The audio is still sent there.

**A local model does not keep the text local**

- Notes, recaps and titles give a local Ollama model 30 seconds to begin answering;
  chat gives it 300. A large model that is still loading fails, and the transcript
  goes to the next provider, which can be a cloud one. A local-only meeting is
  protected, but gets no notes.
- Question generation (which sends the CV), asking across meetings, speech and
  OpenCode use a connection that honours proxy variables and follows redirects. With
  a proxy set and no exception for this machine, a request to a local server goes to
  the proxy, also for local-only data.

**Showing or indexing text**

- Notes and answers are drawn as Markdown with images left in. If a model writes an
  image address, opening the text could contact that server. Whether it does in the
  running shell has not been tested.
- Project indexing refuses files with secret-looking names, but not folders, so
  `secrets/prod.yaml` is indexed and can be put in a prompt.
- When the project folder is inside a git repository, the `.gitignore` files above
  it are not read, so files the user ignored are indexed.

**Settings**

- `export_meetings` and `voice_commands` accept any text, and anything except exactly
  `true` silently means off.

## Proposed outcome

- **O1.** After a question asked with "No context", the follow-up request contains no profile text, profile documents or meeting notes.
- **O2.** When local-only is on as dictation stops, the audio is sent only to an engine on this machine; otherwise dictation is refused with a message.
- **O3.** A local Ollama model that needs up to 300 seconds to begin answering still produces the notes, recap or title, without moving to another provider.
- **O4.** A request to a server on this machine never goes through a proxy, and a redirect never passes its content to another address.
- **O5.** Showing notes, answers or recaps never loads an image from the network, and links still work.
- **O6.** Files inside a folder with a secret-looking name are not indexed, and ones indexed earlier are gone after the next scan.
- **O7.** Files ignored by a `.gitignore` between the project folder and the root of its repository are not indexed, and ones indexed earlier are gone after the next scan.
- **O8.** `export_meetings` and `voice_commands` accept only `true` or `false`; any other value is refused and changes nothing.

## Affected users and systems

Everyone who uses profiles, local models, project folders or local-only meetings, on
every host. The daemon (`src/daemon/`), the AI and speech clients (`src/ai/`,
`src/speech/`, `src/core/network.rs`), project indexing (`src/core/project.rs`) and
the shell views that show Markdown (`shell/`).

## Constraints

- Local-only never becomes weaker: no request that is refused today is allowed.
- Remote providers can still be reached through a proxy; some networks need it.
- A model that fails for another reason still moves to the next provider as today.
- Waiting for a slow local model must not block recording, chat or stopping.
- Existing databases stay readable. No new dependency.
- Each fix starts with a test that fails on today's code. For O4 and O5 that test
  comes first, because it also shows whether the leak is real.
- Shell tests run through `headless.sh`. No artificial load on p620, and no meeting
  content in tests, issues or commits.

## Out of scope

Slow commands and stale results, the split of `session.rs`, and the remaining medium
and low findings of the review. Each gets its own issue.

## Open questions

None. Decided by the owner on 2026-12-23:

1. Notes wait longer for a slow local model; the fallback to a cloud provider stays
   as it is, and local-only still blocks it (O3).
2. Folders with secret-looking names are skipped even when they hold source code, such
   as `src/secrets/` (O6).
