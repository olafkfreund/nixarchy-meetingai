# Parakeet hotwords (2026-12-09)

Measurement for #136: can sherpa-onnx hotwords make the default local engine
(Parakeet) hear the names in the meeting glossary? On p620, yes:

- With a `bpe.vocab` built from the model's own token list, hotwords raise
  name recall from 1% to 26% at score 1.5, and to 39% at 3.0.
- The cost is a little accuracy on the other words and no meaningful
  speed.
- **Recommendation:** worth shipping, at a moderate score, as a follow-up
  task with its own spec.

## Method

- **Model:** the daemon's Parakeet, int8 TDT 0.6B v3 (`nemo_transducer`),
  from the same store path the service uses.
- **sherpa-onnx:** 2.0.1 (the `sherpa-onnx` crate, shared library from
  nixpkgs).
- **Audio:** generated, no recordings.
  - `tools/hotwords/make_audio.sh` renders 40 meeting-style sentences in two
    piper voices (`en_US-lessac-medium`, `en_GB-alan-medium`), for 80 files
    of 16 kHz mono, each 2.6–5.5 s.
  - The sentences use 15 invented people's names and 5 invented product
    names (`tools/hotwords/names.txt`); 156 name mentions are spoken in
    all.
- **Configurations:**
  - greedy search (today);
  - `modified_beam_search` with 4 active paths;
  - the same with the 20 names as hotwords, at scores 1.5 and 3.0.
- **Hotword encoding:**
  - The model package has only `tokens.txt`. sherpa-onnx needs a
    `bpe.vocab` to encode phrase hotwords and refuses them without one.
  - The example writes a `bpe.vocab` from `tokens.txt` with every piece at
    the same score, so the encoding prefers the fewest, longest pieces.
  - sherpa-onnx logs any hotword it cannot encode and still builds the
    recognizer. The reported run's stderr has no such line ("Cannot find
    ID", "failed to encode"): all 20 names loaded.
- **Measures:**
  - **name recall:** every mention counts, and a mention is a hit only when
    all its words come out exactly, in order;
  - **false names:** per clip, mentions of a listed name heard beyond the
    number said. This is clip-level: a name heard in the wrong place
    within its own sentence is not caught.
  - **other-word errors:** word errors on the non-name words after
    aligning the whole sentence. Substitutions, deletions and insertions
    are counted, except insertions next to a name, because a misheard name
    often splits into extra words.
  - **transcripts unlike beam 4:** how many of the 80 transcripts changed
    when hotwords were added;
  - **real-time factor (RTF):** decode time over audio length, on the clips
    and on 12 pieces of up to 30 s made by joining clips (the daemon's piece
    length).
- **The command,** in the reported run (load average about 14, from other
  work):

  ```bash
  tools/hotwords/make_audio.sh "$scratch/hotwords"   # inside: nix shell nixpkgs#piper-tts nixpkgs#sox
  cargo run --release --example hotwords_eval -- --audio "$scratch/hotwords" \
    --names tools/hotwords/names.txt --model-dir <the daemon's Parakeet directory>
  ```

## Result

| Configuration | Name recall | False names | Other-word errors | Transcripts unlike beam 4 | RTF p95 (clips) | RTF median (30 s pieces) | RTF p95 (30 s pieces) |
|---|---|---|---|---|---|---|---|
| greedy (today) | 2/156 (1%) | 0 | 4.4% | – | 0.091 | 0.086 | 0.088 |
| beam 4 | 4/156 (3%) | 0 | 5.2% | – | 0.100 | 0.092 | 0.094 |
| beam 4 + hotwords 1.5 | 41/156 (26%) | 0 | 5.5% | 67/80 | 0.100 | 0.092 | 0.093 |
| beam 4 + hotwords 3.0 | 61/156 (39%) | 0 | 6.7% | 78/80 | 0.099 | 0.092 | 0.093 |

```mermaid
xychart-beta
title "Name recall by configuration (%)"
x-axis ["greedy", "beam 4", "hot 1.5", "hot 3.0"]
bar [1, 3, 26, 39]
```

- **Hotwords work** once encoded: recall rises steeply with the score, and
  no clip had more mentions of a listed name than were said.
- **The cost:**
  - other-word errors rise from 4.4% (greedy) to 5.5% at score 1.5, and to
    6.7% at 3.0;
  - at 3.0, 78 of 80 transcripts change, including some ordinary words
    (for example, a product name pulled into a nearby word).
- **Speed is not an obstacle:** at the daemon's 30 s piece length, the
  median RTF is 0.092 and p95 0.093–0.094 with beam search (0.086 and
  0.088 greedy), against the 0.3 limit for live use.
- **Names are hard either way:** these names are invented and unusual.
  Many still come out close but not exact.

## Recommendation

- **Ship hotwords for Parakeet as a follow-up task:**
  - feed the meeting glossary (calendar attendees, the owner's
    corrections, profile terms) as hotwords, with `modified_beam_search`;
  - use a moderate score, around 1.5, so ordinary words suffer least;
  - generate the `bpe.vocab` from `tokens.txt` as this example does.
- **That task should measure** on the glossary's real shape (a few to a
  few dozen names per meeting), and check the other-word cost on a longer
  generated conversation, before turning it on by default.

## Glossary-shaped measurement (#168)

Run on 2026-12-10, with the same 80 clips, `examples/hotwords_eval.rs`,
score 1.5, and lists shaped like a meeting's glossary: 5 spoken names;
10 spoken names and 10 distractors (invented names never said,
`tools/hotwords/distractors.txt`); 20 and 20. Recall counts only the
spoken names on the list, against greedy on the same mentions. "Long" is
the clips joined into 30 s pieces, about 5 minutes in all.

| Configuration | Recall on the list | Greedy | Gain | Distractors heard | Other-word errors (clips) | (long) | RTF p95 (clips) |
|---|---|---|---|---|---|---|---|
| greedy | – | – | – | – | 4.4% | 3.4% | 0.092 |
| beam 1 | – | – | – | – | 4.4% | 3.4% | 0.091 |
| beam 4 | – | – | – | – | 5.2% | 3.8% | 0.101 |
| beam 1 + 5 names | 0/38 | 0/38 | +0 | 0 | 4.6% | – | 0.097 |
| beam 1 + 10 + 10 | 4/76 | 1/76 | +4 | 0 | 5.0% | 3.4% | 0.095 |
| beam 1 + 20 + 20 | 7/156 | 2/156 | +3 | 0 | 5.0% | – | 0.095 |
| beam 4 + 5 names | 4/38 | 0/38 | +11 | 0 | 4.8% | – | 0.104 |
| beam 4 + 10 + 10 | 13/76 | 1/76 | +16 | 0 | 4.8% | 4.8% | 0.104 |
| beam 4 + 20 + 20 | 38/156 | 2/156 | +23 | 0 | 5.7% | – | 0.104 |
| beam 4 + 20 names (file) | 41/156 | 2/156 | +25 | 0 | 5.5% | – | 0.102 |
| beam 4 + 20 names (per stream) | 41/156 | 2/156 | +25 | 0 | 5.5% | – | 0.101 |

- **Width:** beam 1 keeps the no-glossary errors at greedy's (4.4%) but
  barely helps names (+3 to +4 points). Beam 4 helps names (+16 to +23)
  at 0.4–1.3 more points of other-word errors on the clips and 1.4 on the
  long run.
- **No distractor was heard** and no false name appeared in any
  configuration. sherpa-onnx logged no hotword encoding error.
- **Per stream works:** phrases joined with `/` on each stream give the
  same result as `hotwords_file`.
- **The daemon's own path** (`--daemon-path`: `parakeet::preload` and
  `transcribe`) matched the example's recogniser, 41/156 with the 20
  names. With the setting off, all 80 transcripts were identical to
  greedy.
- **Decision (owner):** the spec's rule picked beam 1, which would have
  shipped a switch that does almost nothing. The setting ships **off by
  default, at beam 4** and score 1.5: `parakeet_hotwords`, labelled "Help
  local transcription spell the meeting's names". It applies at the next
  recording start or Transcribe again, never in the middle of one.

## Limits of this measurement

- **Generated speech is cleaner than a call,** and the names are invented
  and unusual. Real names the model already knows would score higher in
  every configuration.
- **The `bpe.vocab` is a stand-in,** with equal scores rather than the
  tokenizer's real ones. A vocabulary from the model's original tokenizer
  might encode some names differently.
- **Runs:**
  - Two earlier runs did not count: one had an error in the other-word
    scoring, and in one the hotwords failed to encode.
  - A third run, after both fixes, gave the same recall and error rates as
    the table but had no median for the 30 s pieces.
  - The table is from the fourth run, which added it.
  - Decoding is deterministic, so recall and error rates repeat; RTF varies
    with machine load.
