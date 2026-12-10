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

**Glossary shapes,** at hotword score 1.5. Each list mixes names that are
spoken with distractors: invented names that are never said and may wrongly
pull words.
- **5 phrases:** 5 spoken names.
- **20 phrases:** 10 spoken names and 10 distractors.
- **40 phrases:** all 20 spoken names and 20 distractors.

Recall is scored only over mentions of the spoken names on that list, and
compared with greedy on the same mentions.

**Longer conversation:** the clips joined into about 5 minutes and decoded
in the daemon's 30 s pieces. This measures RTF and other-word errors.

**Measures:** as #136 (name recall, false names, other-word errors, RTF),
plus false names from distractors.

**Beam width.** Use the narrower of 1 and 4 paths that passes the
no-glossary criterion below. #136 already shows 4 paths fails it: 5.2%
against 4.4%.

**Default rule.** On by default only if, at that width, all of these hold:
- with no glossary, other-word errors are no more than greedy + 0.3
  points;
- with the 20-phrase list, other-word errors are no more than greedy + 1.5
  points;
- with the 20-phrase list, name recall gains at least 15 points over
  greedy;
- no distractor is heard as a false name more than once in the 80 clips;
- the 30 s piece RTF p95 is under 0.15.

**Otherwise:**
- if neither width passes the no-glossary criterion, or another criterion
  fails, it ships **off by default**;
- if the recall gain on the 20-phrase list is under 10 points at both
  widths, it does not ship: the eval doc records why, and #168 closes.

Results go in `docs/eval/2026-12-parakeet-hotwords.md`, as a new section.

### 2. One recognizer, hotwords per stream

- **`parakeet::load`** (`src/speech/stt/parakeet.rs`) builds the
  recognizer with:
  - `decoding_method = modified_beam_search`;
  - `max_active_paths` from the measurement;
  - `modeling_unit = "bpe"` and `bpe_vocab` pointing at a file generated
    at load from `tokens.txt`. Use the eval's `bpe_vocab`, moved into
    `parakeet.rs` and used by both.
  - The vocab is written under the daemon's `XDG_RUNTIME_DIR`, which the
    daemon already requires. It is never written next to the read-only
    model in the Nix store, and never to a fixed path in `/tmp`.
- **Per decode:**
  - with hotwords, use `create_stream_with_hotwords(phrases)`;
  - with none, use `create_stream()`.
  - One recognizer and one model in memory; nothing is reloaded per
    meeting.
- **The hotword score** is set on the recogniser, `hotwords_score = 1.5`.
  The crate default is 0, which would boost nothing.
- **If the setting is off,** the recogniser stays greedy, exactly as
  today, and no vocab is written.
- **When a setting change takes effect:**
  - the wanted mode is read from the settings when it is needed, and
    passed in; there is no global copy kept in sync;
  - the recogniser is reloaded for a changed mode only at recording start
    (before live decoding begins) and at the start of Transcribe again
    (which runs only with no recording active);
  - the old recogniser is dropped before the new one loads, so the two are
    never in memory together;
  - a first load uses the current setting;
  - every other path, such as live chunks or the dictation warm-up, uses
    whatever is loaded and never reloads, so live decoding never waits
    for a reload;
  - a change made during a recording applies at the next recording.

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
  string are removed: the separator, `:` (score) and `#`. Control
  characters are removed too, including NUL, which would panic the
  crate's `CString`.
- **Characters with no token:** a phrase with a character the model
  cannot encode (an emoji, a script it lacks) may make sherpa-onnx skip
  the hotwords. So phrases keep only characters found in `tokens.txt`, and
  a phrase that loses any of its characters is dropped.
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
