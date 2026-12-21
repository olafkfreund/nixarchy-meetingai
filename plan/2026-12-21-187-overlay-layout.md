---
status: approved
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
  - shell/Sources.qml                 # compact keeps the uncited warning without the chips
  - shell/tests/harness-desktop.qml   # compact copy button, strip and height checks, options
  - shell/tests/harness-live.qml      # window-states opens the options
  - shell/tests/harness-autoshots.qml # opens the options
  - shell/tests/live-shots.sh         # compact room at the reported size, team-answer
  - shell/tests/fake-daemon.py        # --compact-size, --team-answer
  - shell/tests/ci.sh                 # runs the reported size and team-answer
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

- **O1.** At 140% with a stored size of 603×178, a finished long answer shows at least three full lines in compact (the card may be taller than 178).
- **O2.** Compact is one header row tall while idle: no answer, no pending question and no error.
- **O3.** Compact grows and shrinks with its answer, up to a limit, and stays on the screen; moving or widening the card keeps the stored height.
- **O4.** In the full view the set-once options sit behind one button; a running auto-screenshot with its target window, a reached limit, errors and stop warnings stay visible without it.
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
  Writing bar, errors with Retry, Draft in Gmail, "No meeting lines cited" and "Names
  or lines changed after this answer" stay. Only the source chips are full view only.
- Height: `min(what the content wants, max(stored or default height, floor), screen)`,
  rounded up to a whole pixel (a fractional surface clips the bottom border).
  The floor is the header, the question, any extras and four answer lines, using
  `FontMetrics.lineSpacing`. `compact_h` therefore becomes the limit. No migration.
- No binding loop (the first prototype had one; a separate width removed it in the
  desktop smoke run, where only two checks this plan changes still fail): the width resolves in its own property, which never reads the
  content. The text wraps in that width, the content height follows, then the height,
  and last `y`, clamped with the shown height so a card near the bottom moves up as it grows.
- The 140 px minimum goes: the lower bound is the header strip.
- In compact, releasing a drag writes `compact_h` only when the bottom edge was
  dragged. A move or a width drag leaves the stored value alone, the -1 default included.
- The three top grips are off in compact: the card hangs from its top edge, so a top
  drag has no meaning when the content sets the height.

**Full**

- The row with "What should I say?" gets a button on the right, labelled with the
  meeting language. It toggles `Composer.optionsOpen`, closed at start. Language, its
  hint, the meeting window, the auto-screenshot switch and series show only when open.
- Always visible when they apply: `stopNotice`, `autoShotsNotice`, series errors, and
  the auto-screenshot row while it is on (paused too) or at its limit. While it is on,
  `windowIdentity` stays as well, so the captured window is always named.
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
| O1 at least three answer lines at 140% and 603×178 | `live-shots.sh` compact with `COMPACT_SIZE=603x178 SCALE=140`: the last finished sample, visible height over the rendered line height, stored size and scale asserted | pre-merge |
| O2 one header row while idle | `smoke.sh` keys `compactStrip`, and `compactPending` (a pending question and an error are taller) | pre-merge |
| O3 height follows the answer, on screen, a move keeps the limit | `smoke.sh` keys `compactGrows`, `compactBottom` (grow and shrink at the bottom edge) and `geomCompact` (move, width and bottom drag each checked after its own release) | pre-merge |
| O4 options behind one button, warnings always visible | `smoke.sh` key `optionsToggle`, and with the options closed: the autoshots harness (refusal, target, pause reason, limit), a series error, live-shots stopping | pre-merge |
| O5 more room for the answer in team mode | new live-shots scenario `team-answer`: a long typed answer and enough items to overflow; NOW reaches half the free height, the Items scroll bar shows, and is off when the items fit | pre-merge |
| O6 no flicker while an answer streams on Hyprland | the owner looks at one streamed answer after the deploy | post-merge |

## Steps

1. `shell/NowCard.qml:20-166`, `shell/Sources.qml` (a `chips` switch), `shell/Overlay.qml:109-156`, `:472-538` and `:1316-1320`: the compact
   design above. Tests: `harness-desktop.qml` phase 59 looks for `copyAnswer` in the
   card, not in `compactNow`; phase 63 splits into one phase per release, with a stored
   limit that differs from the shown height; add `compactStrip`, `compactPending`,
   `compactGrows` and `compactBottom`. `smoke.sh:363-382` follows. `live-shots.sh:310` stops
   taking the best of all samples. `fake-daemon.py:240` gets `--compact-size=WxH`,
   `live-shots.sh` passes `COMPACT_SIZE`, and `ci.sh` runs 603x178 at 140%.
   → verify by `smoke.sh` and `live-shots.sh` compact at 100, 140 and 150%
   Deps: none
   Traps: start quickshell only through the scripts in `shell/tests`; fake data only,
   the repo is public; any "Binding loop" line fails the scripts; keep it so.
   Skills: none
2. `shell/Composer.qml:34`, `:163-223`, `shell/Overlay.qml:719-812`, `:899`, `:922`,
   `shell/ItemsPanel.qml:44`: the full-view design above. Tests: add `optionsToggle`
   (language and series hidden, shown after a press) and a series error with the options
   closed; the export flow in `smoke.sh:963` presses the button before it changes the
   language; `harness-autoshots.qml` opens the options only to press the switch, then
   closes them for its checks; `harness-live.qml` window-states opens them; add `team-answer`.
   → verify by `smoke.sh`, `live-shots.sh` team, team-answer, stopping and window-states, `keys.sh`
   Deps: 1 (same file)
   Traps: keep object names, the harnesses find controls by them; the button must be
   reachable with Tab.
   Skills: none
3. `README.md:145-156`, `:391` and `:550`: compact's height rule and header, and where language,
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

- Step 1: compact's minimum width grows with the text size (300 px × scale), so the
  single header row always holds the timer, both meters and three buttons.
- Step 2: beside an answer the item list gets a quarter of the height but at least one
  row's room (up to 45%); at 150% on the default card a plain quarter showed no item.
- Step 2: `shell/tests/keys.sh` and `harness-keys.qml` changed too, not listed in
  `files:`: they check that Tab reaches the options button.
- Step 1, after the diff review: compact's minimum width never exceeds the screen, and
  `live-shots.sh` reads the compact card's place again before every crop.
- Step 2, after the diff review: the new height shares apply in team mode only; the
  interviewer, the brief and voice-opened items keep 35% and 40%.

## Evidence

- 1: `smoke.sh` desktop part → ok, keys compactStrip, compactPending, compactGrows, compactBottom, geomMove, geomWide, geomCompact
- 1: `SCENARIO=compact live-shots.sh` at 100% and 150% → rc 0, 0 geometry problems
- 2: `smoke.sh` in three parts, `keys.sh`, `call-state.sh` → rc 0
- 2: `live-shots.sh` team, team-answer, team-minor, interviewer, stopping, window-states at 100% and 150% → rc 0
- 2: `live-shots.sh` speakers at 100% and 150% → rc 1, the same failure on unchanged main (one live request seen, two wanted)
- 3: README.md
- O1: `COMPACT_SIZE=603x178 SCALE=140 SCENARIO=compact live-shots.sh` → 4.0 lines (122 px at 30.4 px a line); one failure in the loaded full run whose log was not kept, then 4 of 4 passes
- O2: `smoke.sh` keys compactStrip and compactPending → true
- O3: `smoke.sh` keys compactGrows, compactBottom, geomCompact → true
- O4: `smoke.sh` keys optionsToggle and seriesErrorClosed, autoshots harness with the options closed → ok
- O5: `SCENARIO=team-answer live-shots.sh` at 100% and 150% → share 0.5, bar over many items, none over few

## Review triage

- codex r1: 8 findings
- codex r1 F1 [blocker] content height depends on a width from the same binding; y must be clamped after the height; bottom edge unchecked => fixed (plan/2026-12-21-187-overlay-layout.md)
- codex r1 F2 [blocker] the stored limit can be overwritten by the shown height; drags checked together; top drag => fixed (plan/2026-12-21-187-overlay-layout.md)
- codex r1 F3 [blocker] the O1 check could pass on a streaming frame or two lines => fixed (plan/2026-12-21-187-overlay-layout.md)
- codex r1 F4 [blocker] closed options would hide the captured window's name => fixed (plan/2026-12-21-187-overlay-layout.md)
- codex r1 F5 [blocker] no fixture shows a typed answer in team mode => fixed (plan/2026-12-21-187-overlay-layout.md)
- codex r1 F6 the export-flow smoke test looks up the language picker => fixed (plan/2026-12-21-187-overlay-layout.md)
- codex r1 F7 compact would lose the uncited warning; O2 unclear for pending and failed => fixed (plan/2026-12-21-187-overlay-layout.md)
- codex r1 F8 line references for sources and the README => fixed (plan/2026-12-21-187-overlay-layout.md)
- codex-diff r1: 4 findings
- codex-diff r1 F1 compact's minimum width can exceed a very narrow screen at large text => fixed (shell/Overlay.qml)
- codex-diff r1 F2 desktop crops reuse a stale card region, which could include other windows => fixed (shell/tests/live-shots.sh)
- codex-diff r1 F3 the team height shares also changed interviewer mode and the brief => fixed (shell/Overlay.qml)
- codex-diff r1 F4 the README did not say where the series picker is => fixed (README.md)
