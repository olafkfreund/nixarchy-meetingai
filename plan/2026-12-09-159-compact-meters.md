---
status: draft
issue: 159
spec: spec/2026-12-09-159-compact-meters.md
tiers:
  1: "standard — a new QML component, a Client signal and the compact card layout, with new desktop harness checks"
  2: "light — one README paragraph, checked by reading and the diff review"
reviewers:
  - codex      # plan reviewer (manager is Claude): read-only second-opinion on this draft
  - codex-diff # diff reviewer: Claude implements every step; a fresh Codex review gets only the plan, the diff and the contract
files:
  - plan/2026-12-09-159-compact-meters.md
  - shell/Client.qml
  - shell/LevelMeter.qml
  - shell/Overlay.qml
  - shell/tests/harness-desktop.qml
  - shell/tests/smoke.sh
  - README.md
dependencies: []
---

# Plan: compact view, frosted card with live audio meters

Both steps stay with the manager: step 2 describes step 1, and step 1 is
small enough that a fresh worker would cost more than it saves. So
`coders:` is empty.

## Approved decisions (from the spec)

- Shell only; no daemon, protocol or Nix change.
- **Card:** in compact, `Qt.alpha(root.solid, 0.55)`; the full view keeps
  `root.solid`.
  - The border is unchanged.
  - Blur only through the existing opt-in `layerRules.blur`.
  - No text shadow.
- **Signal:** `Client.qml` emits `signal levels(real mic, real system)` in
  its `levels` case (`:378`), beside the existing `micLevel` and
  `systemLevel`. No timer.
- **`LevelMeter.qml`:**
  - one row per side: a label (**You** / **Them**) and 24 bars, newest on
    the right, each at least 2 px high;
  - each signal shifts the history and appends the new value;
  - a muted side (`state.mic === false` / `state.system === false`) or a
    paused recording (`state.paused`) appends 0 and draws dimmed;
  - **Reduce motion** (`Style.reduceMotion` or `reduce_motion`): one
    wide bar at the current level, with no history;
  - the history is cleared when recording stops;
  - colours: the theme accent for You, the popup text colour for Them.
- **Placement:** one line between the compact header and the Now card, You
  on the left half and Them on the right.
  - It is shown only while recording.
  - The Now card's height subtracts it; the minimum compact height stays
    140.
  - "Listening…" stays under it.
- **Not changed:**
  - the full view;
  - `layerRules.noScreenShare`, so screenshots and shares stay black (#144).

## Plan-level decisions (the review should check them)

- **The meter takes its side as a property** (`side: "mic" | "system"`),
  and reads `daemon.state` and `daemon.levels` itself. Overlay places two
  of them in a `Row`. This avoids two near-identical components.
- **History as a JS array property.** A Repeater over `24` with each bar's
  height bound to `history[index]`. The array is replaced on each
  sample, which re-evaluates the bindings once per sample.
- **Colours:** You uses `Commons.Color.accent`, the colour the
  transcript already uses for your own rows (`Transcript.qml:136`); Them
  uses `Commons.Color.popups.text`. No new token.
- **Tests:**
  - drive levels with `test.cast` `levels` events in the desktop harness,
    so the values are fixed and not the fake daemon's sine thread;
  - mute through a cast `state` event with `mic: false`;
  - reduce motion through the overlay client's `setSetting("reduce_motion",
    true)` (`harness-desktop.qml:48`, `overlayClient`), then set it back.

## Steps

1. Meters and the frosted card.
   - `shell/Client.qml`:
     - add `signal levels(real mic, real system)` beside the other
       signals (`:37`–`:63`);
     - in `case "levels"` (`:378`), after setting the two properties, call
       `root.levels(root.micLevel, root.systemLevel)`.
   - `shell/LevelMeter.qml` (new), in the house style of `Sources.qml`
     (`pragma ComponentBehavior: Bound`, the qmllint comment,
     `qs.Commons` imports):
     - properties: `required property var daemon`,
       `required property var theme`, `property string side: "mic"`,
       `property int bars: 24`, `property var history: []`;
     - `readonly property bool off`: `!daemon.recording ||
       daemon.state.paused === true || daemon.state[side] === false`;
     - `readonly property bool still`: `Style.reduceMotion ||
       daemon.reduceMotion`;
     - `Connections { target: daemon; function onLevels(mic, system) … }`
       pushes `off ? 0 : (side === "mic" ? mic : system)` and keeps the
       last `bars` values;
     - `onOffChanged`: when `!daemon.recording`, set `history = []`;
     - layout: a `UiText` label (**You** / **Them**, caption size, dim),
       then the Repeater of bars (bottom-aligned `Rectangle`s, width
       `(width - label) / bars - 1`, height `max(2, level * rowHeight)`).
       With `still`, a single `Rectangle` whose width follows the current
       level instead;
     - `opacity: off ? theme.dim : 1`;
     - objectNames `"meter_" + side`, and `"bar" + index` on each bar.
   - `shell/Overlay.qml`:
     - card `color` (`:385`): `root.compact ? Qt.alpha(root.solid, 0.55)
       : root.solid`;
     - in `compactView` (`:397`) between `compactHeader` and `compactNow`:
       a `Row` with `objectName: "compactMeters"`,
       `visible: backend.recording`, `height: metrics.caption * 1.4`, and
       two `LevelMeter`s each `width: (parent.width - spacing) / 2`;
     - `compactNow.height` (`:448`): subtract
       `(compactMeters.visible ? compactMeters.height + parent.spacing : 0)`;
     - extend `compactDump()` (`:235`) with `cardAlpha: card.color.a`.
   - `shell/tests/harness-desktop.qml`: new phases 83–87 before the final
     dump, now at `:247`. The dump moves to the last new phase; the
     existing `noBriefWhileRecording` and `summonedBrief` stay.
     - **83:** `test.recording {on:true}`, open compact
       (`svc.compact()`), then cast 30 `levels` events with fixed values
       (mic rising 0.1→0.9, system constant 0.5).
     - **84:** record `out.meters`:
       - `compactMeters` visible;
       - 24 bars in each meter;
       - the mic bars' heights are not all equal;
       - the system bars are all equal and above the 2 px floor;
       - `cardAlpha` is about 0.55.
     - **85:** cast `state` with `mic: false`, then 24 more levels; record
       `out.muted`: the mic bars are all at the floor and the meter is
       dimmed, while the system bars still have height.
     - **86:** `setSetting("reduce_motion", true)`; record `out.still`:
       each meter has one bar. Then set it back.
     - **87:** `test.recording {on:false}`; record `out.stopped`:
       `compactMeters` is hidden and the history is empty. Open the full
       view; record `out.fullAlpha === 1`. Then the dump and `Qt.quit()`.
   - `shell/tests/smoke.sh`: in the desktop checks, assert `meters`,
     `muted`, `still`, `stopped` and `fullAlpha` from the harness JSON,
     beside the existing `compactOpen` checks.

   → verify by `nix develop .#shell -c bash shell/tests/smoke.sh`, then
   `nix develop .#shell -c bash shell/tests/lint.sh`, then
   `nix develop .#shell -c bash shell/tests/keys.sh` (run one after the
   other, not together). The red run: the new smoke checks fail before
   the QML change.

   Traps:
   - `git stash` is denied: red runs edit with sed and revert;
   - the harness `texts()` collects hidden items, so check `visible`;
   - shell probes use headless.sh and never start quickshell directly;
   - no `pkill -f` without an anchored pattern;
   - no artificial load on p620.

2. `README.md`: in **During a meeting**, the **Compact view** paragraph
   (around `:146`) gets one sentence:
   - the compact card is see-through and, while recording, shows two
     moving meters, **You** and **Them**;
   - a muted or paused side goes flat;
   - Reduce motion shows the current level only.

   → verify by reading the rendered paragraph and the diff review (README
   prose has no automated check).
   Traps: no meeting content in docs.

## Post-merge

1. Bump nixos_config:
   - a worktree from origin/main;
   - `nix flake update nixarchy-meetingai`;
   - a PR, merged when green;
   - `git pull --ff-only` in `~/.config/nixos`.
2. Deploy p620:
   - announce on the agent bus, then `AGENT_BUS_ANNOUNCED=1 just p620`;
   - restart the shell only (no daemon change), and only when no meeting
     is recording.
3. During the next call, the owner checks that the card is see-through, the
   bars move with each side, and muting the mic flattens You.

## Tests

- `nix develop .#shell -c bash shell/tests/smoke.sh` → all checks pass,
  including the new desktop ones.
- `lint.sh` and `keys.sh` pass.
- No Rust change, so `cargo test` is not required; CI runs it anyway.

## Rollback

Revert the merge commit in meetingai and bump nixos_config again. No data
or settings are written, so nothing needs cleaning up.

## Deviations

None yet.

## Evidence

## Review triage
