---
status: approved
issue: 136
spec: spec/2026-12-09-136-parakeet-hotwords-eval.md
tiers:
  1: "light — a generator script plus two invented word lists, checked by running it into the scratch directory"
  2: "standard — a new evaluation example with scoring logic, checked by unit tests on fixed strings"
  3: "light — one measurement run and a report; the check is the report's table and the recorded command"
reviewers:
  - codex-diff # diff reviewer: a fresh Codex review gets only the plan, the diff and the contract, or not obtained while out of quota (until 2026-12-10 23:52)
files:
  - plan/2026-12-09-136-parakeet-hotwords-eval.md
  - tools/hotwords/make_audio.sh
  - tools/hotwords/names.txt
  - tools/hotwords/sentences.txt
  - examples/hotwords_eval.rs
  - docs/eval/2026-12-parakeet-hotwords.md
dependencies: []
---

# Plan: measure sherpa-onnx hotwords for Parakeet

A measurement. The daemon does not change. All steps stay with the
manager, so `coders:` is empty. There is no plan review: no step is heavy,
and every step has a check.

## Approved decisions (from the spec)

- **Audio:** generated speech only.
  - `piper-tts` (nixpkgs 1.8.0) is run through `nix shell` and never added
    to the package.
  - About 15 invented, easily misheard names and 5 invented product terms,
    in 40 meeting-style sentences, in two piper voices.
  - Output is 16 kHz mono WAV with a reference text per file.
  - Voice models and audio stay in the scratch directory. Only the
    invented lists are committed.
- **Three configurations of the daemon's model** (int8 TDT 0.6B v3,
  `nemo_transducer`, as `src/speech/stt/parakeet.rs:72`):
  1. greedy, as today;
  2. `modified_beam_search` (beam 4) without hotwords;
  3. `modified_beam_search` with the names as hotwords, at scores 1.5 and
     3.0.
- **Measures:**
  - whether each configuration is accepted (or the error);
  - name recall;
  - false names;
  - WER on the other words;
  - RTF median and p95 on 30 s pieces.
- **The report:** `docs/eval/2026-12-parakeet-hotwords.md`, counts and
  rates only, with a recommendation. The limit for live use is RTF p95
  under 0.3.
- One run on p620, not looped.

## Plan-level decisions (the review should check them)

- **Hotwords need a tokenization hint.**
  - sherpa-onnx's offline config has `modeling_unit` and `bpe_vocab`
    (`offline_asr.rs:477-478`) for encoding hotwords. The model directory
    has only `tokens.txt`: no `bpe.vocab`.
  - The example tries `modeling_unit = "bpe"` first. If sherpa-onnx
    rejects that without a vocab, it falls back to writing hotwords as
    space-separated tokens from `tokens.txt`, and records which way
    worked.
  - If neither works, that is the answer: "not supported with this
    model". The report recommends against shipping.
- **The example decodes like the daemon:** the same 30 s pieces at quiet
  points, by calling the public `parakeet::split_points` if it is exported.
  Otherwise it uses fixed 30 s pieces, and says so in the report.
- **Scoring is a pure function, unit-tested:** `score(reference, hypothesis,
  names) -> {names_said, names_hit, false_names, wer_other}`.
  - Words are lower-cased with punctuation stripped.
  - A name counts as hit only when all its words appear in order.
  - WER uses Levenshtein distance over the words that are not names.
- **The model path** is taken from `--model-dir` (default: the daemon's
  model directory lookup, `parakeet::model_dir`). Nothing is downloaded by
  the example.

## Steps

1. `tools/hotwords/`:
   - `names.txt` and `sentences.txt`, invented; sentences use
     `{name}`-style slots;
   - `make_audio.sh OUT_DIR`: fills the slots, runs piper with two
     downloaded voices into `OUT_DIR`, converts to 16 kHz mono with `sox`
     (through `nix shell`), and writes `OUT_DIR/<n>.txt` references.

   → verify by running it into the scratchpad and checking 80 WAV/TXT
   pairs at 16 kHz.

2. `examples/hotwords_eval.rs`:
   - the CLI `--audio DIR --model-dir DIR --names FILE`;
   - the three configurations (score both 1.5 and 3.0);
   - per-configuration JSON plus a Markdown table on stdout;
   - unit tests for `score`: exact hit, partial name, false name, WER on
     fixed strings.

   → verify by `timeout 900 nix develop -c cargo test --example
   hotwords_eval`, and `cargo clippy --all-targets -- -D warnings`.

3. One run on p620, with nothing heavy started for it:
   - `nix develop -c cargo run --release --example hotwords_eval -- --audio
     <scratch> --names tools/hotwords/names.txt`;
   - the report: method, versions, the table, the support answer, and the
     recommendation.

   → verify: the report's numbers match the run's JSON, and the command is
   in the report.

   Traps:
   - No artificial load on p620: one run.
   - No real names or meeting text: the lists are invented.
   - No real recordings.

## Post-merge

No deploy: nothing in the package changes. If the report recommends
shipping, a new issue takes it up.

## Tests

- `cargo test --example hotwords_eval`, and the full `cargo test` →
  pass; clippy clean.

## Rollback

Revert the merge commit.

## Deviations

- Step 2: the first scoring removed names from both sides before a plain word-level distance, so a misheard name's extra words counted as errors on the other words (63% WER on clean speech). The scoring now aligns the whole sentence and counts substitutions and deletions of non-name reference words only. A unit test covers a misheard and a split name.
- Step 2: `--show N` prints the first N transcripts per configuration, which was used to find the scoring error above.
- Step 3: `parakeet::split_points` is crate-private, so the example decodes each file whole. Every file is one sentence of a few seconds, so no splitting applies; the report says so.

## Evidence

- 1: `nix shell nixpkgs#piper-tts nixpkgs#sox -c bash tools/hotwords/make_audio.sh $scratch/hotwords` → "80 files", 16 kHz mono (soxi)
- 2: `timeout 900 nix develop -c cargo test --example hotwords_eval` → 6 passed
- 2: `nix develop -c cargo clippy --all-targets -- -D warnings` → clean
- 3: `cargo run --release --example hotwords_eval -- --audio $scratch/hotwords --names tools/hotwords/names.txt --model-dir <daemon's Parakeet dir>` → greedy recall 2/156, WER 4.4%, RTF p95 0.094; beam 4 the same recall, RTF p95 0.101; hotwords refused as phrases (bpe_vocab missing), accepted as pieces with identical results
- 3: docs/eval/2026-12-parakeet-hotwords.md

## Review triage
