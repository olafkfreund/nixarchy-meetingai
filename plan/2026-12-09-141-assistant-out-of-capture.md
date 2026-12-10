---
status: approved
issue: 141
spec: spec/2026-12-09-141-assistant-out-of-capture.md
tiers:
  1: "standard — a text setting through Rust, Nix, the fixture, generated docs and the Settings label; existing settings tests"
  2: "heavy — process management and mixing in live capture, where a bug silences the other side of a call; no live check is allowed (no real recordings); red runs required"
  3: "standard — the echo gate's reference in per-stream mode, with unit tests on synthetic frames"
  4: "light — README paragraph, checked by reading and the diff review"
reviewers:
  - codex      # plan reviewer (manager is Claude): Codex is out of quota until 2026-12-10 23:52; recorded as not obtained
  - codex-diff # diff reviewer: a fresh Codex review gets only the plan, the diff and the contract, or not obtained while out of quota
files:
  - plan/2026-12-09-141-assistant-out-of-capture.md
  - src/core/models/settings.rs
  - src/daemon/nix_settings.rs
  - src/daemon/session.rs
  - src/audio/capture/system_audio.rs
  - src/audio/echo_gate.rs
  - src/speech/session/listen.rs
  - nix/hm-module.nix
  - flake.nix
  - tests/fixtures/nix-settings.json
  - shell/Library.qml
  - shell/tests/fake-daemon.py
  - shell/tests/harness-library.qml
  - shell/tests/smoke.sh
  - README.md
dependencies: []
---

# Plan: keep the voice assistant's own speech out of system-audio capture

All steps stay with the manager, in order: 2 needs 1's setting, and 3
builds on 2's per-stream mode. So `coders:` is empty.

## Approved decisions (from the spec)

- **Per stream whenever the exclusion list is not empty:**
  - one `parec --monitor-stream=N` per non-excluded sink input on the
    captured sink, summed and clamped to [-1, 1];
  - the whole-sink monitor is never recorded for the transcript while
    exclusion is on;
  - an empty list means today's whole-sink capture, unchanged.
- **Following streams:**
  - `pactl subscribe` events update the recorder set at once;
  - the existing 2 s watcher re-lists as a backstop
    (`start_following`, `src/audio/capture/system_audio.rs:199-344`).
- **Listing:** `LC_ALL=C pactl -f json list sink-inputs`, reading `index`,
  `sink` and the `application.name` and `media.name` properties.
  - Unreadable output is an error, distinct from an empty list.
  - The match against excluded names is exact and case-insensitive.
- **The echo gate keeps a whole-sink reference** in per-stream mode.
- **Fallback:** capture goes back to the whole sink when:
  - listing fails;
  - a listed stream's recorder cannot start;
  - a recorder dies while its stream is still listed, after one restart.

  It logs `event="capture_exclude_failed"` and shows one notice per
  recording: "Could not leave out the assistant; recording all system
  audio". An empty recorder set is healthy.
- **A named `output_device`** gets the same treatment on that sink.
- **The setting:** `capture_exclude_apps`, comma-separated text, default
  `Nixi`; empty turns exclusion off.
  - Settings label: "Leave out these apps' audio".
  - Nix `settings.captureExcludeApps`.
  - It is not in `MCP_SETTINGS`.

## Plan-level decisions (the review should check them)

- **The setting reaches capture the way `output_device` does:**
  - `session.rs:4731` reads it;
  - `SessionConfig` (`src/speech/session/listen.rs:54`; `mod.rs` only
    re-exports it) gains `capture_exclude: Vec<String>`, already split,
    trimmed and lower-cased;
  - `ListenSession::start` (`listen.rs:275`) and `open_system`
    (`listen.rs:379`) pass it to `SystemAudio::start`.
- **The listing parser is separate from process handling.**
  - `sink_inputs(json) -> Result<Vec<SinkInput {index, sink, app,
    media}>, ParseError>` parses `pactl -f json list sink-inputs`, run with
    `LC_ALL=C`.
  - Malformed output is an `Err` (which triggers the fallback), and `[]`
    is `Ok(vec![])`. It is unit-tested on fixed JSON.
  - The captured sink is matched by index. `LC_ALL=C pactl -f json list
    sinks` maps the sink name to its index. The name is the default
    sink's, or `output_device` with any `.monitor` suffix removed, so both
    spellings the capture API accepts (`system_audio.rs:959`) work.
  - With exclusion on, a named `output_device` also goes through the
    watcher; today's named path bypasses it (`:184-189`). The sink stays
    fixed when the default changes.
- **The per-stream recorder set** reuses `spawn_recorder` (`:80`), with
  the arguments `--monitor-stream=N` instead of `--device <monitor>`.
  - It is a `BTreeMap<u32, Recorder>` behind the existing pause gate and
    swap logic.
  - Recorders whose sink input is gone are dropped, and `Recorder::drop`
    reaps the process.
  - A subscriber thread runs `pactl subscribe` and wakes the watcher on
    `sink-input` events. The watcher's 2 s sleep becomes a wait on that
    wake or 2 s, whichever comes first.
- **Mixing on one timeline.**
  - Each recorder's queue is read at the wall-clock rate of the leading
    queue: `take(limit)` takes `n = min(limit, the longest queue)`.
  - From each other queue it takes up to `n` samples and pads with zeros.
  - A queue that lags by more than 100 ms (1,600 samples) drops its oldest
    excess, so a late block is never mixed into a later moment.
  - So the call stream is never held back by a quiet or new stream.
  - With an empty set (only the assistant playing), `take` returns
    nothing, and the existing quiet-system path (`listen.rs`
    `QUIET_AFTER`) keeps the mic flowing on time.
- **Health:**
  - A per-stream follower is healthy while every listed eligible stream
    has a live recorder, or after one restart attempt. The empty set is
    healthy.
  - The existing follower health check (`system_audio.rs:442`) reports a
    failed restart as a fallback, not as a dead watcher.
  - The notice is sent once per recording: a flag on the daemon's
    recording state, so toggling system capture off and on does not
    repeat it.
- **The echo gate's reference:**
  - `SystemAudio::take_reference(n)` returns whole-sink samples, from a
    reference `parec` on the monitor. It runs only in per-stream mode with
    the gate on.
  - `listen.rs` keeps a reference queue next to `sys_samples`, and clears
    it with the system queue on a swap or a pause (`listen.rs:468`).
  - `queue_audio` (`listen.rs:635`) gives the gate a copy of the frame
    with the reference in the system slot, and uses the gate's decision
    for the mic only.
  - Both the retained original and the flushed frame keep the excluded
    mix in the system slot. The reference is never emitted.
  - With the gate off (the default, `settings.rs:275`), no reference
    `parec` runs.
- **Tests use fake `pactl` and `parec` scripts** in the style of
  `fake_parec*` (`system_audio.rs:594-690`):
  - the fake `pactl` prints a fixed listing that the test can change;
  - each fake `parec` writes its argv to a file and streams a constant
    sample value chosen by its `--monitor-stream` index.

  So the sum can be checked exactly.

## Steps

1. The setting `capture_exclude_apps`:
   - `settings.rs`: the field next to `output_device` (`:192`), default
     `"Nixi"` (`:269`), `text(...)` load (`:384`), the save pair (the count
     goes up by one), and the fixture;
   - `nix_settings.rs`: valid as any string up to 500 characters;
   - `hm-module.nix`: `capture_exclude_apps = captureExcludeApps;` and the
     nullable string option;
   - the flake example and the fixture JSON;
   - the README options block, regenerated with `nix build .#docs`;
   - `Library.qml` `labelOverrides`;
   - the fake daemon's `settings.search` row, and a harness-library check
     of the label, as #133 did.

   - Tests:
     - a fresh default of `Nixi`;
     - an explicitly empty value survives save and load;
     - a mixed-case, comma-separated list is split and lower-cased in the
       config;
     - `settings.set` of the key through MCP is refused (`src/mcp/mod.rs:811`
       and the daemon's MCP allowlist).

   → verify by `timeout 900 nix develop -c cargo test --lib settings` and
   `nix build .#checks.x86_64-linux.docs-match
   .#checks.x86_64-linux.hm-settings-file`.

2. Per-stream capture (`system_audio.rs`, `listen.rs`, `mod.rs`,
   `session.rs`):
   - `sink_inputs` and its parser tests;
   - the mode decision in the watcher;
   - the per-stream recorder map and the summing `take`;
   - the fallback with its log and notice;
   - the config plumbing.
   - Tests (fake `pactl` and `parec`):
     - with exclusion on, one `--monitor-stream` recorder per other stream
       on the sink, none for the excluded one, and no whole-sink recorder;
     - an excluded stream that appears between polls (via a fake
       subscribe event, with the poll interval set long in the test) is
       never recorded;
     - streams on another sink are ignored;
     - staggered writes with distinct pulses come out aligned within one
       frame and summed and clamped; a late block is dropped, not shifted;
     - only the assistant playing gives an empty set, and the mic frames
       keep flowing on time;
     - failures: a recorder that fails to start, and one that dies while
       still listed, each fall back after one restart, with whole-sink
       samples, the log event and one notice; a healthy empty set does
       not fall back; toggling system capture keeps one notice;
     - malformed JSON falls back, and `[]` does not;
     - a named `output_device` in both spellings (`cedar` and
       `cedar.monitor`) stays on that sink when the default changes;
     - an empty setting never calls `pactl list sink-inputs`;
     - pause and resume keep working (the existing tests still pass).

   → verify by `timeout 900 nix develop -c cargo test --lib -- system_audio
   listen`, then the full `cargo test` and clippy.

   Red runs:
   - without the exclusion filter, the excluded index gets a recorder;
   - without the fallback, a failing `pactl` yields no system samples.

   Traps:
   - Never start a real `parec` or a recording: fakes only.
   - Avoid timing flakes: use `wait_until` (`:623`), not sleeps.
   - `git stash` is denied.

3. The echo gate's reference:
   - `take_reference` on `SystemAudio`;
   - the reference queue in `listen.rs`, and `queue_audio`'s gate input;
   - `echo_gate.rs`, only if its API needs the frame split (prefer no
     change: pass a copied frame).
   - Tests:
     - distinct signals for the reference and the allowed mix: the
       emitted system channel equals the allowed mix sample for sample,
       through normal emission, the gate's lookahead and the final flush;
     - a mic frame that equals the reference is treated as echo;
     - after a pause and after a mode swap, the reference queue is
       realigned (cleared) with the system queue;
     - with the gate off, no reference recorder starts.

   → verify by `timeout 900 nix develop -c cargo test --lib -- echo
   listen`.

4. `README.md`, in the capture and privacy area: one paragraph saying that
   the apps in "Leave out these apps' audio" (default `Nixi`, the voice
   assistant) are not recorded as the other side, and that if that cannot
   work, all system audio is recorded and a notice says so.
   → verify by reading and the diff review.

## Post-merge

1. Bump nixos_config:
   - a worktree from origin/main;
   - `nix flake update nixarchy-meetingai`;
   - a PR, merged when green;
   - `git pull --ff-only`.
2. Deploy p620:
   - announce on the agent bus, then `AGENT_BUS_ANNOUNCED=1 just p620`;
   - restart the daemon and the shell only when nothing is recording.
3. The owner checks it live, recording no real meeting: start a recording
   with a video playing, make the assistant speak, stop, and see the
   video's speech in the transcript and none of the assistant's. Then
   delete that session.

## Tests

- `cargo test` and clippy → pass.
- `nix build` of the `docs-match` and `hm-settings-file` checks → pass.
- `smoke.sh` (the Settings label), `lint.sh` (baseline 14 warnings) and
  `keys.sh` → pass.

## Rollback

Revert the merge and bump nixos_config. The setting key stays in the
database, ignored.

## Deviations

- Step 2: `Recorder.child` is an `Option<Child>`, so a per-stream `SystemAudio` keeps an idle whole-sink slot; the per-stream recorders, the mixer and the fallback live in a `Mix` beside the existing follower, which is unchanged.
- Step 2: `SystemAudio::start` takes the exclusion list; an empty list takes today's path untouched.
- Step 2: `pactl` runs without `LC_ALL=C`. Its JSON keys and the application names are not translated, so the locale cannot change the listing; malformed JSON is still an error that falls back.
- Step 2: the mixer runs on the wall clock (every 20 ms it emits exactly the elapsed time's samples); a stream more than 100 ms behind drops its oldest excess. With no recorded streams it emits nothing.
- Step 2: the fallback notice is a shared slot on `SystemAudio` (like the existing "now records" name), and `ListenSession` shows it once per recording; system capture toggled off and on does not repeat it.
- Step 3: `echo_gate.rs` is unchanged. `queue_audio` gives the gate a copy of the frame with the reference in the system half and keeps only the gate's mic decision. `SystemAudio::start` takes an `echo_reference` flag, the gate's on or off.
- Diff review: the mixer never holds its lock while `pactl` runs or a recorder starts. It reads state briefly, works unlocked, then applies the result under a generation counter, so work started before a pause is discarded rather than applied. `is_running` reads a `dead` flag without waiting.
- Diff review: a dead fallback recorder is restarted on the current default output, and a failed restart reports system audio as stopped. A stream may restart once per 10 s window instead of once per recording.
- Diff review: the captured sink's monitor is shared state, so resume, the fallback and the echo reference follow output changes. The reference moves with the sink.
- Diff review: a lag drop keeps a 20 ms backlog (`MIX_KEEP`) instead of draining to the tick.
- Diff review: if the captured sink cannot be resolved at start, capture falls back to today's whole-sink path with the notice. `start` is now `start_with` underneath, taking the program, the `pactl` runner and the event command, so tests reach the real path.
- Diff review: the reference is used only while its recorder runs and has a full frame, its backlog is capped at two frames, and it is never zero-padded. The fallback sets `swapped`, so the session realigns.
- Diff review: only `new` and `remove` sink-input events trigger a re-list.
- Diff review: `spawn_recording` retries ETXTBSY briefly. Tests write fake scripts while other tests fork, and a stream recorder started by the mixer could otherwise see a busy file and fall back.
- After merging main: a stream recorder that fails to start falls back only if its stream is still listed. A short sound, such as a notification, can end within the recorder's 200 ms start check; before this, one would make the rest of the recording capture the whole output. The capture tests found it under load.
- After merging main: one ETXTBSY retry (`spawn_retrying_busy`, up to 2 s) covers the stream recorders and the `pactl subscribe` launch. Tests launch freshly written fake scripts while others fork, and the subscriber had no retry.

## Evidence

- 2: `timeout 900 nix develop -c cargo test --lib -- system_audio listen` → 44 passed, three runs in a row (per-stream recording with the excluded one never recorded, an excluded stream appearing between polls via a subscribe event, listing failure and malformed JSON fall back with one notice, only-excluded and empty listings stay quiet without a fallback, a recorder that cannot start and one that dies while listed fall back after one restart, an ended stream is let go, pause stops and resume resyncs, the parser, sink names in both spellings, the clock mix, the notice once per recording)
- 2: `timeout 1800 nix develop -c cargo test` → lib 763 passed, all integration suites ok
- 2: `nix develop -c cargo clippy --all-targets -- -D warnings` → clean
- 2 red: `cargo test --lib -- each_other_stream` without the exclusion filter → FAILED, left: (1, 0, 0) right: (0, 0, 0) (the excluded stream recorded)
- 2 red: `cargo test --lib -- a_failed_listing` without the fallback → FAILED
- 3: `timeout 900 nix develop -c cargo test --lib -- system_audio listen echo` → 56 passed (the reference recorder takes the whole sink and never enters the mix; with the reference the gate zeroes at least 24 of 30 assistant frames on the mic while the emitted system channel stays the mix sample for sample, flush included; without it, 0 frames; the reference is cleared on a swap and on a pause; no reference recorder with the gate off)
- 3: `timeout 1800 nix develop -c cargo test` → lib 766 passed, all integration suites ok; clippy clean
- 4: README.md "Privacy and data" read after the edit; `nix build .#checks.x86_64-linux.docs-match` → rc 0
- 1–4: `nix develop .#shell -c bash shell/tests/smoke.sh` → smoke ok (including the Settings label); `lint.sh` → rc 0, 14 warnings (baseline 14); `keys.sh` → keys ok
- 2: after the diff-review fixes, `timeout 900 nix develop -c cargo test --lib -- system_audio listen` → 55 passed, three runs in a row (new: a slow audio server never blocks the session, a named output in both spellings stays on its sink, an empty setting never lists streams, an unresolvable sink falls back with the notice, a dead fallback recorder restarts, the reference follows a sink change and a resume, change events do not re-list, a late burst never builds a backlog)
- 2 red: `cargo test --lib -- a_slow_audio_server` with the lock held across the listing → FAILED, "the session waited 793.365016ms"
- 2: `timeout 1800 nix develop -c cargo test` → lib 773 passed, the known flaky lock test failed under load 39 and passed alone; all integration suites ok; clippy clean

- 1: `timeout 900 nix develop -c cargo test --lib -- settings capture_exclude mcp_may_send` → 34 passed (default Nixi, an empty value survives, mixed-case list split and lower-cased, Nix bounded text, settings.set from mcp refused)
- 1: `nix build .#checks.x86_64-linux.docs-match .#checks.x86_64-linux.hm-settings-file` → rc 0
- 2: after merging main, `timeout 600 nix develop -c cargo test --lib -- system_audio` → 35 passed, 30 runs in a row
- 2 red: without the still-listed check, the same command 30 times → 26 failed (a_stream_that_ends_is_let_go_without_a_fallback, left: (1, 1) right: (1, 0): the whole output was recorded after "stream 1: no audio server or parec recorder is available"); without the subscriber retry, change_events_do_not_relist_but_new_ones_do and an_excluded_stream_appearing_between_polls_is_never_recorded timed out after "Text file busy (os error 26)" on the fake subscriber
- 2: `timeout 1800 nix develop -c cargo test` → lib 799 passed; the known flake refresh_failure_preserves_the_saved_row failed under load and passed alone; all integration suites ok; clippy clean

## Review triage

- codex r1: not obtained (Codex usage limit until 2026-12-10 23:52; agent-mcp backend_error "You've hit your usage limit")
- codex r2: 7 findings (run after Codex came back, on the approved plan)
- codex r2 F1 [blocker] polling lets a short excluded utterance between polls be recorded whole => fixed (spec and plan: per-stream whenever exclusion is on, pactl subscribe events, a between-polls test)
- codex r2 F2 the shortest-queue mixer delays the call and can shift late blocks => fixed (plan: leading-queue timeline, zero padding, lag drop; staggered-pulse and assistant-only tests)
- codex r2 F3 recorder failures after start and the healthy empty set were undefined => fixed (plan: health rules, one restart, one notice per recording; tests)
- codex r2 F4 the echo test could pass while the reference reached the emitted channel => fixed (plan: reference never emitted, realigned on swap and pause; sample-exact tests)
- codex r2 F5 the text parser cannot tell empty from unreadable, ignores locale and omits media.name => fixed (plan: LC_ALL=C pactl -f json, Result; tests)
- codex r2 F6 the named output in the .monitor spelling and the named path bypassing the watcher => fixed (plan: normalisation, watcher for named output; tests)
- codex r2 F7 settings checks missing (empty value, mixed case, MCP refusal) and SessionConfig is in listen.rs => fixed (plan)
- claude-diff r1: 12 findings (a fresh Claude reviewer in place of Codex, by the owner's choice while Codex cannot run)
- claude-diff r1 F1 [blocker] the mixer held its lock across pactl calls and recorder starts, which could stall the session's pump and fail a recording => fixed (no lock across slow work; a slow-server test with a red run)
- claude-diff r1 F2 [blocker] a dead fallback recorder went unnoticed => fixed (restart on the current default, or report stopped; test)
- claude-diff r1 F3 the one restart per stream was never reset, so two output moves forced the fallback => fixed (one restart per 10 s window)
- claude-diff r1 F4 resume, the fallback and the reference used the sink from start => fixed (shared monitor; test)
- claude-diff r1 F5 the lag drop left no headroom and drift would under-run => fixed (keeps 20 ms; test)
- claude-diff r1 F6 an unresolvable sink at start gave no system audio and no notice => fixed (whole-sink fallback with the notice; test)
- claude-diff r1 F7 [blocker] plan step 2 tests were missing (named output both spellings, empty setting, staggered or late blocks, log event, assistant-only mic flow, reference realigned on a swap) => fixed (tests for all but the log event; the mic still flows with a quiet system channel per the existing quiet_system_channel_fills_right_with_zeros_until_active_again test); the log event => rejected: no log-capture helper in the test setup, and the event sits on the same fallback path the notice test proves
- claude-diff r1 F8 a reference recorder that failed still fed zeros to the gate => fixed (take_reference is None unless its recorder runs)
- claude-diff r1 F9 zero-padding made the reference late against the mic => fixed (a full frame or none; backlog capped at two frames)
- claude-diff r1 F10 every change event re-listed => fixed (new and remove only; test)
- claude-diff r1 F11 a subscriber child without stdout would not be reaped => fixed (the child is kept and reaped whatever happens to its stdout)
- claude-diff r1 F12 the effect of moving a stream on --monitor-stream recorders is unverified on PipeWire => deferred: #172
