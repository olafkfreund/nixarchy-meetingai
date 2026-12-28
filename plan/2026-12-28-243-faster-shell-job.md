---
status: approved
issue: 243
tiers:
  1: "standard — a new flake check, proven by the CI run"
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
anyway, and took 29 minutes.

## Proposed outcome

- **O1.** The `shell` check no longer depends on the app.
- **O2.** `smoke-real` is still part of the pull request checks: a change to the app or the shell files runs it again.
- **O3.** A `shell` job that runs the whole suite takes at most 32 minutes.

## Design

`smoke-real` becomes its own flake check, `shell-real`. The `nix` job builds every check except the one named `shell`, so
it picks this up without a change to `ci.yml`. The `shell` check loses `MEETINGAI_BIN`. By the measured times `shell`
should then take about 27 minutes, less than the `nix` job.

As with every other check, unchanged inputs can come from the build cache, and the test then does not run again.

Rejected: running the live-shots scenarios side by side. It was in the first draft, but `nix` would then be the slowest
job, so a pull request would not finish sooner, and tests with timed steps could become unreliable.

Risk: a `shell-real` failure keeps no artifact; the script prints the end of its logs.

## Done when

| Outcome | Proven by | When |
|---|---|---|
| O1 The `shell` check no longer depends on the app | `nix-store -q --requisites` on the check's derivation does not list the app's derivation; it does before the change | pre-merge |
| O2 `smoke-real` is still part of the pull request checks | `smoke-real ok` in the PR's `nix` log | pre-merge |
| O3 A `shell` job that runs the whole suite takes at most 32 minutes | the PR's `shell` job time, from a log with `shell suite ok` | pre-merge |

## Steps

1. `flake.nix` (check `shell`, line 257): remove `MEETINGAI_BIN`. Add the check `shell-real` with the same tools and
   environment plus `MEETINGAI_BIN`, which copies `shell/`, sets a writable `HOME`, runs `shell/tests/smoke-real.sh` and
   touches `$out`. `shell/tests/ci.sh`: remove the `smoke-real` step. `README.md`: the CI table → verify by the O1
   query here, and the PR's `nix` and `shell` logs
   Deps: none
   Traps: the O1 query only evaluates, it builds nothing; no builds under load on p620; PR #241 also changes `README.md`
   Skills: none

## Tests

`shell/tests/lint.sh` and the O1 query here, the rest in CI.

## Rollback

Revert the commit; nothing outside CI and the tests changes.

## Deviations

None yet.

## Evidence

- 1: `nix-store -q --requisites` on the `shell` check's derivation, searched for the app → 0 matches (1 before); `shell-real` has 1
- 1: `bash shell/tests/lint.sh` → exit 0
- O1: `nix-store -q --requisites` on the `shell` check's derivation, searched for the app → 0 matches
- O2: `nix` job of PR #245, run 52282264224 → `smoke-real ok`
- O3: `shell` job of PR #245, run 52282264224 → 31 min 11 s, 41 live-shots scenarios, `shell suite ok`, the app not compiled

## Review triage

- codex r1: 4 findings
- codex r1 F1 [blocker] O1 and O3 can pass on a cache hit => fixed (plan/2026-12-28-243-faster-shell-job.md)
- codex r1 F2 [blocker] the count of 41 scenarios cannot detect a missing one => rejected: running side by side was dropped, so the scenario loop does not change
- codex r1 F3 running side by side is concurrency, so heavy => rejected: that step was dropped
- codex r1 F4 output of two scenarios can still mix => rejected: that step was dropped
- codex-diff r1: 0 findings
