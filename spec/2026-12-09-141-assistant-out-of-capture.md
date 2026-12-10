---
status: approved
issue: 141
intent: intent/2026-12-09-141-assistant-out-of-capture.md
---

# Spec: keep the voice assistant's own speech out of system-audio capture

## Design

### Chosen approach: per-stream capture with the existing `parec`

System audio today is one `parec` on the default sink's monitor
(`src/audio/capture/system_audio.rs:184-197`, `start_following` at
`:199-344`):
- 16 kHz mono f32;
- a watcher that polls every 2 s and follows a change of default sink.

`parec --monitor-stream=INDEX` records a single sink input (one
application's stream) instead of the whole sink. It works with PipeWire's
Pulse server on p620, and needs no new tools: `parec` and `pactl` already
come from the host.

- **Per stream whenever the exclusion list is not empty.**
  - Capture never records the whole sink while exclusion is on. Otherwise
    a short reply from the assistant that starts and ends between two
    polls would be recorded whole.
  - One `parec --monitor-stream=N` runs per sink input on the captured
    sink, except the excluded ones. Their samples are summed into the
    "them" queue.
  - An empty list means whole-sink capture, exactly as today.
- **Streams are followed by events:**
  - `pactl subscribe` reports new and removed sink inputs, and the
    recorder set is updated at once.
  - The existing 2 s poll re-lists as a backstop, in case an event is
    missed.
  - A new call stream can still lose the few hundred milliseconds
    `parec` takes to start. An excluded stream is never recorded.
- **Which sink inputs:** `LC_ALL=C pactl -f json list sink-inputs` (the
  index, the sink, and the `application.name` and `media.name`
  properties). Unreadable output is an error, distinct from an empty
  list.
- **Exclusion rule:** a sink input whose `application.name` matches an
  excluded name, exact and case-insensitive.
- **The mix:** each per-stream recorder fills its own queue, as the
  current recorder does.
  - `take()` sums what all queues have and clamps to [-1, 1].
  - A recorder whose stream ended is reaped as `Recorder` already is.
  - The pause gate and the existing swap logic stay in front of all of
    them.
- **The echo gate keeps its reference.** In per-stream mode, the whole-sink
  monitor is still recorded, only as the echo reference.
  - If the assistant plays through speakers and the mic hears it, the gate
    still recognises it as playback, not the owner's voice.
  - The plan checks where `EchoGate` takes its reference and wires it to
    that.
- **Fallback:** if listing fails, or a listed stream's recorder cannot
  start or dies while its stream is still listed (after one restart),
  capture goes back to the whole sink. An empty recorder set, such as when
  only the assistant is playing, is healthy and not a failure. It logs `event="capture_exclude_failed"` and shows one
  notice per recording ("Could not leave out the assistant; recording all
  system audio"), never nothing.
- **A named `output_device`** gets the same treatment on that sink.

### The setting

- `capture_exclude_apps`: text, comma-separated application names; the
  default is `Nixi`. Empty turns exclusion off (whole-sink capture only).
  - It is the first list-like setting; it is stored as text, like the
    others.
  - Settings shows it as "Leave out these apps' audio".
  - Nix: `settings.captureExcludeApps` (nullable string), plus the flake
    example and the `nix-settings.json` fixture.
  - Agents cannot change it: it is not in `MCP_SETTINGS`.

## Alternatives rejected

- **A null sink or loopback that MeetingAI creates:**
  - Moving streams into it silences them for the owner unless a loopback
    is added, which changes what the owner hears.
  - A crash leaves the module loaded in the audio server.
  - It needs the same stream watching as the chosen approach.
- **`pw-record` per node:** it records at the node's own rate and needs a
  resampler, plus new spawn and error handling. `parec` already gives
  16 kHz mono f32 and has all that code.
- **Dropping "them" lines while the assistant speaks:** its node is
  `running` even when silent, so nothing signals when it speaks.

## Risks

- **The start of a new stream can be missed** while its `parec` starts,
  usually well under a second. A call's stream normally exists for the
  whole call.
- **The fallback records the assistant.** If per-stream capture fails,
  the whole sink is recorded, assistant included. The notice says so;
  recording nothing would lose the call.
- **Extra processes:** per-stream mode runs one `parec` per playing stream,
  plus the reference monitor. That is usually 2 to 5 small processes.
- **Mixing clips** if several loud streams play at once. Sum and clamp, as
  above.
- Hosts: p620 only; nixos_config gets the lock bump.

## Verification

- **Rust tests**, with fake `parec` and `pactl` scripts (the existing
  `fake_parec*` patterns, `system_audio.rs:594-690`):
  - with exclusion on, recorders start with `--monitor-stream` for each
    other stream and never for the excluded one, and the whole-sink
    monitor is never recorded;
  - an excluded stream that appears between polls is never recorded (the
    subscribe event, with polling disabled in the test);
  - samples from two fake streams are summed and clamped;
  - when the excluded stream goes away, the other streams keep their
    recorders;
  - a failing `pactl list sink-inputs` falls back to the whole sink and
    sends the notice once;
  - an empty setting never lists sink inputs;
  - the setting's default, load and save, its Nix validity, and its
    absence from `MCP_SETTINGS`.
- **Red runs:**
  - without the exclusion filter, the excluded stream is recorded;
  - without the fallback, a failing `pactl` gives no system audio.
- **Suites:** `cargo test`, clippy, the Nix checks `docs-match` and
  `hm-settings-file`, and `smoke.sh` for the Settings row.
- **After deploy on p620**, with no real meeting recorded:
  - the owner starts a recording with a video playing, and makes the
    assistant speak;
  - the transcript has the video's speech and none of the assistant's.
