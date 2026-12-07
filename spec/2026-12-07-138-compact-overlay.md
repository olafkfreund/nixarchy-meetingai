---
status: approved
issue: 138
intent: intent/2026-12-07-138-compact-overlay.md
---

# Spec: compact answer-only overlay

## Design

One overlay, two views, on the same layer surface (namespace
`nixarchy-meetingai`). A new property, `compact`, in `shell/Overlay.qml`
picks the view. The intent's open questions are settled as proposed:
compact takes no keyboard focus and has no composer, and its default is
about 420×220 in the top-right corner.

### The compact view

- The card shows only the Now card (`NowCard`, the same component and
  data, `backend.now`): the question, the answer as it streams, and its
  Copy button from #127.
- Hidden in compact: the header's tabs and mode switch, the transcript,
  suggestions, items panel, composer and Library. A thin header remains,
  holding a drag handle, an **expand** button (to full) and a close
  button.
- With no answer yet, one line: "Listening…" while recording, or "No
  answer yet" otherwise.
- Text sizes are the Now card's own, with no smaller font. A long answer
  scrolls inside the card.

### Input and focus

- `WlrLayershell.keyboardFocus` is `None` in compact and `OnDemand` in
  full, so the call window keeps focus.
- `mask` always covers only the card in compact, recording or not. The
  scrim and click-outside-to-close are full-view only. Clicks next to the
  compact card reach the call.

### Geometry and memory

- Four new numeric settings, `compact_x`, `compact_y`, `compact_w` and
  `compact_h` (-1 means the default), stored and saved exactly as
  `overlay_x`/`y`/`w`/`h` are:
  - `src/core/models/settings.rs`: struct, defaults, load and save list,
    tests;
  - `NUMERIC_SETTINGS` and the allowed keys in `src/daemon/session.rs`;
  - hidden from Library search as `overlay_*` are (`shell/Library.qml:446`).
- One boolean setting, `overlay_compact`, stores the last view.
- `geom` in `Overlay.qml` reads the compact keys when `compact` is on.
  The default is about 420×220 (`Style.space`) at the top right, inside
  `edgeGap`. The minimum is about 300×140; full keeps its 520×420. Drag
  and resize save to whichever set is active, and reset clears only that
  set.
- These are the only daemon changes: settings plumbing, no new command
  or event.

### Switching

- In the overlay: the expand button in compact; a **compact** button in
  full's header; and `Ctrl+.` in full (compact has no focus, so there it
  is the button or the global key).
- A global key and IPC verb. `Service.qml`'s `IpcHandler` gains
  `compact()`, which toggles the view and opens the overlay if it is
  closed. `nix/hm-module.nix`'s `keybindings` gains
  `compact = "SUPER + ALT + SHIFT + W"` (C is taken on p620 by a camera bind; W is free), bound like #126's keys and
  documented in the option text.
- Opening keeps the last view, except where the user asked for another
  surface: `{"library": …}`, `{"meeting": id}` and the model picker
  switch to full first. `{"view": "answer"}` (used by the answer-ready
  chip) opens in the last view, so the answer is in sight either way.

### Tests

- `shell/tests/smoke.sh`:
  - compact shows the Now card and no composer, transcript or Library;
  - the IPC `compact` toggles the view and opens a closed overlay;
  - `{"meeting": id}` from compact lands in full at that meeting;
  - geometry writes go to `compact_*` in compact and to `overlay_*` in
    full.
- `shell/tests/keys` (#126's bind check) and the flake's keybindings
  check include `compact`.
- Rust: the settings round-trip test covers the new keys, and -1 stays
  the default.
- Live shots (`tests/shots.sh`): a compact scenario with geometry
  checks, so it fits at 420×220 and its text doesn't clip at the
  default theme.

## Alternatives rejected

- **A second layer surface for compact.** That would need two
  namespaces, two layer rules (#127 blur and no-animation, #144 screen
  share) and two sets of state. One surface keeps every rule working on
  both views.
- **Shrinking the full overlay below 520×420.** Its panels don't fit and
  the composer would steal focus.
- **Storing geometry in QML only** (`PersistentProperties`). That is lost
  on a shell restart, which the intent rules out.
- **Typing a question in compact.** It would need keyboard focus, and
  the call window would lose it.

## Risks

- p620 only, and the shell only. The full view's behaviour must not
  change; the existing smoke and shots suites guard that.
- Focus switching on a layer surface while it is mapped: Quickshell
  applies `keyboardFocus` changes live, but this is unverified on this
  version. Fallback: unmap and remap on switching (a short flicker). The
  smoke test checks focus by the composer's `activeFocus`, and a manual
  check on p620 confirms that typing reaches the call window.
- The new settings default to -1 and false. Old databases load unchanged
  (the existing load path with defaults); downgrading leaves unknown
  keys unused.

## Verification

- `cargo test` (settings), `nix develop .#shell -c bash shell/tests/lint.sh`
  and `smoke.sh`, shots, and `nix flake check`.
- On p620 after deploy:
  - `SUPER + ALT + SHIFT + W` toggles the views;
  - compact sits top right next to a browser window and takes no focus,
    so typing still goes to the browser;
  - a typed question answered in full is visible in compact;
  - drag, then restart the shell: the position is kept.
