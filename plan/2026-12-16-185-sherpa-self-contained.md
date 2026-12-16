---
status: approved
issue: 185
tiers:
  1: "light — one Nix file, the dependency list copied from nixpkgs' 1.13.8 package; checked by building sherpa-onnx under both nixpkgs revisions"
reviewers:
  - codex-diff  # agent-team diff review by a fresh run, given only this plan, git diff and the reviewer contract
files:
  - plan/2026-12-16-185-sherpa-self-contained.md
  - nix/sherpa-onnx.nix
dependencies: []
---

# Plan: the sherpa-onnx 2.0.1 override carries its own dependency tarballs (#185)

## Why

`nix/sherpa-onnx.nix` raises nixpkgs' `sherpa-onnx` to 2.0.1 with
`overrideAttrs`, and builds its `preConfigure` as `old.preConfigure + …`: it
inherits nixpkgs' list of the tarballs CMake would otherwise download, and adds
two. That list belongs to whatever version nixpkgs ships. While nixpkgs shipped
1.13.8 it matched what 2.0.1's `cmake/*.cmake` files ask for; nixpkgs `0e38b80e`
ships 2.0.4 and rewrote the list (kaldi-decoder 0.3.0 → 0.6.5, kaldifst 1.8.0 →
1.9.2, openfst 2026-07-09 → 2026-11-21, …). The 2.0.1 sources then find no
`kaldi-decoder-0.3.0.tar.gz`, FetchContent reaches for github.com inside the
sandbox, and the build fails. Every consumer on that nixpkgs is blocked: p620's
deploy of nixarchy edge failed on it on 2026-12-16, with nothing switched. No
cache holds this package; every earlier output was built locally.

This repository's own CI did not see it, because its `flake.lock` still pins a
nixpkgs that ships 1.13.8.

## Proposed outcome

- **O1.** `sherpa-onnx` 2.0.1 builds against nixpkgs `0e38b80e` (the revision
  p620's deploy took), so the nixarchy edge deploy to p620 and razer goes
  through.
- **O2.** It still builds against this repository's own locked nixpkgs, and
  `sherpa-version-match` still passes.
- **O3.** The override no longer reads `old.preConfigure`, so a later nixpkgs
  change to its tarball list cannot change what 2.0.1 gets.

## Design

Replace `old.preConfigure + …` with a complete `preConfigure` of its own: the
`fetchurl` list from nixpkgs' sherpa-onnx `package.nix` at the last revision
that shipped 1.13.8 (the one this repository's `flake.lock` pins), copied
verbatim with its hashes, plus the two tarballs the override already adds
(kaldi-native-fbank 1.22.4, utf8proc 2.12.0). That is the set eight local
builds of 2.0.1 have already used successfully, so it is proven rather than
derived. The comment "the old cache list stays (unused files are harmless)"
goes, replaced by one line saying the list is pinned to 2.0.1 on purpose.

Rejected:

- Deriving the list from 2.0.1's `cmake/*.cmake`: it names 38 archives, most of
  them prebuilt onnxruntime zips for other platforms that nixpkgs replaces with
  its own onnxruntime; the proven set is smaller and already known to build.
- Moving to sherpa-onnx 2.0.4 (drop the shim, bump the crate): cleaner, but the
  crate's API change has to be checked against meetingai's code first. The owner
  chose to keep 2.0.1 (2026-12-16). The shim's comment still says to drop it once
  the crate moves.
- A CI check that builds sherpa-onnx against nixpkgs-unstable: it would have
  caught this, but it is a full C++ build on every PR. Not in this change; the
  residual risk (nixpkgs changing `cmakeFlags` or patches 2.0.1 relies on) is
  named below.

Risk: `overrideAttrs` still inherits nixpkgs' `cmakeFlags`, `buildInputs` and
build phases. A nixpkgs change there can still break 2.0.1; this fix removes the
tarball list, which is what broke today.

## Done when

| Outcome | Proven by | When |
|---|---|---|
| O1 sherpa-onnx 2.0.1 builds against nixpkgs 0e38b80e | step 1's override build with the flake re-locked to nixpkgs `0e38b80e89954d74990f056730ca713b6d95cdd6` green (red on the current file) | pre-merge |
| O2 it builds on the locked nixpkgs and the version check passes | `nix build` of the same attribute without the override, and `nix build .#checks.x86_64-linux.sherpa-version-match` green | pre-merge |
| O3 the override does not read old.preConfigure | `grep -c 'old.preConfigure' nix/sherpa-onnx.nix` prints 0 | pre-merge |

## Steps

1. `nix/sherpa-onnx.nix`: replace `preConfigure = old.preConfigure + ''…''`
   with a complete `preConfigure` built from nixpkgs' sherpa-onnx
   `package.nix` at the revision this repository's `flake.lock` pins
   (`nix flake archive --json | jq -r '.inputs.nixpkgs.path'`, then
   `pkgs/by-name/sh/sherpa-onnx/package.nix`): each `fetchurl` with its URL and
   hash, and the `cp` lines that place them, plus the existing kaldi-native-fbank
   1.22.4 and utf8proc 2.12.0. Remove the "old cache list stays" comment; keep
   the header comment.
   → verify by building the override directly with
   `nix build --impure --expr '(builtins.getFlake (toString ./.)).inputs.nixpkgs.legacyPackages.x86_64-linux.callPackage ./nix/sherpa-onnx.nix { }'`
   (O2), then the same expression with the flake re-locked to `0e38b80e` in a
   scratch copy of `flake.lock` (O1). Red first: the second build on the
   current file fails with `Could not resolve host: github.com` at
   `kaldi-decoder.cmake:39`. Then `nix build .#checks.x86_64-linux.sherpa-version-match`
   and `grep -c 'old.preConfigure' nix/sherpa-onnx.nix` → 0.
   Deps: none
   Traps: `--impure` reads the environment; nothing here is unfree-sensitive.
   A flake sees only tracked files: commit or `git add` before evaluating. Do
   the 0e38b80e build in a scratch copy of the lock, never commit that lock.
   Skills: none

## Post-merge

1. In nixos_config, move `nixarchy-meetingai` to the merged commit, then
   `just update-commit-deploy p620 nixarchy` (runners idle, nothing queued,
   announced on `#agents`), then razer.

## Tests

- The two override builds above (locked nixpkgs, and 0e38b80e): both green.
- `sherpa-version-match`: green.
- `nix flake check` is not how this repository's CI runs; `ci.yml`'s own jobs
  run on the PR.

## Rollback

Revert the commit; the override returns to `old.preConfigure +`, which still
builds on this repository's own locked nixpkgs.

## Deviations

- The override takes a plain attribute set (`overrideAttrs { … }`), because nothing reads `old` any more; `lib` joins its arguments for `concatMapStringsSep`.

## Evidence

- 1: nix/sherpa-onnx.nix
- 1: `185-build.sh nix/sherpa-onnx.nix 0e38b80e89954d74990f056730ca713b6d95cdd6` → rc 0, /nix/store/a7kg263kb69qlh6gvlci930cmzkr72ia-sherpa-onnx-2.0.1
- 1: `185-build.sh nix/sherpa-onnx.nix d3b13ad75cc492690728f9307e443dec9ef9a20e` → rc 0, /nix/store/kyhljwnzyl25siwgnqizl6w9vm5gsann-sherpa-onnx-2.0.1
- 1 red: `185-build.sh <previous nix/sherpa-onnx.nix> 0e38b80e89954d74990f056730ca713b6d95cdd6` → rc 1, Build step for kaldi_decoder failed, kaldi-decoder.cmake:39, Could not resolve host: github.com
- O1: `nix build --impure --expr '<nixpkgs 0e38b80e>.callPackage ./nix/sherpa-onnx.nix { }'` → rc 0
- O2: `nix build .#checks.x86_64-linux.sherpa-version-match` → rc 0; the locked-nixpkgs build above → rc 0
- O3: `grep -c 'old.preConfigure' nix/sherpa-onnx.nix` → 0

## Review triage
- codex-diff r1: 0 findings
