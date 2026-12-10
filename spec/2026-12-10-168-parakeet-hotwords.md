---
status: approved
issue: 168
intent: intent/2026-12-10-168-parakeet-hotwords.md
---

# Spec: feed the meeting glossary to Parakeet as hotwords

## Design

### 1. Measure first (gates the default)

Extend `examples/hotwords_eval.rs` (#136) and keep its audio
(`tools/hotwords/make_audio.sh`, invented names, piper voices).

**Recognizer modes.** The daemon will use one recognizer (below), so
measure the no-glossary path in the modes it could run:
- greedy (today);
- `modified_beam_search` with 1 path;
- `modified_beam_search` with 4 paths.

**Glossary shapes,** at hotword score 1.5:
- 5, 20 and 40 phrases;
- in each, only some phrases are spoken, and the rest are distractors.
  Distractors are invented names that are never said, and they may wrongly
  pull words.

**Longer conversation:** the clips joined into about 5 minutes and decoded
in the daemon's 30 s pieces. This measures RTF and other-word errors.

**Measures:** as #136 (name recall, false names, other-word errors, RTF),
plus false names from distractors.

**Default rule.** On by default only if, at the chosen beam width, all of
these hold:
- with no glossary, other-word errors are no more than greedy + 0.3
  points;
- with 20 phrases, other-word errors are no more than greedy + 1.5
  points;
- name recall gains at least 15 points;
- no distractor shows up as a false name more than once in the 80 clips;
- the 30 s piece RTF p95 is under 0.15.

Otherwise it ships **off by default**. If recall gains under 10 points, it
does not ship; the eval doc records why and #168 closes.

Results go in `docs/eval/2026-12-parakeet-hotwords.md`, as a new section.

### 2. One recognizer, hotwords per stream

- **`parakeet::load`** (`src/speech/stt/parakeet.rs`) builds the
  recognizer with:
  - `decoding_method = modified_beam_search`;
  - `max_active_paths` from the measurement;
  - `modeling_unit = "bpe"` and `bpe_vocab` pointing at a file generated
    at load from `tokens.txt`. Use the eval's `bpe_vocab`, moved into
    `parakeet.rs` and used by both.
  - The vocab is written to the daemon's runtime directory, never next to
    the read-only model in the Nix store.
- **Per decode:**
  - with hotwords, use `create_stream_with_hotwords(phrases)`;
  - with none, use `create_stream()`.
  - One recognizer and one model in memory; nothing is reloaded per
    meeting.
- **If the setting is off,** the recognizer stays greedy, exactly as
  today, and no vocab is written. Turning the setting on or off drops the
  loaded decoder, so the next decode loads the right one, about 2.5 s,
  never during a recording.

### 3. The phrases

- **A new `hotwords(&Glossary) -> Vec<String>`,** next to the existing
  `glossary()` string (`src/daemon/session.rs:70`). It holds whole
  phrases in this order:
  1. attendee names;
  2. corrected spans;
  3. profile terms.
- **Rules for each phrase:**
  - deduplicated, case-insensitive;
  - at most 40 phrases, each at most 4 words and 40 characters.
- **Sanitising:** phrases come from calendar invitations, so they are
  untrusted data. Characters sherpa-onnx treats as syntax in a hotword
  string are removed, and the plan names them from the crate's docs: the
  separator, `:score` and `#` boost. Control characters are removed too.
- **`SttHints`** (`transcription.rs:403`) gains `hotwords: Vec<String>`,
  filled where `glossary` is filled (`session.rs:5273`). It is passed down
  the batch path to `transcribe_in_process`, then to
  `parakeet::transcribe(samples, rate, &hotwords)`.
- The online engines keep using `glossary` as today.
- **Transcribe again** (#131, `retranscribe_run`) passes the meeting's
  hotwords too.

### 4. The setting

- **The setting:** `parakeet_hotwords`, a boolean. Its default comes from
  the rule in §1.
- **Where it is set:** in settings and as a Nix module option
  (`nix/hm-module.nix`), like the other speech settings. No shell control
  for now.

## Alternatives rejected

- **Two recognizers** (greedy, and beam with hotwords): about 1.1 GB more
  memory for a rarely-different result.
- **Reload the recognizer per meeting with a hotwords file:** a 2.5 s load
  at the start of every recording, and a temporary file of names.
- **Generate `bpe.vocab` in the Nix package:** it touches packaging and
  the model fetch. Generating it at load is about 10 lines, already
  written and tested in the eval.
- **Feed the 200-character glossary string as is:** it splits multi-word
  names into separate words and mixes in nothing else useful. Phrases keep
  "Kiran Rao" whole.

## Risks

- **Other words get worse** with beam search or hotwords. This is the
  reason for the measurement gate and the switch.
- **A distractor-heavy glossary pulls ordinary words** toward names, for
  example a large calendar invite. The cap of 40 and the distractor
  measure bound this.
- **Untrusted phrases** could inject hotword syntax. They are sanitised,
  with a unit test.
- **sherpa-onnx API details** (the separator in the per-stream hotwords
  string) are checked against the crate source in the plan, not assumed.
- **The measurement** is short single runs on p620, as in #136.
- p620 only.

## Verification

- The eval numbers and the default decision are in the eval doc.
- **Unit tests:**
  - `hotwords()` ordering, dedupe, caps and sanitising, including a
    calendar name containing the separator and `:`;
  - `bpe_vocab` (moved from the eval);
  - a fake decoder proves the phrases reach `parakeet::transcribe` on the
    live and the Transcribe again paths, and that an empty list uses the
    plain stream.
- **The setting:** a round trip through settings and the Nix module
  check.
- **A real model check on p620** with generated speech only, through the
  eval:
  - the daemon's own loader (via `parakeet::transcribe`) gives the eval's
    hotword result;
  - with the setting off, the transcript is identical to greedy.
- `cargo test` and clippy `-D warnings` pass.
