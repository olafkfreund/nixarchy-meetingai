---
status: approved
issue: 197
spec: spec/2026-12-23-197-privacy-leaks.md
tiers:
  1: "heavy — decides which path private text and audio take"
  2: "heavy — decides whether a transcript moves to a cloud provider"
  3: "heavy — decides whether excluded text is sent"
  4: "heavy — decides whether dictation audio leaves the machine"
  5: "heavy — untrusted text that can cause network requests"
  6: "heavy — keeps secrets out of the index"
  7: "light — two names in an existing list, with a test"
  8: "light — README text"
reviewers:
  - codex       # agent-team plan review of this draft
  - codex-diff  # agent-team diff review by a fresh run, given only this plan, git diff and the reviewer contract
files:
  - intent/2026-12-23-197-privacy-leaks.md
  - spec/2026-12-23-197-privacy-leaks.md
  - plan/2026-12-23-197-privacy-leaks.md
  - src/core/network.rs
  - src/core/project.rs
  - src/ai/recap.rs
  - src/ai/titling.rs
  - src/ai/chat/engine.rs
  - src/ai/chat/opencode.rs
  - src/ai/catalog/models.rs
  - src/speech/stt/transcription.rs
  - src/daemon/session.rs
  - src/daemon/nix_settings.rs
  - tests/provider_flow.rs        # calls the client function that gets an address
  - tests/network_resilience.rs   # the same
  - shell/Client.qml
  - shell/Library.qml
  - shell/ItemsPanel.qml
  - shell/NowCard.qml
  - shell/Transcript.qml
  - shell/tests/harness-images.qml   # new
  - shell/tests/fake-daemon.py
  - shell/tests/smoke.sh
  - shell/tests/lint.sh
  - README.md
dependencies: []
---

# Plan: text and audio go only where the user expects (#197)

Eight fixes from a code review. Line numbers are for `7079f90`; `session.rs` is
`src/daemon/session.rs`. The manager does all steps in one session: most of them change
`session.rs` or build on step 1.

## Done when

| Outcome | Proven by | When |
|---|---|---|
| O1 After "No context", no profile, documents or notes are added to the question or the follow-up request | step 3 tests | pre-merge |
| O2 With local-only on, dictation audio goes only to an engine on this machine | step 4 tests | pre-merge |
| O3 A local Ollama model that starts slowly still writes notes, recap and title, with no other provider | step 2 tests | pre-merge |
| O4 No proxy for a server on this machine, and no redirect passes the content on | step 1 tests | pre-merge |
| O5 Notes, answers and recaps never load a network image; links still work | step 5 shell test | pre-merge |
| O6 Files in secret-named folders are not indexed, and earlier rows go | step 6 tests | pre-merge |
| O7 Files the repository ignores inside the project folder are not indexed, and earlier rows go | step 6 tests | pre-merge |
| O8 Both settings accept only `true` or `false` | step 7 test | pre-merge |

## Rules for every step

- Write the test first, run it on the old code, and note the failure as `- <n> red:` in Evidence. Step 8 is text and has none.
- A check counts only when its output shows that the named tests ran (not "0 passed").
- `<test>` below means `RUST_TEST_THREADS=8 nix develop --command cargo test --lib <name>`.
- Before each commit: the whole library suite and clippy. Run the test binary in parts
  (`daemon::session` in two halves, the rest apart): together it can pass two minutes.
- The repository is public: invented names and text only. No artificial load on p620.
- Local-only never becomes weaker: no test that expects a refusal may be loosened.

## Steps

1. **One place chooses the HTTP client, by address (O4).**
   - `network.rs`: move `loopback_url` here from `session.rs`. Build every client here, with `redirect(Policy::none())`. A loopback address gets a client with `no_proxy()`; any other keeps the proxy variables. Keep each client in a `OnceLock`, one per (loopback, limits) pair: chat 180/30 s, loading 600/300 s, speech 120/30 s.
   - `chat_client`, `loading_chat_client` and `speech_client` take the address. `engine::http_client` (`engine.rs:67`) and `loading_http_client` (`:62`) pass it on.
   - Remove `meeting_client`, `meeting_loading_client` and `build_meeting_client` (`recap.rs:633-663`). For chat the address is `config.endpoint()`; a provider without one (a command-line provider) uses no HTTP, so any client will do.
   - Callers: `recap.rs:593`, `session.rs:4631`, `:8923`, `:9590`, `:10121`, `models.rs:287` and `:343`, `opencode.rs:230` and `:384`, `transcription.rs:227`, `:344`, `:508`, the two files in `tests/`, and the unit tests at `network.rs:113`, `engine.rs:636` and `:848` and `session.rs:15110`.
   - Test helper for the proxy: the test starts its own binary again for one ignored test, with `HTTP_PROXY`, `HTTPS_PROXY` and `ALL_PROXY` set to a stub and every lowercase form and `NO_PROXY` removed, because the clients are built once per process.
   → verify by `<test> proxy` and `<test> redirect`. With the proxy set, a notes request, a question, an ask, a model list, an OpenCode call and each of the three speech requests reach a loopback stub and the proxy sees none; a plain `http://` remote address does reach the proxy. A 307 to a second stub sends nothing to the second stub, for every caller; chat and speech report the status. OpenCode's model list may report an unreadable answer, and the Ollama model check (`models.rs:350`) keeps the model, as today.
   Deps: none
   Traps: write the proxy test before the change, as it also shows whether the leak is real. Notes and chat are protected already, so the red must come from question generation, asking, speech or OpenCode. The chain filter at `session.rs:3653` keeps using `local_notes_provider`. `ollama` with a `:cloud` model is contacted at a loopback address, but `local_notes_provider` must still call it remote. Do not touch that function.
   Skills: none

2. **Notes, recaps and titles wait for a loading local model (O3).**
   - `attempt_chain` (`recap.rs:579`): use the loading client when `loopback_ollama(config)` (`session.rs`, make it `pub(crate)`), as `run_chain` does (`session.rs:4630`).
   - One helper `chain_limit(base, chain)`: `base`, plus 300 s when any provider in the chain is `loopback_ollama`. Use it in `ask` (`recap.rs:562`, base 120) and `request_title` (`titling.rs:104`, base 20). Follow-ups stay at 25 s (`session.rs:4804`).
   - `ask_once` (`:8923`) and `questions_generate` (`:10121`) use the same client choice and keep their overall limits.
   → verify by `<test> slow_local_model`: an Ollama stub that stays silent for 31 s still gives notes, a saved recap and a title, and the second provider in the chain gets no request. `<test> chain_limit`: a table with and without Ollama, and with an Ollama cloud model (no extra time).
   Deps: 1
   Traps: the test really waits 31 s; no test seam for the limits. Notes run one at a time under `self.notes`; nothing new may hold `inner` while waiting.
   Skills: none

3. **"No context" also covers the follow-ups (O1).**
   - `session.rs:696`: add `turn_no_context: bool` next to `turn_from_agent`, `false` at `:2054`, set in `begin_send` at `:4453`.
   - `spawn_follow_ups` (`:4748`): pass it to `system_prompt`, and use empty notes in place of `cite_window` when it is set. The transcript stays.
   - `begin_send` (`:4509`): with `no_context` and a quoted line, drop the notes and the sources labelled `N` that `cite_window` returns; keep the quoted line as `[1]`.
   → verify by `<test> follow_ups` and `<test> no_context`: a "No context" question about a quoted line sends the line but no notes; after a question with `no_context`, the follow-up request at the stub has no profile text, document or meeting notes; after a normal question it has all three; a normal question after a "No context" one has them again.
   Deps: none
   Traps: the test must go through `begin_send`, not call `spawn_follow_ups` alone. Automatic answers get no follow-ups. The conversation so far is still sent, by decision in the spec: seed the private text in the profile, document and notes, not in an earlier answer.
   Skills: none

4. **Dictation checks where the audio goes (O2).**
   - `dictate_stop` (`session.rs:8067`): refuse when local-only is on and `speech_leaves(&dictation.speech)`. New text: "Local-only is on and your speech engine is not on this machine, so the dictation was not sent."
   - Test at `:14534`: expect the new text.
   → verify by `<test> dictation`: a remote OpenAI-compatible engine and a remote custom engine are refused with exactly the new text. A custom engine whose batch address is a loopback stub and whose `stream_url` is remote is refused and the stub counts 0 requests (1 on the old code). A loopback engine is sent its audio: the stub counts 1.
   Deps: none
   Traps: use `https://speech.invalid` for remote addresses: plain `http` is allowed only for loopback (`providers.rs:78`). Keep the stricter check at the start of dictation (`session.rs:3860`).
   Skills: none

5. **Model text cannot load images (O5).**
   - `Client.qml`, next to `stripCites` (`:355`): `function safeMarkdown(text)` returns the text with U+200B put between `!` and `[`, and after a `<` that is followed by a letter, `/`, `!` or `?`, unless `http://` or `https://` follows.
   - Use it before `themedLinks` or `capHeadings` in `Library.qml:859` and `:1475`, `ItemsPanel.qml:94`, `NowCard.qml:111` and `Transcript.qml:313`.
   - `lint.sh`: fail when an element with `Text.MarkdownText` does not call `safeMarkdown`.
   - `harness-images.qml` with a `fake-daemon.py --images <port>` mode, started from `smoke.sh`: show notes, a Library answer, the last-time recap, the current answer and an expanded earlier answer. Each holds an inline image, one with a title, a reference image, an `<img>` tag and one behind mismatched backticks, with a different path per view. A local HTTP stub logs the paths. A bare `Text` in the harness, with `textFormat: Text.MarkdownText` set, loads `/control`. The harness also reports that each view showed its text, and the address of the link under each `[text](address)` and `<https://...>`.
   → verify by `bash shell/tests/smoke.sh` and `bash shell/tests/lint.sh` in `nix develop .#shell`: the log holds `/control` and nothing else, every view showed its text, and both link forms keep their exact address after `themedLinks`. On the old code the log also holds the views' paths. Look at a screenshot: no box where the invisible character is.
   Deps: none
   Traps: run it first. If `/control` arrives but no view's path does on the old code, the leak is not real: stop and ask the owner. Start quickshell only through `headless.sh`. The notes editor and the stored notes must not contain the character.
   Skills: none

6. **Secret folders and the repository's ignore files (O6, O7).**
   - `project.rs:215` `filter_entry`: a folder below the root is refused when it is in `SKIP_DIRS` or `is_secret(&name)`.
   - `project.rs:212-213`: `let in_repo = folder.ancestors().any(|p| p.join(".git").exists());`, then `.parents(in_repo)` and `.require_git(in_repo)`.
   → verify by `<test> project`: `secrets/prod.yaml` and `credentials/aws.json` are not indexed; a project folder that is itself called `secrets` still is; a subfolder of a repository leaves out what the repository's `.gitignore` names; a `.gitignore` with `*` above the repository root changes nothing; outside a repository, one above the folder changes nothing and one inside still works; a chosen folder that the repository ignores is still indexed, by decision in the spec, but a rule naming a file in it still counts. Rows indexed before are gone after a scan, for both rules.
   Deps: none
   Traps: with `require_git(false)` the `ignore` crate does not see the repository root and goes on to `~/.gitignore`. `.git` can be a file (a worktree), so use `exists`. Tests run in a temporary folder that must not itself be in a repository. Stored folders are already absolute and resolved (`profiles.rs:148`).
   Skills: none

7. **Two settings are checked (O8).**
   - `nix_settings.rs:47`: add `export_meetings` and `voice_commands` to the true-or-false list, and to its table test.
   → verify by `<test> settings`: the table test, and a test in `session.rs` that stores a value, sends `on`, `1`, `True` and empty through `settings.set`, and reads the stored value back unchanged, for both keys.
   Deps: none
   Traps: turning `voice_commands` on also needs an enrolled voice (`session.rs:9275`); test its refusals with invalid text only.
   Skills: none

8. **README (O3, O4, O6, O7).**
   - `README.md:496`: folders with secret-looking names, and `.gitignore` files up to the repository root, are left out.
   - `README.md:884`: servers at `localhost` or a loopback address never use the proxy; a server that redirects needs its final address in the settings.
   - Where local models are described: notes wait up to 5 minutes for a model that is loading before another provider is tried; Local-only prevents the fallback.
   → verify by reading it against the code.
   Deps: 1, 2, 6
   Traps: none
   Skills: none

## Post-merge

1. Nothing is required for an outcome. After the owner's flake update and Home Manager switch, a real meeting with a cold local model is a useful extra check.

## Tests

- After each step: its own tests, the library suite and clippy.
- Before the PR: `RUST_TEST_THREADS=8 nix develop --command cargo test --workspace --no-fail-fast`,
  `nix develop --command cargo clippy --workspace --all-targets -- -D warnings`,
  `nix develop --command cargo fmt --all -- --check`, `nix flake check --no-build`, and
  `bash shell/tests/lint.sh` and `bash shell/tests/smoke.sh` in `nix develop .#shell`. All pass.
- CI runs the whole shell suite.

## Rollback

Revert the merge. There is no schema change. Files left out of a project index come back with the next scan.

## Deviations

- Step 1: the unit tests at `engine.rs:848` and `session.rs:15110` use a small `client_for(config)` helper, as the app's callers do.
- Step 2: `client_for` also picks the longer limit, so chat, notes, asking and question generation share one choice.
- Steps 2, 3, 4 and 7 are one commit: their tests share `session.rs`. The test stub there now sends `Connection: close`; without it a follow-up sent right after an answer could reuse the closed connection.
- Step 5: the harness puts the text into the real views itself, so `fake-daemon.py` needs no new mode. In `Transcript.qml` the folded text is cleaned too: on Show it is drawn as Markdown for a moment and loaded images. On the old code the first screen froze while its images failed to load, so the Library views were checked on their own there.
- Step 5: `safeMarkdown` runs after `capHeadings` and after the folded text is stripped, not before: removing `**` or a backtick could join `!` and `[` again.
- Step 8: the proxy text is under the providers, not at line 884, which is generated from the Nix module.

## Evidence

- 1 red: `cargo test --lib -- prox redirect` → 6 failed: through the proxy variables, question generation, ask, the model list, OpenCode and speech did not reach the loopback server directly (0 of 2, 0 of 1, 0 of 1 and 0 of 3 requests), and a redirected question and speech request were sent on
- 1: `cargo test --lib -- prox redirect` → 10 passed; the whole library suite (970), the integration tests and clippy pass
- 2 red: `cargo test --lib slow_local_model` → 2 failed: the recap went to the second provider ("text left the machine") and the title was not written
- 2: `cargo test --lib -- slow_local_model chain_limit` → 4 passed, after a real wait of 31 s
- 3 red: `cargo test --lib no_context_` → 2 failed: "PRIVATE-ROLE was sent" in the follow-up request, "PRIVATE-NOTES was sent" with a quoted line
- 3: `cargo test --lib -- no_context_ follow_ups` → 8 passed, 12 times in a row
- 4 red: `cargo test --lib dictation` → 2 failed: with local-only on, the audio was sent on to a remote engine
- 4: `cargo test --lib dictation` → 3 passed
- 5 red: `harness-images.qml on the old shell code` → the stub was asked for /now, /recap, /ask and /notes images (inline, titled, reference, behind backticks), and the first screen froze
- 5: `bash shell/tests/smoke.sh` → exit 0, "images: five views load nothing and keep their links", and the control image was requested; screenshots show no stray character
- 5: `bash shell/tests/lint.sh` → exit 0; with the old ItemsPanel, NowCard and Transcript it fails and names them
- 5 red: `harness-images.qml with formatting between "!" and "["` → images loaded from the notes heading and the folded answer; fixed by calling safeMarkdown last
- 6 red: `cargo test --lib core::project` → 3 failed: secret folders and files that the repository ignores were indexed
- 6: `cargo test --lib core::project` → all passed
- 7 red: `cargo test --lib on_off_settings` → 1 failed: `on` was accepted
- 7: `cargo test --lib on_off_settings` → 1 passed; with steps 1 to 4 and 6, the whole library suite (981), the integration tests and clippy pass
- 8: README.md
- O1: `cargo test --lib no_context_` → 3 passed
- O2: `cargo test --lib dictation` → 3 passed
- O3: `cargo test --lib slow_local_model` → 3 passed (recap, title, rolling notes), none sent to the second provider
- O4: `cargo test --lib -- prox redirect` → 10 passed
- O5: `bash shell/tests/smoke.sh` → exit 0, "images: five views load nothing and keep their links"
- O6: `cargo test --lib secret_folders` → 1 passed
- O7: `cargo test --lib repository` → 2 passed
- O8: `cargo test --lib on_off_settings` → 1 passed

## Review triage

- codex r1: 7 findings
- codex r1 F1 [blocker] O7: a chosen folder that the repository ignores is still indexed, and a parent `.ignore` can bring a file back => fixed (spec/2026-12-23-197-privacy-leaks.md)
- codex r1 F2 [blocker] O1: earlier answers are still in the history, and a quoted line brings the notes back => fixed (spec/2026-12-23-197-privacy-leaks.md)
- codex r1 F3 O5: the link test can pass while links written in another form break => fixed (plan/2026-12-23-197-privacy-leaks.md)
- codex r1 F4 O4: not every caller reports the status of a redirect, and lowercase proxy variables were not cleared => fixed (plan/2026-12-23-197-privacy-leaks.md)
- codex r1 F5 O2: the test address could not show that nothing was sent => fixed (plan/2026-12-23-197-privacy-leaks.md)
- codex r1 F6 unit-test callers, the saved recap and the stored setting were missing from the checks => fixed (plan/2026-12-23-197-privacy-leaks.md)
- codex r1 F7 the post-merge step should name a NixOS rebuild => rejected: the app is installed by its Home Manager module
- codex-diff r1: 5 findings
- codex-diff r1 F1 [blocker] removing formatting after safeMarkdown can create an image again => fixed (shell/Transcript.qml)
- codex-diff r1 F2 the README does not say that a parent `.ignore` above the repository counts and can bring a file back => fixed (README.md)
- codex-diff r1 F3 no redirect test for notes, the model list and OpenCode, and no proxy test for notes => fixed (src/daemon/session.rs)
- codex-diff r1 F4 no slow-model test for the rolling notes => fixed (src/daemon/session.rs)
- codex-diff r1 F5 recorded test commands with two filters do not run as written => fixed (plan/2026-12-23-197-privacy-leaks.md)
