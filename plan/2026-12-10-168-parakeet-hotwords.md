---
status: draft
issue: 168
spec: spec/2026-12-10-168-parakeet-hotwords.md
tiers:
  1: "standard — extends an existing eval example; the measurement gates everything after it"
  2: "heavy — the live recogniser's decoding mode and a process-global decoder swap; a wrong mode changes every transcript; red run required"
  3: "heavy — untrusted calendar text enters a decoder's hotword syntax; sanitising needs a red run"
  4: "standard — one boolean setting through Rust, Nix, the fixture and the label, with the existing settings tests"
  5: "light — README paragraph and the eval doc section, checked by reading and the diff review"
reviewers:
  - codex      # plan reviewer (manager is Claude); a fresh Claude reviewer by the owner's choice if Codex cannot run
  - codex-diff # diff reviewer: a fresh review given only the plan, the diff and the contract; Claude in its place if Codex cannot run
files:
  - plan/2026-12-10-168-parakeet-hotwords.md
  - examples/hotwords_eval.rs
  - tools/hotwords/make_audio.sh
  - tools/hotwords/names.txt
  - tools/hotwords/distractors.txt
  - docs/eval/2026-12-parakeet-hotwords.md
  - src/speech/stt/parakeet.rs
  - src/speech/stt/transcription.rs
  - src/daemon/session.rs
  - src/core/models/settings.rs
  - src/daemon/nix_settings.rs
  - nix/hm-module.nix
  - flake.nix
  - tests/fixtures/nix-settings.json
  - shell/Library.qml
  - shell/tests/fake-daemon.py
  - examples/accuracy_replay.rs
  - README.md
dependencies: []
---

# Plan: feed the meeting glossary to Parakeet as hotwords

All steps stay with the manager, in order.

**Step 1 decides what ships:**
- it does not ship: stop after step 5's doc part, and close #168 with the
  reason;
- it ships off by default: steps 2–5, with the default `false`;
- it ships on by default: steps 2–5, with the default `true`.

## Approved decisions (from the spec)

1. **Measure first,** in `examples/hotwords_eval.rs` with the #136 audio:
   - **No glossary:** greedy, `modified_beam_search` with 1 path and with
     4 paths.
   - **Glossaries** of 5, 20 and 40 phrases at score 1.5, padded with
     distractors (invented names that are never spoken).
   - **A longer conversation:** about 5 minutes joined from the clips, in
     30 s pieces, for RTF and other-word errors.
   - **On by default** only if, at the chosen beam width, all of these
     hold:
     - with no glossary, other-word errors are at most greedy + 0.3 points;
     - with 20 phrases, other-word errors are at most greedy + 1.5 points;
     - name recall gains at least 15 points;
     - no distractor is heard as a false name more than once in the 80
       clips;
     - the 30 s piece RTF p95 is under 0.15.
   - **Off by default** otherwise.
   - **Not shipped** if recall gains under 10 points.
   - The results go in a new section of
     `docs/eval/2026-12-parakeet-hotwords.md`.
2. **One recogniser.**
   - With the setting on: `modified_beam_search`, the measured
     `max_active_paths`, `modeling_unit = "bpe"`, and a `bpe_vocab`
     generated at load from `tokens.txt`.
   - The vocab is written to the runtime directory, never the Nix store.
   - `create_stream_with_hotwords` when there are phrases, `create_stream`
     when there are none.
   - With the setting off: greedy exactly as today, and no vocab.
3. **Phrases:** `hotwords(&Glossary) -> Vec<String>`.
   - Order: attendee names, corrected spans, profile terms.
   - Deduplicated case-insensitively.
   - At most 40 phrases, each at most 4 words and 40 characters.
   - Sanitised of hotword syntax and control characters.
   - Carried in `SttHints.hotwords` down the batch path to
     `parakeet::transcribe`. **Transcribe again** passes them too.
   - The online engines keep `glossary`.
4. **Setting:** `parakeet_hotwords` (bool), in settings and the Nix module.
   Its default comes from step 1.

## Plan-level decisions (the review should check them)

- **The per-stream hotword string format is checked, not assumed.**
  - `create_stream_with_hotwords(&str)` passes its string to sherpa-onnx's
    C API.
  - The C++ side is believed to split phrases on `/`, and each phrase may
    end with ` :score`.
  - Step 1 proves it: the eval gets a run with the 20 names given per
    stream (joined with `/`) instead of `hotwords_file`. Recall must match
    the file run within 2 mentions. If it does not, try `\n`, and record
    the separator that works in Deviations.
- **Sanitising:** remove `/`, `:`, `#`, `\n`, `\r` and every other control
  character, then collapse spaces. A phrase left empty is dropped. This is
  the syntax sherpa-onnx gives meaning to in a hotword line: the separator,
  the score suffix, and the boost.
- **When a mode change takes effect:**
  - `parakeet.rs` holds the wanted mode (`static HOTWORDS: AtomicBool`) and
    the loaded decoder's mode.
  - `preload()` reloads when they differ. It runs at recording start
    (`session.rs:4991`) and after a speech settings change
    (`session.rs:6686`), off the recording path.
  - `transcribe()` never reloads for a mode change; it uses whatever is
    loaded. A change made during a recording takes effect at the next
    preload, and never stalls live decoding.
  - At daemon start, the wanted mode is set from settings before the first
    preload.
- **The setting shows in the Library's generic settings list,** as every
  setting does (`shell/Library.qml:25` label overrides). It gets a label
  only. The spec's "no shell control" means no new control; the generic
  row is unavoidable without hiding it, which would be new code.
- **`transcribe_chunk` and `transcribe_with_prompt` gain a
  `hotwords: &[String]` argument.** Every caller is updated:
  - `transcription.rs:155`, `422`, `1240`, `1243` and `1844`;
  - `session.rs:5663`;
  - `examples/accuracy_replay.rs:524` and `536`.
  - The examples and the non-Parakeet paths pass `&[]`.

## Steps

1. **Extend the eval** (`examples/hotwords_eval.rs`,
   `tools/hotwords/distractors.txt`), then measure.
   - Add the setups:
     - beam 1 with no hotwords;
     - beam N (1 and 4) with 5, 20 and 40 phrases at 1.5, where the list
       is the first k of the 20 names plus distractors to fill it;
     - beam 4 with the 20 names per stream (the separator check).
   - Add a distractor false-name count: any distractor heard in a clip
     counts.
   - Add a "long" mode: join all clips into about 5 minutes, then decode
     in 30 s pieces through `parakeet::split_points`. Report other-word
     errors and RTF.
   - Generate the audio in this session's scratch directory, with
     `tools/hotwords/make_audio.sh` inside `nix shell nixpkgs#piper-tts
     nixpkgs#sox`.
   - Run once on p620.
   - Apply the rule and record it:
     - the decision and the chosen beam width in Deviations;
     - the numbers in Evidence.
   - **Check:**
     ```bash
     nix develop -c cargo build --release --example hotwords_eval
     ```
     Then the single run.
   - **Traps:**
     - no artificial load: one run;
     - invented names only;
     - the eval's existing unit tests still pass:
       ```bash
       timeout 1800 nix develop -c cargo test --example hotwords_eval
       ```

2. **`src/speech/stt/parakeet.rs`: modes and per-stream hotwords.**
   - Move `bpe_vocab` here as `pub(crate)`. The eval uses it through
     `meetingai::speech::stt::parakeet`, which is made `pub` if needed.
   - `Decoder` becomes `FnMut(i32, &[f32], &[String]) -> String`. The
     fakes in tests are updated.
   - `load(hotwords_on)`:
     - when on, write `bpe.vocab` under `$XDG_RUNTIME_DIR/nixarchy-meetingai/`
       (mode 0700 dir), falling back to `std::env::temp_dir()`;
     - set the beam config;
     - when a decode has phrases, join them with the verified separator
       and call `create_stream_with_hotwords`.
   - Add `set_hotwords(bool)`, `preload()` reloading on a mode mismatch,
     and `transcribe(samples, rate, hotwords: Vec<String>)`.
   - **Unit tests:**
     - with a fake loader, `preload` reloads exactly when the mode changes
       and `transcribe` does not;
     - `bpe_vocab` (moved test).
   - **Red run:** the mode-mismatch test fails before the reload logic.
   - **Check:**
     ```bash
     timeout 1800 nix develop -c cargo test parakeet
     ```
   - **Traps:**
     - `DECODE` then `DECODER` lock order, as today;
     - tests sharing the global fake decoder take `DECODER_TESTS`
       (`transcription.rs:1835`).

3. **Phrases and plumbing**
   (`src/daemon/session.rs`, `src/speech/stt/transcription.rs`,
   `examples/accuracy_replay.rs`).
   - Write `fn hotwords(g: &Glossary) -> Vec<String>` next to `glossary()`
     (`session.rs:70`), with sanitising per the plan-level decision.
   - Add `SttHints.hotwords`, filled at `session.rs:5272`.
   - Add the `hotwords` argument through `queue_chunks`,
     `transcribe_chunk`, `transcribe_with_prompt` and
     `transcribe_in_process`, to `parakeet::transcribe`.
   - In `retranscribe` (`session.rs:5481`), compute the meeting's phrases
     under the lock and pass them through `retranscribe_run` to
     `recognise`.
   - **Tests:**
     - `hotwords()`: order, dedupe, caps, a calendar name holding `/`,
       `:1.5`, `#` and a newline is sanitised, and an empty glossary gives
       `[]`;
     - with a fake decoder, the live batch path and Transcribe again
       deliver the meeting's phrases to the decoder;
     - an empty glossary delivers `[]`.
   - **Red run:** the sanitising test fails against an unsanitised first
     version.
   - **Check:**
     ```bash
     timeout 1800 nix develop -c cargo test hotwords
     timeout 1800 nix develop -c cargo test retranscribe
     ```
   - **Traps:**
     - attendee names in tests are invented;
     - never hold `inner` across `.await`.

4. **Setting `parakeet_hotwords`.** Follow the `keep_audio` pattern of
   commit 3da26d0:
   - `src/core/models/settings.rs` (field, key, default from step 1, load
     and save, tests);
   - `src/daemon/nix_settings.rs` (boolean key, test);
   - `nix/hm-module.nix` and `flake.nix` (option and check);
   - `tests/fixtures/nix-settings.json`;
   - `shell/Library.qml` label override;
   - `shell/tests/fake-daemon.py`.
   - Call `parakeet::set_hotwords` at daemon start and in `settings_set`
     (`session.rs:7910`) for this key.
   - **Check:**
     ```bash
     timeout 1800 nix develop -c cargo test settings
     nix flake check
     nix develop .#shell -c bash shell/tests/smoke.sh
     ```
     The shell lint baseline stays at 14.
   - **Traps:**
     - the settings pair counts in the existing tests change with the new
       key; update them;
     - merges with other settings branches keep both sides.

5. **Docs.**
   - Add a "Glossary-shaped measurement (#168)" section to
     `docs/eval/2026-12-parakeet-hotwords.md` with the step 1 numbers and
     the decision.
   - If it ships, add a README paragraph on what the setting does and its
     default.
   - **Check:** read it through; the diff review.

## Post-merge

1. Bump `nixarchy-meetingai` in nixos_config through a worktree and a PR,
   then `just p620`.
2. Announce on the agent bus, check `state.get` shows no recording, then
   restart the daemon with `AGENT_BUS_ANNOUNCED=1`.
3. Confirm the setting value with `ctl settings.get`.
4. Update the vault dashboard row and copy the eval doc to `Docs/eval/`.

## Tests

```bash
timeout 1800 nix develop -c cargo test
nix develop -c cargo clippy --all-targets -- -D warnings
nix develop .#shell -c bash shell/tests/smoke.sh
nix develop .#shell -c bash shell/tests/lint.sh
```

Expected: everything passes, the shell lint stays at 14 warnings, and the
known load flakes pass when rerun alone.

## Rollback

- Turn `parakeet_hotwords` off in the Nix module: decoding is greedy, as
  before.
- Or revert the merge commit.

## Deviations

None yet.

## Evidence

## Review triage
