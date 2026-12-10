---
status: approved
issue: 174
author: olafkfreund
---

# Intent: Transcribe again: live recording priority, speakers and note chunks

## Problem

The #131 diff review left two gaps in **Transcribe again**:

1. **A new recording can start while an older meeting is transcribed
   again.** Local Parakeet has one decoder, so live recognition waits
   behind each batch chunk. It is not known how long that delay is. If it
   is noticeable, the live transcript (and its answers) lags during a real
   call.
2. **The new transcript loses what the old one had.**
   - Every line is written without a speaker number, so speaker names
     from an online engine with speaker separation no longer apply.
   - The live note chunks still describe the old transcript. They are used
     for citations and as the export summary fallback, so they can cite
     lines that no longer exist.

## Proposed outcome

- A recording that starts during **Transcribe again** is not slowed down
  in a way the owner can notice. The delay is measured first. The batch
  pauses while recording only if the delay matters.
- After **Transcribe again**:
  - lines carry the speaker numbers the engine reports, so named
    speakers still show when the engine separates speakers;
  - no citation or export points at the old transcript.

## Affected users and systems

- The daemon's Transcribe again run and live recognition
  (`src/daemon/session.rs`), and the note chunks in the database.
- p620 only.

## Constraints

- Synthetic audio and data only; no real recordings in tests or in the
  repository.
- Measure on p620 without artificial load: a short run, no stress loops.
- No change to the shell unless the spec shows one is needed.

## Open questions

- If the measured delay is small, is a note in the plan enough, with no
  pause added? The spec proposes a threshold.
