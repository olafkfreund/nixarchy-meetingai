---
status: approved
issue: 136
intent: intent/2026-12-09-136-parakeet-hotwords-eval.md
---

# Spec: measure sherpa-onnx hotwords for Parakeet

## Design

A measurement only. The daemon does not change.

### Audio: generated speech of invented names

- `tools/hotwords/make_audio.sh` builds a test set with `piper-tts`
  (nixpkgs 1.8.0, run through `nix shell`, never added to the package):
  - about 15 invented names that are easy to mishear (for example "Kiran
    Rao", "Siobhan Okafor", "Teodor Wnuk"), plus 5 invented product terms;
  - 40 meeting-style sentences, each naming one or two of them, in two
    piper voices;
  - written as 16 kHz mono WAV with a reference transcript per file.
- The voice models are downloaded into the scratch directory when the
  script runs. Nothing generated goes into the repository except the
  sentence list and the name list, which are invented.

### The measurement: `examples/hotwords_eval.rs`

- It loads the Parakeet model the daemon uses
  (`src/speech/stt/parakeet.rs:72`, `nemo_transducer`, int8 TDT 0.6B v3)
  three ways, through `OfflineRecognizerConfig` (sherpa-onnx 2.0.1 exposes
  `decoding_method`, `max_active_paths`, `hotwords_file` and
  `hotwords_score`):
  1. greedy search, as today;
  2. `modified_beam_search` without hotwords (beam 4);
  3. `modified_beam_search` with the name list as hotwords, at scores 1.5
     and 3.0.
- For each, over all files, it reports:
  - whether the model accepted the configuration, or the error sherpa-onnx
    gave (this answers "does TDT support hotwords");
  - **name recall:** listed names transcribed exactly, out of all spoken;
  - **false names:** listed names that appear where none was said;
  - **word error rate** on the other words, to show what hotwords cost;
  - **real-time factor** (decode time over audio time), median and p95,
    on 30 s pieces as live decoding uses.
- It runs once, on p620, with nothing else heavy started for it.

### The report: `docs/eval/2026-12-parakeet-hotwords.md`

- The method, the configurations, a table of the numbers above, and a
  recommendation: ship (which method and score) or not.
  - The deciding limit for live use: RTF p95 under 0.3, so a 30 s piece
    decodes in under 9 s on p620.
- Counts and rates only. The invented names may appear, since they are
  not real people.

## Alternatives rejected

- **Owner recordings:** the owner chose generated speech only.
- **Measuring through the live daemon:** it mixes in capture and the line
  filter. Calling the recognizer directly isolates decoding.
- **espeak-ng voices:** too robotic for a speech model trained on human
  speech. Piper is closer.

## Risks

- **Generated speech is cleaner than a real call,** so recall may look
  better than it will be live. The report says so.
- **The TDT model may reject `modified_beam_search` or hotwords.** That is
  a valid answer: the report records it and recommends not shipping.
- **Load on p620:** about one run of a few minutes; never looped.

## Verification

- The example builds, and its unit tests pass: the recall and WER scoring
  on fixed strings.
- One run on p620 produces the report's table, and the command is
  recorded in the report.
- `cargo test` and clippy stay green.
