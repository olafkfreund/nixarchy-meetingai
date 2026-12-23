---
status: approved
issue: 207
tiers:
  1: "standard — editor state with regression checks in the Library harness"
  2: "standard — request order and a save guard, with regression checks"
  3: "standard — start errors in the bar and a key binding, with checks"
  4: "light — runs checks and records them"
coders: # the owner asked for a parallel workflow; each group works in its own worktree
  1: claude # independent of step 3; same worker as step 2, which shares its file
  2: claude # after step 1, same worker
  3: claude # independent
reviewers:
  - codex (plan) # agent-team is on and the plan has standard steps
  - codex (diff) # another provider than the implementer
files:
  - plan/2026-12-23-207-library-text-kept.md
  - shell/Library.qml
  - shell/BarWidget.qml
  - shell/Service.qml
  - nix/hm-module.nix
  - flake.nix # the check of the generated key bindings
  - README.md # only if it describes the start key's command
  - shell/tests/harness-library.qml
  - shell/tests/harness-bar.qml
  - shell/tests/fake-daemon.py
  - shell/tests/smoke.sh
dependencies: []
---

# Plan: the Library keeps typed text, and a refused start is shown

## Why

- **Text disappears.** When meeting notes are ready or a provider changes, the Library loads
  everything again, also the profile and prompt that are being edited. Unsaved text is
  replaced. A finished project index does the same to the profile fields.
- **Text lands in the wrong prompt.** After a switch to another prompt the old text stays in
  the editor until the new one arrives. Save already uses the new prompt's name.
- **A refusal is hidden.** Renaming a profile to an existing name selects that other profile
  at once and drops the daemon's error. A failed profile save is dropped too.
- **A refused start is hidden.** From the bar menu the error goes into a transcript that is
  not open. The key calls the command line tool, whose answer nobody sees.

## Proposed outcome

- **O1.** Unsaved text in a profile or prompt stays when the Library refreshes in the background.
- **O2.** Save never stores one prompt's text under another prompt.
- **O3.** A refused rename or a failed save shows its error, and the editor stays on the same profile with its text.
- **O4.** A refused start from the bar menu or the key gives a notification with the reason; when consent is missing, the overlay opens too.

## Design

- The Library remembers what it last loaded into each field and for which profile or prompt.
  A field whose text differs from that is unsaved. A refresh of the same profile or prompt
  leaves unsaved fields alone and updates the others.
- Choosing another profile, mode or prompt still replaces the text, as today.
- The bar menu and the key show a refused start as a notification. When consent is missing
  the overlay opens too, because recording is allowed from there. The overlay alone does not
  say why: its consent question belongs to its own connection. The key goes through the shell,
  as the pause key does.

Rejected: a question before unsaved text is replaced by the user's own choice (a new feature);
stopping background refreshes while the Library is open (lists would be stale); a notification
from the command line tool (scripts use it too).

Accepted limits: the start key no longer works when the shell is not running, like the pause
key. If another program changes a profile that has unsaved text here, the unsaved text wins
when it is saved.

Risk: the start key's command changes in the generated bindings, so it works only after the
owner has switched.

## Done when

| Outcome | Proven by | When |
|---|---|---|
| O1 Unsaved text in a profile or prompt stays when the Library refreshes in the background | harness-library checks of steps 1 and 2 | pre-merge |
| O2 Save never stores one prompt's text under another prompt | harness-library checks of step 2 | pre-merge |
| O3 A refused rename or a failed save shows its error, and the editor stays on the same profile with its text | harness-library checks of step 1 | pre-merge |
| O4 A refused start from the bar menu or the key gives a notification with the reason, and opens the overlay when consent is missing | harness-bar checks of step 3 and the flake check of the bindings | pre-merge |

## Steps

Two workers run at the same time, each in its own worktree: steps 1 and 2, and step 3. The
manager joins their changes, runs step 4 and makes the commits. Every check first
runs against the old behaviour and must fail there.

1. `shell/Library.qml`, profiles: keep the name, about text and brief that were last loaded.
   `onCurChanged` for the same profile replaces only fields without unsaved text; for another
   profile it replaces all. `saveProfile` and the Rename button get a callback: on success
   take over the saved values and reload; after a rename also move the remembered profile name
   and `watchLoadedFor` to the new name, so unsaved text and watch rules stay; on failure set
   `root.error` and change nothing else. The two context settings are sent only after a
   successful save. → verify by `smoke.sh` with new checks in `harness-library.qml`: type,
   send `notes.updated` and `profiles.indexed`, text is still there; an untouched field does
   update; rename to an existing name; a
   successful rename with unsaved text and an unsaved watch rule; a failed save.
   Deps: none
   Traps: `cur` is found by name and falls back to the selected profile, so after a rename
   `selName` must change before the list arrives. A save during which the user types on must
   not mark the newer text as saved. The fake daemon accepts every rename and save today: it
   must refuse a duplicate name, and a save on request of the test.
   Skills: none
2. `shell/Library.qml`, prompts: `loadPrompt` remembers the mode and kind it asked for and
   ignores an answer for another one. For the same prompt it leaves unsaved text alone.
   A switch empties the editor, and it and Save are disabled until the text has arrived. Save
   sends the mode and kind of the loaded text, and takes over the saved text on success; on
   failure it sets `root.error`. "Reset to default" always replaces the text. → verify by
   `smoke.sh` with new checks: type and send `notes.updated` and `providers.changed`; switch
   and press Save before a delayed answer; two switches whose answers arrive in reverse; reset.
   Deps: 1
   Traps: `onTabChanged` and `load()` also call `loadPrompt`. A failed `prompts.get` must not
   leave an empty text that can be saved.
   Skills: none
3. `shell/BarWidget.qml`, `shell/Service.qml`, `nix/hm-module.nix`, `flake.nix`:
   `choose("record.start")` gets a callback that shows the reason with `notify-send`, without
   the `consent_required: ` or `local_only: ` prefix, and opens the overlay when consent is
   missing. "Take notes" uses the same callback. `Service.qml` gets an IPC function `record`
   that sends `record.start` without arguments and does the same through its own `notifyError`
   and `summon`. The record key runs `omarchy-shell meetingai record`, and the flake check
   `hm-binds` covers it. → verify by `harness-bar.qml` checks (refused for consent and for
   another reason, from the menu and through the service) and by building `hm-binds`.
   Deps: none
   Traps: a plain Start resumes the last meeting: never add `new: true`. `smoke.sh`
   replaces `notify-send` with a script that logs each call. `hm-binds` expects `pause` last in
   its list. Do not touch the
   stop, mic and system keys.
   Skills: none
4. Final checks and evidence → verify by the commands under Tests, then the Codex diff review.
   Deps: 1, 2, 3
   Traps: quickshell only through the scripts in `shell/tests/`; no artificial load on p620.
   Skills: none

## Post-merge

1. The owner updates the flake, switches and restarts the shell, then presses the start key once.

## Tests

- `nix develop .#shell`: `shell/tests/smoke.sh`, `call-state.sh`, `keys.sh`, `lint.sh`: rc 0.
- The flake check that covers the key bindings: builds.
- No Rust file changes, so the Rust suite runs in CI only.

## Rollback

Revert the merge commit and switch. Nothing stored changes.

## Deviations

- Step 1: a profile that is open only because it is the selected one is pinned as soon as its
  text is edited. Otherwise restoring a chat, which selects another profile, replaced the text.
- Step 1: a rename also changes the name in the local profile list, or the editor would fall
  back to another profile until the new list arrives.
- Step 1: the two context settings are sent only if the saved profile is still shown and
  selected when the answer arrives.
- Step 2: a prompt that cannot be loaded shows its error on the Prompts tab. Reset does not
  touch another prompt that was opened before its answer.
- Steps 1 and 2: each new request clears the previous error, as elsewhere in the Library.
- Step 3: the `language_unsupported: ` prefix is removed too, as "Take notes" from a call does.
- README.md did not need a change.

## Evidence

- 1: 1745c56
- 1 red: `the Library section of smoke.sh, old Library.qml` → aboutKept, duplicateRefused, renameKept, saveRefused, typedOnKept False
- 1 red: `the same section before the pin and the cleared error` → aboutKept, briefUpdated, duplicateRefused, otherReplaced, errorCleared False
- 2: 1745c56
- 2 red: `the Library section of smoke.sh, old Library.qml` → promptKept, switchEmptied, lateIgnored, promptSaveRefused, failedGetNotSavable False; recapStored held the answer prompt
- 2 red: `the same section before the reset fix` → resetOtherKept False
- 3: 3b19248
- 3 red: `the bar section of smoke.sh, old QML` → no overlay, no notification of the four reasons, 3 instead of 5 plain starts
- 3 red: `nix build .#checks.x86_64-linux.hm-binds, old key command` → error: hm-binds
- 4: `shell/tests/smoke.sh, call-state.sh, keys.sh, lint.sh` → rc 0 each, on 1745c56
- 4: `nix build .#checks.x86_64-linux.hm-binds --no-link` → rc 0
- O1: `shell/tests/smoke.sh` → aboutKept, renameKept, typedOnKept, promptKept, resetOtherKept true
- O2: `shell/tests/smoke.sh` → recapStored is the recap prompt; switchEmptied, lateIgnored, failedGetNotSavable true
- O3: `shell/tests/smoke.sh` → duplicateRefused, saveRefused, promptSaveRefused, errorCleared true
- O4: `shell/tests/smoke.sh` and hm-binds → four reasons notified, the overlay opens for consent only, 5 plain starts

Not proven here: the start key through a real shell (post-merge). The check that a failed prompt
load shows its error never had a failing run of its own.

## Review triage

- codex-plan r1: not obtained (quota_exhausted: the codex subscription is out of quota; try later or use another backend)
- codex-diff r1: not obtained (quota_exhausted: the codex subscription is out of quota; try later or use another backend)
- Check agent, steps 1 and 2: 4 findings (stale error, lost text when the selection changes, silent failed load, reset of another prompt), all fixed in 1745c56; these fixes had no second review
- Check agent, step 3: 0 findings
