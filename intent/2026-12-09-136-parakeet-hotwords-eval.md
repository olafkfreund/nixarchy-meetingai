---
status: draft
issue: 136
author: olafkfreund
---

# Intent: measure sherpa-onnx hotwords for Parakeet

## Problem

Since #123 the glossary (calendar attendees, the owner's corrections,
profile terms) reaches the notes prompts and the online speech engines,
but not Parakeet, the default local engine. Names that Parakeet mishears
stay misheard in the transcript; the notes only fix them afterwards.

sherpa-onnx has a `hotwords` option for transducer models, but:
- it needs `modified_beam_search` decoding, where Parakeet runs greedy
  today (`src/speech/stt/parakeet.rs:72`, model type `nemo_transducer`);
- beam search is slower, and live transcription has to keep up;
- it is not known whether the TDT model in use supports hotwords at all.

Nothing should ship until those are measured.

## Proposed outcome

A report in `docs/eval/` that answers, on p620:
- **Support:** does the installed Parakeet TDT model accept hotwords with
  the sherpa-onnx version we use?
- **Accuracy:** name and term recall on replayed audio, with and without
  hotwords.
- **Latency:** real-time factor with `modified_beam_search` against
  today's greedy decoding.
- **A recommendation:** ship it (with which settings), or not.

The daemon does not change in this task.

## Affected users and systems

- A new evaluation example under `examples/` and a report in `docs/eval/`.
- p620 for the measurement only; no deploy.

## Constraints

- Counts and rates only in the repository: no real names or meeting text.
  The audio is synthetic (generated speech) or an owner recording kept
  outside the repository.
- No artificial load on p620 beyond the measurement itself, run once and
  not in a loop.
- No real recordings are made for it.

## Open questions

- **Audio source:** generated speech (text-to-speech of invented names) is
  safe for the public repo but may not sound like a real call. Is that
  enough, or do you have a recording outside the repo you want it
  measured on (only counts are written down)?
