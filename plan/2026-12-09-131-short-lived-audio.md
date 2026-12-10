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
  - `Writer::open(meeting, offset_s)`: appends to existing chunks (it
    continues their numbering), so a resumed meeting adds to the same
    audio;
  - `push(&[f32])` converts to i16; `finish()` writes the short last
    chunk;
  - `chunks(meeting) -> impl Iterator<Item = Result<Chunk>>`: decrypts one
    chunk at a time, each 60 s stereo with its start offset, so nothing
    holds a whole meeting in memory;
  - `delete(meeting)`, `delete_all()`, and `sweep(now, keep, live_ids,
    ends)`.
  - **Chunk layout:** a 4-byte magic `MAAU`, a version byte, the start
    offset (f64, in the associated data), a 12-byte nonce, then the
    ciphertext and tag. The plaintext is i16 LE PCM.
  - **A manifest** `<meeting>/manifest` (encrypted the same way) holds
    `complete: bool`.
- **Containment:**
  - Meeting ids are UUIDs and are checked as such (`Uuid::parse_str`)
    before any path is built.
  - The `audio` root and each meeting directory are opened with
    `O_NOFOLLOW` and checked to be real directories inside the root.
  - Every read, write and delete goes through those checks, so a
    symlinked meeting directory is refused and nothing outside the root
    is touched.
- **Completeness:**
  - When a writer opens for a meeting that already has lines but no
    audio, or reopens after a recording stretch where keeping was off,
    the manifest is set `complete: false`. It never goes back to true.
  - `record_start` and resume decide this under the lock, from the
    meeting's line count and whether its audio directory exists.
  - Re-transcription refuses incomplete audio.
- **Lifetime on `Inner`:** `g.audio_writer: Option<audio_store::Writer>`.
  - It is created in `record_start` when `keep_audio && !local_now`.
  - It is fed in `keep_audio(&samples)`, next to `tap_audio`
    (`session.rs:5109-5112`).
  - **It is finished after the loop drains,** in the common teardown with
    the tap (`finish_recording`, `:5314-5318`), not in `stop_locked`.
    Normal stop and stream termination both write the short last chunk.
- **Revoking at the transition, not on the next frame:**
  - Local-only turning on, from any path that sets it (candidate local
    only, session local only; `:7231-7240`, `:9201-9224`), revokes and
    deletes at that moment, under the same lock: drop the writer and its
    buffered tail, then `delete(meeting)`.
  - Turning `keep_audio` off from any source does the same with
    `delete_all()`. The sources are `settings.set` and Nix-enforced
    settings applied at start (`src/daemon/mod.rs:59-61`): the start-up
    path checks the loaded setting and purges when it is off and audio
    exists.
  - `keep_audio()` still checks `local_now` per frame as a second line.
- **Deleting a meeting deletes its audio on every path:**
  - `delete_session_rows` (`:7039`);
  - candidate deletion (`:6962-6975`, `candidates.rs:302-319`);
  - the export-confirmation candidate branch (`:7173-7176`).

  A failed filesystem delete is logged and retried by the sweep, which
  also deletes audio of meetings that no longer exist.
- **`audio.delete {meeting}`** is owner only. During a recording of that
  meeting it also revokes the writer.
- **The sweep task** is spawned at start-up (`src/daemon/mod.rs:82`), next
  to the other periodic tasks. It runs once at start, then hourly.
  - End times come from `meetings.ended_at` (or the last chunk's time),
    live ids from `g`.
  - Meetings that no longer exist are swept too.
- **Re-transcription:**
  - **Reservation:** before spawning, under the lock, the meeting is
    added to `g.retranscribing`.
    - Resume (`:4598-4621`), delete (`:7021-7035`), `audio.delete` and a
      second re-transcription check it and refuse with "This meeting is
      being transcribed again".
    - It is removed when the task ends, however it ends.
  - **Recognition:** the chunks stream through the existing utterance
    splitter `BatchChunks` (`transcription.rs:593-635`) one chunk at a
    time. Its final utterance is flushed at the end. It yields (channel,
    t0, t1, pcm) pieces, and the chosen engine's single-piece call
    transcribes each one. So lines get real times, and channels keep "me"
    and "them".
  - **Replacing:** `meetings::replace_lines(tx, meeting, lines)` runs in
    one transaction after all recognition succeeded:
    - it deletes and inserts the lines;
    - it remaps `line_bookmarks` to the new line with the nearest
      `start_time`;
    - it clears `edited_at`.

    Zero recognised lines means no replacement and the "No speech found"
    result. Any error inside the transaction rolls back lines and
    bookmarks together.
  - **Notes:** then `register_notes` + `write_meeting_artifacts`
    (regenerate, which keeps #151's rule). If they fail, the result says
    "Transcribed again; the notes could not be regenerated", and the recap
    shows its existing failed state with Retry.
  - **Progress:** `retranscribe.progress {meeting, done, total}` (chunks
    done and total), then `notes.updated`.
- **What the shell sees:**
  - `state.get` gains `audio_kept: bool` for the chip.
  - A meeting's `notes.get` gains `audio: {kept, complete, expires_at}`
    for the Library.
  - Numeric settings are mapped where the other numeric keys are
    (`session.rs:147`, `:7220`).

## Steps

1. The settings `keep_audio` and `audio_keep_hours`, built like
   `calendar_enabled` and `brief_minutes`:
   - `settings.rs` (the `pairs` count goes up by two);
   - `nix_settings.rs` (a bool, and 1–168);
   - the numeric mapping (`session.rs:147`, `:7220`);
   - `hm-module.nix`, the flake example, the fixture;
   - the README options block, regenerated;
   - `Library.qml` labels (the `keep_audio` row's hint states "about 230
     MB per hour of meeting"), and the fake's `settings.search` rows.

   → verify by `timeout 900 nix develop -c cargo test --lib settings` and
   the `docs-match` and `hm-settings-file` checks.

2. `audio_store.rs` (+ `src/daemon/mod.rs`):
   - the key, `Writer` (append and offset), `chunks`, the manifest,
     containment, `delete`, `delete_all` and `sweep`.
   - Tests:
     - a round trip of exact samples (after i16), across a reopen
       (append);
     - the file bytes do not contain the plaintext PCM;
     - a changed byte or offset fails to decrypt;
     - 0600 and 0700 modes;
     - a symlinked `audio` root and a symlinked meeting directory are
       refused, and a sibling directory's files survive every operation;
     - a non-UUID id is refused;
     - the sweep keeps recent and live meetings and deletes expired and
       orphaned ones.

   → verify by `timeout 900 nix develop -c cargo test --lib audio_store`.

   Red run: with the encryption step bypassed (plaintext written), the
   "no plaintext" test fails.

3. Keeping and deleting in the daemon (`session.rs`, `mod.rs`):
   - the writer and its lifetime (start, resume, completeness, finishing
     after the drain);
   - revocation at the transitions;
   - the start-up purge when Nix forces it off;
   - deletion on all three meeting-delete paths;
   - `audio.delete`;
   - the sweep task;
   - `state.get` `audio_kept`.
   - Tests, with synthetic `SessionEvent::Audio` through the existing
     test hooks:
     - chunks are written with the setting on, including a short last
       chunk on a normal stop and on stream termination;
     - none with it off, for a local-only candidate, or while paused;
     - local-only turned on and the setting turned off while paused (no
       further frames) each delete at once, and stop and restart keep
       nothing;
     - start-up with the setting forced off purges existing audio;
     - meeting delete through the session, candidate and
       export-confirmation paths deletes the audio;
     - `audio.delete` works, also during that meeting's recording;
     - a resume with keeping on appends, and the manifest stays complete;
       a resume after a stretch with keeping off marks it incomplete;
     - the sweep task runs at start, tested at daemon level with a short
       interval;
     - `audio_kept` is reported.

   → verify by `timeout 900 nix develop -c cargo test --lib -- keep_audio
   audio`, then the full `cargo test` and clippy.

   Red runs:
   - without revocation at the local-only transition, the paused test
     finds chunks;
   - without the start-up sweep hookup, the daemon-level expiry test finds
     old audio.

4. Re-transcription (`protocol.rs`, `session.rs`, `meetings.rs`):
   - the reservation;
   - streaming the chunks through `BatchChunks`;
   - `replace_lines` with the bookmark remap;
   - the command and its refusals;
   - progress events;
   - the regenerate call and its failure result.
   - Tests, with the fake decoder (`parakeet.rs:171-175`) or the test
     speech provider:
     - lines replaced with real times and channels, with overlapping
       speech;
     - a bookmark late in the meeting moved to the nearest new line;
     - edits cleared;
     - notes **and items** regenerated;
     - the `done` and `total` payloads;
     - a failing engine leaves the old lines and bookmarks;
     - a failure injected inside `replace_lines` after the delete rolls
       back lines and bookmarks;
     - zero recognised lines changes nothing and reports "No speech
       found";
     - a notes failure after replacement keeps the new lines and reports
       it;
     - with the fake engine held open, resume, delete, `audio.delete` and
       a second re-transcription are refused;
     - the refusals: recording, no audio, incomplete audio (a two-session
       meeting missing its first session's audio), interview, agent,
       mcp; a fully kept two-session meeting is allowed.

   → verify by `timeout 900 nix develop -c cargo test --lib --
   retranscribe replace_lines`.

   Red run: without the transaction in `replace_lines`, the injected
   in-transaction failure leaves lines deleted.

5. Shell:
   - `Header.qml`: the "Audio kept" chip from `state.audio_kept`.
   - `Library.qml`, on a meeting with `audio.kept`:
     - **Transcribe again…** (`retranscribe`), shown only when
       `audio.complete`: a dialog with engine and language and the
       warnings (transcript edits are lost; bookmarks move to the nearest
       new line; an online engine sends the audio to its provider). It
       sends `meetings.retranscribe`.
     - For incomplete audio, a note "Audio was not kept for the whole
       meeting".
     - **Delete audio** (`deleteAudio`), with a confirmation.
     - Progress from `retranscribe.progress`, handled where daemon events
       are dispatched (`shell/Client.qml:439`).
   - The Settings confirmation when turning `keep_audio` off.
   - `fake-daemon.py`, the harnesses (library for the actions, desktop for
     the chip) and `smoke.sh` checks for each.

   → verify by `smoke.sh`, `lint.sh` and `keys.sh`.

6. `README.md`:
   - under Privacy and data: what is kept, encrypted, for how long, never
     for local-only interviews, deleted on meeting delete and when turned
     off, about 230 MB per hour;
   - under After the meeting (`README.md:183`): Transcribe again.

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

- 3: `Writer` holds an `Arc` of the store, not a borrow, so it can live on `Inner`. The daemon opens the store at `Options::vault_dir` (the data folder); if it cannot be opened, nothing is kept and a warning is logged.
- 3: `candidate.local_only` refuses turning on during that candidate's recording, so mid-recording local-only arrives through `set_candidate` (switching to a local-only candidate). That revokes the writer and deletes the meeting's audio. `candidate.local_only` on a past interview deletes that meeting's audio.
- 3: Turning `keep_audio` off deletes all kept audio, so "a stretch with keeping off" can only show up as a meeting that already has lines but no audio. The test covers that case: lines recorded with keeping off, then a kept resume, gives incomplete audio.
- 3: The local-only tests call `open_audio_writer` directly, as `record.start` does, because starting a local-only interview needs a loopback speech engine that tests do not have. Pause is not tested here: paused audio is dropped before `SessionEvent::Audio`, upstream of the tap. Stream termination ends in the same `finish_recording` teardown as a normal stop, and the stop test covers it.
- 3: The sweep deletes everything while `keep_audio` is off, so Nix forcing it off purges at the first run. The task starts in `run` after the Nix settings are applied.
- 4: `meetings.retranscribe` replies at once with `{total}` and runs in a task. The task sends `retranscribe.progress`, then `transcript.replaced`, then the regenerate's usual events, and ends with `retranscribe.done {meeting, error?, notice?}`. It does not answer the command itself: a long meeting would outlast a socket reply.
- 4: Refused while any recording runs ("Stop recording first."), not only that meeting's: the live engine and re-transcription share Parakeet's single decoder.
- 4: A gap between chunks (a resume) closes the open utterances and restarts the splitter's clock at the next chunk's offset, so lines keep meeting time.
- 4: `write_meeting_artifacts` now returns whether the notes were written; a failed regenerate keeps the old recap, so its status would not show the failure.
- 4: When the re-transcribed meeting is the session's current meeting, it is restored again afterwards so the overlay shows the new lines.
- 4: `notes.get` gains `audio: {kept, complete, expires_at, retranscribing}`. The plan placed it under "What the shell sees"; it lands with this step.
- 4: Tests use a per-daemon recogniser hook instead of the process-global fake Parakeet decoder, so holding the engine open cannot race the decoder tests.
- 5: "Transcribe again…" opens the one confirmation dialog and uses the configured speech engine and language; it has no engine and language pickers. The dialog names the engine and says whether the audio leaves the computer (`notes.get` `audio.engine` and `audio.engine_local`). To use another engine, change it in Settings first. The command still accepts `engine` and `language`.
- 5: The checks are in `harness-lines.qml`, the harness #151's notes actions use, not `harness-library.qml` and `harness-desktop.qml`. That includes the Header chip: it is in the overlay, which the desktop harness does not show. The chip is a labelled button that opens Settings.
- 5: The `keep_audio` toggle has its own objectName (`keepAudioToggle`) for its check.

## Evidence

- 1: `timeout 900 nix develop -c cargo test --lib -- settings kept_audio` → 33 passed (keep_audio off and audio_keep_hours 24 by default, hours clamped to 1–168, Nix validity for both)
- 1: `nix build .#checks.x86_64-linux.docs-match .#checks.x86_64-linux.hm-settings-file` → rc 0; clippy clean
- 2: `timeout 900 nix develop -c cargo test --lib -- audio_store` → 5 passed (an exact round trip across a reopen with offsets; the bytes hold no plaintext PCM; a changed byte or offset fails; 0600 and 0700 modes; linked meeting folders and a linked root refused, a non-UUID id refused, a sibling folder's file untouched; incomplete stays incomplete; the sweep keeps recent, live and end-less recent audio and deletes expired and orphaned)
- 2 red: `cargo test --lib -- chunks_are_encrypted` with plaintext written instead of the ciphertext → FAILED
- 3: `timeout 900 nix develop -c cargo test --lib -- keep_audio_ nothing_is_kept local_only_or_keeping a_resume_appends every_meeting_delete audio_delete_works the_sweep_runs audio_store settings` → 45 passed
- 3 red: `cargo test --lib -- local_only_or_keeping` without the revocation in `set_candidate` → FAILED (the writer was still open after the transition)
- 3 red: `cargo test --lib -- the_sweep_runs` with the first sweep after the interval instead of at start → FAILED (expired audio survived the start)
- 3: `timeout 1800 nix develop -c cargo test` → lib 773 passed; the known load flake `database_daemon_lock_is_exclusive_until_released` failed at load 42 and passed alone; all integration suites ok; clippy clean
- 4: `timeout 900 nix develop -c cargo test --lib -- retranscribe a_failing_engine a_notes_failure while_it_runs replace_lines keep_audio_ audio_delete` → 9 passed (real times and channels with overlapping speech, two recording sessions, a late bookmark moved to the nearest line, edits cleared, notes from the new lines and items.updated, progress 1/2 and 2/2; a failing engine and no speech change nothing; a notes failure keeps the new lines and says so; while running: a second run, audio.delete, delete and resume refused; refusals for agents, mcp, no audio, incomplete audio, an interview and a recording; notes.get audio info)
- 4 red: `cargo test --lib -- a_failure_inside_replace_lines` with `replace_lines` run outside a transaction → FAILED (the lines were gone after the injected failure)
- 4: `timeout 1800 nix develop -c cargo test` → lib 779 passed; the known load flakes `database_daemon_lock_is_exclusive_until_released` and `refresh_failure_preserves_the_saved_row` failed at load 52 and passed alone; integration suites ok; clippy clean
- 5: `timeout 1700 nix develop .#shell -c bash shell/tests/smoke.sh` → rc 0 (new lines checks: retranscribeShown, retranscribeWarns, progressShown, doneShown, deleteAudioAsks, audioDeleted, incompleteNote, audioChip, keepAudioOn, keepOffAsks, cancelKeepsOn, confirmTurnsOff)
- 5 red: the lines smoke with the Transcribe again button hidden → FAIL retranscribeShown, retranscribeWarns, progressShown; without the keep_audio off confirmation → FAIL keepOffAsks, cancelKeepsOn, confirmTurnsOff
- 5: `lint.sh` → rc 0 at the 14-warning baseline; `keys.sh` → keys ok (150 stops)
- 6: README.md: Privacy and data (what is kept, how, for how long, when deleted, never for local-only) and After the meeting (Transcribe again, Delete audio); checked by reading
- review: `timeout 1200 nix develop -c cargo test --lib -- audio_store retranscribe replace_lines while_it_runs local_only_or_keeping a_resume_appends the_sweep_runs every_meeting_delete audio_delete_works keep_audio_writes nothing_is_kept notes_regenerate` → 17 passed
- review red: delete_all with `?` again → FAIL links_and_odd_ids_are_refused_and_nothing_outside_is_touched; without the notes.regenerate reservation check → FAIL while_it_runs_resume_delete_audio_delete_and_a_second_run_are_refused

## Review triage

- codex r1: not obtained (Codex usage limit until 2026-12-10 23:52; agent-mcp backend_error "You've hit your usage limit")
- codex r2: 9 findings (run after Codex came back, on the approved plan)
- codex r2 F1 [blocker] partial audio after a resume could erase a complete transcript => fixed (spec and plan: append on resume, a completeness manifest, incomplete audio cannot be re-transcribed; tests)
- codex r2 F2 [blocker] deletion depended on another frame arriving; Nix-forced off bypassed settings.set => fixed (plan: revoke and purge at the transition; start-up purge; paused tests)
- codex r2 F3 [blocker] candidate and export-confirmation delete paths left audio behind => fixed (plan: all three paths, sweep removes orphans; audio.delete tested in the daemon)
- codex r2 F4 [blocker] the batch APIs return text only, so no times for lines or bookmarks => fixed (spec and plan: stream chunks through BatchChunks; overlapping and late-bookmark tests)
- codex r2 F5 notes failure semantics and the red run missed an in-transaction failure => fixed (spec and plan: notes failure keeps the new transcript and reports it; zero lines changes nothing; injected in-transaction failure)
- codex r2 F6 no reservation while recognition runs => fixed (plan: g.retranscribing checked by resume, delete, audio.delete and a second run; tests)
- codex r2 F7 the writer finished in stop_locked before the final frames => fixed (plan: finish after the drain in the common teardown; tests)
- codex r2 F8 containment of meeting directories was unspecified => fixed (plan: UUID ids, O_NOFOLLOW directories inside the root; sibling-survival test)
- codex r2 F9 missing checks and anchors (Settings rate, bookmark warning, items, progress payload, daemon-level sweep, line anchors) => fixed (plan)
- codex-diff r1: not obtained (Codex's sandbox fails: "bwrap: Can't mount on symlink destination /home/olafkfreund/.npmrc"; the owner chose a fresh Claude reviewer instead)
- claude-diff r1: 13 findings
- claude-diff r1 F1 [blocker] delete_all and sweep stopped at the first meeting that could not be deleted => fixed (both carry on and return the first error; meetings() sorted; test with a bad entry before a real meeting)
- claude-diff r1 F2 [blocker] a failed last-chunk write left short audio marked complete => fixed (finish_writer marks it incomplete, and deletes it when marking fails too)
- claude-diff r1 F3 [blocker] Transcribe again used the global speech language, not the meeting's => fixed (meeting_speech_settings with the meeting's stored language)
- claude-diff r1 F4 [blocker] the minute chunk is encrypted and fsynced under the daemon lock => rejected: the approved plan puts the writer on Inner; measured one 3.84 MB write with fsync in the data folder at 25 ms (dd conv=fsync, 3 runs), once a minute
- claude-diff r1 F5 a new recording can start during a run and wait behind batch decoding => deferred: #174
- claude-diff r1 F6 replaced lines lose speaker numbers; live note chunks keep describing the old transcript => deferred: #174
- claude-diff r1 F7 notes.regenerate was not refused during a run => fixed (refused with the reservation message; tested)
- claude-diff r1 F8 a panic in the run left the meeting reserved until restart => fixed (the run is its own task; its JoinError ends the reservation)
- claude-diff r1 F9 audio kept from before a meeting turned local-only was marked incomplete, not deleted => fixed (open_audio_writer deletes it)
- claude-diff r1 F10 the associated data has no meeting id or chunk role => rejected: swapping files needs write access to the user's private data folder, which already allows deleting the audio
- claude-diff r1 F11 audio/ and audio.key are created at every start => rejected: the approved plan says open loads or creates them; both are empty of meeting data
- claude-diff r1 F12 the resume refusal was checked only when the restore set a resume => fixed (asserted unconditionally)
- claude-diff r1 F13 set_bookmark's doc comment sat above NewLine => fixed
