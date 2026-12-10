---
status: approved
issue: 174
spec: spec/2026-12-10-174-retranscribe-followups.md
tiers:
  1: "heavy — rewrites a meeting's lines, chunks and item anchors in one transaction; a wrong anchor or label misattributes content; red run required"
  2: "heavy — the notes run after Transcribe again must not duplicate items; touches the shared notes pipeline; red run required"
  3: "standard — a short measurement example on the real model, no product code"
  4: "standard — only if step 3's rule says so: a pause loop in retranscribe_run with a daemon test"
reviewers:
  - claude      # plan reviewer in place of Codex (out of quota until 2026-12-10 23:52, and its sandbox fails on the ~/.npmrc symlink), by the owner's choice
  - claude-diff # diff reviewer: a fresh Claude review given only the plan, the diff and the contract, for the same reason
files:
  - plan/2026-12-10-174-retranscribe-followups.md
  - src/db/repos/meetings.rs
  - src/db/mod.rs
  - src/ai/recap.rs
  - src/daemon/session.rs
  - examples/decode_contention.rs
dependencies: []
---

# Plan: Transcribe again: live recording priority, speakers and note chunks

All steps stay with the manager, in order. Step 2 depends on step 1's
tests. Step 4 runs only if step 3's rule says so.

## Approved decisions (from the spec)

1. **`meetings::replace_lines` deletes the meeting's `meeting_note_chunks`**
   in its existing transaction. The Regenerate job that `retranscribe_run`
   already starts summarises the new lines from scratch.
2. **Items are kept, re-anchored and not extracted twice.**
   - **Kept:** every item of the meeting stays. After notes are written,
     all items are final (`items::finalize`, `src/db/repos/items.rs:335`),
     so none can be told apart as untouched.
   - **Re-anchored:** in the same transaction, each item whose
     `source_line` was one of the meeting's old lines moves to the new line
     nearest that old line's `start_time`, the way bookmarks move. An item
     whose source line is not found keeps `NULL`.
   - **Not extracted twice:** the notes run after Transcribe again writes
     chunk summaries but drops the items and series continuations parsed
     from them.
3. **Each new line takes its label and speaker from the old line on the
   same channel that overlaps it most in time.**
   - Channel 0 is `me`/`room`: a `room` line stays `room`.
   - Channel 1 is `them`, with its speaker.
   - With no overlap, the line keeps its default `who` and has no speaker.
   - Nothing is taken from the engine.
4. **Measure live-decode contention, then decide.** Pause if the live p95
   latency rises by more than 1.0 s, or if any live piece waits behind more
   than one batch piece. Otherwise only record the result.
5. **The pause, if added:**
   - before each piece, `retranscribe_run` waits while a recording is
     active, checking every second;
   - the progress event carries `"paused": true`;
   - no shell change.

## Plan-level decisions (the review should check them)

- **Overlap:**
  - the overlap is `min(end) - max(start)` and must be greater than 0;
  - the largest overlap wins;
  - a tie goes to the old line with the earlier `start_time`;
  - old `them` lines without a speaker still win on overlap (the new line
    then has no speaker);
  - old `me` and `room` lines carry only their `who`.
- **Old lines are read before the delete:** `rowid`, `who`, `speaker`,
  `start_time` and `end_time` for the meeting. Item anchors are resolved
  from this list, by rowid, before any new line is inserted, because
  rowids can be reused (`meeting_lines` has no AUTOINCREMENT).
- **Item re-anchoring:**
  - select the meeting's items with a non-null `source_line` that is in
    the old-rowid set;
  - after the new lines are inserted, set `source_line` to the rowid of
    the new line nearest the old line's `start_time`, using the same
    nearest rule as bookmarks;
  - an item whose `source_line` is not in the old set (already dangling,
    or from another meeting) gets `NULL`, because its rowid may now name a
    new line.
- **No FTS work:** no triggers feed an FTS table from chunks or items.
  `notes_fts` holds only the recap, and the Regenerate save rewrites it.
- **The "no items" flag:**
  - `NotesJob` gains `extract_items: bool`, `true` by default in
    `register_notes` (`session.rs:2836`); `retranscribe_run` sets it to
    `false` on its job;
  - `write_meeting_artifacts` passes it to `recap::generate_attempt`
    (`session.rs:6389`), which passes it to `notes` and on to
    `chunk_pending` (`recap.rs:828`) as a new argument;
  - when `false`, `chunk_pending` empties `extracted` before items are
    stored or continued;
  - the other callers pass `true`: `recap::generate` (`recap.rs:1110`) and
    the rolling call (`recap.rs:1086`).

## Steps

1. **`src/db/repos/meetings.rs:676` `replace_lines`:** clear the chunks,
   re-anchor the items, and carry labels and speakers.
   - **Changes,** in the transaction:
     - read the old lines as above;
     - delete the chunks;
     - delete and insert the lines;
     - when inserting, pass `who` and `speaker` from
       `carry(&old, channel, start, end)`, a private function;
     - re-anchor the items;
     - move the bookmarks as today.
   - **`NewLine.who` stays** the engine side (`me`/`them`), and `carry`
     maps it to a channel.
   - **Tests,** all named `replace_lines_*` so the check runs them,
     with synthetic text:
     - `replace_lines_clears_note_chunks`;
     - `replace_lines_reanchors_items_by_time`: an item on an old line
       moves to the nearest new line, and a dangling one becomes `NULL`;
     - `replace_lines_keeps_every_item` (count, text and status
       unchanged);
     - `replace_lines_carries_room_and_speakers`: largest overlap, tie,
       zero overlap, the other channel, and a speakerless `them`;
     - `replace_lines_rollback_keeps_chunks_and_anchors`, with
       `FAIL_AFTER_DELETE`.
   - **Red run:** `replace_lines_clears_note_chunks` and
     `replace_lines_carries_room_and_speakers` fail on main.
   - **Check:**
     ```bash
     timeout 1800 nix develop -c cargo test replace_lines
     ```
   - **Traps:**
     - synthetic data only;
     - known load flakes are rerun alone;
     - never put a second `--` before `--nocapture`.

2. **No duplicated items after Transcribe again**
   (`src/daemon/session.rs`, `src/ai/recap.rs`).
   - Add the `extract_items` flag as in the plan-level decision, and set
     it to `false` in `retranscribe_run`.
   - **Daemon test** `retranscribe_keeps_items_speakers_and_drops_old_chunks`.
     It is a new test next to the one at `session.rs:15972`, and uses the
     `recognise_hook` fake. Seed a team meeting with:
     - a `them` line with speaker 2 and a stored name for speaker 2;
     - a `room` line;
     - one note chunk whose body is a marker (`OLDCHUNKMARKER`);
     - one finalised item on the `them` line.

     Use its own chat stub that answers every request and records them
     all: the loop at `session.rs:11222-11238`. It returns a team chunk
     reply that carries one item. Do not use `image_test_provider`, which
     answers only once. After `retranscribe.done`, check:
     - no recorded request contains `OLDCHUNKMARKER`;
     - the item count is still 1, and the item's `line` resolves to the
       new line;
     - the overlapping new line has speaker 2, and its name resolves;
     - the `room` line is still `room`.
   - **Red run:** on main, the marker is in the consolidation request and
     the item count is 2.
   - **Check:**
     ```bash
     timeout 1800 nix develop -c cargo test retranscribe
     timeout 1800 nix develop -c cargo test recap
     ```
   - **Traps:**
     - never hold `inner` across `.await`;
     - the existing rolling and finish paths must pass `true`; the `recap`
       tests prove nothing else changed.

3. **`examples/decode_contention.rs`: measure.**
   - Use `nixarchy_meetingai::speech::stt::parakeet::transcribe`, the
     daemon's own path and lock.
   - Set the model through `NIXARCHY_MEETINGAI_PARAKEET_DIR` on the
     command line, not with a flag.
   - Takes `--audio DIR`, the #136 clips made by
     `tools/hotwords/make_audio.sh` in this session's scratch directory.
   - Build 15 s "batch" and 5 s "live" pieces by joining clips.
   - **Phase A:** time 12 live decodes alone, 1 s apart.
   - **Phase B:** a task decodes batch pieces back to back, with an
     `.await` between them, as `retranscribe_run` has. At the same time,
     time 12 live decodes, 1 s apart, and count the batch pieces finished
     during each live wait.
   - **Output:** p50 and p95 for A and B, and the most batch pieces seen
     during one wait. With 12 samples, p95 is nearly the maximum; the
     Evidence says so.
   - **Before the single run:**
     - `ctl state.get` shows no recording;
     - announce on the agent bus that p620 will run one about 1-minute
       decode measurement;
     - nothing else is started meanwhile.
   - Record the numbers in Evidence, and the decision in Deviations.
   - **Check:**
     ```bash
     nix develop -c cargo build --release --example decode_contention
     ```
     Then the single run.
   - **Traps:**
     - one run, no loops;
     - about 1.1 GB for the model;
     - the example competes for CPU with the daemon, hence the
       no-recording check.

4. **(Only if step 3 says pause) `src/daemon/session.rs`
   `retranscribe_run`: pause while recording.**
   - Before each `self.recognise(...)` call: while
     `self.inner.lock().recording.is_some()`, emit
     `retranscribe.progress` once with `"paused": true` and sleep 1 s.
     Drop the lock before sleeping.
   - **Daemon test** `retranscribe_pauses_while_recording`. Set a fake
     active recording through the test helpers before the run, and count
     the `recognise_hook` calls. Check:
     - none happen while the recording is active;
     - `paused` is emitted;
     - the run finishes after the recording is cleared.
   - **Check:**
     ```bash
     timeout 1800 nix develop -c cargo test retranscribe
     ```
   - **Traps:** never hold the `inner` lock across `.await`.

## Post-merge

1. Bump `nixarchy-meetingai` in nixos_config through a worktree and a PR,
   then `just p620`.
2. Announce on the agent bus, check `state.get` shows no recording, then
   restart the daemon with `AGENT_BUS_ANNOUNCED=1`.
3. Update the vault dashboard row.

## Tests

```bash
timeout 1800 nix develop -c cargo test
nix develop -c cargo clippy --all-targets -- -D warnings
```

Expected: everything passes, apart from the known load flakes, which pass
when rerun alone.

## Rollback

Revert the merge commit. The changes affect only meetings that are
transcribed again after the deploy. Their chunks are rebuilt by
Regenerate.

## Deviations

- Step 1: "keeps every item" and "re-anchors items by time" are one test,
  `replace_lines_keeps_every_item_and_reanchors_it_by_time`, since they
  share the setup. The rollback test is named
  `replace_lines_rollback_keeps_chunks_and_item_anchors`.
- Step 2: the daemon test sets `chat_provider` directly instead of through
  `settings.set`. `settings.set` sweeps kept audio while keeping is off,
  so the meeting had no audio left to transcribe.
- **Step 3 decision: no pause, so step 4 is not done.** The live p95 rose
  by 0.90 s (rule: more than 1.0 s), and every live wait sat behind
  exactly one batch piece (rule: more than one). This is close to the
  threshold:
  - a 5 s live chunk took up to 1.38 s instead of 0.48 s while Transcribe
    again ran;
  - the sample is 12 decodes on a host at load average about 25 from
    other builds.

  If a real call shows lag during Transcribe again, step 4's pause is the
  follow-up.
- **Step 2's "no items" mechanism changed after the diff review.**
  - **Replaced:** the `NotesJob.extract_items` flag covered only the one
    notes run that Transcribe again starts. If that run failed, the next
    Regenerate extracted every item again.
  - **Now:** `replace_lines` stores the last new line's rowid in a new
    column, `meetings.items_kept_through` (a guarded ALTER in
    `src/db/mod.rs`, default 0). `chunk_pending` skips an extracted item
    whose line is at or before it; an item with no line uses the chunk's
    last line.
  - **Coverage:** every later notes run is covered. Lines recorded later
    (a resume) get higher rowids, so they still get items.
  - **Files:** this adds `src/db/mod.rs`. The flag and the
    `too_many_arguments` allow are gone. The spec's decision ("not
    extracted twice") is unchanged.

## Evidence

- 1: 06e8d64
- 1: `timeout 1800 nix develop -c cargo test --lib replace_lines` → 6 passed
- 1 red: `timeout 1800 nix develop -c cargo test --lib replace_lines` (new tests, before the change) → 3 failed: replace_lines_clears_note_chunks, replace_lines_carries_room_and_speakers_by_overlap, replace_lines_keeps_every_item_and_reanchors_it_by_time
- 2: 41adbbe
- 2: `timeout 1800 nix develop -c cargo test --lib retranscribe` → 3 passed; `cargo test --lib recap` → 32 passed
- 2 red: `timeout 1800 nix develop -c cargo test --lib retranscribe_keeps_items` (before the flag) → FAILED: "no second copy", left: 2 (the old item plus a re-extracted "Send the figures again")
- 3: examples/decode_contention.rs
- 3: `NIXARCHY_MEETINGAI_PARAKEET_DIR=<daemon model> decode_contention --audio <80 #136 clips>` (one run, p620, nothing recording, load average about 25 from other builds) → alone p50 0.470 s, p95 0.483 s; with batch p50 0.793 s, p95 1.383 s; p95 increase 0.90 s; at most 1 batch piece per live wait (all 12 waits: 1). 12 samples, so p95 is close to the maximum.
- 4: not applicable (step 3 rule: no pause)
- tests: `timeout 1800 nix develop -c cargo test --no-fail-fast` → all binaries pass except 3 known load flakes in the lib (database_daemon_lock_is_exclusive_until_released, refresh_failure_preserves_the_saved_row, concurrent_first_opens_share_one_key); each passes alone (1 passed)
- 2 (review fix): `timeout 1800 nix develop -c cargo test --lib retranscribe` → 4 passed, including retranscribe_then_a_later_regenerate_still_extracts_no_second_copy
- 2 red: `timeout 1800 nix develop -c cargo test --lib retranscribe` with the items_kept_through check disabled (`if false && …`, restored afterwards) → 2 failed: "no second copy", left: 2, in both item tests
- tests (after the review fix): `timeout 1800 nix develop -c cargo test --no-fail-fast` → all binaries pass except the known flake refresh_failure_preserves_the_saved_row (passes alone)
- clippy: `nix develop -c cargo clippy --all-targets -- -D warnings` → clean

## Review triage

- claude r1: 9 findings (a fresh Claude reviewer in place of Codex, by the owner's choice; Codex is out of quota until 2026-12-10 23:52 and its sandbox fails on the ~/.npmrc symlink)
- claude r1 F1 [blocker] the untouched-draft items delete matches nothing, because finalize clears draft on every item, and Regenerate would duplicate every item => fixed (spec reopened: keep and re-anchor items, no extraction after Transcribe again; plan steps 1 and 2)
- claude r1 F2 the FTS check tests nothing, because no triggers feed FTS from chunks or items => fixed (plan-level decision: no FTS work)
- claude r1 F3 kept items' source_line rowids can be reused by the new lines => fixed (spec and step 1: re-anchor by time, dangling becomes NULL)
- claude r1 F4 room lines become "You" after Transcribe again => fixed (spec and step 1: the label carries by channel overlap)
- claude r1 F5 the step 2 check does not run the new unit tests => fixed (tests named replace_lines_*; the checks are listed per step)
- claude r1 F6 the daemon test would pass on main with the one-shot stub, and the plan cited the assert, not the recording loop => fixed (step 2: its own all-requests stub, loop at 11222-11238, a red run on the consolidation request)
- claude r1 F7 the measurement needs a no-recording check and announcement, since it shares the CPU with the daemon => fixed (step 3)
- claude r1 F8 wrong crate path and model flag; 12-sample p95 is noisy => fixed (step 3: nixarchy_meetingai, the env var, noted in Evidence)
- claude r1 F9 other readers of meeting_note_chunks and items checked; none break => rejected: no change needed (informational)
- claude-diff r1: 3 findings (a fresh Claude reviewer in place of Codex, by the owner's choice; verdict READY)
- claude-diff r1 F1 the no-items flag lasted one notes run; a failed run followed by Regenerate duplicated every item => fixed (stored meetings.items_kept_through marker; test retranscribe_then_a_later_regenerate_still_extracts_no_second_copy with a red run)
- claude-diff r1 F2 carry copies any non-"them" who on channel 0 (tests store "mic") => rejected: production writes only me, them and room; keeping the old label is the intended behaviour
- claude-diff r1 F3 the no-pause decision rests on one 12-sample run near the threshold => rejected: recorded openly in Deviations, with step 4 named as the follow-up
