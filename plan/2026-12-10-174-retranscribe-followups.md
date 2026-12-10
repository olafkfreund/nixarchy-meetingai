---
status: draft
issue: 174
spec: spec/2026-12-10-174-retranscribe-followups.md
tiers:
  1: "heavy — deletes a meeting's note chunks and untouched draft items in a transaction (data loss if wrong); red run required"
  2: "heavy — speaker numbers move between transcripts, and a wrong mapping names the wrong person; red run required"
  3: "standard — a short measurement example on the real model, no product code"
  4: "standard — only if step 3's rule says so: a pause loop in retranscribe_run with a daemon test"
reviewers:
  - codex      # plan reviewer (manager is Claude); a fresh Claude reviewer by the owner's choice if Codex cannot run
  - codex-diff # diff reviewer: a fresh review given only the plan, the diff and the contract; Claude in its place if Codex cannot run
files:
  - plan/2026-12-10-174-retranscribe-followups.md
  - src/db/repos/meetings.rs
  - src/daemon/session.rs
  - examples/decode_contention.rs
dependencies: []
---

# Plan: Transcribe again: live recording priority, speakers and note chunks

All steps stay with the manager, in order. Steps 1 and 2 change the same
function. Step 4 runs only if step 3's rule says so.

## Approved decisions (from the spec)

1. **The old chunks go.** `meetings::replace_lines` deletes the meeting's
   `meeting_note_chunks` rows in its existing transaction. The Regenerate
   job that `retranscribe_run` already starts then summarises the new lines
   from scratch.
2. **Untouched old items go.** The same transaction deletes the meeting's
   extracted items that `recap.rs:398` `eligible` selects: `draft`,
   `status = 'open'`, `origin_item IS NULL`. Edited, closed or carried-over
   items stay.
3. **Speakers carry over by time overlap.**
   - Before deleting, read the old lines' (`who`, `speaker`, `start_time`,
     `end_time`).
   - Each new line takes the speaker of the old line on the same `who`
     with the largest positive time overlap, counting only old lines whose
     speaker is set.
   - If no such line overlaps, the speaker is `None`.
   - The speaker is never taken from the engine.
4. **Measure live-decode contention, then decide.**
   - `examples/decode_contention.rs` uses the real model and generated
     speech.
   - Pause if the live p95 latency rises by more than 1.0 s, or if any
     live piece waits behind more than one batch piece.
   - Otherwise only record the result.
5. **The pause, if added:**
   - before each piece, `retranscribe_run` waits while a recording is
     active, checking every second;
   - the progress event carries `"paused": true`;
   - no shell change.

## Plan-level decisions (the review should check them)

- **Ties in overlap** go to the earlier old line, a stable order by
  `start_time`. An overlap of exactly 0 does not count.
- **The items delete** uses the same columns as `eligible`, in SQL inside
  `replace_lines`. The column names are checked in `src/db/schema/schema.sql`
  and `src/db/repos/items.rs` in step 1. If extracted items hang off
  another table (sources, links), the plan follows the table's own
  `ON DELETE CASCADE`. Where there is none, the dependent rows are deleted
  explicitly, and a deviation is recorded.
- **Search index:** if note chunks or items feed an FTS table through
  triggers, the triggers handle the delete. Step 1 checks that the FTS row
  count drops in its test.

## Steps

1. **`src/db/repos/meetings.rs:676` `replace_lines`: delete the chunks and
   untouched drafts.**
   - In the transaction, after the bookmark read and before the line delete:
     - `DELETE FROM meeting_note_chunks WHERE meeting_id=?1`;
     - delete the meeting's items where `draft=1 AND status='open' AND
       origin_item IS NULL`.
   - Update the doc comment.
   - **Tests** (new, next to `replace_lines_swaps_the_transcript…` at about
     line 925):
     - chunks are gone;
     - an untouched draft is gone;
     - an edited (non-draft) item, a closed item and a carried-over item
       stay;
     - with `FAIL_AFTER_DELETE`, the chunks and items stay (the rollback).
   - **Red run:** the new test fails on main (the chunks remain).
   - **Check:**
     ```bash
     timeout 1800 nix develop -c cargo test replace_lines
     ```
   - **Traps:**
     - synthetic data only;
     - known load flakes rerun alone;
     - never put a second `--` before `--nocapture`.

2. **`replace_lines`: carry speakers by overlap.**
   - Read the old lines' `who`, `speaker`, `start_time` and `end_time`
     before the delete.
   - Pass the mapped speaker to `add_line` (today `None`).
   - Keep the mapping as a small private function,
     `speaker_by_overlap(old, who, start, end) -> Option<i64>`, with its
     own unit tests:
     - the largest overlap wins;
     - the other side is ignored;
     - no overlap or zero overlap gives `None`;
     - a tie goes to the earlier line;
     - old lines without a speaker are ignored.
   - **Daemon test:** extend
     `retranscribe_replaces_lines_with_real_times_moves_bookmarks_and_regenerates`
     (`src/daemon/session.rs:15972`), or add a sibling test. Seed a "them"
     line with speaker 2, a stored speaker name for 2, and one note chunk
     with a recognisable body. After Transcribe again:
     - the overlapping new line has speaker 2, and its name resolves;
     - the regenerated notes prompt contains no text from the old chunk
       body. The fake chat provider's recorded requests are checked, as the
       existing glossary test does at `session.rs:11253`.
   - **Red run:** the daemon test fails on main (speaker `None`, and the
     old chunk is in the prompt).
   - **Check:**
     ```bash
     timeout 1800 nix develop -c cargo test retranscribe
     ```
   - **Traps:** the Retranscribe tests use the `recognise_hook` fake;
     never a real model in `cargo test`.

3. **`examples/decode_contention.rs`: measure.**
   - Args: `--audio DIR` (the #136 clips from `tools/hotwords/make_audio.sh`)
     and `--model-dir`.
   - Use `meetingai::speech::stt::parakeet::transcribe`, the daemon's own
     path and lock.
   - Build 15 s "batch" pieces and 5 s "live" pieces by joining clips.
   - **Phase A:** time 12 live decodes alone, 1 s apart.
   - **Phase B:** a task decodes batch pieces back to back, with an
     `.await` between them as `retranscribe_run` has. At the same time,
     time 12 live decodes, 1 s apart, and count the batch pieces finished
     during each live wait.
   - Print the p50 and p95 latency for A and B, and the largest number of
     batch pieces seen during one live wait.
   - It runs about a minute, once, on p620, with nothing else started.
     Generate the audio in this session's scratch directory.
   - Record the command and numbers in Evidence, and the decision (pause
     or not) in Deviations.
   - **Check:**
     ```bash
     nix develop -c cargo build --release --example decode_contention
     ```
     Then the single run.
   - **Traps:**
     - no artificial load: one run, no loops;
     - check that `state.get` shows no recording only if the daemon is
       touched (it is not; the example loads its own model);
     - about 1.1 GB of memory for the model.

4. **(Only if step 3 says pause) `src/daemon/session.rs`
   `retranscribe_run`: pause while recording.**
   - Before each `self.recognise(...)` call: while
     `self.inner.lock().recording.is_some()`, emit
     `retranscribe.progress` once with `"paused": true` and sleep 1 s.
     Drop the lock before sleeping.
   - **Daemon test:** start Transcribe again with a `recognise_hook` that
     counts calls. Set a fake active recording before the first piece
     (or through the test helpers used elsewhere). Then check:
     - no piece is recognised while it is active;
     - `paused` is emitted;
     - after it is cleared, the run finishes.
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

Revert the merge commit. The deletes only affect meetings that are
transcribed again after the deploy. Their lost chunks are rebuilt by
Regenerate, and lost untouched drafts are re-extracted.

## Deviations

None yet.

## Evidence

## Review triage
