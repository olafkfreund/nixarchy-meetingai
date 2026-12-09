---
status: draft
issue: 141
author: olafkfreund
---

# Intent: keep the voice assistant's own speech out of system-audio capture

## Problem

MeetingAI records "them" from the monitor of the default output sink
(`parec`, `src/audio/capture/system_audio.rs:165`). The desktop voice
assistant (`application.name` `Nixi`, a `WebKitWebProcess` with media role
`webaudio`) plays its replies to that same default sink. So whatever the
assistant says during a meeting is transcribed as the other side speaking,
and lands in the transcript, the notes and the items.

The measurement (`docs/eval/2026-12-voice-assistant-capture.md`) found:
- the assistant is one `Stream/Output/Audio` node with a stable
  `application.name`;
- the node is `running` even while silent, so its state cannot tell when
  it speaks. Dropping "them" lines while it speaks is therefore not
  possible.

## Proposed outcome

- **The assistant's speech never reaches the "them" transcript,** while
  everything else on the default sink (the call, a shared video) is
  captured as today.
- Which applications are left out is a setting with the assistant as its
  default, so the owner can add others (for example a music player).
- If the leaving-out cannot work (no PipeWire, or the tools are missing),
  capture falls back to today's behaviour and says so once, rather than
  recording nothing.

## Affected users and systems

- Daemon capture: `src/audio/capture/system_audio.rs` and its callers.
- Settings and the Nix module (the deny list).
- p620 only; nixos_config gets the lock bump.

## Constraints

- No change to the owner's own audio routing or WirePlumber config is
  required (the issue's option 2 is rejected for that reason).
- The call's audio must not get later or choppier than today's; the echo
  gate and the voice check keep working.
- A capture of a named `output_device` (not the default sink) keeps
  working.
- Never make real recordings to test it: synthetic streams only.

## Open questions

- **Approach:** the issue recommends per-node capture (record the sink's
  streams separately and leave out denied applications). This means
  following streams as they appear and disappear during a call, which is
  more moving parts than one `parec`. Is that the approach you want, or
  should the spec first compare it with a PipeWire filter/loopback node
  that MeetingAI creates itself (still no owner config)?
