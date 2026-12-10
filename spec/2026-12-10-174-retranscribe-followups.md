---
status: approved
issue: 174
intent: intent/2026-12-10-174-retranscribe-followups.md
---

# Spec: Transcribe again: live recording priority, speakers and note chunks

## Design

### 1. Old summaries are cleared with the old lines

This is a bug found while writing this spec, and it is worse than the
issue says.

**Today:**
- `meetings::replace_lines` (`src/db/repos/meetings.rs:676`) replaces the
  lines but leaves `meeting_note_chunks`.
- Each chunk covers line rowids up to its `last_line`. The new lines get
  higher rowids, so the notes pass
  (`src/ai/recap.rs:1271`, `notes`):
  - treats them all as new;
  - summarises them into new chunks;
  - then consolidates the old and the new chunk bodies together.
- So after **Transcribe again**, the notes mix both transcripts, and
  citations and the export fallback can still point at the old one.

**Change:** `replace_lines` deletes the meeting's note chunks in the same
transaction. The Regenerate run that follows (already started by
`retranscribe_run`) then summarises the new lines from scratch.

**Items from the old chunks** (team meetings):
- The same transaction deletes the meeting's untouched extracted items,
  the ones `recap.rs:398` `eligible` selects: draft, open, not carried over.
- Items the owner edited, closed or carried over stay.
- The new chunks extract items again, so drafts are not duplicated.

### 2. Speakers carry over by time, not from the engine

The issue proposed "carry speakers through from the engine". That does not
work:
- Parakeet has no speakers.
- Deepgram's batch path is called once per utterance, and each call
  numbers its speakers from 0. The numbers do not match across calls or
  match the live session's, so stored speaker names would land on the
  wrong people.

**Instead:** before deleting, `replace_lines` reads the old lines' `who`,
`speaker`, `start` and `end`. Each new line takes the speaker of the old
line on the same side (`who`) that overlaps it most in time. If no old
line with a speaker overlaps it, the speaker is `None`.

This keeps the live session's speaker separation, and the names given to
it, whichever engine transcribes again. `add_line` already takes the
speaker argument (today `None`).

### 3. Live recognition comes first: measure, then decide

**Today:**
- One lock, `DECODE` (`src/speech/stt/mod.rs:10`), covers every
  in-process decode.
- Batch pieces are utterances of at most 15 s (`LONGEST`,
  `transcription.rs:518`). At the measured real-time factor of about 0.09,
  that is about 1.4 s.
- So a live chunk waits at most about one batch piece, unless the lock
  keeps going back to the batch.

**Measurement:**
- A short example, `examples/decode_contention.rs`, on p620 with the real
  model and generated speech (the #136 audio from
  `tools/hotwords/make_audio.sh`, joined into pieces).
- One thread decodes 15 s pieces back to back for about 60 s. Another
  times 5 s "live" pieces through the same lock.
- The same live timing is taken with nothing else running.
- One run of about a minute, nothing else started.

**Rule:**
- **Pause** if the live p95 latency rises by more than 1.0 s, or if any
  live piece waits behind more than one batch piece.
- **Pausing:** `retranscribe_run` waits before each piece while a
  recording is active, checking every second. The progress event carries
  `"paused": true`. The shell needs no change.
- **Otherwise** the result is recorded in the plan's Evidence and nothing
  else changes.

## Alternatives rejected

- **Take speaker numbers from a diarising batch call:** the numbers are
  per call and meaningless across calls (above).
- **Keep the old chunks and mark them stale:** a second state to carry
  everywhere chunks are read. Deleting is simpler, and Regenerate rebuilds
  them.
- **Refuse to start a recording during Transcribe again:** blocks the
  owner's real call for a background job. Recording always wins.
- **Pause without measuring:** the approved intent asks for the
  measurement first. Pausing is about 10 lines if needed.

## Risks

- **Old items are deleted:**
  - only untouched drafts go;
  - if the new run's item extraction fails, the meeting has fewer items
    until the owner regenerates;
  - the notes failure notice already covers that case.
- **A wrong speaker by overlap:** when two speakers talk over each other,
  a new line can take the wrong one. That is no worse than live
  separation, which already made the same split.
- **The measurement** runs the model for about a minute on p620. It is
  one short run with no loops, per the no-artificial-load rule.
- p620 only.

## Verification

- **`replace_lines` unit tests** with synthetic lines:
  - chunks are gone after a replace;
  - untouched draft items are gone, and edited or closed items stay;
  - speakers map by overlap, including no overlap, the other side, and a
    tie broken by the larger overlap;
  - the existing bookmark and rollback tests still pass.
- **The #131 Retranscribe daemon test** gains a meeting with note chunks
  and a speaker name:
  - after Transcribe again, the notes come only from new chunks;
  - the named speaker still shows on the new lines.
- **The measurement's numbers** go in the plan's Evidence, with the
  decision. If pausing is added: a daemon test where a recording starts
  mid-run, no piece is decoded until it stops, and `paused` is emitted.
- `cargo test` and clippy `-D warnings` pass.
