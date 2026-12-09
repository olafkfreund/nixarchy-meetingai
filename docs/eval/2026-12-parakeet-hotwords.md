# Parakeet hotwords (2026-12-09)

Measurement for #136: can sherpa-onnx hotwords make the default local engine
(Parakeet) hear the names in the meeting glossary? On p620, no: with the
model and sherpa-onnx version we ship, hotwords have no effect. **Do not ship
hotwords for Parakeet.**

## Method

- **Model:** the daemon's Parakeet, int8 TDT 0.6B v3 (`nemo_transducer`),
  from the same store path the service uses.
- **sherpa-onnx:** 2.0.1 (the `sherpa-onnx` crate, shared library from
  nixpkgs).
- **Audio:** generated, no recordings.
  - `tools/hotwords/make_audio.sh` renders 40 meeting-style sentences in two
    piper voices (`en_US-lessac-medium`, `en_GB-alan-medium`), for 80 files
    of 16 kHz mono.
  - The sentences use 15 invented people's names and 5 invented product
    names (`tools/hotwords/names.txt`); 156 names are spoken in all.
  - Each file is one sentence of a few seconds, so each decodes as a single
    piece. The daemon's 30 s splitting does not come into play.
- **Configurations:**
  - greedy search (today);
  - `modified_beam_search` with 4 active paths;
  - the same with the 20 names as hotwords, at scores 1.5 and 3.0.
- **Measures:**
  - **name recall:** a name counts only when all its words come out
    exactly, in order;
  - **false names:** a listed name heard where none was said;
  - **WER on the other words:** substitutions and deletions of non-name
    reference words after aligning the whole sentence. Insertions are left
    out, because a misheard name often splits into extra words.
  - **real-time factor (RTF):** decode time over audio length.
- **The command,** run once on p620 (load average about 18, from other
  work):

  ```bash
  tools/hotwords/make_audio.sh "$scratch/hotwords"   # inside: nix shell nixpkgs#piper-tts nixpkgs#sox
  cargo run --release --example hotwords_eval -- --audio "$scratch/hotwords" \
    --names tools/hotwords/names.txt --model-dir <the daemon's Parakeet directory>
  ```

## Result

| Configuration | Hotwords accepted | Name recall | False names | WER (other words) | RTF median | RTF p95 |
|---|---|---|---|---|---|---|
| greedy (today) | – | 2/156 (1%) | 0 | 4.4% | 0.088 | 0.094 |
| beam 4 | – | 2/156 (1%) | 0 | 4.4% | 0.096 | 0.101 |
| beam 4 + hotwords 1.5 | as pieces only | 2/156 (1%) | 0 | 4.4% | 0.097 | 0.102 |
| beam 4 + hotwords 3.0 | as pieces only | 2/156 (1%) | 0 | 4.4% | 0.097 | 0.103 |

- **Support:** sherpa-onnx refuses hotwords given as phrases for this model
  ("bpe_vocab: '' does not exist"). The model package has only
  `tokens.txt`, not the `bpe.vocab` that sherpa-onnx needs to encode
  phrases.
- **Token pieces:** given hotwords already split into the model's pieces
  (greedy longest match against `tokens.txt`), sherpa-onnx accepts the
  configuration. The transcripts are identical to plain beam search at both
  scores, so the hotwords have no effect.
- **Names:** invented names are very hard for the model either way (for
  example, a two-word name came out as two different words). Recall is about
  1% in every configuration. The other words are fine at 4.4%.
- **Speed:** beam search costs about 9% more decoding time than greedy (p95
  RTF 0.101 against 0.094), far under the 0.3 limit for live use. Speed is
  not the obstacle.

## Recommendation

- **Do not ship hotwords for Parakeet** with this model and sherpa-onnx
  2.0.1: they are refused, or accepted without effect.
- **Keep fixing names after recognition,** as today: the glossary corrects
  names in the notes and items prompts (#123), and online engines take it
  as a prompt.
- **Possible follow-up, not started:** a `bpe.vocab` exported from the
  model's original SentencePiece tokenizer (from the NeMo checkpoint) might
  let sherpa-onnx encode hotwords properly. That would need its own
  measurement.

## Limits of this measurement

- **Generated speech is cleaner than a call,** and the names are invented
  and unusual. Real names that the model already knows would score higher
  in every configuration.
- **One run,** to avoid loading p620. Decoding is deterministic, so the
  recall and WER would repeat; the RTF varies with machine load.
