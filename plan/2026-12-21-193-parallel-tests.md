---
status: approved
issue: 193
tiers:
  1: "light — one test timeout, checked by the full test run"
  2: "light — one test waits for a lock instead of trying once, checked by the full test run"
  3: "standard — a retry limit that is longer in test builds only and two test waits, checked by the chat tests and the full run"
  4: "light — one test signals instead of sleeping, checked by the full test run"
reviewers:
  - codex       # agent-team plan review of this draft
  - codex-diff  # agent-team diff review by a fresh run, given only this plan, git diff and the reviewer contract
files:
  - plan/2026-12-21-193-parallel-tests.md
  - src/ai/catalog/models.rs
  - src/ai/chat/cli.rs
  - src/audio/capture/system_audio.rs
  - src/cli.rs
dependencies: []
---

# Plan: the test suite passes with 128 tests at once (#193)

## Why

`cargo test --lib` on p620 runs 128 tests at once and failed in every one of 12 full runs
on 2026-12-21, on unchanged `main` too. A red local run then says nothing about a change.
Five causes, none of them a fault a user can meet:

- **Two model catalogue tests (every run).** Their fake server gives up on a missing client
  after 5 s. The tests open a database first, which takes longer while 128 tests use the
  disk. Seen: "arrival ok=false after 5.00 s". With 60 s they passed four runs out of four.
- **Daemon lock test (six runs in 12).** It drops the lock and takes it again at
  once. A process that another test starts holds a copy of the lock between its fork and
  its exec, so the lock can look taken for a moment. The error seen fits; the copy itself
  was not observed.
- **Two chat process tests (two runs in 12).** Seen: the run returned at once
  instead of running its script. `spawn` retries a script that is still "busy" for 100 ms
  only, while the audio code allows 2 s and notes that a busy host needs more than 0.5 s.
  This is the likely cause; the error text was not caught. One of the two also gives its
  script only 500 ms to start (seen: its pid file did not exist).
- **One system audio test (one run in 12).** Its fake "new stream" event comes after a
  fixed 0.6 s. When that is before the test has added the stream, nothing lists again for a
  minute. Read from the code and the wait that timed out.
- **`concurrent_first_opens_share_one_key`:** fixed by #189 (PR #192), not here.

## Proposed outcome

- **O1.** `cargo test --lib` passes on p620 with its default number of threads, five full
  runs in a row.
- **O2.** The tests still check what they checked before, with one stated change: the daemon
  lock must be free soon after its holder lets go, no longer at the first try. That it is
  exclusive while held is checked as before.
- **O3.** The app behaves as before: no release build changes.

## Design

Each test waits for the event it depends on, with a generous limit, instead of a short fixed
time. A generous limit costs nothing when the tests pass. The chat `spawn` retries for 2 s in
test builds only (`cfg!(test)`) and keeps its 100 ms in the app.

Rejected: the longer retry in the app too (a cancel is not heard while `spawn` retries, and
OpenCode holds its server lock during it, so a cancel could take 2 s); limiting the number of test threads (hides the races, and makes every run slower);
marking the tests as ignored or repeating them on failure (the same, and a real fault would
be missed).

Risk: a test that really hangs takes up to 60 s to fail instead of 5 s.

## Done when

| Outcome | Proven by | When |
|---|---|---|
| O1 the suite passes with default threads | five full `cargo test --lib` runs in a row on p620, with #192 merged into the branch | pre-merge |
| O2 the tests still check the same, but for the stated lock change | the assertions stay; the diff review checks both halves of the lock test | pre-merge |
| O3 the app behaves as before | the diff outside test code is the one `cfg!(test)` limit in `spawn` | pre-merge |

## Steps

1. `src/ai/catalog/models.rs:495`: the fake server waits 60 s for a client, and its comment
   (`:476`) says so → verify by `cargo test --lib ai::catalog`
   Deps: none
   Traps: a test may leave its server thread waiting; it is detached and ends with the process
   Skills: none
2. `src/cli.rs:248`: after `drop(first)`, retry `acquire_database` every 10 ms for up to 10 s,
   and only while the error is "another daemon already owns the meeting database"
   → verify by `cargo test --lib cli::tests`
   Deps: none
   Traps: none
   Skills: none
3. `src/ai/chat/cli.rs`
   - `:273` `spawn`: `if cfg!(test) { 100 } else { 5 }` retries of 20 ms, so 2 s in tests, as
     in `src/audio/capture/system_audio.rs:131`, and 100 ms in the app as today.
   - `:1134` `dropping_the_future_kills_the_group`: poll the run together with a wait for both
     pid files (up to 10 s), and drop the run once they can be read as numbers. The run ending
     first is a failure that prints its result. Then wait up to 2 s for both processes to be
     gone, as `cancel_kills_the_whole_group` does.
   - `:1023` `cancel_kills_the_whole_group`: the wait for the grandchild goes from 5 s to
     10 s and must end with its pid; without one the test fails there and never cancels. That
     same pid is the one checked at the end. The 5 s limit on the run (`:1045`) counts from
     the cancel, not from the start.
   → verify by `cargo test --lib ai::chat`
   Deps: none
   Traps: the cancel test must still prove that a cancel ends the run quickly
   Skills: none
4. `src/audio/capture/system_audio.rs:1973`: the fake event script waits for a file that the
   test creates after it has changed the stream list, instead of `sleep 0.6`, the way
   `change_events_do_not_relist_but_new_ones_do` (`:2285`) already does
   → verify by `cargo test --lib audio::capture`
   Deps: none
   Traps: the backstop poll stays at 60 s, so that only the event can find the new streams
   Skills: none

## Tests

Five full runs of `cargo test --lib` one after another, not at the same time (p620 is shared);
then `RUST_TEST_THREADS=8 cargo test --workspace`, clippy and fmt: all exit 0.

## Rollback

Revert the commit.

## Deviations

None yet.

## Evidence

- 1: `cargo test --lib -- ai::catalog cli::tests ai::chat audio::capture` → rc 0
- 2: `cargo test --lib -- ai::catalog cli::tests ai::chat audio::capture` → rc 0
- 3: `cargo test --lib -- ai::catalog cli::tests ai::chat audio::capture` → rc 0
- 4: `cargo test --lib -- ai::catalog cli::tests ai::chat audio::capture` → rc 0
- O1: `cargo test --lib` with 128 threads on p620, five runs in a row on the final code → 929 passed, 0 failed each time; 12 of 12 runs failed before
- O2: `RUST_TEST_THREADS=8 cargo test --workspace --no-fail-fast`, clippy and fmt → rc 0, 982 passed; the diff review found no other weakened assertion
- O3: `git diff origin/fix/189-first-open-locked...HEAD -- src` → outside test code only the `cfg!(test)` limit in `spawn`

## Review triage

- codex r1: 4 findings
- codex r1 F1 [blocker] a longer retry in the app delays a cancel and holds the OpenCode lock => fixed (plan/2026-12-21-193-parallel-tests.md)
- codex r1 F2 the cancel test could cancel before the grandchild exists and still pass => fixed (plan/2026-12-21-193-parallel-tests.md)
- codex r1 F3 the lock test proves less than before and the plan did not say so => fixed (plan/2026-12-21-193-parallel-tests.md)
- codex r1 F4 three line references were off by a few lines => fixed (plan/2026-12-21-193-parallel-tests.md)
- codex-diff r1: 1 finding
- codex-diff r1 F1 the two processes each got 2 s to end, the plan says 2 s for both => fixed (src/ai/chat/cli.rs)
