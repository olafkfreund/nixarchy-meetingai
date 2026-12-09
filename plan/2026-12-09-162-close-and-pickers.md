---
status: draft
issue: 162
spec: spec/2026-12-09-162-close-and-pickers.md
tiers:
  1: "light — a read-only probe of Quickshell's layer change under headless sway; no repository file changes except the plan's Evidence"
  2: "standard — the close() guard and a harness shell stub that calls back, with a RangeError check in the smoke"
  3: "standard — the picker count, the layer and focus switch, four dialogs wired, harness checks and a static check"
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
- **`close()`** (`Overlay.qml:248`) returns at once when `!root.opened`.
  Otherwise it sets `opened = false` and then calls `shell.hide(pluginId)`
  as today. The call to `hide` stays.
- **Pickers:**
  - `property int pickers: 0` and `readonly property bool picking:
    pickers > 0` on the overlay;
  - each of the four dialogs reports its `visible` change:
    - Attach (`Composer.qml:271`);
    - Candidate CV (`Library.qml:1317`);
    - the Library export folder (`Library.qml:1885`);
    - the export prompt's Choose folder (`Overlay.qml:531`);
  - `Composer` and `Library` get `signal pickerShown(bool shown)`, which the
    overlay connects to; the overlay's own dialog calls the overlay function
    directly;
  - open adds 1 and close takes 1, never below 0;
  - `open()` resets `pickers` to 0.
- **While picking:**
  - `WlrLayershell.layer` is `WlrLayer.Bottom` (otherwise
    `WlrLayer.Overlay`);
  - `WlrLayershell.keyboardFocus` is `WlrKeyboardFocus.None` (otherwise
    today's rule: `None` in compact, `OnDemand` in full).
  - Nothing else changes: the view, the tab, the text, the geometry and the
    open state.
  - The same while recording.
- **Fallback:** if Quickshell does not apply a layer change to a surface
  that is already mapped, the window is hidden while picking instead
  (`visible: root.opened && !root.picking`, or the existing visibility
  binding plus `!root.picking`).
- **Tests:**
  - the harness shell stub gets a `hide` that calls `overlay.close()` back;
  - `qml_bad` adds `RangeError`;
  - a static check that every `FileDialog {` and `FolderDialog {` is wired.

## Plan-level decisions (the review should check them)

- **The spike settles the path before any code changes.** Step 1 runs a
  throwaway QML file (in the scratchpad, not in the repository) under the
  same headless sway `headless.sh` starts, with `WAYLAND_DEBUG=1`. It maps
  a `PanelWindow` on `WlrLayer.Overlay`, then switches it to `Bottom`, and
  greps the protocol log:
  - `zwlr_layer_surface_v1#…set_layer(1)` after the switch means the
    layer path works (Bottom is 1, Overlay is 3);
  - a destroy and re-create of the layer surface also works, but means a
    remap, so the plan checks that `opened` and the window size are kept;
  - neither means the fallback is used.

  Sway and Hyprland both implement `set_layer` (layer-shell v2 and later),
  so a request sent under sway also works on p620's Hyprland. The result
  is recorded in Evidence, and the path chosen in Deviations.
- **Where the overlay window's layer lives:** the `PanelWindow` at
  `Overlay.qml:~352`–`363`. The layer binding becomes `root.picking ?
  WlrLayer.Bottom : WlrLayer.Overlay`. The focus binding becomes
  `root.compact || root.picking ? WlrKeyboardFocus.None :
  WlrKeyboardFocus.OnDemand`.
- **Wiring each dialog:** each one gets `onVisibleChanged: <reporter>(visible)`.
  The reporter is `root.pickerShown(visible)` in Composer and Library, and
  `root.pickerSeen(visible)` in Overlay. The overlay has `function
  pickerSeen(shown) { root.pickers = Math.max(0, root.pickers + (shown ? 1
  : -1)); }`, and `Connections` on `composer` and `lib` route their
  `pickerShown` signals to it. The static check greps each `FileDialog {`
  or `FolderDialog {` block (up to its closing brace at the same indent)
  for `onVisibleChanged`.
- **Harness wiring:** `harness-desktop.qml`'s `Overlay` gets `shell:
  shellStub`. `shellStub.hide(id)` counts its calls and calls
  `overlay.close()`, as the real shell's `invokeIfLoaded(id, "close")`
  does. The other harnesses keep their stubs. The desktop one is where
  closing is exercised, and the stub is the only change it needs.
- **Testing pickers without opening a real dialog:** a real `FileDialog`
  would start a portal on the private test bus, which has no services.
  The harness calls `overlay.pickerSeen(true/false)` and
  `composer`/`lib.pickerShown(…)` (through the overlay's `addChip`-style
  pass-through, or by finding the Library object). The static check covers
  the wiring of the real dialogs.

## Steps

1. Spike: the layer change under headless sway.
   - In the scratchpad, write `layer-probe/shell.qml`: a `ShellRoot` with a
     `PanelWindow` (anchors top/left, 200×100, `WlrLayershell.layer:
     root.low ? WlrLayer.Bottom : WlrLayer.Overlay`), and a `Timer` that
     sets `low = true` after 1 s, logs, and quits after 2 s.
   - Run it inside a copy of `headless.sh`'s setup (private bus and
     headless sway): `WAYLAND_DEBUG=1 timeout 10 quickshell -p
     <dir> 2> probe.log`.
   - `grep -E 'zwlr_layer_surface_v1.*set_layer|zwlr_layer_shell_v1.*get_layer_surface|zwlr_layer_surface_v1.*destroy' probe.log`.

   → verify by that grep. The result decides the path for step 3 and goes
   in Evidence and Deviations.

   Traps:
   - never run quickshell against the real session: `headless.sh` unsets
     `HYPRLAND_INSTANCE_SIGNATURE` and points `WAYLAND_DISPLAY` at the
     private sway;
   - no `/tmp/nm.*` wildcards;
   - no files left in the repository.

2. Close once.
   - `shell/Overlay.qml:248`: the guard, `if (!root.opened) return;`, as
     the first line of `close()`, with a one-line comment naming #162.
   - `shell/tests/harness-desktop.qml`:
     - `shellStub` gets `property int hides: 0` and `function hide(id) {
       root.hides++; overlay.close(); return true; }` (it is inside
       `ShellRoot`, so it reaches `overlay`);
     - the `Overlay` gets `shell: shellStub`;
     - new phases after the last (#159's phase 96 dumps and quits; the
       dump moves to the new last phase):
       - **97:** `overlay.open("{}")`; set `root.hidesBefore =
         root.hides`; call `overlay.escapePressed()` until it reaches
         `close()` (clear the Library and the last-time drawer first:
         `overlay.library = false`, `overlay.lastOpen = false`);
       - **98:** record `out.closedOnce`: `!overlay.opened && root.hides
         === root.hidesBefore + 1`. Then `overlay.open("{}")` and
         `shellStub.hide("x")`, the shell's own hide;
       - **99:** record `out.shellHide`: `!overlay.opened`, and `hides`
         went up by exactly 1 (the stub's call; the `close()` it makes
         returns at once). Then `overlay.open("{}")`;
       - **100:** record `out.reopened`: `overlay.opened`.
   - `shell/tests/smoke.sh`:
     - `qml_bad` gains `|RangeError`;
     - the desktop `want` gains `closedOnce`, `shellHide`, `reopened`.

   → verify by `nix develop .#shell -c bash shell/tests/smoke.sh`, then
   `lint.sh`, then `keys.sh`. Red run: the smoke with HEAD's `Overlay.qml`
   fails on `RangeError` (now in `qml_bad`) or `closedOnce`.

   Traps:
   - the existing phases already call `overlay.close()` indirectly (for
     example Escape in the brief phases). Once the stub calls back, any
     earlier close also runs `hide` once. Check the earlier desktop
     expectations still hold, and if one counted closes, note it under
     Deviations;
   - `git stash` is denied: red runs copy the file aside and restore it.

3. Pickers on top.
   - `shell/Overlay.qml`:
     - `property int pickers: 0`, `readonly property bool picking:
       root.pickers > 0`, and `function pickerSeen(shown)`;
     - `open()` (`:154`) sets `root.pickers = 0` first;
     - the window: layer and focus bindings as above, or the fallback
       `visible` term if step 1 says so;
     - `FolderDialog { id: exportPromptDialog … onVisibleChanged:
       root.pickerSeen(visible) }` (`:531`);
     - `Connections { target: composer; function onPickerShown(shown) {
       root.pickerSeen(shown); } }` and the same for `lib`;
     - `compactDump()` gains `layer: win.WlrLayershell.layer` and
       `picking: root.picking` (the dump already has `noFocus`).
   - `shell/Composer.qml`: `signal pickerShown(bool shown)` beside the
     other signals (`:24`–`:41`); `FileDialog { id: files …
     onVisibleChanged: root.pickerShown(visible) }` (`:271`).
   - `shell/Library.qml`: `signal pickerShown(bool shown)`; both dialogs
     (`attachDialog` `:1317`, `exportFolderDialog` `:1885`) get
     `onVisibleChanged: root.pickerShown(visible)`.
   - `shell/tests/harness-desktop.qml`, phases after step 2's:
     - **101:** full view, Library on the restore tab, `"draft"` typed in
       the question box (through `overlay.addChip`-style access, or the
       composer found by objectName). Then `overlay.pickerSeen(true)`;
     - **102:** record `out.pickLowered`: `compactDump().layer ===
       WlrLayer.Bottom` (or, on the fallback, `!win.visible`),
       `compactDump().noFocus`, still `opened`, and the Library tab and
       draft unchanged. Then `overlay.pickerSeen(true)` again (a second
       picker) and `overlay.pickerSeen(false)`;
     - **103:** record `out.pickStillLow`: still lowered with one picker
       left. Then `overlay.pickerSeen(false)`;
     - **104:** record `out.pickRestored`: layer `Overlay`, focus
       `OnDemand` (not `noFocus`), the view and draft unchanged. Then
       compact plus recording (`test.recording {on:true}`) and
       `overlay.pickerSeen(true)`;
     - **105:** record `out.pickCompactRecording`: lowered while recording
       in compact. Then `overlay.pickerSeen(false)`, stop recording, and
       `overlay.pickerSeen(true)` with no matching close, then
       `overlay.close()` and `overlay.open("{}")`;
     - **106:** record `out.pickReset`: `picking` false after `open()`,
       layer `Overlay`. Then the dump and `Qt.quit()`.
   - `shell/tests/smoke.sh`:
     - the desktop `want` gains the five `pick*` keys;
     - a static check (Python, beside the other checks) that reads
       `shell/*.qml`, finds each `FileDialog {` and `FolderDialog {` block
       by brace depth, and fails unless the block contains
       `onVisibleChanged` and `picker`. It also fails unless exactly four
       such blocks exist, so a new dialog makes the author look here.

   → verify by `smoke.sh`, `lint.sh` and `keys.sh` (one after another).
   Red run: the smoke with HEAD's `Composer.qml` fails the static check.

   Traps:
   - the harness `find()` skips hidden items: read the window through
     `compactDump()`, not by finding it;
   - no real file dialog is opened in tests (the private bus has no
     portal);
   - on the fallback, hiding the window must not change `opened`, or
     `BarState.overlayOpen` would flicker.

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
   - Escape and × close the overlay, and no `RangeError` appears in the
     journal;
   - Attach, Attach CV and Choose folder show their picker on top; choosing
     or cancelling brings the overlay back as it was.

## Tests

- `nix develop .#shell -c bash shell/tests/smoke.sh` → smoke ok.
- `lint.sh` → rc 0, no new warnings. `keys.sh` → keys ok.
- No Rust change; CI runs `cargo test` anyway.

## Rollback

Revert the merge commit and bump nixos_config again. No data or settings
are written.

## Deviations

None yet.

## Evidence

## Review triage
