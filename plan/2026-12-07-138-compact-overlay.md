---
status: draft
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
  `OnDemand` in full. In compact the `mask` is always the card, with no
  scrim and no click-outside-to-close.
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

1. **Settings** in `src/core/models/settings.rs`:
   - fields after `overlay_h` in `Settings` (line 180+): `compact_x`,
     `compact_y`, `compact_w` and `compact_h` (`i32`, default -1), and
     `overlay_compact` (`bool`, default false);
   - load: `int("compact_*")` and `flag("overlay_compact", …)` (~line
     429);
   - pairs: add them beside `overlay_*` (~line 516), with `.max(-1)` on
     the ints;
   - update the "Writes all 39 setting keys" doc count;
   - extend `overlay_geometry_defaults_to_minus_one_and_round_trips`
     (line 552) to the compact keys and `overlay_compact`.
   - `src/daemon/session.rs:147`: `NUMERIC_SETTINGS` gains the four
     `compact_*` keys (array length 12). `settings.set` accepts them
     because `settings_map` is built from the same pairs.

   → verify by `cargo test settings`; then `cargo test` and `cargo clippy -- -D warnings`.
   Red: before the change, the extended test fails to compile or fails.
   Traps: keep `overlay_compact` out of `NUMERIC_SETTINGS`.
2. **Compact view** in `shell/Overlay.qml`:
   - `readonly property bool compact: backend.settings.overlay_compact === true || backend.settings.overlay_compact === "true"`,
     set through a `setCompact(on)` function that calls
     `backend.setSetting("overlay_compact", on)`;
   - the `geom` block (lines 81-91) picks the key prefix (`compact_` or
     `overlay_`), the default size and the minimums from `compact`. The
     compact default x is `winW - w - edgeGap` and y is `edgeGap`;
   - `saveGeom` and `resetGeom` (lines 109-113) use the active prefix;
   - the `PanelWindow` (line 286):
     - `keyboardFocus: root.compact ? WlrKeyboardFocus.None : WlrKeyboardFocus.OnDemand`;
     - `mask: Region { item: (backend.recording || root.compact) ? card : full }`;
     - the scrim and the click-outside `MouseArea` are disabled when
       `compact`;
   - inside `card`: when `compact`, show a compact header row
     (`objectName: "compactHeader"`, a drag area through the same
     `beginGrab` and `dragTo`, then expand and close `IconButton`s) and
     the `NowCard` filling the rest, or the empty-state `UiText`. The
     full layout's items get `visible: !root.compact`;
   - full header: a compact `IconButton` (`objectName: "compactButton"`)
     and a `Shortcut { sequence: "Ctrl+."; enabled: !root.compact }`;
   - `open()` (line 123): the `library`, `meeting` and model-picker paths
     call `setCompact(false)` first;
   - `shell/Library.qml:446`: also filter keys starting with `compact_`.

   → verify with `nix develop .#shell -c bash shell/tests/lint.sh`, plus
   step 4's smoke.
   Traps: the composer must not get focus in compact (`Qt.callLater`
   focusInput in `open()` and `onLibraryChanged` is skipped there). If
   `keyboardFocus` does not apply live while mapped, toggle
   `win.visible` around the change, and record it under Deviations.
3. **IPC and bind:**
   - `shell/Service.qml`:
     - `function compact()`: if the overlay is closed, summon it with
       `{"compact":true}`; otherwise call the overlay's toggle;
     - `IpcHandler` gains `function compact(): string`;
   - `Overlay.qml`'s `open()` handles `p.compact === true` with
     `setCompact(true)`, and exposes `toggleCompact()` for the service,
     the way `catchUp` reaches it;
   - `nix/hm-module.nix`:
     - `defaultKeybindings.compact = "SUPER + ALT + SHIFT + W"`;
     - the `keys.compact` entry is
       `[ "Meeting AI: compact view" "omarchy-shell meetingai compact" ]`;
     - the option description lists `compact`;
   - `flake.nix` `hm-binds`: add `[ "W" "compact" ]` and update the
     message ("six").

   → verify with
   `nix build .#checks.x86_64-linux.hm-binds .#checks.x86_64-linux.shell`.
   Traps: check how `meetings()` reaches the overlay (`root.shell.summon`
   with a payload) and reuse that path; no new socket command.
4. **Tests:**
   - `shell/tests/fake-daemon.py`: `settings.get` includes the five new
     keys (-1 and false), and `settings.set` stores them.
   - `shell/tests/smoke.sh`, with a new block in the desktop harness
     (`harness-desktop.qml`) or a new case:
     1. after `toggleCompact()`, `compactHeader` is visible, and the
        composer, transcript and Library are not;
     2. the IPC `compact` on a closed overlay opens it in compact;
     3. `open('{"meeting":"m1"}')` from compact lands in full with the
        Library at m1;
     4. a drag in compact sends `settings.set` for `compact_x` and
        `compact_y`, not `overlay_*`.
   - `shell/tests/live-shots.sh` and `ci.sh`: a `compact` scenario (the
     live fixture with compact on) at 100% and 150%, with geometry checks
     showing that nothing clips at the default size.

   → verify:

   ```bash
   nix develop .#shell -c bash shell/tests/smoke.sh
   SCENARIO=compact bash shell/tests/live-shots.sh <out>
   ```

   Red: case 1 fails before step 2.
5. **README:** the compact view under the overlay section, and the new
   key in the keys table. Regenerate the options block with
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

None yet.

## Evidence

## Review triage
