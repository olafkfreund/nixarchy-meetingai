---
status: approved
issue: 162
intent: intent/2026-12-09-162-close-and-pickers.md
---

# Spec: closing the overlay works, and file pickers show on top

## Design

Shell only. No daemon, protocol or Nix change.

### Close once (`shell/Overlay.qml:248`)

`close()` returns at once when the overlay is already closed:

```qml
function close() {
    if (!root.opened) return;   // the shell's hide() calls close() back (#162)
    root.opened = false;
    if (root.shell && typeof root.shell.hide === "function") root.shell.hide(root.pluginId);
}
```

- **Closing from inside** (Escape, ×, a click outside): `opened` turns
  false, then `shell.hide()` runs. Its call back into `close()` returns at
  once. `hide()` then clears the shell's record of the open panel, as it
  does today once the loop is gone.
- **The shell hiding it** (its own `hide`, IPC): the first `close()` does
  the same, and the call back returns at once.
- `open()` sets `opened = true` as today, so the next close works again.
- No other code sets the overlay's `opened` to false. `Confirm.qml` has its
  own `opened`.

### Pickers on top

There are four dialogs:

| Dialog | Where |
| --- | --- |
| Attach in the question box (FileDialog) | `Composer.qml` `files` |
| A profile's **Attach** (FileDialog, `profiles.attach`) | `Library.qml` `attachDialog` |
| Library export folder (FolderDialog), from Settings and from an export | `Library.qml` `exportFolderDialog` |
| Export prompt "Choose folder…" (FolderDialog) | `Overlay.qml` `exportPromptDialog` |

The intent listed the fourth as the candidate's **Attach CV…**. That
button opens a typed path field (`CandidateTab.qml:232`), not a picker,
so it is not affected. The profile's **Attach** is the fourth picker.

- **Overlay state:** `property var pickers: ({})` names the dialogs that
  are open now (`{"attach": true}`), and `readonly property bool picking`
  is true while any is open. A set rather than a count, so a late close
  only clears its own name and never another dialog's.
- **Each dialog** reports, under its own name, when it opens and closes,
  through its `visible` change:
  - the dialogs in `Composer` and `Library` emit a new
    `signal pickerShown(string name, bool shown)`, which the overlay
    connects to;
  - the one in `Overlay` calls the overlay's own function.
  - Opening sets its name; closing, by accepting or cancelling, removes it.
- **A reopen clears the set:** `open()` on a closed overlay empties it, so a
  picker whose close was never reported cannot leave the overlay lowered.
  `open()` on an overlay that is already open (a summon, the compact key)
  keeps it, so a live picker stays on top.
- **While `picking`**, the overlay's surface (`Overlay.qml:362`–`363`)
  changes:
  - `WlrLayershell.layer` is `WlrLayer.Bottom` instead of
    `WlrLayer.Overlay`, so ordinary windows, and the picker with them, draw
    above it;
  - `WlrLayershell.keyboardFocus` is `WlrKeyboardFocus.None`, so keys go to
    the picker.
- **Nothing else changes:** the view (full or compact), the Library tab,
  the selection, typed text, the geometry and the open state all stay. The
  layer and focus go back when the last picker closes.
- **The same while recording,** as the owner chose.
- **A fallback if needed:** if the running Quickshell does not apply a layer
  change to a surface that is already shown, the overlay's window is hidden
  (`visible: false`) while picking, and shown again afterwards. The plan's
  first step checks this on p620's Quickshell with headless probes, before
  any other change. The choice is recorded under the plan's Deviations.

### Tests

- **The shell stub in the harnesses** (`harness-desktop.qml`'s
  `shellStub`) gets a `hide(id)` that calls `overlay.close()` back, as the
  real shell does, and counts its calls.
- **`smoke.sh`'s `qml_bad`** pattern adds `RangeError`, so a stack
  overflow fails every suite. It was missed before because it is logged as
  a warning.
- **A static check in `smoke.sh`:** every `FileDialog {` and
  `FolderDialog {` in `shell/*.qml` reports its visibility (it has an
  `onVisibleChanged` that reaches the picker count). A new dialog without
  it fails.

## Alternatives rejected

- **A file list drawn inside the overlay:** the owner chose to keep the
  system picker.
- **Closing the overlay while a picker is open:** it loses the view and
  typed text. The Library tab and the question box would have to be
  rebuilt afterwards.
- **Removing the `shell.hide()` call from `close()`:** the shell would then
  keep the panel recorded as open, and its toggle key would need two
  presses.
- **A window rule in Hyprland to raise the picker:** ordinary windows cannot
  be placed above the Overlay layer.

## Risks

- **A layer change on a mapped surface:** handled by the fallback above. The
  first plan step settles which path runs.
- **A dialog whose `visible` never turns false** (a portal that crashes)
  would leave the overlay lowered. It can still be closed and reopened
  (`SUPER + ALT + M`), and reopening it clears the set.
- **Hosts:** p620 only; nixos_config gets the lock bump.

## Verification

- **Desktop harness (fake daemon):**
  - **Closing:**
    - Escape on an open overlay calls the stub's `hide` exactly once, and
      leaves `opened` false;
    - the stub's own `hide` closes it with one `close()`;
    - a reopen and a second close work;
    - no `RangeError` in the output.
  - **Pickers:**
    - with a picker reported open, the surface is on the Bottom layer with
      no keyboard focus;
    - after it closes, the layer is Overlay and the focus is what it was;
    - the view, the Library tab and the question box text are unchanged;
    - two overlapping pickers keep it lowered until both close;
    - the same holds while recording and in compact;
    - a reopen clears a stuck picker; a summon while open keeps a live
      one;
    - a late close of one picker does not raise the overlay over another.
- **Static check:** all four dialogs are wired; one without the hook fails
  the smoke run.
- **Suites:** `smoke.sh`, `lint.sh` and `keys.sh` pass.
- **After deploy on p620**, the owner checks:
  - Escape and × close the overlay with no RangeError in the journal;
  - Attach shows the picker on top, then choosing a file or cancelling
    brings the overlay back as it was, and typing in the question box
    works again;
  - the same for a profile's Attach, Settings' export folder and the export
    prompt's Choose folder.
