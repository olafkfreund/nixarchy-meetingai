---
status: approved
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
- **History as a JS array property.** A Repeater over `24`, with each
  bar's height bound to its history entry, right-aligned. The array is
  replaced on each sample, which re-evaluates the bindings once per
  sample. No history is kept while the meter is hidden, still or stopped;
  it is cleared on every recording transition and when reduce motion
  turns on.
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
     - `readonly property real level`: `off ? 0 : (side === "mic" ?
       daemon.micLevel : daemon.systemLevel)` (the single bar's value);
     - `Connections { target: root.daemon }`:
       - `function onLevels(mic, system)` appends `off ? 0 : (side ===
         "mic" ? mic : system)` and keeps the last `bars` values. It does
         nothing when `still`, when `!root.visible` or when
         `!daemon.recording`, so a hidden or reduced meter does no work;
       - `function onRecordingChanged()` sets `history = []` on every
         recording transition, whatever `off` was (a muted or paused stop
         included);
     - `onStillChanged`: `history = []` when it turns on;
     - layout:
       - a `UiText` label (**You** / **Them**, caption size, dim) of fixed
         width `labelW`;
       - an `Item { id: barArea; x: labelW; width: root.width - labelW;
         height: root.height }` holding the Repeater of `bars`
         bottom-aligned `Rectangle`s, each `width: barArea.width /
         root.bars - 1` and `x: index * barArea.width / root.bars`;
       - bar `i` shows `history[history.length - bars + i]` when that index
         is ≥ 0, else 0, so samples fill from the right and missing ones
         sit at the 2 px floor; `height: Math.max(2, value * barArea.height)`;
       - with `still`, the Repeater is hidden and a single `Rectangle`
         (`objectName: "levelBar"`) has `width: Math.max(2, root.level *
         barArea.width)`;
     - `opacity: off ? theme.dim : 1`;
     - objectNames `"meter_" + side`, and `"bar" + index` on each bar.
   - `shell/Overlay.qml`:
     - card `color` (`:385`): `root.compact ? Qt.alpha(root.solid, 0.55)
       : root.solid`;
     - in `compactView` (`:401`) between `compactHeader` and `compactNow`:
       a `Row { id: compactMeters; objectName: "compactMeters";
       width: compactView.width; height: metrics.caption * 1.4; spacing:
       Style.spacing.sm; visible: backend.recording }` with two
       `LevelMeter`s, each `width: (compactMeters.width -
       compactMeters.spacing) / 2; height: compactMeters.height`;
     - `compactNow.height` (`:448`): subtract
       `(compactMeters.visible ? compactMeters.height + compactView.spacing : 0)`;
     - extend `compactDump()` (`:235`) with `cardAlpha: card.color.a`.
   - `shell/tests/harness-desktop.qml`: new phases 83–92, inserted before
     the final dump (`:251`–`:252`). The dump and `Qt.quit()` move to the
     last phase; `noBriefWhileRecording` and `summonedBrief` stay recorded
     in phase 82.
     Each check reads the overlay one phase (400 ms) after the cast it
     depends on, because the fake daemon relays casts to the overlay's own
     client. The meter objects are found while visible, in phase 84, and
     kept in harness properties, so later phases can read their `history`
     even after they are hidden.
     - **83:** `test.recording {on:true}`; `svc.compact()`; cast one
       `levels` event (mic 0.9, system 0.5).
     - **84:** find and keep `meter_mic` and `meter_system`; record
       `out.first`: `bar23` of the mic meter is the tallest, and bars 0–22
       are at the 2 px floor. Cast 29 more `levels` (mic rising
       0.1→0.9, system constant 0.5).
     - **85:** record `out.meters`:
       - `compactMeters` visible;
       - 24 bars in each meter;
       - the mic bars are not all equal;
       - the system bars are all equal and above the floor;
       - `cardAlpha` is about 0.55.

       Cast an answer (the existing answer scenario), so the Now card has
       text.
     - **86:** record `out.room`: `answerRoom / answerLine >= 2` (from
       `compactDump()`) with the meters visible. Cast `state {mic:false}`.
     - **87:** cast 24 `levels` with mic 0.8 and system alternating
       0.2/0.7.
     - **88:** record `out.muted`:
       - the mic bars are all at the floor and the meter's opacity is
         dimmed;
       - the system `bar23` and `bar22` differ, and both are above the
         floor.

       Cast `state {mic:true}`.
     - **89:** `setSetting("reduce_motion", true)`; cast one `levels` (mic
       0.6).
     - **90:** record `out.still`: each meter's history is empty, the bars
       are hidden, and the mic `levelBar` width is about 0.6 of its area.
       `setSetting("reduce_motion", false)`; cast `state {mic:false}`;
       then `test.recording {on:false}`, so the stop happens while muted.
     - **91:** record `out.stopped`: `compactMeters` is not visible, and
       both kept meters have `history.length === 0`. Open the full view.
     - **92:** record `out.fullAlpha` as `compactDump().cardAlpha === 1`;
       then the dump and `Qt.quit()`.

     The phases end at about 37 s of the 50 s desktop timeout
     (`smoke.sh:275`).
   - `shell/tests/smoke.sh`: in the desktop checks, assert `first`,
     `meters`, `room`, `muted`, `still`, `stopped` and `fullAlpha` from the harness JSON,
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

- Step 1: the harness phases run 83–96, not 83–92. Phase 91 adds a
  `refilled` check (the history refills after Reduce motion turns off).
  Phases 91–94 were added after the diff review (see Review triage):
  `pausedFlat` (a pause right after speech) and `reopenedClear` (compact,
  then full, then compact again). Then the muted stop, and `fullAlpha` in
  phase 96.
- Step 1, after the diff review: an off meter (muted, paused) draws every
  bar at the floor at once, instead of waiting for zero samples. A pause
  sends no samples. A hidden meter also clears its history.
- Step 1: phase 85 casts a long `answer.delta` instead of reusing the
  existing short answer. The fake's answer is one line, so `answerRoom`
  measured the answer's length rather than the room under the meters.
  With the long answer, the default compact card has 4.3 lines of room
  with the meters showing.
- Step 1: an off meter is also tinted grey (`popups.text` at alpha 0.35),
  besides `opacity: theme.dim`. The spec asks for flat grey bars, and the
  theme's `dim` is 0.9, which alone barely changes the colour.

## Evidence

- 1: 19a34c7
- 1: `nix develop .#shell -c bash shell/tests/smoke.sh` → smoke ok (desktop: first, meters, room, muted, still, refilled, stopped, fullAlpha all as wanted)
- 1: `nix develop .#shell -c bash shell/tests/lint.sh` → rc 0, 14 warnings, the same count as before this change
- 1: `nix develop .#shell -c bash shell/tests/keys.sh` → keys ok (150 stops, 20 named items)
- 1 red: `smoke.sh with HEAD's Client.qml and Overlay.qml and no LevelMeter.qml` → FAIL (desktop): TypeError: Cannot read property 'history' of null
- 1: d1b9b02
- 1: `nix develop .#shell -c bash shell/tests/smoke.sh` after d1b9b02 → smoke ok (pausedFlat, reopenedClear also as wanted)
- 1: `nix develop .#shell -c bash shell/tests/lint.sh` after d1b9b02 → rc 0, 14 warnings, unchanged
- 1 red: `smoke.sh with 19a34c7's LevelMeter.qml` → FAIL (desktop): pausedFlat: want True, got False; reopenedClear: want True, got False
- 2: c08cbc1
- 2: `README.md` → the Compact view paragraph describes the see-through card, the You and Them meters, muted or paused, and Reduce motion

## Review triage

- codex r1: 5 findings
- codex r1 F1 [blocker] history not cleared when stopping while muted or paused (onOffChanged does not fire) => fixed (plan draft: onRecordingChanged clears on every transition; phase 90 stops while muted, 91 checks both histories)
- codex r1 F2 [blocker] phases read results before the overlay receives cast events; hidden items not findable => fixed (plan draft: each check one phase after its cast; meters kept from phase 84)
- codex r1 F3 [blocker] reduced motion still accumulates history; hidden meters process samples => fixed (plan draft: no history while still, hidden or stopped; cleared when still turns on; phase 90 checks the empty history and the bar width)
- codex r1 F4 [blocker] meter row width circular; unqualified width; no rendering rule for an empty history => fixed (plan draft: row width from compactView, barArea, right-aligned samples with a floor; phase 84 checks bar23)
- codex r1 F5 [blocker] checks could pass with a frozen Them meter or no answer room => fixed (plan draft: alternating system levels while muted, answerRoom/answerLine >= 2 with meters visible)
- codex-diff r1: 2 findings
- codex-diff r1 F1 pausing after speech leaves the meters frozen at their last heights, since a pause sends no samples => fixed (d1b9b02)
- codex-diff r1 F2 leaving compact keeps the history, so returning shows a stale waveform => fixed (d1b9b02)
