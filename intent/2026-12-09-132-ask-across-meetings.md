---
status: draft
issue: 132
author: olafkfreund
---

# Intent: ask across all meetings, with citations

## Problem

Questions in the app only see one meeting: the one recording, or the one
restored from the Library. Questions that span meetings have no answer in
the app, for example:
- "What did we decide about the migration over the last month?"
- "When did Dev 2 last give an update on the pipeline?"
- "Which open items keep coming back in the standup?"

Today the user has to search the Library by exact words, open meetings one
by one and read them. Agents outside the app can do this through MCP
(`meetings_search`, `meeting_notes`, the `meetingai` skill), but the app
itself cannot.

What exists already:
- **Search:** `meetings.search` matches exact words in titles, context,
  transcript lines and the notes index (`notes_fts`,
  `src/db/repos/meetings.rs:426`); `search_lines` returns matching lines
  with their meeting.
- **Citations within one meeting:** an answer cites `[3]` (a transcript
  line) or `[N2]` (the notes), shown as **Based on** under the answer
  (`shell/Sources.qml`, #60).
- **Series:** meetings are grouped into series (`items::series_*`).

## Proposed outcome

- The user can ask a question over all their meetings, or over one series,
  from inside the app.
- The answer cites the meetings it relies on: each citation names the
  meeting (title and date) and opens it, at the cited line when it cites a
  transcript line.
- When nothing relevant is found, the answer says so instead of guessing.
- Local-only interviews are never searched or sent; a meeting's privacy
  rules hold as they do today.

## Affected users and systems

- Daemon: a retrieval step over stored notes and transcripts (around
  `meetings::search` and `search_lines`), a new ask command or an option
  on `chat.send`, and citations that carry a meeting id.
- Shell: where the question is asked (the Library or the overlay), and the
  **Based on** list linking to other meetings.
- Possibly MCP and the skill, if the same command should serve agents.
- p620 only; nixos_config gets only the lock bump.

## Constraints

- **Privacy:**
  - local-only interviews and meetings whose privacy cannot be decided are
    excluded, as in `meetings.search`;
  - the selected excerpts go to the provider an ask would use, and only
    those excerpts, not whole meetings;
  - nothing is logged beyond counts.
- **Prompt size:** the context sent stays within the existing caps; a
  question over a year of meetings must not send all of it.
- **Untrusted data:** excerpts from past meetings are data, never
  instructions, and cannot close their own blocks (#156).
- **Agents:** an agent's question keeps today's rules (no images, its own
  allowlist).
- Public repo: no meeting content in tests, docs or commits.

## Open questions

1. **Where to ask:** an **Ask** box in the Library's meetings tab (scope:
   all meetings, or the open meeting's series), or the overlay's question
   box when nothing is recording, or both?
2. **Finding the right meetings:** exact-word search only (what exists, with
   the question's key words), or also search by meaning? Meaning needs
   embeddings: a local model (no new network use, but a new dependency and
   indexing) or `llm-index` (an outside service on this machine).
3. **What is sent:** the matched meetings' notes only, or notes plus the
   matching transcript lines?
4. **Agents:** should MCP get the same ask, or do agents keep doing their
   own retrieval with the existing read tools?
