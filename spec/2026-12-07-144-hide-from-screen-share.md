---
status: approved
issue: 144
intent: intent/2026-12-07-144-hide-from-screen-share.md
---

# Spec: opt-in hiding of the overlay from screen sharing

## Design

### What the live check found (2026-12-07, Hyprland 0.57.0)

`hyprctl eval 'hl.layer_rule({ match = { namespace = "^nixarchy-meetingai$" }, no_screen_share = true })'`
was accepted. A `grim` capture with the overlay open then showed the
**whole monitor the overlay was on (DP-1) black**, and the other monitor
intact. After `hyprctl reload` the overlay showed again.

The rule hides the entire layer surface, not just the card. The full
overlay's surface fills its monitor (2560×1440): it needs that size for
the dimmed background and for click-outside-to-close. So in the full
view the rule blanks the whole monitor, which fails the original "rest
of the screen intact" test. The owner chose to tie the feature to the
compact view (#138).

### The option, tied to the compact view

- **#138 makes the compact view's layer surface only as big as its
  card.** The compact view has no dimmed background and no
  click-outside, so it doesn't need the full-screen surface. This is an
  amendment to #138's plan; it needs no change to #138's spec, which
  already has only the card taking input in compact.
- **`layerRules.noScreenShare`**, off by default, next to
  `noAnimation` and `blur` in `nix/hm-module.nix`. It writes
  `hl.layer_rule({ match = { namespace = "^nixarchy-meetingai$" }, no_screen_share = true })`
  into `meetingai-binds.lua`.
- With it on:
  - **compact view:** only the card is hidden from shares and
    screenshots;
  - **full view:** the monitor the overlay is on shows black in shares
    and screenshots for as long as it is open. Hyprland matches layer
    rules by namespace only, and both views share one.
  - The option text and the README say both plainly: use the compact
    view while presenting.
- `flake.nix`'s `hm-layer-rules` check: `no_screen_share` is absent by
  default and from the noAnimation-only and blur-only outputs, and
  present with the option on.
- **Order:** #144 merges after #138, and is checked on p620 after both
  deploy:
  - with the option on and compact open: a `grim` capture and a browser
    screen share (Chromium `getDisplayMedia`) of the whole screen show
    the card's area hidden, and the rest of that monitor intact;
  - with the full view open: that monitor is black, as documented.
- The eval result goes in `docs/eval/2026-12-screen-share-layer.md`:
  the version, the command, what each capture showed. No screenshots
  with meeting content are committed.

## Alternatives rejected

- **Hide the overlay automatically when a share starts** (watch the
  portal or PipeWire for a screencast). More code, and it would hide the
  answers exactly when the user is presenting and may want them; the
  intent asks for an opt-in rule.
- **On by default.** A hidden region can confuse the other side, and the
  user loses their own screenshots of the overlay.
- **A window rule.** The overlay is a layer surface, not a window, so a
  window rule never matches it.
- **Record and close** (the spec's earlier not-working branch). The owner
  chose to tie the option to the compact view instead.
- **A card-sized surface in the full view too.** The dimmed background
  and click-outside-to-close would need reworking, which is the biggest
  change for the least gain.
- **A second namespace for compact, so the rule matches only compact.**
  #138 rejected a second layer surface: every rule would be written
  twice, and the two views' state would be split.

## Risks

- p620's desktop only.
- **Full view blanks its monitor with the option on.** That is
  documented and opt-in, but a user who forgets can show the other side
  a black monitor. The option text says so.
- **Portal and `grim` may differ.** Hyprland might hide the layer from
  the portal share but not from `grim`, or the other way round. The
  post-deploy check records both. If the browser share still shows the
  compact card, the option text names what it does hide, or the option
  is withdrawn before #144 is closed.
- **Resizing a mapped layer surface.** #138 must show that moving and
  resizing a card-sized surface works on Quickshell; that is #138's risk.
- **A future Hyprland may rename the field.** The flake check only
  proves the line is written. The README names the Hyprland version
  that was checked.

## Verification

- `nix flake check` passes (`hm-layer-rules`, the README options
  check).
- On p620, after #138 and #144 deploy with the option on:
  - compact open: a `grim` capture and a browser screen share hide the
    card's area only;
  - full open: the monitor is black, as documented;
  - option off (`hyprctl reload` after unsetting it): everything shows.
