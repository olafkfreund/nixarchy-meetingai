---
status: approved
issue: 162
spec: spec/2026-12-09-162-close-and-pickers.md
tiers:
  1: "light — a read-only probe of Quickshell's layer change under headless sway; no repository file changes except the plan's Evidence"
  2: "standard — the close() guard and a harness shell stub that calls back, with a RangeError check in the smoke"
  3: "standard — the set of open pickers, the layer and focus switch, four dialogs wired, harness checks through the real signals, a static check"
reviewers:
  - codex      # plan reviewer (manager is Claude): read-only second-opinion on this draft
  - codex-diff # diff reviewer: Claude implements every step; a fresh Codex review gets only the plan, the diff and the contract
files:
  - plan/2026-12-09-162-close-and-pickers.md
  - shell/Overlay.qml
  - shell/Composer.qml
  - shell/Library.qml
  - shell/tests/harness-desktop.qml
  - shell/tests/smoke.sh
dependencies: []
---

# Plan: closing the overlay works, and file pickers show on top

All steps stay with the manager. They are short and sequential: step 3
builds on step 2's harness stub, and step 1 picks step 3's path. So
`coders:` is empty.

## Approved decisions (from the spec)

- Shell only; no daemon, protocol or Nix change.
- **`close()`** returns at once when `!root.opened`. Otherwise it sets
  `opened = false` and calls `shell.hide(pluginId)` as today. The call to
  `hide` stays.
- **The four pickers**, each with a name:

  | Name | Dialog | Opened by |
  | --- | --- | --- |
  | `attach` | `Composer.qml` `FileDialog { id: files }` | the question box's Attach |
  | `profileAttach` | `Library.qml` `FileDialog { id: attachDialog }` | a profile's **Attach** (`profiles.attach`) |
  | `exportFolder` | `Library.qml` `FolderDialog { id: exportFolderDialog }` | Settings' export folder **Change…**, and an export with no folder |
  | `exportPrompt` | `Overlay.qml` `FolderDialog { id: exportPromptDialog }` | the export prompt's **Choose folder…** |

  The candidate's **Attach CV…** opens a typed path field, not a picker,
  and is not affected.
- **The overlay's state:**
  - `property var pickers: ({})`, the names of the open pickers;
  - `readonly property bool picking`, true while any name is set;
  - `function pickerSeen(name, shown)` sets or removes `name`;
  - `Composer` and `Library` get `signal pickerShown(string name, bool
    shown)`, connected to `pickerSeen`;
  - `Overlay`'s own dialog calls `pickerSeen` directly.
- **A reopen clears the set:** `open()` clears `pickers` only when the
  overlay was closed (`!wasOpen`). A summon while open keeps it. A late
  close only removes its own name.
- **While picking:**
  - `WlrLayershell.layer` is `WlrLayer.Bottom` (otherwise `Overlay`);
  - `WlrLayershell.keyboardFocus` is `None`. Otherwise the rule is today's:
    `None` in compact, `OnDemand` in full.
  - Nothing else changes: the view, the tab, the selection, the text and
    the geometry. The same applies while recording.
- **Fallback:** if Quickshell cannot change the layer of a mapped surface,
  the window is hidden while picking instead. `opened` does not change.
- **Tests:**
  - a harness shell stub whose `hide` calls `overlay.close()` back;
  - `qml_bad` adds `RangeError`;
  - a static check that every picker is wired.

## Plan-level decisions (the review should check them)

- **Step 1 decides the path, and a failed run decides nothing.** The probe
  must show five things, in order, in the `WAYLAND_DEBUG` log and the
  probe's own `console.log` markers:
  1. the surface created and first committed on layer 3 (Overlay);
  2. a `MAPPED` marker, logged from `onVisibleChanged` or after the first
     frame;
  3. a `SWITCH` marker logged by the timer;
  4. then either `zwlr_layer_surface_v1…set_layer(1)` followed by a
     `wl_surface…commit`, or a new `get_layer_surface(…, 1, …)` for the
     same window followed by a commit (a remap);
  5. a `BACK` marker and the same for layer 3.

  - Points 1–5 present: the layer path is used.
  - The remap form also logs the window's size before and after, which
    must match.
  - The quickshell or sway launch failing, or any marker missing: the
    probe failed. It is fixed and run again, never read as "use the
    fallback".
  - `set_layer` absent while every marker is present: the fallback is used.

  Rules for the probe:
  - it uses the dev shell's `quickshell` (`command -v quickshell`,
    recorded in Evidence);
  - `MEETINGAI_ON_DESKTOP` is unset;
  - it runs only through `headless.sh`'s private bus and headless sway.

  Whether pickers then stack above the overlay on Hyprland is the owner's
  check on p620. Sway only shows what the client sends.
- **The layer and focus bindings** in the `PanelWindow` (`Overlay.qml`,
  the `WlrLayershell.layer` and `keyboardFocus` lines):
  - the layer becomes `root.picking ? WlrLayer.Bottom : WlrLayer.Overlay`;
  - the focus becomes `root.compact || root.picking ?
    WlrKeyboardFocus.None : WlrKeyboardFocus.OnDemand`;
  - on the fallback, the window's `visible` binding gains `&&
    !root.picking`.

  `compactDump()` gains three fields:
  - `layer`, as an int: 3 for Overlay, 1 for Bottom;
  - `focus`: `"none"` or `"onDemand"`;
  - `shown`: the window's `visible`.

  The harness compares plain values, so it does not import
  `Quickshell.Wayland`.
- **Counting hides honestly.** The stub's `hide(id)` adds 1 to its own
  `hides` property and calls `overlay.close()`.
  - **Escape** on an open overlay: `close()` sets `opened` false and calls
    `hide` (1 call). The `close()` inside it returns at once. So `hides`
    goes up by exactly 1.
  - **The shell's own hide**, where the stub's `hide` is called first:
    `hide` (1), then `close()`, which calls `hide` (2), then `close()`,
    which returns. So `hides` goes up by exactly 2, and `opened` goes
    from true to false once.

  Each phase takes its baseline (`root.base = shellStub.hides`) right
  before its action, because the earlier phase 54 already closes the
  overlay.
- **Picker tests go through the real signals.** Phase 101 finds and keeps
  both objects before the Library hides the conversation:
  - the Composer, by the `keyed()` predicate from `harness-lines.qml:38`
    (`typeof it.fieldKey === "function"`);
  - the Library, by the predicate from `harness-library.qml:26`
    (`typeof it.capHeadings === "function"`).

  The harness then emits `composer.pickerShown("attach", true)` and
  `lib.pickerShown("profileAttach", true)`, so removing either
  `Connections` fails a check. The overlay's own dialog is driven through
  `overlay.pickerSeen("exportPrompt", …)`, the function its
  `onVisibleChanged` calls. The static check then confirms that each of
  the four dialog blocks calls its reporter with its own name.
- **The static check** (Python, in `smoke.sh`) finds every `FileDialog {`
  and `FolderDialog {` block in `shell/*.qml` by brace depth. It fails
  unless:
  - there are exactly four blocks;
  - each contains `onVisibleChanged`, the reporter
    (`root.pickerShown(` or `root.pickerSeen(`), and one of the four names
    as a string;
  - the four names are distinct.

## Steps

1. Spike: the layer change under headless sway.
   - In the scratchpad: `layer-probe/shell.qml`, a `ShellRoot` with a
     `PanelWindow`:
     - anchors top and left, 200×100;
     - `WlrLayershell.layer: root.low ? WlrLayer.Bottom :
       WlrLayer.Overlay`;
     - logs `MAPPED w h` once visible;
     - a timer logs `SWITCH` and sets `low = true` at 1 s, logs `BACK` and
       sets `low = false` at 2 s, logs `SIZE w h` and quits at 3 s.
   - A runner script in the scratchpad sets `work`, sources the repo's
     `shell/tests/headless.sh`, and runs
     `WAYLAND_DEBUG=1 timeout 10 quickshell -p <probe dir>` with stdout
     and stderr in `probe.log`.
   - A checker (Python, scratchpad) reads `probe.log` and applies the rules
     in "Step 1 decides the path".

   → verify by the checker's verdict: `layer`, `remap` (with sizes equal),
   `fallback`, or `failed`. On `failed`, fix the probe and run again. The
   verdict and the quickshell path go in Evidence; the path chosen goes in
   Deviations.

   Traps:
   - never against the real session;
   - no `/tmp/nm.*` wildcards;
   - nothing left in the repository.

2. Close once.
   - `shell/Overlay.qml`, `close()`: `if (!root.opened) return;   // the
     shell's hide() calls close() back (#162)` as its first line.
   - `shell/tests/harness-desktop.qml`:
     - `shellStub` gets `property int hides: 0` and `function hide(id) {
       shellStub.hides++; overlay.close(); return true; }`;
     - the `Overlay` gets `shell: shellStub`;
     - `property int base: 0` on the root;
     - new phases after phase 96 (its dump and `Qt.quit()` move to the new
       last phase; its other checks stay in 96):
       - **97:** `overlay.open("{}")`; `overlay.library = false`;
         `overlay.lastOpen = false`; `overlay.previewText = ""`;
       - **98:** `root.base = shellStub.hides`; `overlay.escapePressed()`;
         record `out.closedOnce`: `!overlay.opened && shellStub.hides ===
         root.base + 1`;
       - **99:** `overlay.open("{}")`; `root.base = shellStub.hides`;
         `shellStub.hide("nixarchy.meetingai")`; record `out.shellHide`:
         `!overlay.opened && shellStub.hides === root.base + 2`;
       - **100:** `overlay.open("{}")`; record `out.reopened`:
         `overlay.opened`.
   - `shell/tests/smoke.sh`:
     - `qml_bad` gains `|RangeError`;
     - the desktop `want` gains `closedOnce`, `shellHide`, `reopened`.

   → verify by `nix develop .#shell -c bash shell/tests/smoke.sh`, then
   `lint.sh`, then `keys.sh`. Red run: the smoke with HEAD's `Overlay.qml`
   (copied aside and restored) fails on `RangeError` or `closedOnce`.

   Traps:
   - with the stub calling back, phase 54's `overlay.close()` now also
     runs `hide` once. Check that every earlier desktop expectation still
     holds; any that changes goes in Deviations;
   - `git stash` is denied.

3. Pickers on top.
   - `shell/Overlay.qml`:
     - `property var pickers: ({})`;
     - `readonly property bool picking: Object.keys(root.pickers).length
       > 0`;
     - `function pickerSeen(name, shown)`: copy the object, set or delete
       `name`, assign it back;
     - `open()`: `if (!wasOpen) root.pickers = ({});` after `wasOpen` is
       read;
     - the window's layer, focus (and, on the fallback, `visible`)
       bindings as decided;
     - `exportPromptDialog`: `onVisibleChanged:
       root.pickerSeen("exportPrompt", visible)`;
     - `Connections { target: composer; function onPickerShown(name,
       shown) { root.pickerSeen(name, shown); } }`, and the same for `lib`;
     - `compactDump()` gains `layer`, `focus` and `shown`.
   - `shell/Composer.qml`:
     - `signal pickerShown(string name, bool shown)` beside the other
       signals;
     - `files`: `onVisibleChanged: root.pickerShown("attach", visible)`.
   - `shell/Library.qml`:
     - the same signal;
     - `attachDialog`: `onVisibleChanged: root.pickerShown("profileAttach",
       visible)`;
     - `exportFolderDialog`: `onVisibleChanged:
       root.pickerShown("exportFolder", visible)`.
   - `shell/tests/harness-desktop.qml`, phases after step 2's:
     - **101:** in full view, before the Library opens:
       - keep `root.comp = root.keyed(card)` and `root.libObj =
         root.libraryOf(card)` (helpers copied from `harness-lines.qml`
         and `harness-library.qml`);
       - type `"draft text"` into `composerInput`;
       - `overlay.showLibrary("restore")`; select the first meeting;
       - capture `root.before`: `{ geom, tab: libObj.tab, selected:
         libObj.selectedId, draft: comp text }`;
       - `root.comp.pickerShown("attach", true)`.
     - **102:** record `out.pickLowered`:
       - `layer === 1` on the layer path, or `shown === false` on the
         fallback;
       - `focus === "none"`;
       - `opened`;
       - the tab, selection and draft as before.

       Then `root.libObj.pickerShown("profileAttach", true)` and
       `root.comp.pickerShown("attach", false)`.
     - **103:** record `out.pickStillLow`: still lowered, with
       `profileAttach` left. Then `root.libObj.pickerShown("profileAttach",
       false)`.
     - **104:** record `out.pickRestored`:
       - `layer === 3` and `shown === true`;
       - `focus === "onDemand"`;
       - geometry, tab, selection and draft equal `root.before`.

       Then `overlay.setCompact(true)` and `test.recording {on:true}`.
     - **105:** wait: proceed only when the overlay's client reports
       `recording` (retry this phase up to 5 times). Then
       `overlay.pickerSeen("exportPrompt", true)`.
     - **106:** record `out.pickCompactRecording`: lowered and `focus ===
       "none"`. Then `overlay.pickerSeen("exportPrompt", false)`; record
       `out.compactFocusBack`: `focus === "none"` (compact's own rule) and
       `layer === 3`. Then `test.recording {on:false}` and
       `overlay.setCompact(false)`.
     - **107:** a live picker survives a summon, and a stale one does not
       survive a reopen:
       - `root.comp.pickerShown("attach", true)`;
       - `overlay.open("{}")` while open;
       - record `out.summonKeeps`: still lowered;
       - `root.comp.pickerShown("attach", false)`;
       - `root.libObj.pickerShown("exportFolder", true)` (never reported
         closed);
       - `overlay.close()`; `overlay.open("{}")`;
       - record `out.reopenClears`: `layer === 3`.

       Then a late `root.libObj.pickerShown("exportFolder", false)` with
       `attach` open again (`root.comp.pickerShown("attach", true)`
       first). Record `out.lateCloseKeepsOther`: still lowered.

       Then `root.comp.pickerShown("attach", false)`, the dump and
       `Qt.quit()`.
   - `shell/tests/smoke.sh`:
     - the desktop `want` gains `pickLowered`, `pickStillLow`,
       `pickRestored`, `pickCompactRecording`, `compactFocusBack`,
       `summonKeeps`, `reopenClears` and `lateCloseKeepsOther`;
     - the static check as decided.

   → verify by `smoke.sh`, `lint.sh` and `keys.sh`, one after another.
   Red runs:
   - the smoke without the `Connections` on `composer` fails
     `pickLowered`;
   - with `Composer.qml`'s `onVisibleChanged` removed, it fails the static
     check.

   Traps:
   - `find()` skips hidden items: keep the objects found in phase 101, and
     read the window only through `compactDump()`;
   - no real file dialog is opened (the private bus has no portal);
   - on the fallback, hiding the window must not change `opened`;
   - the desktop timeout (50 s at `smoke.sh`): phases run to about 107 ×
     0.4 s ≈ 43 s plus the retries. If needed, raise it to 60 s and note
     that under Deviations.

## Post-merge

1. Bump nixos_config:
   - a worktree from origin/main;
   - `nix flake update nixarchy-meetingai`;
   - a PR, merged when green;
   - `git pull --ff-only` in `~/.config/nixos`.
2. Deploy p620:
   - announce on the agent bus, then `AGENT_BUS_ANNOUNCED=1 just p620`;
   - restart the shell only when nothing is recording. The daemon is
     unchanged.
3. On p620, the owner checks:
   - Escape and × close the overlay, with no `RangeError` in the journal;
   - these show their picker on top: the question box's Attach, a
     profile's Attach, Settings' export folder **Change…**, and the export
     prompt's Choose folder;
   - choosing or cancelling brings the overlay back as it was, and typing
     in the question box works.

## Tests

- `nix develop .#shell -c bash shell/tests/smoke.sh` → smoke ok.
- `lint.sh` → rc 0, no new warnings. `keys.sh` → keys ok.
- No Rust change; CI runs `cargo test` anyway.

## Rollback

Revert the merge commit and bump nixos_config again. No data or settings
are written.

## Deviations

- Step 1 chose the layer path, not the fallback. Quickshell 0.3.2 sends
  `set_layer` on the mapped surface, then a commit, in both directions, and
  keeps the size. No `visible` term was added.
- Step 2: no earlier desktop expectation changed when the stub began
  calling `close()` back. Phase 54 still passes.
- Step 3: the overlay connects the children's `pickerShown` signals with
  `onPickerShown` handlers on the `Library { id: lib }` and
  `Composer { id: composer }` declarations, not with separate `Connections`
  blocks. The effect is the same, and the red run without the Composer's
  handler fails `pickLowered`.
- Step 3: the harness phases run 101–108, not 101–107. The capture of
  `before` and the wait for recording each got their own phase. The
  desktop timeout went from 50 s to 60 s, as the plan allowed.

## Evidence

- 1: `WAYLAND_DEBUG=1 quickshell -p layer-probe under headless.sh (quickshell /nix/store/5zjsqdacgkfk1vif63cil60y023b3vnp-quickshell-0.3.2/bin/quickshell)` → created on layer 3 then committed, MAPPED, SWITCH, set_layer(1) then commit, BACK, set_layer(3) then commit, SIZE 200 100; checker verdict: layer
- 2: fbcc904
- 2: `nix develop .#shell -c bash shell/tests/smoke.sh` → smoke ok (closedOnce, shellHide, reopened)
- 2: `nix develop .#shell -c bash shell/tests/lint.sh` → rc 0, 14 warnings, unchanged; `keys.sh` → keys ok
- 2 red: `smoke.sh without the close() guard` → FAIL (desktop): QML errors above, RangeError: Maximum call stack size exceeded.
- 3: 6eea4be
- 3: `nix develop .#shell -c bash shell/tests/smoke.sh` → smoke ok (pickers: 4 dialogs report their visibility; the eight pick checks as wanted)
- 3: `nix develop .#shell -c bash shell/tests/lint.sh` → rc 0, 14 warnings, unchanged; `keys.sh` → keys ok
- 3 red: `smoke.sh without the Composer's onPickerShown handler in Overlay.qml` → FAIL (desktop): pickLowered: want True
- 3: 64c751e
- 3: `nix develop .#shell -c bash shell/tests/smoke.sh` after 64c751e → smoke ok (libraryShown added); lint rc 0, 14 warnings
- 3 red: `smoke.sh with Composer.qml's onVisibleChanged commented out` → FAIL (pickers): a dialog in Composer.qml does not report its visibility with root.pickerShown under a known name
- 3 red: `smoke.sh with pickerSeen switching the Library off` → FAIL (desktop): pickLowered; FAIL (desktop): pickRestored
- 3 red: `smoke.sh without Composer.qml's onVisibleChanged` → FAIL (pickers): a dialog in Composer.qml does not report its visibility under a known name

## Review triage

- codex r1: 6 findings
- codex r1 F1 [blocker] the fourth picker is a profile's Attach, not the candidate's Attach CV (an inline path field) => fixed (spec and plan revised: named pickers table)
- codex r1 F2 [blocker] a shell-initiated hide calls the stub twice; the counter's owner and baselines were wrong => fixed (plan: Escape +1, shell hide +2, baselines per phase on shellStub.hides)
- codex r1 F3 [blocker] open() resetting a count loses a live picker on a summon; a late close could raise the overlay over another picker => fixed (spec: a set of named pickers, cleared only by a reopen from closed; phase 107)
- codex r1 F4 [blocker] the probe could pick a path from an inconclusive run => fixed (plan: five ordered markers, failed runs re-run, the quickshell used recorded)
- codex r1 F5 [blocker] picker tests bypassed the child signals => fixed (plan: Composer and Library found and their signals emitted; static check names each dialog)
- codex r1 F6 fallback and restoration lacked executable checks => fixed (plan: layer, focus and shown in compactDump; before/after state compared; recording waited for; focus per view)
- codex-diff r1: 3 findings
- codex-diff r1 F1 the recording case could pass when recording never started => fixed (64c751e: recordingSeen and the overlay client's recording required)
- codex-diff r1 F2 the compared state did not include whether the Library is shown => fixed (64c751e: library in state(), libraryShown)
- codex-diff r1 F3 the static check accepted a commented-out handler and either reporter => fixed (64c751e: comments stripped, the reporter per component, an active line required)
