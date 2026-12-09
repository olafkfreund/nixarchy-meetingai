---
status: draft
issue: 131
author: olafkfreund
---

# Intent: optional short-lived audio for re-transcription and speaker separation

## Problem

MeetingAI keeps no audio: it transcribes as it listens and throws the
sound away. That protects privacy, but it means:
- a transcript damaged by a bad engine choice, a wrong language or a
  network failure can never be redone;
- speakers on the other side are all "them" (or "Speaker 1, 2…" with an
  online engine). Online speaker separation on the device failed in #61
  (36% coverage, 9.3% errors, `docs/eval/2026-11-diarization.md`).
  Separating speakers offline, over the whole meeting at once, is a
  different and easier problem, but it needs the audio.

## Proposed outcome

- **Off by default.** When the owner turns it on, a meeting's audio is
  kept, encrypted, for a short time (for example 24 hours or 7 days), then
  deleted automatically.
- **Re-transcribe:** while it is kept, the owner can transcribe the
  meeting again (another engine or language), replacing the lines.
- **Name speakers:** speakers are separated offline after the meeting.
  The owner names each one once, and names carry over within a series.
- The owner can delete a meeting's audio at any time, and deleting the
  meeting deletes it.

This is large. The intent covers the goal; the spec will propose a first
slice.

## Affected users and systems

- Daemon capture, storage (an encrypted audio store and its cleanup), the
  speech engines, and the Library.
- Settings and the Nix module.
- p620 only.

## Constraints

- Audio is never kept for a local-only interview, and never without the
  owner's setting; the overlay shows when audio is being kept.
- Encrypted at rest like the database; deleted on schedule even if the app
  was not running at the deadline (cleaned up at the next start).
- Never sent to a provider unless the owner re-transcribes with an online
  engine, which then says so.
- Before speaker naming ships, offline separation is measured on synthetic
  audio. `examples/diarize_eval` from #61 was removed since; it comes back
  or is replaced.
- No real recordings in tests or the repository.

## Open questions

- **First slice:** ship keeping audio plus re-transcribe first, and
  speaker separation as a second task after its measurement? (I'd
  recommend this; separation may fail its measurement like #61 did.)
- **How long:** what retention default do you want (24 hours, 7 days)?
