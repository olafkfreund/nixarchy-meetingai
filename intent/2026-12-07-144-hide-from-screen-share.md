---
status: approved
issue: 144
author: olafkfreund
---

# Intent: opt-in hiding of the overlay from screen sharing

## Problem

When the user shares their screen in the meeting being transcribed, the
MeetingAI overlay is shared too: the other side sees the live transcript
and the suggested answers. #127 dropped a fix because no rule for it was
found then.

The installed Hyprland (0.57.0) has a `no_screen_share` rule property
(the string is in the binary). Omarchy uses it in **window** rules for
password managers. The overlay is a **layer surface** (namespace
`nixarchy-meetingai`), and nothing shows yet whether Hyprland applies the
property to layers.

## Proposed outcome

Either:

- an opt-in Home Manager option, `layerRules.noScreenShare` (off by
  default), next to #127's `layerRules.blur` and `layerRules.noAnimation`.
  With it on, a screen share taken while the overlay is open does not show
  the overlay, and the user's own screen still does; or
- if Hyprland does not honour the property on layers, a recorded result
  (what was tried, what the share showed), the README saying the overlay
  is visible in shares, and the issue closed with no option added.

## Affected users and systems

- `nix/hm-module.nix` (the generated `~/.config/hypr/meetingai-binds.lua`)
  and its flake check; README.
- p620, the only host that imports meetingai. The live check needs a
  screen share on p620's desktop.

## Constraints

- Off by default: a share that hides part of the screen can confuse the
  other side, so it is the user's choice.
- No change to the overlay's QML or the daemon.
- The live check reloads Hyprland rules on p620: announce on the agent
  bus first, and undo the test rule with `hyprctl reload`.

## Open questions

- Which share path counts for the check: a browser call (WebRTC through
  xdg-desktop-portal-hyprland) is what matters in meetings. Proposed: one
  browser share of the whole screen, plus `grim` as a second capture path.
