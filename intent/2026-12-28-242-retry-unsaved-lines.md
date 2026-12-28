---
status: approved
issue: 242
author: olafkfreund
---

# Intent: a transcript line that fails to save is saved later

## Problem

During a meeting each finished line is saved once. When that fails, for example because the disk is full for a
moment, the app shows an error and the line stays in the live view, but nothing tries to save it again. Freeing
the space does not help: the line is missing when the meeting is opened later, and from everything made from the
saved lines. With audio not kept (the default), it cannot be recovered.

The live view can also be wrong about it. For a line over 32,000 bytes it says "the complete original is saved",
even when saving has just failed.

Found by reading `push_transcript` in `src/daemon/session/live.rs`, not from a report. How often it happens on
the owner's machines is not known.

## Proposed outcome

- **O1.** A line that could not be saved during a meeting is saved, in full, once saving works again.
- **O2.** Such a line is stored exactly once, in the meeting it was spoken in, with its own times, also when another meeting has started since.
- **O3.** A meeting the user deleted does not come back, in whole or in part, because of a late line.
- **O4.** The app never says a line is saved when it is not.
- **O5.** If lines are still unsaved when the meeting ends or the app quits, the user is told that lines are missing and how many.
- **O6.** While saving keeps failing, the user gets one warning, not one for every line, and a message when it works again.

## Affected users and systems

- Daemon: `src/daemon/session/live.rs`, and stop, split and quit in `src/daemon/session/`.
- Overlay: the live transcript, which gets a line's id later than today.
- Everyone who records; no change to the stored data format is expected.

## Constraints

- Recording and live answers must not wait for a retry.
- Memory for unsaved lines is bounded.
- Quitting must not hang on a disk that stays full.
- Tests, issues and docs use invented text only.

## Open questions

1. **Unsaved lines when the app quits.** Recommended: try once more, then tell the user how many are lost.
   Writing them to another file would leave meeting text outside the encrypted database.
2. **Notes made while lines are unsaved.** Recommended: at the end of a meeting, try the unsaved lines before the
   notes are written, and write the notes from what is saved if that fails.
