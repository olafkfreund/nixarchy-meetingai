---
status: approved
issue: 144
intent: intent/2026-12-07-144-hide-from-screen-share.md
---

# Spec: opt-in hiding of the overlay from screen sharing

## Design

**Measure first, then build or close.** The code is only written if a
live check shows Hyprland honours `no_screen_share` on a layer surface.

### 1. Live check on p620

1. Announce on the agent bus (the check changes Hyprland's live rules).
2. Open the overlay (`omarchy-shell meetingai show`).
3. Add the rule at runtime:
   `hyprctl eval 'hl.layer_rule({ match = { namespace = "^nixarchy-meetingai$" }, no_screen_share = true })'`.
   Record the reply. An error such as an unknown field is a result in
   itself: it means "not supported for layers".
4. Capture the screen two ways, with the overlay open:
   - `grim` of the whole output (wlr-screencopy, the path screenshot
     tools and many recorders use);
   - a browser screen share of the whole screen through
     xdg-desktop-portal-hyprland, the path calls use. Concretely: a
     `getDisplayMedia` test page in Chromium, with a frame of the shared
     stream saved to a file.
5. Remove the test rule with `hyprctl reload` and check the overlay is
   visible in a `grim` capture again.

Result **hidden in both** (the overlay's area is blacked out or missing,
the rest of the screen is intact): build step 2. Result **visible in
either path**: skip step 2 and close as in step 3.

### 2. If it works: the option

- `nix/hm-module.nix`, beside `layerRules.noAnimation` and
  `layerRules.blur`:
  `noScreenShare = lib.mkEnableOption "hide the overlay from screen shares and screenshots (a Hyprland layer rule in …)";`
  Off by default.
- The same file's `meetingai-binds.lua` text gains, when on:
  `hl.layer_rule({ match = { namespace = "^nixarchy-meetingai$" }, no_screen_share = true })`.
- `flake.nix`'s `hm-layer-rules` check gains: no `no_screen_share` by
  default; present with the option on; absent from the noAnimation-only
  and blur-only outputs.
- README: the option under the keybindings and layer-rules note, saying
  it also hides the overlay from your own screenshots.
- The compact view (#138) uses the same layer, so the rule covers it.

### 3. If it does not work

- Add a short `docs/eval/2026-12-screen-share-layer.md`: the Hyprland
  version, the commands, what each capture showed.
- README: one line saying the overlay is visible in screen shares; close
  the overlay (`SUPER + ALT + M`) or share a single window instead.
- Close #144 with a link to that document.

## Alternatives rejected

- **Hide the overlay automatically when a share starts** (watch the
  portal or PipeWire for a screencast). More code, and it would hide the
  answers exactly when the user is presenting and may want them; the
  intent asks for an opt-in rule.
- **On by default.** A hidden region can confuse the other side, and the
  user loses their own screenshots of the overlay.
- **A window rule.** The overlay is a layer surface, not a window, so a
  window rule never matches it.

## Risks

- p620's desktop only. The runtime rule lasts until `hyprctl reload`. A
  failed eval changes nothing.
- Hyprland may hide the layer from the portal share but not from `grim`,
  or the other way round. The check records both. Only "hidden in both"
  counts as works, so the option never claims more than it does.
- A future Hyprland may rename the field. The flake check only proves the
  line is written. The README names the Hyprland version that was
  checked.

## Verification

- Step 1's captures, saved under the scratchpad and described in the PR
  (and in the eval doc if it fails). No meeting content in them: the
  overlay is shown with an empty session.
- If built: `nix flake check` (`hm-layer-rules`) passes; on p620 with
  the option on, after deploy, a `grim` capture with the overlay open does
  not show it.
