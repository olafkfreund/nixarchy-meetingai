---
status: approved
issue: 159
author: olafkfreund
---

# Intent: compact view, frosted card with live audio meters

## Problem

During a call the compact overlay (#138) is an opaque card in the top
right. Until a question is answered it shows only "Listening…", so it looks
as if nothing is happening even while the meeting is recorded and
transcribed. It also hides the part of the call window behind it.

The data for a sign of life is already there: the daemon sends `levels`
events (mic and call audio, 0–1, about five a second), which the shell keeps
as `micLevel` and `systemLevel` (`shell/Client.qml:39`). Today they only dim
the mic and speaker icons in the full view's header (`shell/Header.qml:103`).

## Proposed outcome

In the compact view:
- **Frosted card:** the background is the theme's background at about 55%
  opacity, so the call shows through. With `layerRules.blur` on, Hyprland
  blurs what is behind it. The text stays readable.
- **Audio meters:** two small rows of moving bars, **You** (mic) and
  **Them** (call audio), showing the last few seconds of level and
  scrolling as it changes. A muted side, or a paused recording, shows flat
  grey bars.
- With **Reduce motion** on, the bars do not scroll; each meter shows only
  the current level.
- The answer still takes the card's room when there is one. The meters stay
  visible above or beside it.

## Affected users and systems

- Shell only: `shell/Overlay.qml` (the compact card), maybe a small new
  meter component, and the desktop test harness.
- No daemon, protocol or Nix change. p620 gets the lock bump only.

## Constraints

- **Screen sharing:** with `layerRules.noScreenShare` on, screenshots and
  shares still show the overlay as black. That is intended (#144) and is not
  changed.
- **No extra load:** the meters run from the existing level events, with
  no new timers polling the daemon.
- Compact keeps taking no keyboard focus, and clicks beside the card still
  reach the call.
- The full view is unchanged.
- Public repo: no meeting content in tests or docs.

## Open questions

Settled with the owner (2026-12-09):

1. **How see-through:** frosted glass (about 55% opacity, plus blur when
   it is on); not fully clear, and no setting.
2. **Activity display:** two moving bar meters, You and Them; not a
   pulsing ring or a waveform line.
