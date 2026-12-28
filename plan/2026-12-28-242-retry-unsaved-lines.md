---
status: approved
issue: 242
spec: spec/2026-12-28-242-retry-unsaved-lines.md
tiers:
  1: "standard — one database function, with a regression test"
  2: "heavy — data loss and concurrency: a queue under the session lock and a background task"
  3: "heavy — data loss: finish, delete, replace, split and quit decide what is dropped or reported"
  4: "standard — local overlay logic, covered by the headless overlay test"
  5: "light — one README paragraph"
reviewers:
  - codex (plan) # default plan review
  - codex (diff) # another provider than the implementer
files:
  - intent/2026-12-28-242-retry-unsaved-lines.md
  - spec/2026-12-28-242-retry-unsaved-lines.md
  - plan/2026-12-28-242-retry-unsaved-lines.md
  - src/db/repos/meetings.rs
  - src/daemon/session.rs
  - src/daemon/session/unsaved.rs # new: the queue
  - src/daemon/session/live.rs
  - src/daemon/session/recording.rs
  - src/daemon/session/calls.rs
  - src/daemon/session/library.rs
  - src/daemon/session/notes.rs
  - src/daemon/session/interview.rs
  - src/daemon/session/command_tests.rs
  - shell/Client.qml
  - shell/Transcript.qml
  - shell/tests/harness-lines.qml
  - shell/tests/smoke.sh
  - shell/tests/fake-daemon.py
  - README.md
dependencies: []
---

# Plan: a transcript line that fails to save is saved later

Today `push_transcript` (`src/daemon/session/live.rs:189`) inserts a finished line once. If that fails, the line is only
in the live view and is lost. After this change it waits in memory and is saved when saving works again.

Decisions from the approved spec:

1. **Queue.** `Inner` holds the unsaved lines in spoken order: id, meeting id, who, speaker, full text, times. While it
   is empty, saving works as today. While it is not, new lines join its end and are not saved ahead of older ones.
2. **Stored once.** The id is made before the first try and reused. An id that is already stored counts as saved.
3. **Tries.** Every 5 s by one background task while the queue is not empty; when a recording finishes, before its end is
   stored and its notes are requested; and once at quit. From the front, stopping at the first failure, at most 200 lines
   for each hold of the session lock, with a 100 ms wait for a busy database instead of 5 s.
4. **Dropped only when** the meeting is gone, is deleted, or was replaced by Transcribe again. Transcribe again refuses
   when kept audio does not cover an unsaved line, as it does today for a stored one.
5. **Split** does not run for a meeting with unsaved lines. Its split marks stay stored.
6. **Events.** `transcript.final` gets `unsaved`; new event `transcript.saved` with the ids. An unsaved line has no id in
   `id`, so it has no Correct, Bookmark or Ask. The text of a shortened line says "is saved" only when it is.
7. **Messages.** One error when saving starts to fail, one notice when nothing waits any more. An error on a meeting that
   ends with unsaved lines, with their count; the notes are not written again. At quit a desktop notification with the
   count only, sent by the daemon, and the same count in the log.
   *Narrower than the spec:* the spec says the count is of lines "not in the notes". The notes are read later, and a line
   can be saved in between, so the text is "N lines were not saved when the meeting ended. They may be missing from its
   notes." Holding back saves until the notes are done would make the count exact, but would risk the lines for longer.
8. **Bound.** At most 2,000 lines and 8 MB of text, also for a single line. Lines beyond it are not kept. They are counted
   as lost for their meeting until the app quits or the meeting is deleted or replaced, and every message above adds them.
9. **No late voice check.** A late line keeps the label it had when spoken.

No change to the database format. A crash or power cut still loses the waiting lines.

## Done when

| Outcome | Proven by | When |
|---|---|---|
| O1 a line that could not be saved is saved in full once saving works | `unsaved_lines_are_saved_in_full_and_in_order` | pre-merge |
| O2 stored exactly once, in its own meeting, with its times | `unsaved_lines_stay_in_their_meeting`, `a_stored_line_is_not_stored_twice` | pre-merge |
| O3 a deleted meeting does not come back | `unsaved_lines_go_with_their_meeting` | pre-merge |
| O4 the app never says a line is saved when it is not | `unsaved_lines_say_so`, `an_unsaved_line_is_not_cited`, and the `lines` part of `shell/tests/smoke.sh` | pre-merge |
| O5 unsaved lines at the end or at quit are reported with their count | `finishing_with_unsaved_lines_counts_them`, `quitting_with_unsaved_lines_counts_them`, `quitting_twice_still_notifies` | pre-merge |
| O6 one warning and one message, not one for each line | `ten_unsaved_lines_give_one_error_and_one_notice` | pre-merge |

## Steps

1. `src/db/repos/meetings.rs:381`: add `add_line_as(c, id, ...)` with today's insert plus `ON CONFLICT(id) DO NOTHING`.
   `add_line` makes the id and calls it, so its other callers do not change. → verify by a test next to it: the same id
   twice gives one row with the first text; an unknown meeting is still an error.
   Deps: none
   Traps: only a conflict on `id` may be ignored, so no `INSERT OR IGNORE`.
   Skills: none
2. New `src/daemon/session/unsaved.rs`, a field `unsaved` in `Inner` (`src/daemon/session.rs:740`), and
   `src/daemon/session/live.rs:189`. → verify by the tests of O1, O2, O4 and O6, and `the_queue_is_bounded` (2,001 lines
   keep 2,000 and lose one; text just over 8 MB, also as one line, is lost and counted).
   - `Unsaved`: the queue, its bytes, whether the retry task runs, whether the user was warned, and the lost lines of each
     meeting.
   - `push_transcript`: make the id; if the queue is empty, try `add_line_as`; otherwise, or when it fails, queue the line.
     Return the id only when the line is saved, so the watch and voice check of `handle_live_event` work as today.
     The event has `"id": null, "unsaved": "<id>"`, or `"unsaved": null` for a saved line.
   - `Entry` (`session.rs:253`): `id` stays "stored row", `None` until saved, because answers cite any entry that has one
     (`config.rs:394`). A new `pending` holds the id until then.
   - `save_unsaved(g) -> bool`: one part. On an error, look the meeting up: gone → drop the entry and go on; there, or the
     lookup fails → stop. For what was saved: emit `transcript.saved` with `{"ids": [...]}`, move `pending` to `id`, and
     correct the text of shortened entries. The usual busy wait is put back on every way out.
   - After any save that leaves the queue empty while the user was warned: the notice, with the lost count if there is one.
     A line lost for its size alone leaves no queue, so the next line that is saved gives the notice.
   - The task: sleep 5 s, then try, until the queue is empty. The flag is cleared under the lock that saw it empty, so a
     line queued just after starts a new task. In tests the wait is 50 ms.
   Deps: 1
   Traps: `Inner` is behind a blocking lock: never hold it across an `await`. Log no text, only counts and the error.
   For `a_stored_line_is_not_stored_twice`, store the queued line's own id by hand first, then let the daemon try.
   Skills: none
3. What happens around a recording. → verify by the tests of O3 and O5, and one test for each point below that has a name.
   - `recording.rs:1394` `finish_recording`: after `settle_checks`, call `save_unsaved` until it is empty or stops, for at
     most 3 s in all, letting go of the lock between parts. Then store the end, and emit the meeting's error whether or not
     that worked.
   - `recording.rs:1190-1225` `audio_covers`: unsaved lines of the meeting count too. Extend the gap test at
     `command_tests.rs:8561`: an unsaved line in a gap refuses Transcribe again.
   - `recording.rs:1059` Transcribe again: after `replace_lines` succeeds, and under the same lock, drop the meeting's
     entries and lost count. On failure keep them. `replacing_the_transcript_settles_unsaved_lines` tests both.
   - `library.rs:1042` and `interview.rs:268`, the two places that delete a meeting: the same drop, after success.
   - `library.rs:966` `discard_rule`: false while the meeting has unsaved or lost lines, because the stored rule counts
     stored lines only. Every offer and the discard itself use it. `a_meeting_with_unsaved_lines_is_not_discardable`.
   - `calls.rs:785-816` `apply_splits`: return no parts, under the second lock, just before `split_at`. The marks stay
     stored, so the meeting is split when it is next recorded and stopped, as after a failed split today.
     `a_meeting_with_unsaved_lines_is_not_split`.
   - `recording.rs:214-231` (Play) and `library.rs:474` `load_lines` (reopen, Transcribe again): take the queue into account
     for the next speaker number and the time offset. `load_lines` also sends the meeting's unsaved lines, after the stored
     ones. `resuming_with_unsaved_lines_keeps_time_and_speakers` covers both, with a speaker no longer in the live window.
   - `notes.rs:565` `transcript_get`: without `around`, a new field `unsaved` with the meeting's unsaved lines, in the form
     of a line but with `id` null and `unsaved` set. `lines` does not change, so agents see the same text as today.
   - `calls.rs:1018` `quit`: only the first call does the work (`quitting.swap`). After the wait, try again until empty or
     stopped, at most 3 s in all. Under one lock take what is left and the lost counts out of `Inner`, so the task cannot
     save or report them after they are counted. If there are any, log the count and run `notify-send`, waiting at most
     2 s, then shut down. The program is a field on `Daemon`, as `gog_program` is, so tests use a slow stand-in.
   Deps: 2
   Traps: the service is killed 130 s after a stop request and quit already waits up to 120 s: 3 s and 2 s are the budget.
   The notification has no meeting title or text.
   Skills: none
4. `shell/Client.qml:300-435` and `shell/Transcript.qml:116`. → verify by new checks in the `lines` part of
   `shell/tests/smoke.sh`, with `shell/tests/harness-lines.qml`.
   - A row gets `unsaved` (the id, or empty). Its key is `lineId`, or `unsaved` when that is empty; `pushLine`, `rebuild` and
     `showStored` match rows by the key, so a line is shown once, saved or not.
   - `rebuild()` raises `rowsEpoch` first, so an earlier rebuild stops, and puts the reply's `unsaved` lines after the last
     page of stored ones.
   - `transcript.saved` moves `unsaved` to `lineId`, which brings the buttons back, and corrects the text of a shortened row.
     An id that is not shown causes one `rebuild()`, for example when the save came between two pages. While an older part
     is being read nothing is done, as going back to live rebuilds.
   - The mark is the text "Not saved yet", from the row's `unsaved`, in the style of the row's other small labels.
   - Checks: the mark and missing buttons, and both after the event; an unsaved line before and during a jump to an older
     line, then back to live; reopening its meeting; a save between two pages. Each time the line is there exactly once.
   Deps: 2, 3
   Traps: start quickshell only through the scripts in `shell/tests/`; invented text only; an event or reply without the new
   field must work as today. `shell/tests/fake-daemon.py` answers `transcript.get`.
   Skills: none
5. `README.md`, "During a meeting": what "Not saved yet" means, that the app tries again by itself, and that quitting or a
   crash loses such lines. → verify by reading it against the tests' texts.
   Deps: 3, 4
   Traps: none
   Skills: none

## Tests

- Red first: write the O1, O5 and O6 tests against today's code, with only the calls that exist today, and record the failures.
- Saving is refused with a SQLite trigger on `meeting_lines` (`RAISE(ABORT,'full')`), as `command_tests.rs:8264` does
  for `meeting_items`.
- `cargo test --lib -- unsaved` and the related tests (`split`, `retranscribe`, `finish`, `quit`, `delete`, `discard`, `resum`) → pass.
- `cargo test --workspace`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo fmt --check` → clean.
- `shell/tests/lint.sh` and `shell/tests/smoke.sh` → pass. CI runs the rest on the pull request.
- No load tests on the owner's machines. A really full disk is not tested; the trigger stands in for it.

## Rollback

Revert the merge commit. Nothing stored changes form, so no data needs to be converted back.

## Deviations

- Files not in the list: `src/db/mod.rs` and `src/db/encryption.rs` (the usual 5 s wait has a name now, so it can be put
  back after a try), and `src/daemon/session/citation_tests.rs` (its entries need the new field).
- `transcript.saved` also has `meeting`, one event for each. Without it, a save for an earlier meeting would act on the
  meeting that is shown.
- Step 4: a save that arrives while a rebuild runs starts the rebuild again, whether or not the line is shown, because the
  event can overtake a reply that still calls the line unsaved. Without a running rebuild an unknown id does nothing, as
  the overlay may have dropped its oldest rows. Rebuilds have their own counter, not `rowsEpoch`, so that they do not
  cancel a jump to a line.
- After the diff review: a line that does not fit in the queue is shown without the mark, and the user is told once that new
  lines are lost, a second error next to the one of decision 7. `transcript.get` gives the waiting lines only with the last
  page, and `src/mcp/mod.rs` (not in the list) takes them out of what agents get. Reopening a meeting shows the newest 500
  lines, stored and waiting together.
- The bound's test is called `the_unsaved_queue_is_bounded`.

## Evidence

- 1: cf502fd
- 1: `cargo test --lib -- a_line_added_twice` → 1 passed
- 2: cf502fd
- 2: 211d638
- 2 red: `cargo test --lib -- unsaved` with the old code → 3 of 3 failed: "the lines were not saved", 10 errors where 1 was wanted, no error with a count
- 3: cf502fd
- 3 red: `cargo test --lib -- finishing_with_unsaved_lines` with the old code → failed, no error on the meeting
- 3: `cargo test --lib -- split retranscribe finish quit delet discard resum restor transcript citation` → 200 passed, 1 ignored
- 4: cf502fd
- 4: 211d638
- 4: `shell/tests/smoke.sh` → smoke ok, with 8 new checks in the lines part; `shell/tests/lint.sh` → exit 0
- 5: README.md
- O1: `cargo test --lib -- unsaved_lines_are_saved_in_full_and_in_order` → passed
- O2: `cargo test --lib -- unsaved_lines_stay_in_their_meeting a_stored_line_is_not_stored_twice` → 2 passed
- O3: `cargo test --lib -- unsaved_lines_go_with_their_meeting replacing_the_transcript` → 2 passed
- O4: `cargo test --lib -- unsaved_lines_say_so an_unsaved_line_is_not_cited` → 2 passed, and `smoke.sh` as above
- O5: `cargo test --lib -- finishing_with_unsaved quitting_` → passed
- O6: `cargo test --lib -- ten_unsaved_lines` → passed
- All: `cargo test --workspace -- --test-threads=8` → library 1159 passed, 6 ignored, no failures anywhere; clippy with `-D warnings` and `cargo fmt --check` clean
- Two runs on a busy machine (load 45 to 55) failed on time limits, in tests this change does not touch: 11 scan and wait tests, and `duplicateRefused` in `smoke.sh`. All passed when run again.

## Review triage

- codex-plan r1: 8 findings
- codex-plan r1 F1 [blocker] Transcribe again can drop an unsaved line that the kept audio does not cover => fixed (plan/2026-12-28-242-retry-unsaved-lines.md)
- codex-plan r1 F2 [blocker] the overlay loses an unsaved line after a jump, reopen or reconnect => fixed (plan/2026-12-28-242-retry-unsaved-lines.md)
- codex-plan r1 F3 [blocker] a second quit can shut down before the notification, and the last tries have no total limit => fixed (plan/2026-12-28-242-retry-unsaved-lines.md)
- codex-plan r1 F4 the count at the end can differ from what the notes contain => fixed (plan/2026-12-28-242-retry-unsaved-lines.md)
- codex-plan r1 F5 Play does not use the changed offset and speaker number => fixed (plan/2026-12-28-242-retry-unsaved-lines.md)
- codex-plan r1 F6 one oversized line breaks the 8 MB bound, and lost counts can vanish before quit => fixed (plan/2026-12-28-242-retry-unsaved-lines.md)
- codex-plan r1 F7 an unsaved line with an id would be cited in answers => fixed (plan/2026-12-28-242-retry-unsaved-lines.md)
- codex-plan r1 F8 a meeting whose lines wait can be offered for discard => fixed (plan/2026-12-28-242-retry-unsaved-lines.md)
- codex-diff r1: 4 findings
- codex-diff r1 F1 [blocker] a line dropped because the queue is full is marked as waiting => fixed (211d638)
- codex-diff r1 F2 agents get every waiting line with each transcript call => fixed (211d638)
- codex-diff r1 F3 reopening a meeting with many waiting lines goes over the live window and the event channel => fixed (211d638)
- codex-diff r1 F4 no test saves a line between two real pages => fixed (211d638)
