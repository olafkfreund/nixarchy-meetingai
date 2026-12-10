---
status: approved
issue: 168
author: olafkfreund
---

# Intent: feed the meeting glossary to Parakeet as hotwords

## Problem

Names and terms are misheard on local transcription, and the notes then
carry the wrong spelling. The glossary (calendar attendees, the owner's
corrections, profile terms) reaches only the online engines. Local
Parakeet, the default, gets nothing.

#136 measured this (`docs/eval/2026-12-parakeet-hotwords.md`) on
generated speech with invented names:
- sherpa-onnx hotwords work with the shipped Parakeet model;
- name recall rose from 1% to 26% at score 1.5;
- errors on other words rose from 4.4% to 5.5%;
- decoding stayed far faster than real time.

That measurement used a fixed list of names. A real glossary has a few to
a few dozen names per meeting, and it has not been tried on a longer
conversation.

## Proposed outcome

- When a meeting has glossary terms, local Parakeet hears them better:
  names are spelled as in the glossary more often.
- With an empty glossary, transcription is exactly as today.
- Before it is on by default, it is measured on the glossary's real shape
  and on a longer generated conversation, and the result is written down.
  If the cost on other words is too high, it ships off by default, or not
  at all.

## Affected users and systems

- Local speech recognition (`src/speech/stt/parakeet.rs`) and where the
  glossary is built (`src/ai`).
- Model setup: hotwords need a `bpe.vocab` built from the model's
  `tokens.txt`.
- Settings and the Nix module, if a switch is needed.
- p620 only.

## Constraints

- Live transcription must stay real time on p620.
- Synthetic speech and invented names only, in tests, measurements and
  the repository.
- No artificial load on p620: measurement runs are short and one at a
  time.
- No new model downloads beyond what is generated from files already
  shipped.

## Open questions

- Default: on when the glossary is non-empty, or an opt-in setting? The
  spec proposes one after the measurement.
