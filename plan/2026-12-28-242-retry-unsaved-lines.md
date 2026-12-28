---
status: draft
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
  - src/daemon/session/interview.rs
  - src/daemon/session/command_tests.rs
  - shell/Client.qml
  - shell/Transcript.qml
  - shell/tests/harness-lines.qml
  - shell/tests/smoke.sh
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
4. **Dropped only when** the meeting is gone, is deleted, or was replaced by Transcribe again.
5. **Split** does not run for a meeting with unsaved lines. Its split marks stay stored.
6. **Events.** `transcript.final` gets `unsaved`; new event `transcript.saved` with the ids. An unsaved line has no id in
   `id`, so it has no Correct, Bookmark or Ask. The text of a shortened line says "is saved" only when it is.
7. **Messages.** One error when the queue starts to fill, one notice when it is empty again. An error on a meeting that
   ends with unsaved lines, with the count not in its notes; the notes are not written again. At quit a desktop
   notification with the count only, sent by the daemon, and the same count in the log.
8. **Bound.** 2,000 lines and 8 MB of text. Lines beyond it are not kept, and are counted as lost in those messages.
9. **No late voice check.** A late line keeps the label it had when spoken.

No change to the database format. A crash or power cut still loses the waiting lines.

## Done when

| Outcome | Proven by | When |
|---|---|---|
| O1 a line that could not be saved is saved in full once saving works | `unsaved_lines_are_saved_in_full_and_in_order` | pre-merge |
| O2 stored exactly once, in its own meeting, with its times | `unsaved_lines_stay_in_their_meeting`, `a_stored_line_is_not_stored_twice` | pre-merge |
| O3 a deleted meeting does not come back | `unsaved_lines_go_with_their_meeting` | pre-merge |
| O4 the app never says a line is saved when it is not | `unsaved_lines_say_so`, and the `lines` part of `shell/tests/smoke.sh` | pre-merge |
| O5 unsaved lines at the end or at quit are reported with their count | `finishing_with_unsaved_lines_counts_them`, `quitting_with_unsaved_lines_counts_them` | pre-merge |
| O6 one warning and one message, not one for each line | `ten_unsaved_lines_give_one_error_and_one_notice` | pre-merge |

## Steps

1. `src/db/repos/meetings.rs:381`: add `add_line_as(c, id, ...)` with today's insert plus `ON CONFLICT(id) DO NOTHING`.
   `add_line` makes the id and calls it, so its other callers do not change. → verify by a test next to it: the same id
   twice gives one row with the first text; an unknown meeting is still an error.
   Deps: none
   Traps: only a conflict on `id` may be ignored, so no `INSERT OR IGNORE`.
   Skills: none
2. New `src/daemon/session/unsaved.rs`, a field `unsaved` in `Inner` (`src/daemon/session.rs:740`), and
   `src/daemon/session/live.rs:189`. → verify by the tests of O1, O2, O4 and O6, and the bound (2,001 refused lines
   keep 2,000 and count one as lost).
   - `Unsaved`: the queue, its bytes, whether the retry task runs, and lost lines counted for each meeting. An empty
     queue accepts one line of any size, so there is always a queue when something is unsaved.
   - `push_transcript`: make the id; if the queue is empty, try `add_line_as`; otherwise, or when it fails, queue the line.
     Return the id only when the line is saved, so the watch and voice check of `handle_live_event` work as today.
     `Entry.id` is `Some` for unsaved lines too. The event has `"id": null, "unsaved": "<id>"`, or `"unsaved": null`.
   - `save_unsaved(g) -> bool`: one part. On an error, look the meeting up: gone → drop the entry and go on; there, or the
     lookup fails → stop. Emit `transcript.saved` with `{"ids": [...]}`, correct the text of shortened `Entry` rows, and
     when the queue becomes empty emit the notice, with the lost count if there is one. The usual busy wait is put back on
     every way out.
   - The task: sleep 5 s, then try, until the queue is empty. The flag is cleared under the lock that saw it empty, so a
     line queued just after starts a new task. In tests the wait is 50 ms.
   Deps: 1
   Traps: `Inner` is behind a blocking lock: never hold it across an `await`. Log no text, only counts and the error.
   Skills: none
3. What happens around a recording. → verify by the tests of O3 and O5, `a_meeting_with_unsaved_lines_is_not_split`, and
   `resuming_with_unsaved_lines_keeps_time_and_speakers`.
   - `recording.rs:1394` `finish_recording`: after `settle_checks`, call `save_unsaved` until it is empty or stops, letting
     go of the lock between parts. Emit the meeting's error after its end is stored. Then forget its lost count, but not
     while quitting, as quit reports it.
   - `recording.rs:1059` Transcribe again: after `replace_lines` succeeds, and under the same lock, drop the meeting's
     entries and lost count. On failure keep them.
   - `library.rs:1042` and `interview.rs:268`, the two places that delete a meeting: the same drop, after success.
   - `calls.rs` `apply_splits`: return no parts, before `split_at`, under the lock it already holds. The marks stay
     stored, so the meeting is split when it is next recorded and stopped, as after a failed split today.
   - `library.rs:474` `load_lines`: take the queue into account for the next time offset and speaker number, so resuming
     such a meeting does not reuse them.
   - `calls.rs:1018` `quit`: after the wait, try once more (parts until empty or stopped). If lines are left or lost, log
     the count and run `notify-send`, waiting at most 2 s, then shut down. Take the counts out of `Inner` first, because
     `quit` can run twice. The program is a field on `Daemon`, as `gog_program` is, so tests use a stand-in.
   Deps: 2
   Traps: the service is killed 130 s after a stop request and quit already waits up to 120 s, so nothing here may wait
   longer than the times above. The notification has no meeting title or text.
   Skills: none
4. `shell/Client.qml:409-435` and `shell/Transcript.qml:116`. → verify by new checks in the `lines` part of
   `shell/tests/smoke.sh`, with `shell/tests/harness-lines.qml`.
   - A row gets `unsaved` (the id, or empty). `transcript.saved` moves it to `lineId`, which brings the buttons back, and
     corrects the text of a shortened row. If a row with that `lineId` is already there, the unsaved one is removed.
   - `rebuild()` keeps unsaved rows. A saved id that is not shown at all causes one `rebuild()`, unless an older part of
     the transcript is being read; going back to live rebuilds anyway.
   - The mark is the text "Not saved yet", from the row's `unsaved`, in the style of the row's other small labels.
   Deps: 2
   Traps: start quickshell only through the scripts in `shell/tests/`; invented text only; an event without the new field
   must work as today.
   Skills: none
5. `README.md`, "During a meeting": what "Not saved yet" means, that the app tries again by itself, and that quitting or a
   crash loses such lines. → verify by reading it against the tests' texts.
   Deps: 3, 4
   Traps: none
   Skills: none

## Tests

- Red first: write the O1, O5 and O6 tests against today's code, with only the calls that exist today, and record the failures.
- Saving is refused with a SQLite trigger on `meeting_lines` (`RAISE(ABORT,'full')`), as `command_tests.rs:8264` does.
- `cargo test --lib -- unsaved` and the related tests (`split`, `retranscribe`, `finish`, `quit`, `delete`) → pass.
- `cargo test --workspace`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo fmt --check` → clean.
- `shell/tests/lint.sh` and `shell/tests/smoke.sh` → pass. CI runs the rest on the pull request.
- No load tests on the owner's machines. A really full disk is not tested; the trigger stands in for it.

## Rollback

Revert the merge commit. Nothing stored changes form, so no data needs to be converted back.

## Deviations

None yet.

## Evidence

## Review triage
