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

- Step 2, scoring: the first version removed names from both sides before a plain word distance, so a misheard name's extra words counted as errors on the other words (63% on clean speech). Scoring now aligns the whole sentence: it counts substitutions and deletions of non-name words, and insertions except next to a name. Every name mention is counted, not just the first. Unit tests cover each case.
- Step 2, hotword encoding: the plan's fallback (hotwords pre-split into `tokens.txt` pieces) does not work. sherpa-onnx splits the pieces again and cannot find them ("Cannot find ID for token"). It logs this but still builds the recognizer, so the run looked accepted. The example now writes a `bpe.vocab` from `tokens.txt` (equal scores) and uses `modeling_unit = "bpe"`. The reported run's stderr has no encoding errors.
- Step 2, live-size timing: `parakeet::split_points` is crate-private, and each clip is one short sentence. The example therefore also times 12 pieces of up to 30 s, made by joining clips with 0.3 s of silence.
- Step 2, additions: `--show N` (prints transcripts) and a count of transcripts that differ from plain beam search.
- Step 1: one invented name happened to be a real person's name. It is replaced with another invented name.
- Step 3, outcome: the first report concluded "no effect, do not ship". That was wrong, because the hotwords never loaded. The corrected run shows recall going from 1% to 26–39%, so the report now recommends shipping as a follow-up.

## Evidence

- 1: `nix shell nixpkgs#piper-tts nixpkgs#sox -c bash tools/hotwords/make_audio.sh $scratch/hotwords` → "80 files", 16 kHz mono (soxi)
- 2: `timeout 900 nix develop -c cargo test --example hotwords_eval` → 8 passed
- 2: `nix develop -c cargo clippy --all-targets -- -D warnings` → clean
- 3: `cargo run --release --example hotwords_eval -- --audio $scratch/hotwords --names tools/hotwords/names.txt --model-dir <daemon's Parakeet dir>` → greedy recall 2/156; beam 4 4/156; hotwords 1.5 41/156; hotwords 3.0 61/156; other-word errors 4.4% / 5.2% / 5.5% / 6.7%; p95 RTF on 30 s pieces at most 0.094; 0 encoding errors in stderr
- 3: docs/eval/2026-12-parakeet-hotwords.md
- 3: fourth run (after the second review) → the same recall and error rates; 30 s pieces RTF median 0.086 greedy, 0.092 beam and hotwords; 0 encoding errors in stderr
- 2: an empty --audio directory → Error: "no .wav files in …"

## Review triage
- codex-diff r1: 7 findings
- codex-diff r1 F1 [blocker] the hotwords never loaded: sherpa-onnx logged encoding errors for all 20 names and built the recognizer anyway, so "no effect" was unproven => fixed (a bpe.vocab from tokens.txt; the run checked for 0 encoding errors; the conclusion reversed)
- codex-diff r1 F2 [blocker] insertions were never counted, so the rate was not a WER => fixed (insertions count except next to a name; tests)
- codex-diff r1 F3 [blocker] one name in the public list was a real person's => fixed (replaced with an invented name)
- codex-diff r1 F4 "identical transcripts" was claimed without comparing them => fixed (the example counts transcripts that differ from beam 4)
- codex-diff r1 F5 speed was measured only on short clips => fixed (also 30 s pieces)
- codex-diff r1 F6 only the first mention of a name was counted => fixed (every occurrence; tests)
- codex-diff r1 F7 the report said one run without mentioning the earlier ones => fixed (the report names the runs)
- codex-diff r2: 5 findings
- codex-diff r2 F1 [blocker] the replaced real name still appears in the #136 spec's example => fixed (removed from the spec). The same invented example name also appears in earlier specs and plans for #123 and #127, from before this task => rejected: out of this task's scope; it is a common invented example, not a meeting attendee, and is reported to the owner
- codex-diff r2 F2 the false-name count is per clip, not per position => fixed (the report describes it as clip-level and words the conclusion that way)
- codex-diff r2 F3 the median RTF on 30 s pieces was missing => fixed (emitted; fourth run; report table)
- codex-diff r2 F4 the scratch directory could reuse an existing path => fixed (a UUID directory made with create_dir)
- codex-diff r2 F5 an empty audio directory panicked in percentile => fixed (a clear error, checked)
