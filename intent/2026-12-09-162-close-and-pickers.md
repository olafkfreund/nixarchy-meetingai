---
status: draft
issue: 162
author: olafkfreund
---

# Intent: closing the overlay works, and file pickers show on top

## Problem

The overlay can look frozen, and then refuses to close. Two faults combine.

1. **Closing loops.**
   - `Overlay.close()` (`shell/Overlay.qml:248`) sets `opened = false` and
     calls `shell.hide(pluginId)`.
   - The Omarchy shell's `hide()` calls the panel's own `close()` again
     (`shell.qml:1379`, `invokeIfLoaded(id, "close")`). That calls `hide()`,
     and so on until the JavaScript stack overflows.
   - The journal shows these as bursts of "RangeError: Maximum call stack
     size exceeded" from the shell: 24 lines at 10:05 on 2026-12-09, more at
     10:29 and 11:27.
   - Every Escape, the × in the compact view and a click outside the card
     go through this path. The shell's bookkeeping of open panels can then
     be left behind.
   - The test harnesses use a shell stub without `hide`, so no test ever
     ran this path.
2. **File pickers open out of sight.**
   - The overlay is a full-screen layer-shell surface on the Overlay layer
     (`Overlay.qml:362`).
   - Four buttons open a Qt file or folder dialog, which is an ordinary
     window. Ordinary windows are always drawn under the Overlay layer, so
     the picker opens hidden and seems to take the clicks and keys. The four
     buttons are:
     - **Attach** in the question box (`Composer.qml:232`, `:271`);
     - **Attach** for a candidate's CV (`Library.qml:1314`, `:1317`);
     - **Choose folder…** in the export prompt (`Overlay.qml:527`);
     - the Library's export folder (`Library.qml:135`, `:1869`).

The user reported both together: Attach seemed to freeze the overlay, and
closing it then failed.

## Proposed outcome

- Escape, ×, and a click outside the card close the overlay once, with no
  error in the journal. The shell's own hide still closes it as before.
- Each of the four pickers appears on top and can be used. When it closes,
  by choosing or by cancelling, the overlay is back as it was: the same
  view, the same Library tab, and nothing typed is lost.
- Recording and the daemon are not affected by any of this.

## Affected users and systems

- Shell only: `shell/Overlay.qml`, `shell/Composer.qml`,
  `shell/Library.qml`, and the shell tests (a shell stub whose `hide`
  calls back into `close()`, as the real shell does).
- No daemon, protocol or Nix change. p620 gets the lock bump.

## Constraints

- The compact view and its focus rules (#138) and the screen-share hiding
  (#144) keep working.
- No change to the Omarchy shell itself, which is another repository. The
  fix must hold whether or not that shell's `hide()` calls `close()`.
- No artificial load on p620. Shell probes use `headless.sh`.
- Public repo: no meeting content in tests or docs.

## Open questions

1. **How the picker gets on top:**
   - (a) *Recommended:* while a picker is open, move the overlay below
     ordinary windows (the Bottom layer) or hide its surface, then restore
     it when the picker closes. Small, and it keeps the system picker.
   - (b) A file list drawn inside the overlay instead of the system picker.
     More work, but nothing ever leaves the overlay.
2. **While recording:** the overlay stays a click-through card during a
   recording. Should a picker opened then also lower the overlay, the same
   way? The recommendation is yes, for the same reason.
