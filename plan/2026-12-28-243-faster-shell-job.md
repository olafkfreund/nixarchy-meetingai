---
status: draft
issue: 243
tiers:
  1: "standard — a new flake check, proven by the CI run"
  2: "standard — scenarios run side by side; proven by a forced failure and repeated CI runs"
reviewers:
  - codex (plan) # default plan review
  - codex (diff) # another provider than the implementer
files:
  - plan/2026-12-28-243-faster-shell-job.md
  - flake.nix # the shell check, and the new shell-real check
  - shell/tests/ci.sh
  - README.md # the CI table
dependencies: []
---

# Plan: a faster `shell` job in CI

## Why

On the last pull request run the `shell` job took 48 minutes, the longest of all jobs. About 21 of them went on
building, mostly the app, which only `smoke-real` needs, a test of 4 seconds. The `nix` job builds the app
anyway. After that, 41 live-shots scenarios ran one after the other, in about 15.5 minutes.

## Proposed outcome

- **O1.** The `shell` job no longer builds the app, and `smoke-real` still runs on every pull request.
- **O2.** All 41 live-shots scenarios still run, and one that fails still fails the job and names itself.
- **O3.** The `shell` job takes at most 30 minutes, in three runs in a row without a failure.

## Design

- `smoke-real` becomes its own flake check, `shell-real`. The `nix` job builds every check except the one named
  `shell`, so it picks this up without a change to `ci.yml`. The `shell` check loses `MEETINGAI_BIN`.
- `ci.sh` runs the live-shots scenarios through `xargs -P`, two at a time (`SHOT_JOBS`, default 2). Each scenario
  already has its own work folder, sway, D-Bus session and output folder. Its output goes to a file and is printed
  in one piece when it ends, so logs do not mix. `xargs` fails when any scenario fails.

Rejected: shorter waits inside the tests (they give slow machines room), and dropping scenarios. More than two at a
time is left for later: how many a runner takes before the timing gets unreliable is not known.

Risks: two scenarios at once can make a slow runner miss a timed step. If that happens in the three runs, set
`SHOT_JOBS` to 1 in `ci.sh`; O1 alone should still meet O3. A `shell-real` failure keeps no artifact; the script prints
the end of its logs.

## Done when

| Outcome | Proven by | When |
|---|---|---|
| O1 The `shell` job no longer builds the app, and `smoke-real` still runs on every pull request | the PR's logs: no `Compiling` line in `shell`, `smoke-real ok` in `nix` | pre-merge |
| O2 All 41 live-shots scenarios still run, and one that fails still fails the job and names itself | the count of `=== live-shots` in the PR's log, and a local run with one scenario made to fail | pre-merge |
| O3 The `shell` job takes at most 30 minutes, in three runs in a row without a failure | three runs of the job on the PR | pre-merge |

## Steps

1. `flake.nix` (check `shell`, line 257): remove `MEETINGAI_BIN`. Add the check `shell-real` with the same tools and
   environment plus `MEETINGAI_BIN`, which copies `shell/`, sets a writable `HOME`, runs `shell/tests/smoke-real.sh` and
   touches `$out`. `shell/tests/ci.sh`: remove the `smoke-real` step. `README.md`: the CI table → verify by
   `nix build --dry-run .#checks.x86_64-linux.shell` not listing the app, and the PR's `nix` log
   Deps: none
   Traps: no builds under load on p620; PR #241 also changes `README.md`
   Skills: none
2. `shell/tests/ci.sh`, the live-shots loops: as in Design, the `compact-small-140` run included → verify by the whole
   suite in CI three times, and locally by a run where one scenario is made to fail: non-zero exit, its name in the output
   Deps: 1
   Traps: start quickshell only through the scripts in `shell/tests/`; no load on p620, so the full suite runs in CI only
   Skills: none

## Tests

`shell/tests/lint.sh` here, the rest in CI. The job is started again twice after the first green run.

## Rollback

Revert the commits; nothing outside CI and the tests changes.

## Deviations

None yet.

## Evidence

## Review triage
