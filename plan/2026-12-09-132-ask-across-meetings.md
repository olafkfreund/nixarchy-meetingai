---
status: approved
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
  - src/daemon/server.rs
  - tests/daemon_flow.rs
  - shell/Library.qml
  - shell/tests/fake-daemon.py
  - shell/tests/harness-grounded.qml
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
- **Shell test home:** `harness-grounded.qml`. It already drives the
  Library's line hits through `openHit` into a restored meeting whose rows
  replay (`harness-grounded.qml:77`–`:106`, the fake's grounded
  `session.restore`), so a line chip can be followed until the line really
  opens. `meetings.ask` is answered by `fake-daemon.py` with that mode's
  meeting and line ids.
- **Retrieval order (refines the spec's 50 / 200 limits, so that filters
  cannot starve the result):**
  1. Per word, `meetings::search(c, word, 500)`, the repo's cap.
  2. Drop ineligible meetings (`askable`, series) **before** any ranking
     or limit.
  3. Score each eligible meeting by distinct words matched; keep the best
     12, ties to the newer.
  4. For those 12 only, `search_lines(c, word, Some(meeting), 8)` per
     word. The lines are deduplicated by line id, so a line matching two
     words counts once, for the bonus and in the excerpt.
  5. Add the line bonus (at most 3), re-rank, and keep 6.

  `search_lines` is never called without a meeting, so newer out-of-scope
  lines cannot use up a global limit. Shortcut: only the newest 500
  matching meetings per word are seen; upgrade to a SQL eligibility filter
  if a library grows past that.
- **Budget admission:** meetings are admitted in **score** order until the
  16,000-character budget is spent (a meeting that does not fit is skipped
  whole, and the next one is tried). The admitted set is then labelled
  `M1`… newest first.
- **"Exact words" are substrings.** The existing helpers match with `instr`
  and FTS phrases, so `plan` also finds `planet`. The approved spec chose
  these helpers, so this is kept and the README says "meetings that
  contain those words".
- **Cloud while idle:** `cloud()` returns false without a live recording
  (`session.rs:2026`), and the bar shows Cloud only while recording
  (`BarWidget.qml:128`). The title job has the same rule. So
  `RemoteTurn` covers an ask during a recording. For every ask, the reply
  also carries `provider` (the config id) and `cloud` (whether it left the
  machine), and the card shows "Answered by ‹provider›" with "· cloud"
  when it did. The bar's idle behaviour is not changed.
- **Not blocking the shell:** the socket reader runs commands in order
  unless they are in its slow list (`server.rs:94`). `"meetings.ask"` is
  added to that list, so a `record.stop` on the same connection is not
  held behind an ask.
- **Failures:**
  - `chat_config` returning `None` gives `no_model(local)`
    (`session.rs:1490`), the same message a question gets, with no
    request sent;
  - the time limit is `const ASK_TIMEOUT` (90 s; 1 s under `cfg(test)`),
    and on expiry the reply is "The provider did not answer in time";
  - `RemoteTurn` is a drop guard, so it is released on error and timeout
    too, followed by `emit_state`.
- **Library close:** the Library's `onVisibleChanged` (`Library.qml:491`)
  also sets `asking = false`, `askCard = null` and bumps `askSeq`, and so
  does × on the card, so a stale reply is ignored and Ask is usable again
  after reopening.

## Steps

1. Daemon (`src/daemon/ask.rs`, `mod.rs`, `protocol.rs`, `session.rs`).
   - `mod.rs`: `pub mod ask;`.
   - `server.rs:94`: add `"meetings.ask"` to the slow-command list.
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
   - `tests/daemon_flow.rs`: on one socket connection, send
     `meetings.ask` to a `provider_with` stub that waits about 2 s, then
     `state.get`. The `state.get` reply arrives before the ask's.
   - Tests in `session.rs` (stub provider):
     - **the hint** without a provider call;
     - **no match** without a provider call;
     - **ranking, budget and scope**, across seven or more seeded
       meetings:
       - an older high-scoring meeting and a newer lower-scoring one
         compete for the last budget, and the higher score wins;
       - the admitted labels are newest first, and the 6-meeting cut and
         `searched` are asserted;
       - a line matching two words is excerpted once and counted once;
       - the series scope keeps only that series;
     - **filters before limits:** 60 newer out-of-scope meetings each
       match the word, and one older in-scope meeting also does. The
       older one is found, and only its markers reach the request body;
     - **privacy**, with the request body checked for unique title, recap
       and line markers:
       - a local-only interview (`Some(true)`) is never sent;
       - an undecided meeting (`None`) is never sent: the candidate
         mismatch fixture (as at `session.rs:~11943`), with its
         precondition `meeting_privacy == None` asserted first;
       - an ordinary finished meeting is sent (positive control);
       - the red run admits `None` in `askable` and sees the undecided
         markers sent;
     - **failures:**
       - local-only with no local model gives the exact
         `no_model(true)` text, and the stub sees no request;
       - a stalled stub hits `ASK_TIMEOUT` and gives "The provider did not
         answer in time";
       - after either failure, `remote_turns` is back to 0;
     - **reply fields:** `provider` and `cloud` are present;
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
   full `timeout 900 nix develop -c cargo test` (integration tests
   included) and `cargo clippy --all-targets -- -D warnings`.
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
   - the card shows "Answered by ‹provider›" (+ " · cloud") from the
     reply;
   - `onVisibleChanged` (`:491`) also clears `asking`, `askCard` and bumps
     `askSeq`.
   - `fake-daemon.py`: in grounded mode, `meetings.ask` replies after
     0.3 s (1.5 s when `test.ask_slow` is set) with a fixed answer, and two
     sources: notes of one grounded meeting, and a line of another (a
     known `GROUND_ROWS` id). `test.ask_error` makes the next ask fail.
   - `harness-grounded.qml`: new phases at the end:
     1. type a query, check Enter still searches;
     2. Ask: the card shows "Asking…", then the answer, "From 2 meetings"
        and 2 chips;
     3. Copy puts the answer on the clipboard;
     4. the notes chip selects that meeting;
     5. × closes it, and an ask closed before its reply stays closed;
        closing the Library during a slow ask, reopening it and asking
        again works, and the older reply is ignored;
     6. with a series selected, the scope shows its name and the request
        carries `series`;
     7. the error path.

     The line chip is checked last: it restores the other meeting, and
     the check waits until that line is the one opened and outlined, as
     the existing `lineHit0` check does (`harness-grounded.qml:106`).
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

- `timeout 900 nix develop -c cargo test` (lib and integration) → pass (rerun the known
  flaky lock test alone if it fails).
- `cargo clippy --all-targets -- -D warnings` → clean.
- `smoke.sh`, `lint.sh`, `keys.sh` → pass.

## Rollback

Revert the merge commit and bump nixos_config. Nothing is stored, so no
data needs cleaning up.

## Deviations

- Step 1: `cited` copies the code-skipping rules of `cited_sources`
  instead of sharing a helper (the plan left this choice to the
  implementer). The labels differ (`M2`, `M2.5` against `3`, `N2`), so a
  shared helper would have meant changing `cited_sources` and its callers.
- Step 1: the first failures test replaced "local-only with no local
  model" with a local-routing check, on the wrong belief that it could not
  be set up without reaching Ollama. The diff review refuted that. Since
  e8cb5e6 the test has both: local-only routes to a local provider, and
  local-only with only a non-local Ollama (`https://192.0.2.1`, never
  reached) gives `no_model(true)` with nothing sent.
- Step 1, after the diff review (e8cb5e6), additions outside the plan text:
  - an answer whose admitted meetings include an interview gets an
    interview rule in the prompt and passes `guard::with_retry`, the
    interviewer path's verdict guard;
  - at the time limit the call is cancelled through its watch channel and
    given 10 s (`ASK_CLEANUP`) to finish, so OpenCode can abort and delete
    its session;
  - nothing is sent when no meeting fits the budget;
  - titles are capped at 200 characters and speaker labels at 60;
  - the README notes the interview limits.
- Step 1: the log line's "counts only" is checked by reading
  (`session.rs`, `event = "meetings_ask"`). No tracing capture was added.
- Step 1: an empty question returns the question box's own empty-question
  error (`SendError::Empty`).
- Step 2: the fake daemon's ask hooks (`test.ask_error`, `test.ask_slow`,
  `test.ask_series`) run in grounded mode; the existing `test.*` branch
  only runs in desktop mode. The slow reply waits 1.2 s, so the stale
  reply lands between two harness phases. The grounded harness timeout
  goes from 25 s to 45 s for phases 18–31.
- Step 2: the provider shows in the same line as the count: "From N
  meetings · answered by ‹provider› · cloud".

## Evidence

- 1: 563ae2b
- 1: `timeout 900 nix develop -c cargo test --lib meetings_ask` → 6 passed
- 1: `timeout 900 nix develop -c cargo test --lib daemon::ask` → 5 passed
- 1: `timeout 900 nix develop -c cargo test --test daemon_flow a_slow_meetings_ask` → 1 passed
- 1: `timeout 1800 nix develop -c cargo test` → lib 731 passed, all integration suites ok
- 1: `timeout 900 nix develop -c cargo clippy --all-targets -- -D warnings` → clean
- 1 red: `askable admitting None (meeting_privacy != Some(true))` → meetings_ask_never_sends_local_only_or_undecided_meetings panicked: UNDECIDEDNOTES was sent
- 1 red: `ask.rs without untag on title, notes and lines` → meetings_ask_ranks_caps_untags_and_cites failed on the single </meetings_excerpts> assertion
- 1 red: `server.rs without "meetings.ask" in the slow list` → a_slow_meetings_ask_does_not_block_the_connection panicked: state.get waited behind the ask
- 2: 4dac318
- 2: `nix develop .#shell -c bash shell/tests/smoke.sh` → smoke ok (grounded ask: 14 checks, askFrom, chips, 5 payloads)
- 2: `nix develop .#shell -c bash shell/tests/lint.sh` → rc 0, 14 warnings, unchanged
- 2: `nix develop .#shell -c bash shell/tests/keys.sh` → keys ok
- 2 red: `smoke.sh with HEAD's Library.qml` → FAIL (grounded ask): askEnabled
- 1: e8cb5e6
- 1: `timeout 900 nix develop -c cargo test --lib -- meetings_ask a_cloud_ask an_ask_over image` → 20 passed
- 1: `timeout 1800 nix develop -c cargo test` after e8cb5e6 → lib 735 passed, all integration suites ok; clippy clean
- 1 red: `the interview guard bypassed (if false && interview)` → an_ask_over_interviews_passes_the_verdict_guard panicked: Ok "A strong candidate: hire [M1]."
- 3: 4d99464
- 3: `README.md` → the Ask across meetings paragraph after The Library

## Review triage

- codex r1: 8 findings
- codex r1 F1 [blocker] Cloud stays off for an idle Library ask (cloud() needs a live recording; bar shows Cloud only while recording) => fixed (plan draft: RemoteTurn kept for asks during a recording; reply carries provider and cloud, and the card names the provider; idle bar unchanged, as for the title job)
- codex r1 F2 a slow ask blocks later commands on the same connection => fixed (plan draft: meetings.ask in server.rs slow list; daemon_flow test on one connection)
- codex r1 F3 filtering after the SQL limits can hide every eligible result => fixed (plan draft: fetch 500, filter before ranking, lines per kept meeting; test with 60 newer out-of-scope meetings)
- codex r1 F4 the privacy test does not exercise undecided privacy => fixed (plan draft: candidate-mismatch fixture with its None precondition, unique markers, a positive control, red run admitting None)
- codex r1 F5 closing the Library can keep the answer or leave Ask disabled => fixed (plan draft: onVisibleChanged clears asking, askCard and bumps askSeq; close-during-ask test)
- codex r1 F6 ranking and budget order need an observable check => fixed (plan draft: score-order admission, newest-first labels, seven-plus meetings, a two-word line counted once)
- codex r1 F7 provider failure behaviour lacks checks => fixed (plan draft: no_model(local), ASK_TIMEOUT const, remote_turns back to 0)
- codex r1 F8 shell check stops before the line opens; Rust suite narrowed to --lib => fixed (plan draft: harness-grounded replay path waits for the opened line; full cargo test)
- codex-diff r1: 7 findings
- codex-diff r1 F1 [blocker] cross-meeting answers skip the interview assessment guard => fixed (e8cb5e6)
- codex-diff r1 F2 [blocker] the outer timeout drops the call, so OpenCode never aborts or deletes its session => fixed (e8cb5e6)
- codex-diff r1 F3 the remote-guard test used a loopback (local) provider, so it never exercised RemoteTurn => fixed (e8cb5e6: a_cloud_ask_holds_cloud_until_it_ends with ollama-cloud pointed at the stub)
- codex-diff r1 F4 the no-local-model test can be set up with a non-loopback Ollama; the deviation was wrong => fixed (e8cb5e6)
- codex-diff r1 F5 citation parsing scanned the whole rest of the answer for each [M => fixed (e8cb5e6: cited_looks_only_a_label_ahead)
- codex-diff r1 F6 the question was sent with no excerpts when no meeting fitted the budget => fixed (e8cb5e6)
- codex-diff r1 F7 the budget did not count the excerpt wrapper => fixed (e8cb5e6: the_budget_counts_the_wrapper_and_long_titles_are_cut)
