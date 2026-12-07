# Hiding the overlay from screen shares (#144)

Hyprland 0.57.0 (built 2026-11-04, commit `64bde62`), p620 with two
2560×1440 monitors (DP-1, DP-3), 2026-12-07.

## What was tried

With the overlay open (full view, empty session), a runtime layer rule:

```bash
hyprctl eval 'hl.layer_rule({ match = { namespace = "^nixarchy-meetingai$" }, no_screen_share = true })'
```

Hyprland replied `ok`. `hyprctl layers` showed the overlay's layer at
`0,0 2560x1440` on DP-1.

## What the capture showed

| Capture | Rule on | Result |
|---|---|---|
| `grim`, whole desktop | no | overlay visible |
| `grim`, whole desktop | yes | **DP-1 entirely black**, DP-3 intact |
| `grim` after `hyprctl reload` | removed | overlay visible again |

`no_screen_share` hides the whole layer surface, not just what is drawn on
it. The full view's surface covers its monitor (it needs that for the
dimmed background and click-outside-to-close), so the rule blanks the
monitor.

No browser share was taken at this point: the `grim` result already ruled
out the full view.

## Decision

The owner chose to tie the option to the compact view (#138). Compact's
surface is only as big as its card, so the rule should hide just the card.
`layerRules.noScreenShare` is opt-in, and its description says that the full
view blanks its monitor while open.

## After deploy (compact view)

To be filled in after #138 and #144 are deployed on p620 with the option
on:

- compact open, `grim`: _pending_
- compact open, browser `getDisplayMedia` share of the whole screen: _pending_
- full open, `grim`: _pending_ (expected: that monitor black)
