---
status: approved
issue: 159
intent: intent/2026-12-09-159-compact-meters.md
---

# Spec: compact view, frosted card with live audio meters

## Design

Shell only. No daemon, protocol or Nix change.

### Frosted card (`shell/Overlay.qml`)

- The card's colour is `root.solid` today, an opaque copy of the theme's
  popup background (`Overlay.qml:48`, used at `:385`).
- In compact it becomes the same colour at alpha 0.55
  (`Qt.alpha(root.solid, 0.55)`); the full view keeps `root.solid`.
- The border stays as it is, so the card's edge is visible over any video.
- Blur comes from the existing opt-in `layerRules.blur` rule on the
  `nixarchy-meetingai` namespace (`nix/hm-module.nix:492`). Nothing is
  added for it.
- Text keeps its colours. Over bright video the frosted background plus the
  theme's text colour is the readability floor; no text shadow is added.

### Level history (`shell/Client.qml`)

- The `levels` case (`Client.qml:378`) already sets `micLevel` and
  `systemLevel`. It also emits a new `signal levels(real mic, real system)`,
  so a meter sees every sample, including repeats of the same value.
- No timer is added. The daemon sends levels about five times a second while
  recording and none when it stops.

### The meter (`shell/LevelMeter.qml`, new)

- One row per side: a short label (**You** or **Them**) and 24 thin bars,
  newest on the right, which is about the last 5 seconds.
- Each `levels` signal shifts the history left and appends the new value.
  The bars bind their height to the history; a bar has a minimum height of
  2 px, so silence shows as a flat line.
- **Muted or paused:** when that side is off (`state.mic === false` or
  `state.system === false`) or the recording is paused (`state.paused`),
  new samples are taken as 0 and the bars are drawn in the dimmed grey used
  elsewhere (`metrics.dim` opacity).
- **Reduce motion** (`Style.reduceMotion` or the app setting, as
  `Header.qml:42` checks it): the history is not kept; the row shows one
  wide bar at the current level.
- The history is cleared when recording stops, so a new recording does not
  start with old bars.
- Colours: the theme's accent for You and the popup text colour for Them,
  as the transcript tells the two sides apart. No new colour tokens.

### Placement in the compact view

- One line between the compact header and the Now card: the You meter on
  the left half and the Them meter on the right half.
- It shows only while recording. When not recording the line is not there,
  and the card looks as it does today.
- The Now card's height subtracts the meter line, so an answer still fits.
  The minimum compact height (140) does not change.
- "Listening…" stays under the meters until there is an answer.

## Alternatives rejected

- **Fully clear background or an opacity setting:** the owner chose frosted
  glass with no setting.
- **A pulsing ring or a waveform line:** the owner chose bar meters.
- **A timer that samples `micLevel` and `systemLevel`:** it adds work when
  nothing changes and misses repeated values. The event carries every
  sample already.
- **Meters in the full view too:** the full view shows the transcript
  moving, and the intent keeps it unchanged.

## Risks

- **Readability** over bright video at 0.55 alpha without blur. The owner
  can turn on `layerRules.blur`; a higher alpha is a one-line change.
- **Screenshots and shares** still show the overlay black with
  `layerRules.noScreenShare` on. That is intended (#144).
- **Load:** 48 small rectangles repainting five times a second, only while
  compact and recording.
- Hosts: p620 only; nixos_config gets the lock bump.

## Verification

- **Shell harness (`shell/tests/harness-desktop.qml` with the fake daemon,
  which already sends `levels` events):**
  - compact and recording: both meters exist; after some level events
    their bar heights differ from each other and change over time;
  - the card's colour alpha is 0.55 in compact and 1 in full;
  - mic muted: the You bars are flat and dimmed, the Them bars still move;
  - reduce motion: each meter has a single bar;
  - stopping the recording hides the meters and clears their history;
  - the existing compact checks still pass (focus, geometry, answer room).
- **Shell suites:** `smoke.sh`, `lint.sh` and `keys.sh` pass.
- **After deploy on p620**, the owner checks during a call that the card is
  see-through, the bars move with each side's voice, and muting the mic
  flattens the You row.
