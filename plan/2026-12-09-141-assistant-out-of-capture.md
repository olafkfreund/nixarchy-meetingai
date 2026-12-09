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
  - src/speech/session/mod.rs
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

- **Two capture modes, chosen by the existing 2 s watcher**
  (`start_following`, `src/audio/capture/system_audio.rs:199-344`):
  - **whole sink**, as today, while no excluded application has a stream
    on the captured sink;
  - **per stream** while one does: one `parec --monitor-stream=N` per other
    sink input on that sink, with their samples summed and clamped to
    [-1, 1] in `take()`.
- **Listing:** `pactl list sink-inputs`, reading the sink, the index and
  `application.name`. The match against excluded names is exact and
  case-insensitive.
- **The echo gate keeps a whole-sink reference** in per-stream mode.
- **Fallback:** if listing or per-stream recording fails, capture goes back
  to the whole sink, logs `event="capture_exclude_failed"`, and shows one
  notice per recording: "Could not leave out the assistant; recording all
  system audio".
- **A named `output_device`** gets the same treatment on that sink.
- **The setting:** `capture_exclude_apps`, comma-separated text, default
  `Nixi`; empty turns exclusion off.
  - Settings label: "Leave out these apps' audio".
  - Nix `settings.captureExcludeApps`.
  - It is not in `MCP_SETTINGS`.

## Plan-level decisions (the review should check them)

- **The setting reaches capture the way `output_device` does:**
  - `session.rs:4731` reads it;
  - `SessionConfig` (`src/speech/session/mod.rs`) gains `capture_exclude:
    Vec<String>`, already split, trimmed and lower-cased;
  - `ListenSession::start` (`listen.rs:275`) and `open_system`
    (`listen.rs:379`) pass it to `SystemAudio::start`.
- **The listing parser is separate from process handling.**
  `sink_inputs(text) -> Vec<SinkInput {index, sink, app}>` parses `pactl
  list sink-inputs` output: `Sink Input #N`, `Sink: <id>`, and the
  `application.name = "…"` property. It is unit-tested on fixed text.
  - The captured sink is matched by index. `pactl list sinks short` maps
    the sink name (from `pactl get-default-sink`, or `output_device`) to
    its index once per poll.
- **The per-stream recorder set** reuses `spawn_recorder` (`:80`), with
  the arguments `--monitor-stream=N` instead of `--device <monitor>`.
  - It is a `BTreeMap<u32, Recorder>` behind the existing pause gate and
    swap logic.
  - Recorders whose sink input is gone are dropped, and `Recorder::drop`
    reaps the process.
  - Switching modes swaps under the gate, as a sink change does today. One
    swap of up to 2 s may be lost, as with a sink change today.
- **`take(limit)` in per-stream mode** takes `min(limit, shortest
  non-empty queue)` from each recorder and sums them. A recorder with no
  data yet contributes zeros, so one silent stream never holds the others
  back. The result is clamped.
- **The echo gate's reference:**
  - `SystemAudio::take_reference(n)` returns whole-sink samples, from a
    reference `parec` on the monitor, running only in per-stream mode.
  - `listen.rs` keeps a reference queue next to `sys_samples`.
    `queue_audio` (`listen.rs:635`) passes the gate a copy of the frame
    with the reference in the system slot, while the emitted frame keeps
    the excluded mix.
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
     - an excluded stream present means one `--monitor-stream` recorder
       per other stream on the sink and none for the excluded one;
     - streams on another sink are ignored;
     - the summed and clamped samples;
     - when the excluded stream goes away, back to the whole sink;
     - a failing `pactl` falls back, with one notice;
     - an empty setting never calls `pactl list sink-inputs`;
     - a named `output_device`;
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
     - in per-stream mode with the gate on, a mic frame that equals the
       reference is treated as echo;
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

None yet.

## Evidence

## Review triage

- codex r1: not obtained (Codex usage limit until 2026-12-10 23:52; agent-mcp backend_error "You've hit your usage limit")
