---
status: approved
issue: 232
spec: spec/2026-12-24-232-new-streams-shift.md
tiers:
  1: "heavy — two threads share the capture state"
reviewers:
  - codex (plan) # default plan review
  - claude (diff) # Codex is out of quota; a fresh agent with only the plan, the diff and the reviewer contract
files:
  - intent/2026-12-24-232-new-streams-shift.md
  - spec/2026-12-24-232-new-streams-shift.md
  - plan/2026-12-24-232-new-streams-shift.md
  - src/audio/capture/system_audio.rs
  - src/speech/session/listen.rs # the test of O2
dependencies: []
---

# Plan: with excluded apps, a new sound does not make the other side late

With excluded apps each playing app has its own recorder. The thread that mixes them also starts new recorders and waits
200 ms for each, delivering nothing. After 250 ms the session fills in silence, and the other side stays late.

Decisions from the approved spec:

1. The mix runs in its own thread every 20 ms; the watcher only lists streams and starts recorders.
2. Mixed audio goes into the output queue while the shared lock is held, so nothing is mixed after a pause or the
   fallback has begun. Order: shared state, then queue.
3. A new stream enters the mix with its queue before its recorder has settled; the recorder is added afterwards.
   Ended meanwhile: the entry goes. Cannot be recorded: fallback. Paused meanwhile: the recorder is ended.
4. The end of either thread counts as the end of system audio; both are joined at the close.

## Done when

| Outcome | Proven by | When |
|---|---|---|
| O1 With excluded apps, system audio keeps flowing while recorders for new sounds start, also for several at once | new_streams_do_not_hold_up_the_mix | pre-merge |
| O2 After new sounds start, the other side's audio is still level with the microphone | new_streams_leave_the_system_side_level | pre-merge |

## Steps

1. `src/audio/capture/system_audio.rs`, `Stream`, `MixCtx::tick`, `Mix::start`, `running` and `Drop` (lines 886 to 1413), as in
   the decisions. Tests there: the longest pause with three new streams, and the first block of a new stream reaches
   the mix. Test in `src/speech/session/listen.rs`: the backlog of system audio after three new streams → verify by
   `cargo test --lib`, the tests of O1 and O2 red without the change
   Deps: none
   Traps: never hold the shared lock while a recorder starts or `pactl` runs; no artificial load on p620
   Skills: none

## Tests

`cargo test --workspace`, clippy with `-D warnings`, `cargo fmt --check`. The tests of the capture several times.

## Post-merge

1. The owner records a call with excluded apps while short sounds play, and looks at the times of the lines.

## Rollback

Revert the commit; nothing stored changes.

## Deviations

- Step 1: the test of O2 is in `system_audio.rs`, next to the fake recorder it needs. `listen.rs` only gets a test
  helper that returns the backlog.
- Step 1, after the review: the tests start five new streams instead of three, with limits of 700 ms, and a new test
  covers decision 2.

## Evidence

- 1 red: `cargo test --lib -- new_streams` on the old code → 2 failed: paused 1043 ms, 1011 ms late (five new streams)
- 1 red: `cargo test --lib -- mixed_audio`, with the audio handed on outside the lock → 1 failed
- 1: `cargo test --lib -- audio::capture speech::session` → 94 passed
- 1: `cargo test --lib -- the_start_of` → passes on the old code too, fails when a stream joins the mix only after its recorder settled
- 1: `cargo fmt --check` and clippy with `-D warnings` → rc 0
- 1: the whole library suite on p620 under load → 15 failed, all in the daemon's tests; the same 15 fail with `system_audio.rs` of main, and pass when run alone
- 1: the capture tests, 9 rounds on each version in turn → 0 failed here, 1 on main. In an earlier run under more load four fallback and launch tests failed here at times; in 25 more rounds of those on each version → 0 failed here, 1 on main
- O1: `cargo test --lib -- new_streams_do_not_hold_up_the_mix` → ok
- O2: `cargo test --lib -- new_streams_leave_the_system_side_level` → ok

## Review triage

- codex-plan r1: not obtained (quota_exhausted)
- claude-diff r1: 4 findings
- claude-diff r1 F1 the tests of O1 and O2 do not check that the new streams were recorded => fixed (src/audio/capture/system_audio.rs)
- claude-diff r1 F2 no test fails when audio is handed on outside the lock => fixed (src/audio/capture/system_audio.rs)
- claude-diff r1 F3 the time limits leave little room on a slow host => fixed (src/audio/capture/system_audio.rs)
- claude-diff r1 F4 recorders still start one after another, so the first audio of a third new sound is missing => rejected: as before, and accepted in the spec
