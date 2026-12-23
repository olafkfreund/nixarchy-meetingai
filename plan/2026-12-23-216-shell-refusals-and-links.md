---
status: approved
issue: 216
spec: spec/2026-12-23-216-shell-refusals-and-links.md
tiers:
  1: "standard — local logic in one file and two fields, with regression checks"
  2: "heavy — untrusted text decides what a click opens"
  3: "standard — three buttons use the existing dialog; existing checks must change too"
  4: "standard — order of Escape and a click area, with a check"
  5: "light — one argument, with an existing check"
  6: "standard — how values reach the daemon's service, with an evaluation check"
  7: "standard — the lint gate and about 14 cleaned warnings"
  8: "light — joins the pieces, runs checks and records them"
coders: # the owner asked for parallel work; each group works in its own worktree
  1: claude # group A (Client.qml): independent of 3 to 7
  2: claude # group A: after step 1, same worker, same files; heavy
  3: claude # group B (questions and preview): independent of 1, 2 and 5 to 7
  4: claude # group B: after step 3, same worker
  5: claude # group C (notification, Nix, lint): independent
  6: claude # group C: same worker, independent
  7: claude # group C: after step 5, same worker, shares Service.qml
reviewers:
  - claude (diff) # Codex is out of quota; a fresh agent with only the plan, the diff and the reviewer contract
files:
  - intent/2026-12-23-216-shell-refusals-and-links.md
  - spec/2026-12-23-216-shell-refusals-and-links.md
  - plan/2026-12-23-216-shell-refusals-and-links.md
  - shell/Client.qml
  - shell/Library.qml
  - shell/ItemsPanel.qml
  - shell/NowCard.qml
  - shell/Transcript.qml
  - shell/Overlay.qml
  - shell/Service.qml
  - shell/BarWidget.qml
  - shell/Confirm.qml
  - shell/CandidateTab.qml
  - shell/tests/lint.sh
  - shell/tests/smoke.sh
  - shell/tests/live-shots.sh
  - shell/tests/fake-daemon.py
  - shell/tests/harness-lines.qml
  - shell/tests/harness-library.qml
  - shell/tests/harness-delete-export.qml
  - shell/tests/harness-images.qml
  - shell/tests/harness-live.qml
  - shell/tests/harness-desktop.qml
  - nix/hm-module.nix
  - flake.nix # only the check hm-service-options
  - README.md
dependencies: []
---

# Plan: the overlay, the bar and the Library say what really happened

Eight small faults: links in answers open anything, refused changes look saved, buttons remove
text without asking, and a few things get lost without a word. Three workers fix them at the same
time. The manager joins their changes, runs step 8 and makes the commits. Each step starts with a
test that fails on today's code; keep its output for `## Evidence`. Find code by function name,
line numbers move.

Words used here: a **harness** is a test file in `shell/tests/` that runs the real shell code
without a desktop. The **fake daemon** (`fake-daemon.py`) answers it. `smoke.sh` runs the harnesses
and compares their results with lists of expected values.

Fixed decisions:

- A link in an answer opens only with `http://` or `https://`. Not `mailto:`, not `obsidian://`.
  A blocked link does nothing. Links on filed items stay as they are.
- After a refusal the stored value comes back. Refused text is added to the error line.
- The failure of an older question becomes an error line; it is never dropped.
- A question before the loss is enough: no undo, no stored copies.
- Values in `extraEnvironment` are passed on literally.
- No `qmldir` file in `shell/`. No change to the daemon, the protocol or the dependencies.

Not in this task: which question an error line belongs to; `<` and `&` in notifications;
the old provider's model after a refused provider choice; a message for a blocked link; the wording
of a question in the Candidate tab, which stays in its field next to the error; a number the daemon
pulls into its allowed range, which shows as typed until the page opens again. Each is rare or only
cosmetic, and none loses anything.

## Who does what

| Group | Steps | Files |
|---|---|---|
| A refusals and links | 1, 2 | `Client.qml`, `NowCard.qml`, `Transcript.qml`, `Library.qml` (`settingField` and `askAnswer` only), `ItemsPanel.qml`, `fake-daemon.py`, `harness-lines.qml` (after phase 85), `harness-delete-export.qml`, `harness-images.qml`, `lint.sh` (Python part only) |
| B questions and preview | 3, 4 | `Library.qml` (`resetPrompt` and the recipe buttons only), `Overlay.qml`, `harness-library.qml`, `harness-lines.qml` (phases 45 and 46), `harness-live.qml`, `live-shots.sh`, `README.md` |
| C notification, Nix, lint | 5, 6, 7 | `Service.qml`, `BarWidget.qml`, `Confirm.qml`, `CandidateTab.qml`, one comment in `Overlay.qml`, `harness-desktop.qml`, `hm-module.nix`, `flake.nix`, `lint.sh` (the `qmllint` call only) |

- The manager makes one worktree per group from the commit that approves this plan. #208 and #209
  change no file of this plan except the README, so the work does not wait for them; `main` is taken
  over before the last checks. Workers do not stage or commit.
- The shell checks have short time limits. Only one of them runs at a time on this machine.
- All groups add expected names to `smoke.sh`. Each adds its own new `for key in (...)` lines and
  does not touch the long existing lists.
- Group A gives the README sentence of step 2 to the manager, so only B edits the README.

## Done when

| Outcome | Proven by | When |
|---|---|---|
| O1 A link in an answer opens only when it is a web address | the images check of step 2 and the new lint rule | pre-merge |
| O2 After a refused change the stored value is back, with the error | the lines and delete-export checks of step 1 | pre-merge |
| O3 The failure of an earlier question leaves the newer one alone and is shown | the lines check of step 1 | pre-merge |
| O4 Reset, delete and restore ask first; Cancel changes nothing | the lines and library checks of step 3 | pre-merge |
| O5 Escape closes the preview first, it closes with the Library, and clicks stop there | the show-prompt check of step 4 | pre-merge |
| O6 The notifications appear for every title | the desktop check of step 5 | pre-merge |
| O7 The daemon gets every value as written | the flake check of step 6 | pre-merge |
| O8 CI fails on a new warning in the shell's code | `lint.sh` and its own wrong file, step 7 | pre-merge |

## Steps

1. **Refused changes and late failures** (`shell/Client.qml`, `shell/Library.qml`,
   `shell/ItemsPanel.qml`, `shell/tests/fake-daemon.py`, `shell/tests/harness-lines.qml`,
   `shell/tests/harness-delete-export.qml`, `shell/tests/smoke.sh`)
   - New `refreshSettings()`: sends `settings.get` and, when ok, passes the answer to
     `onEvent({ event: "settings", settings: ... })`, which also corrects the voice check's pause.
     `refresh()` calls it instead of its own `settings.get`.
   - New `refused(r, typed)`: returns false when `r.ok`. Otherwise it calls `failed(r)`, with
     `" Not saved: " + typed` added to the error when `typed` is not empty, and returns true.
   - `setSetting` without a callback: on a refusal `refused(r, "")`, then `refreshSettings()`.
     The branch with a callback stays as it is.
   - `updateItem`: remember `currentMeeting` before sending; on a refusal `refused(r, fields.text)`,
     then `refreshItems` for that meeting. `updateQuestion`: the same with `fields.note` and
     `refreshCand()`.
   - `Library.qml`, `settingField`: the stored value is `root.client.settings[key]`, or
     `srow.modelData.value` when that is undefined. When the field is finished and its value equals
     the stored one, do nothing. Otherwise call `setSetting(key, value, function(r) {...})`. On a
     refusal: `refused(r, <typed text>)`, then set the field's `text` to the stored value. When ok:
     `root.error = ""`.
   - `ItemsPanel.qml`, the item's `TextInput`: `objectName: "itemText"`, and
     `Keys.onReturnPressed: focus = false` with the same for `Keys.onEnterPressed`. Leaving the field
     then sends the text once, and the refreshed items are no longer held back.
   - `askReply(seq)`: on a failure, `answerFailed(message)` only when `root.askSeq === seq`,
     otherwise `addRow("error", "", message, false)`.
   - Fake daemon: refuse `audio_keep_hours` outside 1 to 168, `items.update` when the text holds
     `[refuse]` (the mark #207 uses), and `questions.update` when the note holds it.
   → verify by new phases in `harness-lines.qml` between 85 and the final dump, and by
   `harness-delete-export.qml` for the question, both checked by `smoke.sh`:
     - `setSetting("voice_commands", true)` without an enrolled voice (the fake daemon refuses that
       already): one phase later the setting is not true and an error shows;
     - on the settings page (find the fields by `accessibleName`), give the field of
       `audio_keep_hours` the focus, set its text to 500 and give the focus to the field of
       `capture_exclude_apps`. One phase later the first field shows 24 again and `error` is set.
       Then take the focus from the second field: one phase later `error` is still set. The daemon's
       log has `settings.set audio_keep_hours` once and `settings.set capture_exclude_apps` never;
     - with the Library closed and `overlay.itemsOpen` true, give an `itemText` the focus, set a text
       holding `[refuse]` and call `Keys.returnPressed(null)`: one phase later the old text is back,
       the last error line holds the typed text, and the log has `items.update` once;
     - with a waiting question in `now`, call `askReply(askSeq - 1)` with an error: `answering` and
       `awaitingStart` stay true, `now.error` stays empty, the last row is the error. Then
       `askReply(askSeq)` with an error: it is in `now.error`;
     - in `harness-delete-export.qml`, at the end of phase 6, `updateQuestion` for the first question
       of `cand` with a note holding `[refuse]`; at the start of phase 7, before the deletion, the
       old note is back and the Library's `error` holds the typed text.
     All five fail today.
   Deps: none
   Traps: `failed()` writes to the Library while it is open and to the transcript otherwise, so
   close the Library before the item check. When the daemon is not connected, `send` calls the
   callback at once and the refetch fails too; use its answer only when ok, or the error shows
   twice. While an item is being edited, `setItems` waits in `pendingItems`; keep that. Do not
   use `onAccepted` for Enter in the item: the field would send twice. Do not restore the settings
   field with `root.search()`: the rows are equal to the shown ones, so Qt rebuilds nothing and 500
   stays. Do not compare with `srow.modelData.value` alone: it is old after a successful save, so
   going from 24 to 48 and back would not be sent. The run
   stops after 60 seconds and one phase takes 0.5: add at most 8 phases. Put `const` or `let` in
   blocks; step 7 makes a `var` there an error.
   Skills: none

2. **Links in answers** (`shell/Client.qml`, `shell/NowCard.qml`, `shell/Transcript.qml`,
   `shell/Library.qml`, `shell/tests/lint.sh`, `shell/tests/harness-images.qml`,
   `shell/tests/smoke.sh`)
   - `Client.qml`, next to `openLink`: `openAnswerLink(url)` calls `openLink(url)` when
     `/^https?:\/\//i` matches the text, and otherwise does nothing.
   - `onLinkActivated` in `NowCard.qml` and `Transcript.qml` calls `root.daemon.openAnswerLink(link)`,
     in `Library.qml` (`askAnswer`) `root.client.openAnswerLink(link)`.
   - `lint.sh`, in the Python part: fail and name the file when `openUrlExternally` appears in any
     `shell/*.qml` other than `Client.qml`.
   → verify in this order:
     - write the lint rule first and run `lint.sh` on today's code: it names the three files. This
       is the failing run for `## Evidence`;
     - `harness-images.qml`: set the client's `opener` to a function that collects addresses. Find
       the text of the views `now`, `row` and `ask` as `record()` does, and emit `linkActivated` with
       `file:///etc/hostname`, `obsidian://new?name=x`, `mailto:a@example.com`, `//example.com/x` and
       `https://example.com/ok`. `smoke.sh` wants the last one, three times, and nothing else;
     - let `openAnswerLink` pass everything for one run: this check must fail. Then put it back.
   Deps: 1
   Traps: never emit these links while a view still calls `Qt.openUrlExternally`: it would try to
   open them for real. The view `ask` is on screen only from phase 12, `now` and `row` before phase
   7. The views `recap` and `notes` have no link handler; leave them.
   README sentence for the manager, in "Privacy and data" as a new bullet: "**Links in answers.** A
   link in an answer opens only when it is a web address (`http` or `https`). Links to files or
   other apps do nothing, because the text comes from a model."
   Skills: none

3. **Ask before text is removed** (`shell/Library.qml`, `shell/tests/harness-lines.qml`,
   `shell/tests/harness-library.qml`, `shell/tests/smoke.sh`, `README.md`)
   - `resetPrompt()`: keep `mode` and `kind` first, then
     `root.confirmRequested("Replace this prompt with the default text? Your text is removed.", "Reset", function() {...}, null)`
     around the clearing of `root.error` and the send.
   - `recipeDelete`: keep the recipe's id and stored name, then ask `Delete the recipe "<name>"?`
     with the button "Delete".
   - `recipesReset`: ask "Put back the shipped recipes? Your changes to them are replaced; your own
     recipes stay." with the button "Restore". Tooltip: "Put back the shipped recipes; your own stay,
     your changes to the shipped ones do not".
   - README, "Recipes": "**Restore defaults** asks first, then brings the built-in ones back. Your
     changes to those are replaced; your own recipes stay." In the settings list: "**Prompts:** every
     prompt per mode, editable, with a reset that asks first."
   → verify by the harnesses. `harness-lines.qml`, phases 45 and 46: after `recipeDelete`, `confirmOk`
   is there and `recipeItem0` is still "Follow-up email"; press `confirmCancel`, then `recipeDelete`
   again and `confirmOk`: it is deleted. The same for `recipesReset`. `smoke.sh` wants
   `recipe delete {"id": 1}` and `recipe reset {}` in the log exactly once each, because a delete by
   Cancel cannot be seen on screen within the same phase. `harness-library.qml`, first `promptReset`:
   `confirmOk` is there and `promptText` still holds the typed text; press `confirmCancel`. In a new
   step after it the typed text is still there; then `promptReset` and `confirmOk`. These fail today.
   Deps: none
   Traps: the present steps expect a result at once, so they must press `confirmOk` too: two
   `promptReset` presses in `harness-library.qml`, `recipeDelete` and `recipesReset` in
   `harness-lines.qml`. In the second `promptReset` step, press `confirmOk` before `promptKind`
   changes, or the late answer is no longer tested. Dialogs run the action after they close.
   In `harness-lines.qml` do not renumber phases; do several presses in one phase. The steps in
   `harness-library.qml` are a list, so one can be added.
   Skills: none

4. **The prompt preview** (`shell/Overlay.qml`, `shell/tests/harness-live.qml`,
   `shell/tests/live-shots.sh`)
   - `escapePressed()`, first branch: when `root.promptPreviewOpen && !root.compact`, set
     `promptPreviewOpen` to false.
   - `onLibraryChanged`: when the Library closes, set `promptPreviewOpen` to false.
   - `promptPreviewDialog`: a `MouseArea { objectName: "promptPreviewShield"; anchors.fill: parent }`
     as its first child, below the text and the Close button.
   → verify by scenario `show-prompt`: in the last timer, before `Qt.quit()`, press Escape twice and
   log `SHOW_PROMPT_ESC {...}`. After the first: preview closed, Library open. After the second:
   Library closed. Then open the Library and the preview again and set `library` to false: preview
   closed. Also log that the shield is there and covers the dialog. `live-shots.sh` checks all of it.
   Fails today.
   Deps: 3
   Traps: do it in the last timer, not earlier: the screenshot needs the open dialog. `live-shots.sh`
   has a list of accepted line prefixes (`SHOW_PROMPT |...`); add `SHOW_PROMPT_ESC `. The compact view hides the
   dialog, so without the `compact` condition one Escape there would seem to do nothing.
   Skills: none

5. **Notifications with any title** (`shell/Service.qml`, `shell/tests/harness-desktop.qml`,
   `shell/tests/smoke.sh`)
   - `offer()`: `command.push("--", "nixarchy-meetingai", body);`.
   → verify by changing the title "Planning" in phase 57 of `harness-desktop.qml` to "- Planning".
   In the `expect` list of `smoke.sh`, put `"--"` before `"nixarchy-meetingai"` in the row with
   `keep=Keep recording` and in both rows with `keep_together=Keep as one`, and use the new title in
   the last one. Fails today.
   Deps: none
   Traps: the other notifications do not go through `offer()`, so their rows stay as they are.
   Skills: none

6. **extraEnvironment as written** (`nix/hm-module.nix`, `flake.nix`)
   - Only the `extraEnvironment` line of `daemonEnv`:
     `lib.mapAttrsToList (n: v: lib.replaceStrings [ "%" ] [ "%%" ] (builtins.toJSON "${n}=${v}")) cfg.extraEnvironment`
   → verify by `hm-service-options`: add `extraEnvironment.SPACED = "a b%20c\"d";` to `full` and
   require `''"SPACED=a b%%20c\"d"''` in `fullDaemon.Environment`; `FOO` becomes `''"FOO=bar"''`.
   Fails today. Build only this check:
   `nix build .#checks.x86_64-linux.hm-service-options`.
   Deps: none
   Traps: between `''` quotes Nix keeps the backslash as it is. `daemonEnv` is also used for
   `X-Restart-Triggers`, which needs only a text. Do not edit the option's description: the README
   would have to be generated again.
   Skills: nix-language

7. **The lint check fails on warnings** (`shell/tests/lint.sh`, `shell/BarWidget.qml`,
   `shell/Service.qml`, `shell/Confirm.qml`, `shell/CandidateTab.qml`, `shell/Overlay.qml`)
   - Put the `qmllint` call with its `-I` options in a function `lint`. Files without a first line
     `pragma Singleton` go through one call with `--max-warnings 0`. The two others, `BarState.qml`
     and `CallOffer.qml`, go one by one with `--max-warnings 1`, with a comment that says why (see
     the spec's S8: a warning without a line number, and no `qmldir` in `shell/`).
   - Before that, a small wrong file in the temporary directory,
     `import QtQuick; Item { width: notDefinedAnywhere }`: `lint --max-warnings 0` must refuse it, or
     the script fails.
   - Clean today's warnings: `root.calls` instead of `calls` in the nested parts of
     `BarWidget.qml` and at `calls.reloadNow()` in `Service.qml`; `const` for the three `var` in the
     key handler of `Confirm.qml` and for `var m` in `CandidateTab.qml`; at the end of the line
     `Connections { target: win.screen; ...` in `Overlay.qml`, the comment
     `// qmllint disable incompatible-type`.
   → verify by `lint.sh`: the wrong file passes today, so the new self-check fails before
   `--max-warnings` is added. Afterwards rc 0. Then `call-state.sh` and `smoke.sh`: rc 0.
   Deps: 5
   Traps: the list above is from main before #207, so take it again first. Do not switch off a whole
   category. `root` must be the file's own root where `root.calls` is written. If one of the two
   single files gives more than one warning, stop and tell the manager; do not raise the number.
   Skills: none

8. **Join and check** (manager, the task's worktree)
   - Join A, then B, then C. Run `lint.sh` on the joined code and clean what A and B brought in.
   - Add the README sentence of step 2.
   - Run the commands under Tests, fill in Evidence, then the diff review.
   → verify by the commands under Tests.
   Deps: 1, 2, 3, 4, 5, 6, 7
   Traps: no artificial load on p620; quickshell only through the scripts in `shell/tests/`. The
   repository is public: no real names or meeting content in tests, commits or screenshots.
   Skills: none

## Post-merge

1. The owner updates the flake, switches and restarts the shell. The daemon restarts once if
   `extraEnvironment` is set.
2. The owner opens **Show prompt** and presses `Escape`, and clicks a web link in an answer.
3. The pull request text says that `%` and quotes in `extraEnvironment` are now passed on literally.

## Tests

- `nix develop .#shell --command bash shell/tests/lint.sh`: rc 0.
- The same with `smoke.sh`, `call-state.sh` and `keys.sh`: rc 0.
- The same with `SCENARIO=show-prompt SCALE=100` and `SCALE=150` for `live-shots.sh`: rc 0.
- `nix build .#checks.x86_64-linux.hm-service-options .#checks.x86_64-linux.docs-match`: builds.
- CI runs the whole shell suite and the Rust suite. No Rust file changes.

## Rollback

Revert the merge commit. Nothing stored changes.

## Deviations

- The branch holds #208, #209, #211, #57, #213, #212 and #214, which are merged before it, so that
  all are tested together.
- One commit per group (steps 1 and 2, 3 and 4, 5 to 7). A rollback of one step therefore reverts its
  neighbours too.
- Step 1: the test client moves to a meeting that has items first; five new phases in the lines
  harness. `smoke.sh` got new names in existing lists as well as new lines.
- Step 3: the question before "Restore defaults" also says that unsaved text in the editor is removed
  (a8851a8); a check agent found that it did not.
- Step 7: the list of warnings in the plan was not complete. `qmllint` also counts warnings that it
  does not print: 35 `var` declarations in blocks, which are now `const` or `let`, and one property
  named `state`, which has a comment that allows it. `shell/Select.qml` changed for this and is not
  in `files:`. When the lint refuses a file, it prints the reasons as JSON.

## Evidence

- 1: d05d299
- 1 red: `lines and delete-export harness, old shell code` → "FAIL (lines): refusedSettingBack: want True, got False" and 6 more; "refusedNoteBack: False"
- 2: d05d299
- 2 red: `shell/tests/lint.sh, before the link change` → "FAIL (lint): openUrlExternally outside Client.qml: Library.qml, NowCard.qml, Transcript.qml"
- 2 red: `images harness, openAnswerLink passing everything` → file, obsidian and mailto links were opened
- 3: 96b30d5, a8851a8
- 3 red: `library and lines harness, old shell code` → "FAIL (library): resetAsks: want True, got False", "FAIL (lines): recipeDeleteAsks: want True, got False"
- 4: 96b30d5
- 4 red: `live-shots.sh SCENARIO=show-prompt, old shell code` → "FAIL (show-prompt): Escape or shield"
- 5: a90660c
- 5 red: `desktop harness, old shell code` → the notify-send calls had no "--"
- 6: a90660c
- 6 red: `nix build .#checks.x86_64-linux.hm-service-options, old module` → "service options not applied"
- 7: a90660c
- 7 red: `lint.sh without --max-warnings` → "FAIL (lint): a file with a warning passed"
- 8: a8851a8
- 8: `nix build hm-service-options and docs-match` → both build
- 8: `smoke.sh, call-state.sh, keys.sh and live-shots.sh show-prompt at 100 and 150 percent, on a8851a8` → all exit 0
- 8: `lint.sh, smoke.sh, call-state.sh, keys.sh, live-shots.sh at 100 percent and both nix builds on c88cb6a, with #57 and #211 to #214` → all exit 0; the shell and nix files are the same in bb7e738
- 8: `the full Rust suite on ae5e082, the same Rust code as bb7e738` → library 1134 passed, 0 failed, 6 ignored; every other part exit 0
- O1: `smoke.sh (images); lint.sh` → passed
- O2: `smoke.sh (lines, delete-export)` → passed
- O3: `smoke.sh (lines)` → passed
- O4: `smoke.sh (lines, library)` → passed
- O5: `live-shots.sh, SCENARIO=show-prompt` → passed at 100 and 150 percent
- O6: `smoke.sh (desktop)` → passed
- O7: `nix build .#checks.x86_64-linux.hm-service-options` → builds
- O8: `lint.sh` → passed; a file with a warning is refused

Not proven here: a refusal by the real daemon, a real key press or mouse click, a real notification,
and systemd reading a quoted value on a running unit.

## Review triage

- codex-diff r1: not obtained (Codex is out of quota; the owner said to continue without it)
- Check agents, groups A and C: 0 findings
- Check agent, group B: 2 findings: existing test lines were edited, no conflict came of it; the question before "Restore defaults", fixed (a8851a8)
- claude-diff r1: 6 findings, none blocking
- claude-diff r1 F1 an evidence note may be sent twice after Enter => deferred: #223
- claude-diff r1 F2 a settings field left before the reply can send the same value twice => rejected: the value is the same, and at most an error shows twice
- claude-diff r1 F3 the mouse wheel can still scroll the page under the preview => rejected: O5 is about clicks, and scrolling changes nothing
- claude-diff r1 F4 the lint rule does not refuse a link handler that calls openLink directly => rejected: no view does this
- claude-diff r1 F5 shell/Select.qml is not in files: => rejected: already recorded under Deviations
- claude-diff r1 F6 any refusal ends the answering state of another question => deferred: #223
