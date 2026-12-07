---
status: approved
issue: 144
spec: spec/2026-12-07-144-hide-from-screen-share.md
tiers:
  1: "light — a live measurement with no file change; its captures are the check"
  2: "light — one opt-in HM option, one Lua line and an extended existing flake check (two code files, ~15 lines), README regenerated"
  3: "light — documentation only (the not-supported branch)"
reviewers:
  - codex-diff # diff reviewer: Claude implements every step; a fresh Codex review gets only the plan, the diff and the contract. No plan review: every step is light and has a check.
files:
  - plan/2026-12-07-144-hide-from-screen-share.md
  - nix/hm-module.nix
  - flake.nix
  - README.md
  - docs/eval/2026-12-screen-share-layer.md   # step 3 only
dependencies: []
---

# Plan: opt-in hiding of the overlay from screen sharing

## Approved decisions

- **Measure first.** Code is written only if Hyprland 0.57 honours
  `no_screen_share` on the overlay's layer surface (namespace
  `nixarchy-meetingai`) in **both** capture paths: `grim`
  (wlr-screencopy) and a browser screen share through
  xdg-desktop-portal-hyprland. If either path shows the overlay, write
  down the result and close the issue.
- **If it works:** `layerRules.noScreenShare`, off by default, next to
  `noAnimation` and `blur`. It writes
  `hl.layer_rule({ match = { namespace = "^nixarchy-meetingai$" }, no_screen_share = true })`
  into `meetingai-binds.lua`. The README says it also hides the overlay
  from your own screenshots. It covers the compact view (#138) too,
  because that is the same layer.
- **Rejected:** hiding automatically when a share starts, on by
  default, and a window rule.
- **No meeting content** in captures, commits or docs: the overlay is
  shown with an empty session.

## Steps

1. **Live check on p620.** No file changes.
   - Read the agent bus and post that Hyprland's rules will change for a
     few minutes.
   - With the live `HYPRLAND_INSTANCE_SIGNATURE` taken from quickshell's
     environ, run `omarchy-shell meetingai show`, then:

     ```bash
     hyprctl eval 'hl.layer_rule({ match = { namespace = "^nixarchy-meetingai$" }, no_screen_share = true })'
     ```

     Record the reply.
   - Capture A: `grim` of the whole output into the scratchpad.
   - Capture B: a Chromium tab with a local page calling
     `navigator.mediaDevices.getDisplayMedia()` on the whole screen.
     Draw one frame to a canvas and save it as a PNG through Claude in
     Chrome or by hand.
   - `hyprctl reload`, then a third `grim` capture to show the overlay is
     visible again.

   → verify by looking at A and B for the overlay's rectangle.
   Traps: stale Hyprland signature in this session; the AGENT_BUS hook;
   Hyprland must not be left with the test rule. If B can't be obtained
   by automation, ask the owner to do the share by hand. Never count A
   alone as "works".
2. **Only if both A and B hide it.**
   - `nix/hm-module.nix:386-389`: add `noScreenShare = lib.mkEnableOption "…"`.
   - `nix/hm-module.nix:475-480`: add the `lib.optionalString cfg.layerRules.noScreenShare` line.
   - `flake.nix` `hm-layer-rules` (~line 391):
     - no `no_screen_share` in `lua { }`, in noAnim or in blur;
     - present in `lua { noScreenShare = true; }`.
   - README: the layer-rules sentence, then the regenerated options
     block: `nix build .#docs` and paste it between the nix-options
     markers.

   → verify by:

   ```bash
   nix build .#checks.x86_64-linux.hm-layer-rules .#checks.x86_64-linux.readme-options
   ```

   or `nix flake check` if those names differ.
   Traps: the README options check fails when the block is stale.
3. **Only if A or B shows the overlay.**
   - `docs/eval/2026-12-screen-share-layer.md`: the Hyprland version, the
     eval reply, and what A and B showed.
   - README: one line saying the overlay shows in screen shares; close
     it, or share one window.

   → verify with `nix flake check` (the README check).

## Post-merge

1. If step 2 ran:
   - in nixos_config, a PR on a worktree that bumps meetingai in
     `flake.lock` and sets `layerRules.noScreenShare = true` in
     `hosts/common/nixos/omarchy-meetingai.nix`;
   - p620 test build, CI, merge, then `just p620` (announced on the bus);
   - `hyprctl reload` takes the new Lua, then a `grim` capture with the
     overlay open shows it hidden.
2. Close #144 with the result.

## Tests

- Step 1: the three captures, described in the PR.
- Step 2: the flake checks above pass.
- Step 3: `nix flake check` passes.

## Rollback

- Revert the PR. The option is off by default, so revert or unset it in
  nixos_config and run `hyprctl reload`.
- Step 1's runtime rule goes with `hyprctl reload`.

## Deviations

None yet.

## Evidence

## Review triage
