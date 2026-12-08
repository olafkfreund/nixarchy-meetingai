---
status: approved
issue: 144
spec: spec/2026-12-07-144-hide-from-screen-share.md
tiers:
  1: "light — a live measurement with no file change; its captures are the check"
  2: "light — one opt-in HM option, one Lua line and an extended existing flake check (two code files, ~15 lines), README regenerated"
  3: "light — documentation only: the eval record"
reviewers:
  - codex-diff # diff reviewer: Claude implements every step; a fresh Codex review gets only the plan, the diff and the contract. No plan review: every step is light and has a check.
files:
  - plan/2026-12-07-144-hide-from-screen-share.md
  - nix/hm-module.nix
  - flake.nix
  - README.md
  - docs/eval/2026-12-screen-share-layer.md
dependencies: []
---

# Plan: opt-in hiding of the overlay from screen sharing

## Approved decisions

- **Live result (step 1, done 2026-12-07):**
  - Hyprland 0.57.0 accepts `no_screen_share` in `hl.layer_rule`, and
    `grim` then shows the overlay's whole monitor black. The layer
    surface fills its monitor, so the rule hides the whole monitor, not
    the card.
  - The owner chose to tie the feature to the compact view (#138).
- **#138 makes compact's layer surface card-sized** (an amendment to
  #138's plan). #144 merges after #138.
- **The option:**
  - `layerRules.noScreenShare`, off by default, writes
    `hl.layer_rule({ match = { namespace = "^nixarchy-meetingai$" }, no_screen_share = true })`.
  - With it on, compact hides only the card. The full view blanks its
    monitor in shares and screenshots: layer rules match by namespace,
    and both views share one.
  - The option text and the README say both, and advise using compact
    while presenting.
- **Rejected:**
  - hiding automatically when a share starts;
  - on by default;
  - a window rule;
  - record and close;
  - a card-sized surface in the full view;
  - a second namespace for compact.
- **No meeting content** in captures, commits or docs.

## Steps

1. **Live check on p620.** Done; no file change. Evidence below.
2. **The option.**
   - `nix/hm-module.nix:386-389`: add `noScreenShare = lib.mkEnableOption "…"`.
     The description says:
     - it hides the overlay from screen shares and screenshots;
     - in the compact view only the card is hidden;
     - while the full view is open, its whole monitor shows black;
     - use compact while presenting;
     - checked on Hyprland 0.57.
   - `nix/hm-module.nix:475-480`: the `lib.optionalString cfg.layerRules.noScreenShare`
     line.
   - `flake.nix` `hm-layer-rules` (~line 391):
     - no `no_screen_share` in `lua { }`, in noAnim or in blur;
     - present in `lua { noScreenShare = true; }`.
   - README: one sentence beside the layer-rules note, then the
     regenerated options block (`nix build .#docs`, pasted between the
     nix-options markers).

   → verify with `nix flake check` (`hm-layer-rules` and the README
   options check).
   Traps: the README options check fails when the block is stale. Branch
   from main after #138 merges, so the README's compact section exists
   to point at.
3. **`docs/eval/2026-12-screen-share-layer.md`**:
   - the Hyprland version, the eval command and reply;
   - what `grim` showed with the full-screen surface;
   - the decision, and a line for the post-deploy compact result, to be
     filled in by Post-merge step 2.

   → verify by `nix flake check` and a read-through. No screenshots are
   committed.

## Post-merge

1. After #138 and this PR are both merged, in nixos_config on a worktree:
   - bump meetingai in `flake.lock`;
   - set `layerRules.noScreenShare = true` in
     `hosts/common/nixos/omarchy-meetingai.nix`;
   - PR, p620 test build, CI, merge, and `just p620` (announced on the
     bus), then `hyprctl reload`.
2. On p620:
   - compact open: a `grim` capture and a Chromium `getDisplayMedia`
     share of the whole screen hide only the card;
   - full open: that monitor is black.

   Write the results into the eval doc in a follow-up docs PR.
   If the browser share still shows the compact card, unset the option
   in nixos_config and reopen #144.
3. Close #144.

## Tests

- `nix flake check` passes.
- Post-merge captures as above.

## Rollback

- Revert the PR, or unset the option in nixos_config and run
  `hyprctl reload`. Nothing is stored.

## Deviations

None yet.

## Evidence

- 1: `hyprctl eval 'hl.layer_rule({ match = { namespace = "^nixarchy-meetingai$" }, no_screen_share = true })'` → `ok` (Hyprland 0.57.0, 2026-12-07)
- 1: `grim` with the overlay open and the rule on → DP-1 (the overlay's monitor, 2560×1440) fully black, DP-3 intact; `hyprctl layers` showed the overlay layer at 0,0 2560x1440
- 1: `hyprctl reload`, then `grim` → overlay visible again
- 2: `nix build .#checks.x86_64-linux.hm-layer-rules` → ok (absent by default and with blur or noAnimation alone, present with noScreenShare, no blur or no_anim in that output)
- 2 red: the same check with the Lua line misspelled (`no_screen_sharing`) → `layer rules must follow layerRules.noAnimation, blur and noScreenShare independently, and be absent by default`
- 2: `nix build .#checks.x86_64-linux.docs-match` → ok (README options block regenerated with `nix build .#docs`)
- 3: docs/eval/2026-12-screen-share-layer.md
- 3: `hyprctl layers` with compact open on p620 (8a20436) → `nixarchy-meetingai 4492,40 588x308`; `grim -g` with the rule on → only the card's rectangle black, `grim -o DP-3` → rest of DP-3 intact (2026-12-08)

## Review triage

- codex-diff r1: 2 findings
- codex-diff r1 F1 the option text claims compact hides only the card, which was not yet measured => fixed (docs/eval/2026-12-screen-share-layer.md: measured on p620 2026-12-08, only the card is black)
- codex-diff r1 F2 the check lacks negatives for blur or noAnimation set alone => fixed (d6c2c6a)
