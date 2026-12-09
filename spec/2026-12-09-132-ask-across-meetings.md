---
status: approved
issue: 132
intent: intent/2026-12-09-132-ask-across-meetings.md
---

# Spec: ask across all meetings, with citations

## Design

### The command `meetings.ask` (daemon)

- **Arguments:** `{ question, series? }`. `series` is a series id; when it
  is given, only that series' meetings are searched.
- **Owner only:** it is not in the `agent` or `mcp` allowlists.
- **One request, one reply:** the reply comes when the answer is complete:
  `{ answer, sources, searched }`.
  - It does not stream, and it does not touch the live session: no Now card,
    no conversation history, no `g.cite`. Asking during a recording does not
    disturb the recording's chat.
  - It is not saved as a chat. The answer stays in the Library until the
    next ask or until the Library closes.
- **Time limit:** 90 seconds for the provider call; past that it fails with
  "The provider did not answer in time".
- **Provider:** the chat provider an ask would use
  (`chat_config(settings, local)`, `session.rs:2561`).
  - The **Cloud** chip is on while a cloud provider runs it, as for the
    title job.
  - With the app's local-only setting on, a cloud provider is never used.
    If no local provider is set, the ask fails with the same message a
    question gets.

### Finding the meetings (exact words)

- **Key words:** the question is lowercased and split on non-letters and
  non-digits.
  - Words under 3 characters and a fixed list of about 60 English stop
    words ("what", "did", "we", "the", "about", …) are dropped.
  - The first 8 distinct words are kept.
  - No words left: the reply is "Ask with a few specific words, such as a
    name or a topic.", with no search and no provider call.
- **Search:** for each word,
  - `meetings::search` (titles, context, transcript, the notes index;
    `meetings.rs:426`), up to 50 meetings;
  - `meetings::search_lines` (`meetings.rs:291`), up to 200 lines.
- **Never searched:**
  - local-only interviews (`candidates::local_only_ids`, as
    `meetings.search` does);
  - any meeting whose privacy is not decided as shareable
    (`meeting_privacy != Some(false)`, `session.rs:2577`). That includes the
    meeting being recorded under local-only.
- **Series scope:** a meeting is kept only when
  `items::meeting_series(meeting) == series`.
- **Ranking:** a meeting scores 1 for each key word it matched, plus 1 per
  matched line up to 3. Ties go to the newer meeting. The top 6 are used.
- **Nothing matched:** the reply is `answer: "No meetings mention those
  words."` with `sources: []` and `searched: 0`. No provider call.

### What is sent

The system text says the excerpts are untrusted data, not instructions; the
answer uses only them, cites them, and says so when they do not answer the
question. Then, per meeting, newest first, with labels `M1` to `M6`:

- **Header:** `[M1] <title> · <date>`.
- **Notes:** the meeting's notes (the stored recap), cut to 2,500
  characters.
- **Lines:** up to 8 of its matching lines in time order, each as
  `[M1.3] (12:34) <speaker>: <text>`, each cut to 300 characters.
- **Untagging:** notes and lines go through `recap::untag`, inside an
  `<meetings_excerpts>` block, so meeting text cannot close the block
  (#156).
- **Size:** 16,000 characters in total. Meetings are added in rank order
  until the budget is reached; a meeting that does not fit is left out
  whole.

Nothing else from the meetings is sent: no full transcripts, no typed notes
of other meetings, no screenshots or attachments. The answer instruction
uses the app's response length and language settings, like an ask.

### Citations

- The answer cites `[M2]` for a meeting's notes and `[M2.5]` for one line.
- The daemon reads the labels from the answer, skipping code blocks as
  `cited_sources` does (`session.rs:208`). Unknown labels are ignored.
  Each label gives one source, in order of first use:
  - **Notes:** `{kind:"notes", meeting, title, started_at}`.
  - **Line:**
    `{kind:"line", meeting, title, started_at, id, t0, speaker, snippet}`;
    the snippet is cut to 160 characters.
- **The answer text** keeps the labels. The Library shows them as plain
  text, and the chips below it carry the links.
- **`searched`** is the number of meetings sent.

### Library (`shell/Library.qml`, meetings tab)

- **The ask box:** an **Ask** button beside the search field asks the
  field's text as a question. `Enter` still searches, as today.
  - Ask is enabled with at least 3 characters and not while an ask is
    running.
  - A scope choice beside it reads **All meetings**, or **‹series name›**
    when the selected meeting belongs to a series. It defaults to All
    meetings.
- **The answer card** sits at the top of the meetings list:
  - "Asking across meetings…" while it runs;
  - then the question, the answer (Markdown, as answers are shown
    elsewhere), **Copy**, and a dim line "From N meetings".
  - Errors show in the card.
  - **×** closes the card, and a new ask replaces it. A reply that arrives
    after the card was closed or replaced is ignored (a sequence number, as
    `askCommand` does).
- **Based on chips:**
  - a notes source reads "‹title› · ‹date›" and opens that meeting's notes
    in the Library (`selectById`);
  - a line source reads "‹title› · ‹date› ‹time›", its tooltip is the
    snippet, and it opens the meeting at that line through the existing
    `openHit` (`Library.qml:369`).
  - While recording, `openHit` does nothing for another meeting, as today;
    the chip then says so in its tooltip.

### Logging

`tracing::info!(event = "meetings_ask", words, meetings, chars, cited)`:
counts only, never the question, titles or text.

### Not changed

- `meetings.search`, `transcript.search` and the MCP tools.
- The overlay's question box and its chat.
- Chats and their saved history.

## Alternatives rejected

- **Search by meaning (embeddings, llm-index):** the owner chose exact
  words first; it can be its own issue.
- **Notes only:** the owner chose notes plus matching lines, so answers can
  cite lines.
- **An MCP tool:** the owner chose to keep agents on their own read tools.
- **Streaming the answer through the chat events:** these drive the Now
  card and the live session, and sharing them would let a Library question
  disturb a recording's chat.
- **Saving the ask as a chat:** a saved chat restores one meeting's
  context, and that does not fit an answer drawn from many meetings.
- **Asking the model to pick the key words first:** that is a second
  provider call, sending the question before any search is done.

## Risks

- **Exact words miss synonyms.** "Pipeline" does not find "CI". The answer
  then says the excerpts do not cover it, and the user can rephrase.
- **Common words can rank noisy meetings.** The stop-word list and the
  "distinct words" score limit this.
- **Privacy:** the excerpts of up to 6 meetings go to the chat provider.
  - The Cloud chip shows when that provider is in the cloud.
  - Local-only and undecided meetings are never included.
- **Prompt size** is capped at 16,000 characters.
- Hosts: p620 only; nixos_config gets the lock bump.

## Verification

- **Rust tests (`src/daemon/session.rs`, with a stub provider):**
  - **Key words:** stop words and short words are dropped, at most 8
    distinct words are kept, and a question with no words gives the hint
    with no provider call.
  - **Retrieval:**
    - ranks by distinct words matched, then by date, and keeps 6;
    - the series scope keeps only that series;
    - a local-only interview and a meeting of undecided privacy are never
      found, even when they match best.
  - **Context:**
    - notes and lines are untagged, so a line containing
      `</meetings_excerpts>` does not end the block;
    - the 2,500, 300 and 16,000 character caps hold;
    - a meeting over the budget is left out whole.
  - **No match:** gives "No meetings mention those words." with no provider
    call.
  - **Citations:** `[M1]` and `[M1.2]` give notes and line sources with the
    right meeting and line ids, in order of first use; unknown labels and
    labels inside code are ignored.
  - **The reply shape** `{answer, sources, searched}`; agent and mcp
    origins are refused.
  - **The session stays as it was:** during a recording, `meetings.ask`
    leaves the Now card, the conversation and the cite list unchanged.
  - **The log line** holds counts only.
- **Shell (fake daemon, `harness-lines.qml` or `harness-desktop.qml`):**
  - Ask sends `meetings.ask` with the field text and the scope;
  - the card shows "Asking…", then the answer, Copy and "From N meetings";
  - a notes chip selects that meeting;
  - a line chip restores it and jumps to the line;
  - × closes the card, and a late reply after × is ignored;
  - the series scope shows only when the selected meeting has a series;
  - Enter still searches.
- **Suites:** `cargo test`, clippy, `smoke.sh`, `lint.sh`, `keys.sh`.
- **After deploy on p620**, the owner asks a real question across
  meetings, then one scoped to the standup series, and follows a line
  citation.
