---
status: approved
issue: 138
spec: spec/2026-12-07-138-compact-overlay.md
tiers:
  1: "standard — five new settings through the existing settings plumbing, with the round-trip test extended"
  2: "standard — a second view in Overlay.qml (layout, focus, mask, geometry), local QML logic checked by smoke and shots"
  3: "standard — an IPC verb, a bind and its flake check, following #126's pattern"
  4: "standard — new smoke cases and a compact live-shots scenario with geometry checks"
  5: "light — README text and the regenerated options block, with the existing README check"
reviewers:
  - codex      # plan reviewer (manager is Claude): read-only second-opinion on this draft
  - codex-diff # diff reviewer: Claude implements every step; a fresh Codex review gets only the plan, the diff and the contract
files:
  - plan/2026-12-07-138-compact-overlay.md
  - src/core/models/settings.rs
  - src/daemon/session.rs
  - shell/Overlay.qml
  - shell/Header.qml
  - shell/tests/keys.sh
  - shell/tests/harness-keys.qml
  - shell/Library.qml
  - shell/Service.qml
  - shell/tests/fake-daemon.py
  - shell/tests/smoke.sh
  - shell/tests/harness-desktop.qml
  - shell/tests/live-shots.sh
  - shell/tests/ci.sh
  - nix/hm-module.nix
  - flake.nix
  - README.md
dependencies: []
---

# Plan: compact answer-only overlay

## Approved decisions

- **One overlay, two views**, on the same layer surface (namespace
  `nixarchy-meetingai`), so #127's layer rules and #144 apply to both.
  `compact` lives in `shell/Overlay.qml`.
- **Compact shows only the Now card** (`NowCard`, the same data, Copy
  included) under a thin header with a drag handle, **expand** and
  close.
  - No answer yet: "Listening…" while recording, else "No answer yet".
  - No font smaller than the Now card's. A long answer scrolls.
  - Hidden: tabs, mode switch, transcript, suggestions, items, composer
    and Library.
- **Focus:** `WlrLayershell.keyboardFocus` is `None` in compact and
  `OnDemand` in full. Compact has no scrim and no click-outside-to-close.
- **Card-sized surface in compact (amendment for #144, owner's choice
  2026-12-07).**
  - In compact, the layer surface itself is only as big as the card: it
    is anchored top-left, with margins at the card's x and y, and sized
    to its w and h.
  - Full keeps the full-screen surface.
  - Only the card takes input in compact, as the spec requires, and
    Hyprland's `no_screen_share` rule then hides only the card. The
    #144 live check showed a full-screen surface blanks its whole
    monitor.
- **Geometry:**
  - New numeric settings `compact_x`, `compact_y`, `compact_w` and
    `compact_h` (-1 = default) are stored like `overlay_*`.
  - A boolean `overlay_compact` remembers the last view.
  - Compact defaults to about 420×220 top right, inside `edgeGap`, with a
    minimum of about 300×140; full keeps its 520×420 minimum.
  - Drag and resize save to the active set, and reset clears only that
    set.
- **Switching:**
  - Expand in compact; a compact button in full's header; `Ctrl+.` in
    full.
  - IPC `compact()` toggles, and opens the overlay if it is closed.
  - Bind `compact = "SUPER + ALT + SHIFT + W"` (C is taken on p620).
  - `{"library"}`, `{"meeting"}` and the model picker switch to full;
    `{"view":"answer"}` keeps the last view.
- **Daemon:** settings plumbing only; no new command or event.
- **Rejected:** a second layer surface, shrinking full below 520×420,
  QML-only persistence, and typing in compact.

## Steps

1. **Settings.**
   - `src/core/models/settings.rs`:
     - after `overlay_h` in `Settings` (line 180+), add `compact_x`,
       `compact_y`, `compact_w` and `compact_h` (`i32`, default -1) and
       `overlay_compact` (`bool`, default false);
     - load: `int("compact_*")` and `flag("overlay_compact", …)` (~line
       429);
     - `pairs()` (line 436): array length 41 → 46, the new pairs beside
       `overlay_*`, with `.max(-1)` on the ints;
     - the "Writes all 39 setting keys" doc becomes the real count;
     - the exhaustive literal in
       `non_default_settings_round_trip_through_database` (line 624) sets
       non-default compact values and `overlay_compact: true`;
     - `overlay_geometry_defaults_to_minus_one_and_round_trips` (line
       552) covers the compact keys.
   - `src/daemon/session.rs:147`: the four `compact_*` keys join
     `NUMERIC_SETTINGS` (length 12). `overlay_compact` is not added: it
     stays a JSON boolean. `settings.set` accepts all five because
     `settings_map` is built from `pairs()` (`session.rs:6812`, `:6867`).
   - `session.rs` daemon test at ~line 9273, after the `overlay_w`
     assertions:
     - `settings.get` returns `compact_w == -1` (a JSON number) and
       `overlay_compact == false` (a JSON bool);
     - after `settings.set compact_w 420` and `overlay_compact true`,
       they read back as `420` and `true`, with those JSON types.

   → verify with `cargo test settings`, `cargo test` and
   `cargo clippy -- -D warnings`. Red: the daemon assertion fails while
   `compact_w` is missing from `NUMERIC_SETTINGS`.
2. **Compact view** in `shell/Overlay.qml` and `shell/Header.qml`.
   - `Overlay.qml`:
     - `readonly property bool compact: backend.settings.overlay_compact === true`;
       `setCompact(on)` calls `backend.setSetting("overlay_compact", on)`;
       `toggleCompact()` is `setCompact(!compact)`;
     - `geom` (lines 81-91) takes the key prefix (`compact_` or
       `overlay_`), the default size and the minimums from `compact`. In
       compact the default is about 420×220 (`Style.space`) at x =
       `winW - w - edgeGap`, y = `edgeGap`, with a minimum of about
       300×140;
     - `endGrab()` (line 105) and `resetGeom()` (line 113) write all four
       keys of the active prefix only;
     - the `PanelWindow` (line 286):
       - `keyboardFocus: root.compact ? WlrKeyboardFocus.None : WlrKeyboardFocus.OnDemand`;
       - anchors: all four edges in full; only `top` and `left` in
         compact. In compact, `margins.left`/`margins.top` are `geom.x`
         and `geom.y`, and `implicitWidth`/`implicitHeight` are `geom.w`
         and `geom.h`;
       - the `card` sits at 0,0 and fills the window in compact, and at
         `geom` in full (line 306);
       - `mask`: unchanged in full; in compact the whole (card-sized)
         window;
       - the scrim `Rectangle` and the click-outside `MouseArea` (lines
         300-302) get `&& !root.compact`;
       - `winW`/`winH` (lines 297-298) come from the screen
         (`win.screen.width`/`height`), not from the window's size. In
         compact the window is card-sized, so `geom`'s clamps would
         otherwise collapse.
     - inside `card`, when compact:
       - a compact header (`objectName: "compactHeader"`) with the same
         `MouseArea` as `Header.qml:49-56`: press, move, release
         (`endGrab`), double-click (`resetGeom`), then `IconButton`s
         `expandButton` (→ `setCompact(false)`) and `compactClose`
         (→ `close()`);
       - the existing `NowCard` (line 585) filling the rest, or a
         `UiText` (`objectName: "compactEmpty"`) saying "Listening…" or
         "No answer yet";
       - every full-layout item gets `visible: !root.compact`; the
         NowCard is reparented or bound so it shows in both views;
     - full view: `Shortcut { sequence: "Ctrl+."; enabled: root.opened && !root.compact; onActivated: root.setCompact(true) }`;
     - `open()` (line 123):
       - read `wasOpen = root.opened` before setting it;
       - `p.compact === true`: `setCompact(wasOpen ? !root.compact : true)`
         (the global key toggles an open overlay and opens a closed one
         in compact);
       - `p.library`, `p.meeting` and `openModelPicker()` (line 138) call
         `setCompact(false)` first;
       - `p.view === "answer"` keeps the current view;
       - `composer.focusInput()` (line 132) and `onLibraryChanged` (line
         28) skip it when compact.
   - `Header.qml`: a `compactButton` `IconButton` in `hdrRight` before
     `settings` (line 128), with a signal `compactClicked` that the
     overlay connects to `setCompact(true)`.
   - `shell/Library.qml:446`: also hide keys starting with `compact_`.

   → verify with `nix develop .#shell -c bash shell/tests/lint.sh` and
   step 4.
   Traps:
   - If `keyboardFocus`, the anchors or the size do not apply live while
     mapped, toggle `win.visible` around the switch, and record it under
     Deviations.
   - A drag in compact moves the surface's margins on every step. If
     that jitters on p620, move the card inside the window while
     dragging and set the margins on release (`endGrab`), and record it
     under Deviations.
3. **IPC and bind.**
   - `shell/Service.qml`: `function compact()` is
     `root.shell.summon("nixarchy.meetingai", "{\"compact\":true}")`, the
     same bridge as `meetings()` (line 289). `IpcHandler` gains
     `function compact(): string { root.compact(); return "ok"; }`. The
     toggle-or-open logic is in `Overlay.open()` (step 2), which sees
     whether it was already open.
   - `nix/hm-module.nix`:
     - `defaultKeybindings.compact = "SUPER + ALT + SHIFT + W"` (line
       93);
     - `keys.compact = [ "Meeting AI: compact view" "omarchy-shell meetingai compact" ]`
       (line 108);
     - the option description lists `compact` (line 376).
   - `flake.nix` `hm-binds` (line 299):
     - insert `[ "W" "compact" ]` **before** `[ "H" "pause" ]`, so
       `lib.init` still drops only `pause` for the `noPause` case;
     - rename `five` to `binds6` and fix the message.

   → verify with
   `nix build .#checks.x86_64-linux.hm-binds .#checks.x86_64-linux.shell`.
4. **Tests.**
   - `shell/tests/fake-daemon.py`:
     - `settings.get` includes the five keys (ints -1, bool false), and
       `settings.set` stores them with their JSON types;
     - `--compact` counts as live (line 81) and starts with
       `overlay_compact: true` and a streamed answer.
   - `shell/tests/harness-desktop.qml` (the streamed-answer and copy probe
     at line 68), new phases run after the existing ones:
     1. `toggleCompact()`: `compactHeader` and the `NowCard` are
        visible and hold the streamed answer's text, and `copyAnswer`
        copies it. The composer, transcript, Library and `compactButton`
        are not visible, and the composer has no `activeFocus`.
     2. In compact, while idle (not recording):
        - the window's anchors are top and left only;
        - its size equals the card's (`geom.w`×`geom.h`), and its
          margins equal `geom.x`/`geom.y`;
        - `winW`/`winH` still equal the screen size;
        - the scrim is not visible.
        Back in full, the window fills the screen again.
     3. Closed, then `open('{"compact":true}')`: opens in compact. The
        same payload again goes to full, and once more back to compact
        (the IPC verb's path).
     4. `open('{"meeting":"m1"}')` from compact lands in full with the
        Library at m1. `openModelPicker()` from compact lands in full.
        `open('{"view":"answer"}')` keeps compact.
     5. Geometry:
        - in compact, a drag and a resize send all four `compact_*`
          values and no `overlay_*`;
        - in full, distinct values send the four `overlay_*` values;
        - switching back restores each view's own rectangle;
        - double-clicking `compactHeader` resets only the `compact_*`
          keys (to -1).
   - `shell/tests/smoke.sh`: assert these phases from the harness output
     (`out.*` keys), and check the log for the `settings.set` payloads
     of phase 5.
   - `shell/tests/keys.sh` and `harness-keys.qml`:
     - `compactButton` joins the required Tab stops (line 37);
     - `Ctrl+.` in full sets compact, and in compact the harness
       confirms the composer cannot take focus.
   - `shell/tests/live-shots.sh`:
     - scenario `compact` maps to the live harness and passes
       `--compact`;
     - the crop function (line 50) uses the compact rectangle in this
       scenario: top right, 420×220 at `edgeGap`;
     - the geometry check (line 185) runs. `ci.sh` adds `compact` to the
       scenario list, which already runs at 100% and 150% with
       `MEETINGAI_GEOMETRY=1`.
     - The shot must contain the answer text (`GEO` dump) and sit at the
       expected top-right position at both scales.

   → verify with `nix develop .#shell -c bash shell/tests/ci.sh` (lint,
   smoke, keys, every shot with geometry). Red: phase 1 fails before
   step 2.
5. **README:** the compact view under the overlay section, and
   `SUPER + ALT + SHIFT + W` in the keys table (`README.md` `###
   Keybindings`, ~line 370). Regenerate the options block with
   `nix build .#docs` and paste it between the markers.

   → verify with `nix flake check`.

## Post-merge

1. In nixos_config, on a worktree:
   - bump meetingai in `flake.lock`;
   - PR, p620 test build, CI, merge, and `just p620` (announced);
   - restart the shell with the live Hyprland signature.
2. On p620:
   - `SUPER + ALT + SHIFT + W` toggles the views;
   - compact sits top right beside a browser window, and typing still
     reaches the browser;
   - a typed question answered in full is visible in compact;
   - drag, restart the shell: the position is kept.
3. Close #138.

## Tests

- `cargo test`, `cargo clippy -- -D warnings`.
- `nix develop .#shell -c bash shell/tests/ci.sh` (lint, smoke, keys,
  shots including compact).
- `nix flake check`.

## Rollback

Revert the PR. The new settings rows stay in the database and are
ignored by older builds, so no migration is needed.

## Deviations

- **Step 2, `winW`/`winH`:** these stay writable properties, because
  `harness-library.qml` sets them to simulate narrow screens. The full view
  sets them from the window as before; compact sets them from the screen
  (`win.syncArea()`).
- **Step 2, size binding:** the window's `implicitWidth`/`implicitHeight`
  read `geom` only in compact. Reading them in full made a binding loop
  through `winW`.
- **Step 2, default size:** compact's default size grows with the text
  size (`Style.space(420) * ts` × `Style.space(220) * ts`). The step 4 shot
  at 150% showed 420×220 leaves the answer 0.6 lines of room.
- **Step 2, Now card:** compact has its own `NowCard` instance
  (`compactNow`) rather than reparenting the full view's.
- **Step 2, `showLibrary()`:** it also switches to full, so every internal
  route to the Library leaves compact, not only `open()`'s payloads.
- **Step 2, Ctrl keys:** they moved into `ctrlKey(key)`, called by the
  card's `Keys.onPressed` (no `Shortcut`). The headless session has no key
  injector, so `harness-keys.qml` calls `ctrlKey(Qt.Key_Period)`. That
  checks the handler, not key delivery.
- **Step 4, shots:**
  - the crop is the monitor's top-right quarter, not the exact card
    rectangle;
  - "contains the answer" is a `COMPACT` dump from `harness-live.qml`:
    the answer must have at least two lines of room, using a new
    `NowCard.answerRoom`. The `GEO` dump lists only text that fits
    entirely in its clip, so it can't show a long, scrolling answer.
- **Codex diff review fixes:**
  - drags in compact use screen coordinates (`screenPt()`);
  - the preview and the confirm dialog are hidden in compact and kept
    for the full view;
  - `setCompact()` compares with the stored value;
  - errors show in compact;
  - screen size changes re-sync the area;
  - the compact Now card cannot collapse (`NowCard.collapsible`).

  On the test side:
  - the geometry phases check exact deltas, the header double-click, and
    the daemon's write log;
  - a drag step follows the moving window;
  - `meetingFull` checks the requested meeting's title;
  - the shots crop the layer itself on Hyprland and assert the
    top-right position.
- **Files added beyond the list:** `shell/NowCard.qml` (`answerRoom`) and
  `shell/tests/harness-live.qml` (the `COMPACT` dump).

## Evidence

- 1: `cargo test settings` → 28 passed; `cargo test` → all suites ok; `cargo clippy --all-targets -- -D warnings` → clean
- 1 red: `cargo test profiles_documents_live_prompt_reset_and_overlay_settings` with `compact_w` missing from `NUMERIC_SETTINGS` → `left: (String("-1"), Bool(false)) right: (Number(-1), Bool(false))`
- 2: `nix develop .#shell -c bash shell/tests/lint.sh` → exit 0
- 2 red: `bash shell/tests/smoke.sh` with `screenPt()` returning window coordinates → `FAIL (desktop): compact move (-40,+40) and resize (+30) must be saved to compact_* only`
- 3: `nix build .#checks.x86_64-linux.hm-binds .#checks.x86_64-linux.hm-layer-rules` → ok
- 4: `nix develop .#shell -c bash shell/tests/smoke.sh` → `smoke ok` (desktop: compact view, key, payloads and geometry)
- 4: `nix develop .#shell -c bash shell/tests/keys.sh` → `keys ok` (compactButton reached; Ctrl+. → compact without focus)
- 4: `SCENARIO=compact SCALE=100|150 MEETINGAI_GEOMETRY=1 bash shell/tests/live-shots.sh` → both exit 0
- 4 red: the same shots at 150% with the fixed 420×220 default → `FAIL (compact): the answer gets 0.6 lines of room, want at least 2`
- 5: `nix build .#checks.x86_64-linux.docs-match` → ok

## Review triage

- codex r1: 7 findings
- codex r1 F1 the IPC path cited `catchUp` (a daemon call), not the summon bridge; open/closed toggling is untested past the first step => fixed (step 3 uses summon like `meetings()`; step 2 `open()` reads `wasOpen`; step 4 phase 3 goes closed→compact→full→compact)
- codex r1 F2 a header-only compact view would pass; no Now card, focus or idle-mask check => fixed (step 4 phases 1-2 use the streamed-answer and copy probe, composer `activeFocus` and the idle mask)
- codex r1 F3 only x/y checked on drag, so a resize or reset could hit the full view's keys; the save function is `endGrab()` => fixed (step 2 names `endGrab`/`resetGeom` and the header MouseArea handlers; step 4 phase 5 checks all four keys in both views and the reset)
- codex r1 F4 shots assume a centred 900×760 crop, the geometry check needs MEETINGAI_GEOMETRY, and `--compact` is not a live fixture => fixed (step 4: crop, live mapping, ci.sh at both scales with geometry)
- codex r1 F5 the header controls are in `Header.qml`, keys.sh needs the new stop, and `openModelPicker()` is a separate entry point => fixed (files list; step 2 Header.qml and `openModelPicker`; step 4 keys checks)
- codex r1 F6 the Rust model test can't catch a missing `NUMERIC_SETTINGS` entry; the array length and the exhaustive literal were unnamed => fixed (step 1 daemon JSON-type test, length 41→46, literal at line 624)
- codex r1 F7 appending `compact` after `pause` breaks `lib.init five` => fixed (step 3 inserts it before `pause`)
- codex-diff r1: 10 findings
- codex-diff r1 F1 [blocker] compact drags used window coordinates while the window moves => fixed (`screenPt()`; harness drag step that follows the window; red run)
- codex-diff r1 F2 [blocker] the preview and the confirm dialog stayed over the compact card => fixed (hidden in compact, kept for full)
- codex-diff r1 F3 a Library or meeting payload before settings load could reopen compact => fixed (`setCompact` compares with the stored value)
- codex-diff r1 F4 a failed answer showed "No answer yet" in compact => fixed (the error shows the card)
- codex-diff r1 F5 a resolution change on the same screen left stale bounds => fixed (screen width/height changes re-sync)
- codex-diff r1 F6 the geometry checks passed a move that did nothing, skipped the double-click and the daemon writes => fixed (exact deltas, header double-click, daemon log)
- codex-diff r1 F7 the surface and routing checks were loose (one anchor, screen size, meeting) => fixed (all four anchors, real screen size, the meeting's title); composer `activeFocus` rejected: the layer's keyboard focus None is what keeps keys away
- codex-diff r1 F8 on Hyprland the crop took a quarter of the card-sized layer and position was not asserted => fixed (crop the layer itself; COMPACT dumps assert top right)
- codex-diff r1 F9 the compact Now card offered a collapse button that did nothing => fixed (`collapsible: false`)
- codex-diff r1 F10 a wrong summon payload raised NameError before `bad` existed => fixed (checked after `bad` is built)
