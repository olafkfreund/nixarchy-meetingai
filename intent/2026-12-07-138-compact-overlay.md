---
status: approved
issue: 138
author: olafkfreund
---

# Intent: compact answer-only overlay

## Problem

The overlay is the only way to see a live answer, and it is large: about
900×760 by default, at least 520×420 (`minW`/`minH` in
`shell/Overlay.qml`). Next to a call window it hides the faces or the
shared screen, so in practice it stays closed and the answers go unread.
The bar's answer-ready chip (#126) says an answer exists, but not what it
says.

Most of the time during a call only two things matter: the question the
other side asked and the current answer (the **Now** card). The
transcript, composer, mode switch and items panel are rarely needed then.

## Proposed outcome

- A compact view of the overlay: the latest question and its answer, and
  little else. It is small enough to sit beside a call window, for
  example in a corner, and it updates live as new answers arrive.
- One key switches between compact and full, from inside the overlay and
  as a global bind and IPC verb, like #126's keys.
- The compact view keeps its own size and position, and the overlay
  remembers which view was last used.
- Copy (#127) works on the compact answer.

## Affected users and systems

- `shell/Overlay.qml` and the Now card, `shell/Service.qml` (IPC verb),
  `nix/hm-module.nix` (bind), smoke tests, README.
- p620 (the only host with meetingai).

## Constraints

- No daemon or protocol change unless one turns out to be needed.
- The full overlay keeps working exactly as now.
- The compact view must stay readable with the theme's font sizes; no
  text smaller than the Now card uses today.
- An opt-in screen-share hiding rule (#144) applies to both views, since
  they share one layer.

## Open questions

- Whether compact view should take keyboard focus (to type a question) or
  stay click-through to the call window. Proposed: no focus and no
  composer; switching to full is the way to type.
- Default size and corner. Proposed: about 420×220, top right.
