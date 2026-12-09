---
status: approved
issue: 131
spec: spec/2026-12-09-131-short-lived-audio.md
tiers:
  1: "standard — two settings through Rust, Nix, the fixture and generated docs; existing settings tests"
  2: "heavy — a new encryption key and encrypted audio at rest; red runs required"
  3: "heavy — privacy: what is kept and when it is deleted (local-only, sweep, meeting delete, setting off); red runs required"
  4: "heavy — re-transcription replaces a meeting's lines, bookmarks and notes in place; red run required"
  5: "standard — the chip, Library actions and settings labels with fake-daemon and harness checks"
  6: "light — README paragraphs, checked by reading and the diff review"
reviewers:
  - codex      # plan reviewer (manager is Claude): Codex is out of quota until 2026-12-10 23:52; recorded as not obtained
  - codex-diff # diff reviewer: a fresh Codex review gets only the plan, the diff and the contract, or not obtained while out of quota
files:
  - plan/2026-12-09-131-short-lived-audio.md
  - src/core/models/settings.rs
  - src/daemon/nix_settings.rs
  - src/daemon/audio_store.rs
  - src/daemon/mod.rs
  - src/daemon/protocol.rs
  - src/daemon/session.rs
  - src/db/repos/meetings.rs
  - nix/hm-module.nix
  - flake.nix
  - tests/fixtures/nix-settings.json
  - shell/Client.qml
  - shell/Header.qml
  - shell/Library.qml
  - shell/tests/fake-daemon.py
  - shell/tests/harness-library.qml
  - shell/tests/harness-desktop.qml
  - shell/tests/smoke.sh
  - README.md
dependencies: []
---

# Plan: keep meeting audio for a short time, and re-transcribe from it

All steps stay with the manager, in order: each builds on the one before.
So `coders:` is empty.

## Approved decisions (from the spec)

- **Tap point:** the recording loop's `SessionEvent::Audio`
  (`src/daemon/session.rs:5109`), next to the debug tap (`tap_audio`,
  `:5234`).
  - The samples are interleaved 16 kHz stereo (mic left, system right).
  - Pause already drops audio before this point.
- **Storage:**
  - 16-bit PCM in 60 s chunks;
  - AES-256-GCM (`aes-gcm` 0.11 is already a dependency) with a random
    nonce per chunk;
  - `<data dir>/audio/<meeting>/<n>.chunk`, directory 0700, files 0600, no
    symlinks (`open_private`, `src/core/security/files.rs:11`);
  - key `audio.key`, 32 bytes, beside the database key and made the same
    way (`src/db/encryption.rs`).
- **When:** only with `keep_audio` on, never for a local-only meeting or
  session. Turning local-only on mid-meeting deletes what was kept and
  stops keeping.
- **Visible:** an "Audio kept" chip while recording, with the retention in
  its tooltip.
- **Deleting:**
  - `audio_keep_hours` (1–168), default **24**;
  - a sweep at start and every hour, counted from the meeting's end (or
    from its last chunk when it has no end), never for a meeting that is
    recording or finishing;
  - `audio.delete {meeting}`;
  - deleting a meeting deletes its audio;
  - turning `keep_audio` off deletes all kept audio, after the Settings
    confirmation.
- **`meetings.retranscribe {meeting, engine?, language?}`** (owner only):
  - It is refused while recording, without audio, for interviews, and for
    agents and mcp.
  - It runs the engine's batch path: Parakeet `transcribe` (`parakeet.rs:160`)
    or online batch (`transcription.rs:150`).
  - **In one transaction:** the lines are replaced, and bookmarks move to
    the nearest new line in time.
  - Then the notes and items regenerate through the existing path.
  - It sends `retranscribe.progress` events, then `notes.updated`. A
    failure leaves the old lines.
  - The confirmation names what is lost (transcript edits) and, for an
    online engine, that the audio goes to the provider.
- **Settings:**
  - `keep_audio` (bool, off), labelled "Keep meeting audio for a short
    time (encrypted) to transcribe again";
  - `audio_keep_hours`;
  - Nix `keepAudio` and `audioKeepHours`;
  - neither is in `MCP_SETTINGS`.

## Plan-level decisions (the review should check them)

- **A module `src/daemon/audio_store.rs`** owns everything on disk:
  - `AudioStore::open(data_dir)` loads or creates `audio.key`;
  - `Writer::new(meeting)`, `push(&[f32])` (it converts to i16), and
    `finish()`;
  - `read(meeting) -> Vec<f32>` (interleaved);
  - `delete(meeting)`, `delete_all()`, and `sweep(now, keep, live_ids,
    ends)`.

  The chunk layout is: a 4-byte magic `MAAU`, a version byte, a 12-byte
  nonce, then the ciphertext and tag. The plaintext is the i16 LE PCM.
- **It is held on `Inner` like `tap`:** `g.audio_writer:
  Option<audio_store::Writer>`.
  - It is created in `record_start` when `keep_audio && !local_now`.
  - It is fed in a new `keep_audio(&samples)`, called next to `tap_audio`.
    It copies `tap_audio`'s rule (`:5234`): if `local_now` turns true, it
    drops the writer and deletes that meeting's audio.
  - It is finished in `stop_locked` (`:4976`).
- **The sweep task** is spawned in the daemon's start-up next to the other
  periodic tasks. It runs once at start, then hourly. The meeting end
  times come from `meetings.ended_at`, and the live ids from `g`.
- **Meeting delete:** `delete_session_rows` (`:7039`) calls
  `audio_store.delete(id)` after the rows are gone.
- **Setting off:** the `settings.set` path for `keep_audio = false` calls
  `delete_all()`. The shell confirms before it sends this.
- **Re-transcription:**
  - It reads the chunks and splits the two channels. The mic is "me" and
    the system channel "them", as live.
  - It runs the batch engine per channel and merges the lines by start
    time.
  - **Replacing:** a new `meetings::replace_lines(tx, meeting, lines)`
    deletes and inserts the lines. It remaps `line_bookmarks` to the new
    line with the nearest `start_time`, and clears `edited_at`. One
    transaction.
  - It then calls the existing `notes.regenerate` internals
    (`register_notes` + `write_meeting_artifacts`), which keep #151's rule
    once that lands.
  - It runs on a spawned task with progress events. A failure before the
    transaction changes nothing.
- **`state.get`** gains `audio_kept: bool` for the chip. A meeting's
  `notes.get` gains `audio: {kept: bool, expires_at}` for the Library.

## Steps

1. The settings `keep_audio` and `audio_keep_hours`, built like
   `calendar_enabled` and `brief_minutes`:
   - `settings.rs` (the `pairs` count goes up by two);
   - `nix_settings.rs` (a bool, and 1–168);
   - `hm-module.nix`, the flake example, the fixture;
   - the README options block, regenerated;
   - `Library.qml` labels, and the fake's `settings.search` rows.

   → verify by `timeout 900 nix develop -c cargo test --lib settings` and
   the `docs-match` and `hm-settings-file` checks.

2. `audio_store.rs` (+ `mod.rs`):
   - the key, `Writer`, `read`, `delete`, `delete_all` and `sweep`.
   - Tests:
     - a round trip of exact samples (after i16);
     - the file bytes do not contain the plaintext PCM;
     - a changed byte fails to decrypt;
     - 0600 and 0700 modes;
     - a symlinked `audio` directory is refused;
     - the sweep keeps recent and live meetings and deletes expired ones.

   → verify by `timeout 900 nix develop -c cargo test --lib audio_store`.

   Red run: with the encryption step bypassed (plaintext written), the
   "no plaintext" test fails.

3. Keeping and deleting in the daemon (`session.rs`):
   - the writer on `Inner`;
   - `keep_audio()`, with the local-only rule;
   - the finish at stop;
   - the sweep task;
   - delete on meeting delete and on setting off;
   - `state.get` `audio_kept`.
   - Tests, with synthetic `SessionEvent::Audio` through the existing
     test hooks:
     - chunks are written with the setting on;
     - none with it off, for a local-only candidate, or while paused;
     - local-only turned on mid-meeting deletes the chunks;
     - meeting delete and setting off delete;
     - `audio_kept` is reported.

   → verify by `timeout 900 nix develop -c cargo test --lib -- keep_audio
   audio`, then the full `cargo test` and clippy.

   Red runs:
   - without the local-only check, the interview test finds chunks;
   - without the sweep hookup, the expiry test finds old audio.

4. Re-transcription (`protocol.rs`, `session.rs`, `meetings.rs`):
   - `replace_lines` with the bookmark remap;
   - the command and its refusals;
   - the spawned task with progress events;
   - the regenerate call.
   - Tests, with a fake engine (the existing test speech provider hook):
     - lines replaced and merged by time;
     - bookmarks moved to the nearest line;
     - edits cleared;
     - notes regenerated;
     - a failing engine leaves the old lines;
     - the refusals: recording, no audio, interview, agent, mcp.

   → verify by `timeout 900 nix develop -c cargo test --lib --
   retranscribe replace_lines`.

   Red run: without the transaction (lines deleted before the engine
   finishes), the failure test finds no lines.

5. Shell:
   - `Header.qml`: the "Audio kept" chip from `state.audio_kept`.
   - `Library.qml`, on a meeting with `audio.kept`:
     - **Transcribe again…** (`retranscribe`): a dialog with engine and
       language and the two warnings, which sends
       `meetings.retranscribe`;
     - **Delete audio** (`deleteAudio`), with a confirmation;
     - progress shown from `retranscribe.progress`.
   - The Settings confirmation when turning `keep_audio` off.
   - `fake-daemon.py`, the harnesses (library for the actions, desktop for
     the chip) and `smoke.sh` checks for each.

   → verify by `smoke.sh`, `lint.sh` and `keys.sh`.

6. `README.md`:
   - under Privacy and data: what is kept, encrypted, for how long, never
     for local-only interviews, deleted on meeting delete and when turned
     off, about 230 MB per hour;
   - under After a meeting: Transcribe again.

   → verify by reading and the diff review.

Traps for all steps:
- Never make real recordings: synthetic samples only.
- No artificial load on p620.
- `record.start` reloads settings.
- `git stash` is denied.
- The known flaky lock test passes when rerun alone.

## Post-merge

1. Bump nixos_config:
   - a worktree from origin/main;
   - `nix flake update nixarchy-meetingai`;
   - a PR, merged when green;
   - `git pull --ff-only`.

   `settings.keepAudio` is not set there unless the owner asks.
2. Deploy p620:
   - announce on the agent bus, then `AGENT_BUS_ANNOUNCED=1 just p620`;
   - restart the daemon and the shell only when nothing is recording.
3. The owner turns it on for one ordinary meeting, then re-transcribes it
   with another engine from the Library. The next day, the audio is gone.

## Tests

- `cargo test` and clippy → pass.
- `nix build` of the `docs-match` and `hm-settings-file` checks → pass.
- `smoke.sh`, `lint.sh` (baseline 14 warnings) and `keys.sh` → pass.

## Rollback

Revert the merge and bump nixos_config. Then delete `<data dir>/audio`
and `audio.key` by hand: the reverted build no longer sweeps. The
settings keys stay, ignored.

## Deviations

None yet.

## Evidence

## Review triage

- codex r1: not obtained (Codex usage limit until 2026-12-10 23:52; agent-mcp backend_error "You've hit your usage limit")
