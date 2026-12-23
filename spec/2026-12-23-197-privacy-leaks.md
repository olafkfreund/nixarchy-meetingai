---
status: approved
issue: 197
intent: intent/2026-12-23-197-privacy-leaks.md
---

# Spec: text and audio go only where the user expects

Line numbers are for `7079f90`; `session.rs` is `src/daemon/session.rs`.

**Revised on 2026-12-23** after Codex reviewed the plan: S1, S4, S5 and S7 changed. S1 and
S7 now state a limit that the first version did not mention.

## Design

### S1. "No context" also covers the follow-ups (O1)

- `begin_send` stores the turn's `no_context` on `Inner`, next to `turn_from_agent`
  (`session.rs:696`, set at `:4453`). Every new turn overwrites it.
- `spawn_follow_ups` (`:4748`) passes it to `system_prompt` in place of the fixed
  `false`, and leaves the meeting notes out when it is set.
- The live transcript stays in both requests: the answer itself includes it today.
- A question about a quoted transcript line gets the meeting notes today even with "No
  context" (`:4509`). It now gets the quoted line and the transcript, without the notes.
- **Limit: the conversation so far is still sent**, with the question and with the
  follow-ups. An earlier answer that quoted the profile or the notes is part of it. "No
  context" means that nothing is added to the conversation; a new chat starts clean.

### S2. Dictation checks where the audio goes (O2)

- `dictate_stop` (`:8067`) refuses when local-only is on and `speech_leaves` (`:1415`)
  is true. That function already checks the address and the streaming address;
  `local_speech`, used today, checks only the engine's name.
- The error says that local-only is on and the speech engine is not on this machine.
- `speech_config` (`:3826`), used at the start of dictation, already checks the address.

### S3. Notes, recaps and titles wait for a loading local model (O3)

- `attempt_chain` (`recap.rs:579`) picks its client as `run_chain` (`session.rs:4630`)
  does: 300 seconds to the first byte for Ollama on this machine, 30 for the rest.
- The overall limits would otherwise cut that short: 120 seconds in `ask`
  (`recap.rs:562`) and 20 in `request_title` (`titling.rs:104`). Each grows by 300
  seconds when the chain contains Ollama on this machine, so a fallback that follows
  still has its normal time.
- Follow-ups keep their 25 seconds. A model that is still loading then gives no
  suggestions, and nothing moves to another provider.
- Asking across meetings (90 seconds) and question generation (120) get the longer
  first-byte limit but keep their overall limit, because someone is waiting.
- Recording, chat and Stop do not wait for this: the meeting is released
  (`session.rs:7214`) before its notes are requested. Notes of other meetings do
  wait, because they are written one at a time.

### S4. One place chooses the HTTP client, by address (O4)

- `src/core/network.rs` becomes the only place that builds clients. `meeting_client`
  and `build_meeting_client` move there from `recap.rs`, and the plain clients go.
- A caller passes the address it is about to contact. An address on this machine gets
  a client that never uses a proxy; any other gets one that honours proxy variables.
  **Neither follows redirects.**
- The choice depends on the address alone, not on `local_notes_provider` as today. An
  Ollama cloud model runs through the local server, and that hop is direct as well.
- Callers to change: chat, notes, asking (`session.rs:8923`), question generation
  (`:10121`), the provider test (`:9590`), model lists (`catalog/models.rs:287, 343`),
  OpenCode's local server (`opencode.rs:230, 384`) and the three speech requests
  (`transcription.rs:227, 344, 508`).
- The time limits of each caller stay, except for S3.
- Live speech over a websocket needs no change: that library uses no proxy and its
  async client follows no redirect.
- A redirect is a failed request. Chat and speech report its HTTP status. OpenCode's model
  list reports an unreadable answer, and the check of a single Ollama model keeps the
  model, as each does today for other failures.
- "This machine" means `localhost` and loopback addresses, as in `loopback_url`. The
  machine's own name or network address does not count.

### S5. Model text cannot load images (O5)

- One function in `Client.qml`, next to `stripCites`, puts an invisible zero-width
  space between `!` and `[`, and after a `<` that could start a tag. An image then
  shows as `!` and a link, and HTML shows as plain text. `<https://...>` and `<http://...>`
  are left alone: they are links, never tags.
- It does not look for code blocks. A rule that skips code could be fooled by
  mismatched backticks, and in code the space is invisible.
- It runs before `themedLinks` (`Overlay.qml:32`), so the app's own link colours stay.
- Used in all five places: `Library.qml:859` and `:1475`, `ItemsPanel.qml:94`,
  `NowCard.qml:111`, `Transcript.qml:313`. Every other `UiText` already sets a
  format, and none uses `AutoText` or `RichText`.
- `shell/tests/lint.sh` fails when a `MarkdownText` view does not use the function.
- The stored notes and the text in the notes editor stay as they are.

### S6. Secret folders are skipped (O6)

- `filter_entry` (`project.rs:215`) also refuses a folder below the project folder
  whose name matches `is_secret`. The project folder itself may have any name: the
  user chose it.
- Files indexed earlier are removed by the next scan. The scan already deletes every
  file it no longer meets; a test covers this case.

### S7. The repository's own ignore files count (O7)

- When the project folder is in a git repository (it or a folder above it holds
  `.git`), the scan uses `parents(true)` and `require_git(true)`. Outside one, both
  stay `false`, as today.
- `parents(true)` alone is not enough: with `require_git(false)` the `ignore` crate
  does not notice the repository root and would also apply `~/.gitignore`.
- `.ignore` files above the folder then count as well, also above the repository root. They
  win over `.gitignore`, as they do inside the folder today, so a `!name` rule in one can
  bring a file back. Someone has to write that rule on purpose.
- **Limit: a folder the user chose is indexed even if the repository ignores that folder
  itself**, for example a private `notes/` folder. Choosing it is the clearer wish, and
  refusing would leave its index empty without a reason the user can see. Rules that name
  files or folders inside it still count.

### S8. Two settings are checked (O8)

- `nix_settings::valid` (`nix_settings.rs:47`) adds `export_meetings` and
  `voice_commands` to its true-or-false list. `settings_set` (`session.rs:9257`)
  already calls it.
- A value in Nix goes through the same check, so an invalid one is skipped there.

## Alternatives rejected

- **Never fall back from a local model to the cloud (S3).** Decided by the owner: the
  fallback is existing behaviour and local-only blocks it.
- **Set `NO_PROXY` for the daemon (S4).** It depends on how the daemon is started, can be
  overridden, and does nothing about redirects.
- **Follow redirects to the same host (S4).** More code for a case not seen; chat has
  refused all redirects without a report.
- **Clean the text in the daemon (S5).** Notes are edited and exported as written, so the
  stored text must not change.
- **Remove images with a pattern for `![..](..)` (S5).** It misses reference images, titles
  and HTML, which is today's problem.
- **Always read parent ignore files (S7).** A `~/.gitignore` containing `*`, common with
  dotfiles, would empty the index.

## Risks

- **S3:** an Ollama server that accepts the connection and then hangs delays the
  fallback by up to 5 minutes instead of 30 seconds. One that is not running still
  fails at once.
- **S4:** a remote server that only works through a redirect stops working for speech
  and model lists. The error shows the HTTP status, and the README says to set the
  final address.
- **S4:** a server on this machine that was deliberately reached through a proxy is now
  contacted directly.
- **S5:** a link that a model writes as HTML shows as text. A font without the zero-width space would show a
  box, so a screenshot is checked.
- **S6, S7:** some files that are found today are no longer found. A repository that
  ignores `*` can leave the index empty; the profile shows 0 files.

## Verification

Each test is written first and must fail on today's code. O4 and O5 come first.

- O1: a session test asks with `no_context` and reads the question and the follow-up
  request at a stub provider: no profile text, document or notes, also when a line is quoted.
  A normal question still has them.
- O2: a session test starts dictation with a remote OpenAI-compatible engine, turns
  local-only on and stops: refused, and the stub gets no request. A loopback one works.
- O3: a stub Ollama that stays silent past a shortened first-byte limit still produces
  notes and a title, and the second provider gets no request.
- O4: a test starts a child process with `HTTP_PROXY` set to a stub proxy and sends each
  kind of request to a loopback stub: the proxy sees none. A stub that answers 307 to a
  second address: the second gets nothing. A remote address still goes to the proxy.
- O5: a headless shell test shows notes, an answer and a recap with images written
  inline, by reference, as HTML and behind mismatched backticks, all pointing at a local
  HTTP stub: no request arrives. Before the fix it must arrive, or the leak is not real
  and S5 goes back to the owner. Links written as
  `[text](address)` and `<https://...>` keep their address, and a screenshot is checked.
- O6: `secrets/prod.yaml` and `credentials/aws.json` are not indexed, and rows indexed
  earlier are gone after a scan.
- O7: a subfolder of a repository leaves out what the repository's `.gitignore` names,
  and earlier rows go. A `.gitignore` above the repository root has no effect,
  and a chosen folder that is itself ignored is still indexed.
- O8: `settings.set` refuses `on`, `1` and `True` for both keys, and the stored value
  stays.

Then the whole library suite, clippy and the shell tests.
