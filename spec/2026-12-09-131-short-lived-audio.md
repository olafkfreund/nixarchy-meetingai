---
status: approved
issue: 131
intent: intent/2026-12-09-131-short-lived-audio.md
---

# Spec: keep meeting audio for a short time, and re-transcribe from it

First slice, as decided: keep the audio and re-transcribe. Separating
speakers is a later task, after its own measurement.

## Design

### Keeping the audio

- **Where it is tapped:** the recording loop already has both channels
  together as interleaved 16 kHz stereo (`SessionEvent::Audio` at
  `src/daemon/session.rs:5109`). The existing debug tap writes this same
  stream as a WAV (`src/daemon/tap.rs:28-35`). The store is fed from the
  same point. Pause already drops audio before this point, so nothing
  from a pause is kept.
- **Format:** 16-bit PCM stereo (mic left, system right): 64 KB/s, about
  230 MB per hour. No compression in this slice.
- **Encryption:** AES-256-GCM (`aes-gcm` is already a dependency).
  - The data is written in 60-second chunks, each with a random nonce.
  - Files go under `<data dir>/audio/<meeting id>/<n>.chunk`; the
    directory is 0700, the files 0600, and symlinks are refused
    (`open_private`, `src/core/security/files.rs:11`).
  - The key is a separate 32-byte `audio.key` beside the database key,
    created the same way (`src/db/encryption.rs:106-137`).
- **When:**
  - only while the setting is on;
  - never for a meeting with a candidate that is local-only;
  - never while the session is local-only.

  If a meeting becomes local-only during the recording, what was kept is
  deleted at once and keeping stops.
- **The overlay shows it:** a small "Audio kept" chip while recording,
  with a tooltip giving how long it is kept.

### Deleting it

- **Retention:** `audio_keep_hours`, default **24**. The owner confirms or
  changes this default at spec approval.
  - A sweep runs at daemon start and every hour. It deletes every
    meeting's audio older than the retention, counted from the meeting's
    end.
  - A meeting still recording or finishing is never swept.
- **Delete now:** `audio.delete {meeting}`, and a Library action "Delete
  audio".
- **Deleting a meeting** deletes its audio (`delete_session_rows`,
  `session.rs:7039`), and so does turning the setting off. Off deletes
  all kept audio after the Settings confirmation: "Turning this off
  deletes kept audio now".

### Re-transcribing

- **`meetings.retranscribe {meeting, engine?, language?}`**, owner only.
  - It is refused while recording, without kept audio, for interviews,
    and for agents and mcp.
  - It decodes the chunks and runs the batch path of the chosen engine:
    Parakeet `transcribe` (`src/speech/stt/parakeet.rs:160`, 30 s pieces),
    or an online batch API (`src/speech/stt/transcription.rs:150`).
  - An online engine shows "This sends the audio to <provider>" in the
    confirmation first.
- **What it replaces**, in one transaction:
  - the meeting's lines;
  - bookmarks, mapped to the new line nearest in time;
  - transcript edits are lost; the confirmation says so.
- **Then** the notes and items are regenerated through the existing
  regenerate path, which keeps the #151 rule for edited notes once that
  lands.
- **Progress:** `retranscribe.progress {meeting, done, total}` events, and
  `notes.updated` when done. A failure leaves the old lines untouched.
- **The Library:** on a meeting with kept audio, a "Transcribe again…"
  action. It shows a dialog with the engine and language, and the
  warnings above.

### The setting

- `keep_audio`: a bool, off by default. The Settings label is "Keep
  meeting audio for a short time (encrypted) to transcribe again".
- `audio_keep_hours`: a number from 1 to 168.
- Nix `settings.keepAudio` and `settings.audioKeepHours`. Neither is in
  `MCP_SETTINGS`.

## Alternatives rejected

- **Storing the audio in the SQLCipher database:** large blobs bloat the
  database and its WAL; separate files are cheaper to delete.
- **Opus or FLAC compression:** a new dependency. It can come later if
  disk use matters (230 MB per hour).
- **Speaker separation in this slice:** the owner put it in a second task,
  after a measurement. `examples/diarize_eval` from #61 was removed and
  comes back then.

## Risks

- **Disk:** 230 MB per hour at the default of 24 hours. Several hours of
  meetings in a day is about 1–2 GB. The Settings row states the rate.
- **A crash during a meeting** leaves chunks for a meeting that may never
  finish. The sweep counts from the last chunk's time when the meeting
  has no end.
- **Privacy:** audio on disk, even encrypted, is new. The feature is off
  by default, never applies to local-only interviews, deletes on a
  schedule, and is visible while active.
- **Re-transcribing loses transcript edits and moves bookmarks.** The
  confirmation says so.
- Hosts: p620 only.

## Verification

- **Rust tests**, with synthetic audio and no real recordings:
  - chunks are encrypted (the bytes are not the PCM) and decrypt back
    exactly;
  - the files are 0600 and a symlink is refused;
  - no chunks with the setting off, for a local-only interview, or during
    a pause;
  - turning local-only on mid-meeting deletes the chunks;
  - the sweep deletes expired audio and keeps recent audio and live
    meetings; deleting a meeting or turning the setting off deletes its
    audio;
  - re-transcribing with a fake engine replaces the lines, maps
    bookmarks, regenerates notes, and leaves the old lines on failure;
  - the refusals (recording, no audio, interview, agent and mcp);
  - the settings and Nix validity.
- **Red runs:** without the local-only check, an interview keeps audio;
  without the sweep, expired audio stays.
- **Shell (fake daemon):** the chip, "Transcribe again…" with its
  warnings, and "Delete audio".
- **Suites:** `cargo test`, clippy, Nix checks, `smoke.sh`, `lint.sh`,
  `keys.sh`.
