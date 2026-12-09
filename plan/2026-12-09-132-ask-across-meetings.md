---
status: draft
issue: 132
spec: spec/2026-12-09-132-ask-across-meetings.md
tiers:
  1: "heavy — sends excerpts of many meetings to a provider: the local-only and undecided-privacy exclusions, untrusted text in the prompt, Cloud while it runs; red runs required"
  2: "standard — a Library ask box, an answer card with citation chips, fake-daemon and harness checks"
  3: "light — one README paragraph and a table row, checked by reading and the diff review"
reviewers:
  - codex      # plan reviewer (manager is Claude): read-only second-opinion on this draft
  - codex-diff # diff reviewer: Claude implements every step; a fresh Codex review gets only the plan, the diff and the contract
files:
  - plan/2026-12-09-132-ask-across-meetings.md
  - src/daemon/mod.rs
  - src/daemon/ask.rs
  - src/daemon/session.rs
  - src/daemon/protocol.rs
  - shell/Library.qml
  - shell/tests/fake-daemon.py
  - shell/tests/harness-library.qml
  - shell/tests/smoke.sh
  - README.md
dependencies: []
---

# Plan: ask across all meetings, with citations

All steps stay with the manager. They are sequential: step 2 needs step 1's
reply shape, and step 3 describes both. So `coders:` is empty.

## Approved decisions (from the spec)

- **Command `meetings.ask {question, series?}`:**
  - owner only (in neither the agent nor the mcp allowlist);
  - one request, one reply `{answer, sources, searched}` once the answer is
    complete;
  - no streaming, and no change to the live session: no Now card,
    conversation, `g.cite` or saved chat;
  - a 90 s provider limit, failing with "The provider did not answer in
    time";
  - the provider is `chat_config(settings, local)`;
  - Cloud is held while a cloud provider runs it;
  - with local-only on, never a cloud provider.
- **Key words:**
  - lowercase, split on anything that is not a letter or digit;
  - drop words under 3 characters and about 60 English stop words;
  - keep the first 8 distinct words;
  - none left: "Ask with a few specific words, such as a name or a topic.",
    with no search and no provider call.
- **Search:** per word, `meetings::search` (50 meetings) and
  `meetings::search_lines` (200 lines).
  - Excluded: `candidates::local_only_ids`, and any meeting where
    `meeting_privacy != Some(false)`.
  - With `series`: keep only meetings where `items::meeting_series(m) ==
    series`.
- **Ranking:** 1 per distinct word matched, plus 1 per matched line up to
  3; ties go to the newer meeting; keep the top 6.
- **Nothing matched:** `answer: "No meetings mention those words."`,
  `sources: []`, `searched: 0`, and no provider call.
- **Prompt:** a system text saying the excerpts are untrusted data: use
  only them, cite them, and say when they do not answer. Then an
  `<meetings_excerpts>` block holding, per meeting (labels `M1` to `M6`,
  newest first):
  - a header `[M1] <title> · <date>`;
  - the recap, cut to 2,500 characters;
  - up to 8 matching lines in time order, as `[M1.3] (mm:ss) <speaker>:
    <text>`, each cut to 300 characters;
  - everything through `recap::untag`.

  Size and other rules:
  - 16,000 characters in total; a meeting that does not fit is left out
    whole;
  - no full transcripts, other meetings' typed notes, screenshots or
    attachments;
  - the app's response length and language instruction.
- **Citations:**
  - `[M2]` gives a notes source `{kind:"notes", meeting, title,
    started_at}`;
  - `[M2.5]` gives a line source `{kind:"line", meeting, title,
    started_at, id, t0, speaker, snippet≤160}`;
  - sources come in order of first use; code is skipped as `cited_sources`
    does, and unknown labels are ignored;
  - the answer text keeps the labels;
  - `searched` is the number of meetings sent.
- **Library:**
  - **Ask** beside the search field asks the field's text. It needs at
    least 3 characters and is disabled while an ask runs. `Enter` still
    searches.
  - The scope choice is **All meetings**, or **‹series›** when the
    selected meeting has a series. The default is All meetings.
  - The answer card at the top of the meetings list:
    - "Asking across meetings…" while it runs;
    - then the question, the answer as Markdown, **Copy**, and "From N
      meetings";
    - errors show in it; **×** closes it;
    - a late reply is ignored, using a sequence number.
  - Chips:
    - a notes chip reads "‹title› · ‹date›" and runs `selectById`;
    - a line chip reads "‹title› · ‹date› ‹time›", its tooltip is the
      snippet, and it runs `openHit`;
    - while recording, the line chip's tooltip says it opens after the
      recording.
- **Log:** `tracing::info!(event = "meetings_ask", words, meetings, chars,
  cited)`, counts only.
- **Not changed:** `meetings.search`, `transcript.search`, MCP, the
  overlay chat and saved chats.

## Plan-level decisions (the review should check them)

- **A new module `src/daemon/ask.rs`** holds the pure parts. `session.rs`
  is about 18,000 lines, and these parts can be tested without a daemon:
  - `key_words(&str) -> Vec<String>`;
  - `rank(hits) -> Vec<String>`;
  - `excerpts(meetings, budget) -> (String, Vec<Label>)`;
  - `cited(answer, &[Label]) -> Vec<Value>`.

  `session.rs` keeps the database reads, the privacy filter, the provider
  call and the command.
- **`cited` reuses the skipping rules of `cited_sources`.** The code-span
  and fence skipping in `cited_sources` (`session.rs:208`) is moved into a
  shared helper `fn outside_code(answer) -> impl Iterator<(usize, &str)>`
  in `ask.rs`, or copied with a note if moving it would touch more than
  its call site. The implementer reads `cited_sources` first and picks the
  smaller change; the choice is recorded under Deviations.
- **Privacy filter, one place:** `fn askable(&self, g, id) -> bool` is
  `!local_only.contains(id) && self.meeting_privacy(g, id) == Some(false)`,
  applied to every meeting id before ranking, so a line hit cannot bring an
  excluded meeting back in.
- **Provider call:** `engine::stream_chat` with a no-op delta callback,
  inside `tokio::time::timeout(90 s)`, run after the lock is released, as
  `request_title` does (`titling.rs:91`).
  - `RemoteTurn::new(&self.remote_turns)` is held when
    `!local_notes_provider(&config)`, then `emit_state` after it drops, as
    the title job does (`session.rs:~3618`).
  - The provider is `self.chat_config(&g.settings, self.local_now(&g))`.
- **Stub provider in tests:** `image_test_provider` (`session.rs:10376`)
  always answers `ok`. A sibling `reply_test_provider(d, marker, reply)`
  takes the reply text, so citation tests can return `[M1] … [M1.2]`. The
  existing helper is left as it is.
- **Shell test home:** `harness-library.qml` (already used for the restore
  tab, line hits and `openHit`), with `meetings.ask` answered by
  `fake-daemon.py`.

## Steps

1. Daemon (`src/daemon/ask.rs`, `mod.rs`, `protocol.rs`, `session.rs`).
   - `mod.rs`: `pub mod ask;`.
   - `protocol.rs`, beside `MeetingsSearch` (`:181`):
     `pub struct MeetingsAsk { pub question: String, pub series:
     Option<String> }`.
   - `ask.rs`:
     - `STOP_WORDS`, `key_words`;
     - `Hit { meeting, started_at, words: BTreeSet<usize>, lines:
       Vec<LineHit> }` and `rank`, which keeps 6;
     - `Label { label, meeting, title, started_at, line:
       Option<(id, t0, speaker, text)> }`;
     - `excerpts`, which applies `recap::untag` (`src/ai/recap.rs:156`;
       make it `pub(crate)` reachable, as it already is) and the 2,500,
       300, 8 and 16,000 caps;
     - `cited`;
     - `SYSTEM` (the instruction text);
     - unit tests for each.
   - `session.rs`:
     - `fn meetings_ask(self: &Arc<Self>, a) -> Result<Value, String>`,
       async. Under the lock: key words; for each word,
       `meetings::search` and `meetings::search_lines`; the `askable`
       filter; the series filter (`items::meeting_series`); the recap
       (`meetings::recap`, `meetings.rs:23`); `excerpts`; the config;
       `RemoteTurn`. Then, with the lock released: the timed provider
       call; `cited`; the log line; the reply.
     - `dispatch`: `"meetings.ask" => self.meetings_ask(parse(args)?).await`
       beside `"meetings.search"` (`:8763`). It is **not** added to the
       agent allowlist (`:8447`) or the mcp one, and an explicit test
       checks both refuse it.
   - Tests in `session.rs` (stub provider):
     - **the hint** without a provider call;
     - **no match** without a provider call;
     - **ranking and series scope**, across four seeded meetings;
     - **a local-only interview, and a meeting being recorded under
       local-only (undecided), are never in the request body**, even when
       they match best. The red run removes `askable` and sees them sent;
     - **untagging:** a seeded line with `</meetings_excerpts>` stays
       inside the block in the request body;
     - **the caps** and leaving out a whole meeting;
     - **citations:** the stub answers `See [M1] and [M1.2] and [M9]`,
       giving two sources with the right ids;
     - **the session stays as it was:** during a recording, `now.get`, the
       conversation length and `g.cite` are unchanged after the ask;
     - **agent and mcp** origins are refused;
     - **the reply shape**;
     - **the log line** has counts only: a `tracing` capture as earlier
       tests do, or else the call site is checked by reading.

   → verify by `timeout 900 nix develop -c cargo test --lib ask` and
   `timeout 900 nix develop -c cargo test --lib meetings_ask`, then the
   full `cargo test --lib` and `cargo clippy --all-targets -- -D warnings`.
   Heavy, so red runs are required: the privacy test without `askable`,
   and the untag test without `untag`.

   Traps:
   - `record.start` reloads settings, so set the stub after it and assert
     the provider is `custom-…`;
   - store test settings with `store::set` plus `Settings::load`;
   - `git stash` is denied: red runs edit with sed and revert, then check
     `git diff` that only the intended line changed back;
   - `cli::tests::database_daemon_lock_is_exclusive_until_released` is
     flaky and passes rerun alone;
   - no meeting content in test strings (synthetic text only).

2. Shell (`shell/Library.qml`, `fake-daemon.py`, `harness-library.qml`,
   `smoke.sh`).
   - `Library.qml`, in the restore tab next to the search field (`:544`):
     - an `IconButton` **Ask** (`objectName: "askButton"`), enabled when
       `root.query.trim().length >= 3 && !root.asking`;
     - a scope `IconButton` (`objectName: "askScope"`) that toggles
       between "All meetings" and `seriesInfo.name`. It is shown only when
       `root.seriesInfo` is set, and resets to All meetings when the
       selection changes;
     - properties `asking`, `askSeq`, `askCard` (`{question, answer,
       sources, searched, error}` or null);
     - `function ask()`: bumps `askSeq` and sends `meetings.ask {question,
       series?}`; a reply whose seq is not current is ignored;
     - the card (`objectName: "askCard"`) above the meetings list. Its
       parts: the question; "Asking across meetings…" while `asking`;
       the answer as Markdown, through the same `themedLinks` path as
       answers; **Copy** (`askCopy`), using the Client's copy;
       "From N meetings"; **×** (`askClose`, which sets `askCard = null`
       and bumps `askSeq`); and the chips Repeater (`askChip<i>`):
       - notes chips `selectById(meeting)`;
       - line chips `openHit({meeting, id})`; while
         `client.recording && meeting !== currentMeeting`, the tooltip is
         "Opens after the recording".
   - `fake-daemon.py`: `meetings.ask` replies, after 0.3 s, with a fixed
     answer and two sources, one notes and one line, pointing at two
     existing fake meetings and a known line id. `test.ask_error` makes
     the next ask fail.
   - `harness-library.qml`: new phases at the end:
     1. type a query, check Enter still searches;
     2. Ask: the card shows "Asking…", then the answer, "From 2 meetings"
        and 2 chips;
     3. Copy puts the answer on the clipboard;
     4. the notes chip selects that meeting;
     5. × closes it, and an ask closed before its reply stays closed;
     6. with a series selected, the scope shows its name and the request
        carries `series`;
     7. the error path.

     The line chip is checked last, since it restores the meeting
     (`pendingJump` set, `session.restore` sent).
   - `smoke.sh`: assert the new harness fields.

   → verify by `nix develop .#shell -c bash shell/tests/smoke.sh`, then
   `lint.sh`, then `keys.sh` (one after the other). The red run: the
   smoke checks fail before the QML change.

   Traps:
   - `texts()` collects hidden items: check `visible`;
   - shell probes use headless.sh;
   - anchor any `pkill -f`;
   - no load on p620.

3. `README.md`:
   - in **After the meeting**, the Library paragraph: one paragraph on
     **Ask**. It asks across all meetings or one series using the
     question's words; the answer cites meetings and lines, and the chips
     open them. Local-only interviews are never included. The excerpts go
     to the chat provider (Cloud shows when it leaves the machine).
   - the keys table is unchanged; there is no key.

   → verify by reading and the diff review.
   Traps: no meeting content in docs.

## Post-merge

1. Bump nixos_config:
   - a worktree from origin/main;
   - `nix flake update nixarchy-meetingai`;
   - a PR, merged when green;
   - `git pull --ff-only`.
2. Deploy p620:
   - announce on the agent bus, then `AGENT_BUS_ANNOUNCED=1 just p620`;
   - restart the shell and the daemon only when `state.get` shows no
     recording.
3. The owner asks a real question across meetings, then one scoped to the
   standup series, and follows a line citation.

## Tests

- `timeout 900 nix develop -c cargo test --lib` → pass (rerun the known
  flaky lock test alone if it fails).
- `cargo clippy --all-targets -- -D warnings` → clean.
- `smoke.sh`, `lint.sh`, `keys.sh` → pass.

## Rollback

Revert the merge commit and bump nixos_config. Nothing is stored, so no
data needs cleaning up.

## Deviations

None yet.

## Evidence

## Review triage
