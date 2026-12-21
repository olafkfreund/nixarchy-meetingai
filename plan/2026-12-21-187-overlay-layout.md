---
status: draft
issue: 187
tiers:
  1: "standard — compact layout and its height rule, checked by smoke.sh and live-shots compact"
  2: "standard — options button and height shares in the full view, checked by smoke.sh, window-states and geometry"
  3: "light — README text, no code"
reviewers:
  - codex          # plan review: agent-team default, the plan has standard steps
  - codex (diff)   # diff review: Claude implements, so another provider reviews
files:
  - plan/2026-12-21-187-overlay-layout.md
  - shell/Overlay.qml                 # compact header, compact height, options rows, height shares
  - shell/NowCard.qml                 # compact form: no chrome, one-line question
  - shell/Composer.qml                # the options button, the series row behind it
  - shell/ItemsPanel.qml              # scroll bar
  - shell/tests/harness-desktop.qml   # compact copy button, strip and height checks, options
  - shell/tests/harness-live.qml      # window-states opens the options
  - shell/tests/harness-autoshots.qml # opens the options
  - shell/tests/live-shots.sh         # compact room at the reported size
  - shell/tests/fake-daemon.py        # --compact-size
  - shell/tests/ci.sh                 # runs the reported size
  - shell/tests/smoke.sh              # expected values
  - README.md
dependencies: []
---

# Plan: an overlay that shows the answer and wastes no space

## Why

- **Compact.** At text size 140% and a saved card of 603×178, a finished answer
  shows no answer text. The header, the meters, the "Now" line and a two-line
  question use the whole card. While listening the card is mostly empty.
- **Full.** Language, auto screenshots, meeting window, language hint and series
  take five rows above the question box, though they are set once per meeting.
  In team mode the answer gets at most 35% of the remaining height.

## Proposed outcome

- **O1.** At 140% and 603×178, a finished answer shows at least three lines in compact.
- **O2.** Compact is one header row tall while there is no answer.
- **O3.** Compact grows and shrinks with its answer, up to a limit; moving the card keeps the stored height.
- **O4.** In the full view the set-once options sit behind one button; a running auto-screenshot, a reached limit, errors and stop warnings stay visible without it.
- **O5.** In team mode an answer may use half of the free height, and a cut-off item list shows a scroll bar.
- **O6.** On Hyprland the compact card does not flicker while an answer streams.

## Design

Prototyped in a scratch copy and rendered headless with fake data: compact at
603×178/140%, team at 2108×1336/140%, live at 900×760/140%. Geometry checks passed
for compact at 100% and team at 150%. The full view gained about 155 px.

**Compact**

- One header row: the timer (or "Meeting AI", plus "No answer yet" when there is
  none), the You and Them meters, then Copy, Full view and Close.
- `NowCard` gets `compact` in place of `collapsible`, whose only user is compact.
  It drops the tinted box, accent bar, padding, the "Now · Ready · model" line, its
  own Copy button and the source chips, and keeps the question to one line. The
  Writing bar, errors with Retry and Draft in Gmail stay. Sources stay in the full view.
- Height: `min(what the content wants, max(stored or default height, floor), screen)`.
  The floor is the header, the question, any extras and four answer lines, using
  `FontMetrics.lineSpacing`. `compact_h` therefore becomes the limit. No migration.
- `geom.cap` carries the stored height, so moving the card (`dragTo("m")`) or
  resizing its width saves the limit, not the shown height. A top or bottom drag
  sets a new limit from the shown height.

**Full**

- The row with "What should I say?" gets a button on the right, labelled with the
  meeting language. It toggles `Composer.optionsOpen`, closed at start. Language, its
  hint, the meeting window, the auto-screenshot switch and series show only when open.
- Always visible when they apply: `stopNotice`, `autoShotsNotice`, and the
  auto-screenshot row while it is on or at its limit. Series errors too.
- Team shares: NOW 0.35 → 0.5, Items 0.4 → 0.25 when both show. `ItemsPanel` gets the
  same scroll bar as NOW.

**Rejected**

- A smaller default size: the default is already 900×760. A larger card is a saved
  size, which double-clicking the header resets.
- Moving the options into Settings: language and series belong to one meeting.
- A separate minimum-height setting: the floor covers it.

**Risks**

- The compact surface now resizes while an answer streams. It is anchored at the top
  left, so it grows downward and moves up only at the screen's edge. Headless sway
  cannot show Hyprland flicker, so that is checked after deploy.
- The options are one press further away. The button shows the language in use.

## Done when

| Outcome | Proven by | When |
|---|---|---|
| O1 at least three answer lines at 140% and 603×178 | `live-shots.sh` compact with `COMPACT_SIZE=603x178 SCALE=140` | pre-merge |
| O2 one header row with no answer | `smoke.sh` key `compactStrip` | pre-merge |
| O3 height follows the answer, a move keeps the limit | `smoke.sh` keys `compactGrows` and `geomCompact` | pre-merge |
| O4 options behind one button, warnings always visible | `smoke.sh` key `optionsToggle`, autoshots harness, live-shots stopping and window-states | pre-merge |
| O5 more room for the answer in team mode | `check-geometry.py` on team at 100% and 150%, and a look at the crops | pre-merge |
| O6 no flicker while an answer streams on Hyprland | the owner looks at one streamed answer after the deploy | post-merge |

## Steps

1. `shell/NowCard.qml:20-124`, `shell/Overlay.qml:109-156` and `:472-538`: the compact
   design above. Tests: `harness-desktop.qml` phase 59 looks for `copyAnswer` in the
   card, not in `compactNow`; add `compactStrip` (window height equals the header strip
   with no answer) and `compactGrows` (a longer answer makes the window taller, never
   above the limit). `smoke.sh:363-382`: a move leaves `compact_h` as stored; a bottom drag
   stores the shown height + 30. `fake-daemon.py:240` gets `--compact-size=WxH`,
   `live-shots.sh` passes `COMPACT_SIZE`, and `ci.sh` runs 603x178 at 140%.
   → verify by `smoke.sh` and `live-shots.sh` compact at 100, 140 and 150%
   Deps: none
   Traps: start quickshell only through the scripts in `shell/tests`; fake data only,
   the repo is public; `geom` must not read the window height (binding loop).
   Skills: none
2. `shell/Composer.qml:34`, `:163-223`, `shell/Overlay.qml:719-812`, `:899`, `:922`,
   `shell/ItemsPanel.qml:44`: the full-view design above. Tests: add `optionsToggle`
   (language and series hidden, shown after a press); `harness-live.qml` window-states
   and `harness-autoshots.qml` open the options first.
   → verify by `smoke.sh`, `live-shots.sh` team, stopping and window-states, `keys.sh`
   Deps: 1 (same file)
   Traps: keep object names, the harnesses find controls by them; the button must be
   reachable with Tab.
   Skills: none
3. `README.md:145-156` and `:550`: compact's height rule and header, and where language,
   auto screenshots and series are now.
   → verify by reading it against the crops
   Deps: 1, 2
   Traps: none
   Skills: none

## Post-merge

1. Bump the flake input in the NixOS config, deploy on p620 outside a meeting, restart
   the shell and check O6.

## Tests

`shell/tests/ci.sh` in full, the parts run in parallel locally: lint, smoke, keys, every
live-shots scenario at 100 and 150%, contrast. Expected: `shell suite ok`.

## Rollback

Revert the PR. No stored data changes: `compact_h` keeps its meaning for the old code.

## Deviations

None yet.

## Evidence

## Review triage
