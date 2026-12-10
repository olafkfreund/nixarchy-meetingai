---
status: approved
issue: 168
spec: spec/2026-12-10-168-parakeet-hotwords.md
tiers:
  1: "standard — extends an existing eval example; the measurement gates everything after it"
  2: "heavy — the live recogniser's decoding mode and when it reloads; a wrong mode changes every transcript, a reload in the wrong place stalls live speech; red run required"
  3: "heavy — untrusted calendar text enters the decoder's hotword syntax; sanitising needs a red run"
  4: "standard — one boolean setting through Rust, Nix, the fixture and the label, with the existing settings tests"
  5: "standard — the real-model check of the daemon's own path, one run on p620"
  6: "light — the eval doc section and a README paragraph, checked by reading and the diff review"
reviewers:
  - claude      # plan reviewer in place of Codex (out of quota until 2026-12-10 23:52, and its sandbox fails on the ~/.npmrc symlink), by the owner's choice
  - claude-diff # diff reviewer: a fresh Claude review given only the plan, the diff and the contract, for the same reason
files:
  - plan/2026-12-10-168-parakeet-hotwords.md
  - examples/hotwords_eval.rs
  - tools/hotwords/distractors.txt
  - docs/eval/2026-12-parakeet-hotwords.md
  - src/speech/stt/parakeet.rs
  - src/speech/stt/transcription.rs
  - src/daemon/session.rs
  - tests/parakeet_decode.rs
  - examples/accuracy_replay.rs
  - src/core/models/settings.rs
  - src/daemon/nix_settings.rs
  - nix/hm-module.nix
  - flake.nix
  - tests/fixtures/nix-settings.json
  - shell/Library.qml
  - shell/tests/fake-daemon.py
  - README.md
dependencies: []
---

# Plan: feed the meeting glossary to Parakeet as hotwords

All steps stay with the manager, in order.

**Step 1 decides what ships:**
- **Does not ship:** do only step 6's doc part, then close #168 with the
  reason.
- **Ships off by default:** steps 2–6, with the default `false`.
- **Ships on by default:** steps 2–6, with the default `true`.

## Approved decisions (from the spec)

1. **Measure first** in `examples/hotwords_eval.rs`, with the #136 audio.
   - **Without a glossary:**
     - greedy;
     - `modified_beam_search` with 1 path;
     - the same with 4 paths.
   - **Glossary lists** at score 1.5:
     - 5 phrases: 5 spoken names;
     - 20 phrases: 10 spoken names and 10 distractors;
     - 40 phrases: all 20 names and 20 distractors.
   - **Recall** is scored over mentions of the spoken names on that list,
     against greedy on the same mentions.
   - **A long run:** about 5 minutes joined from the clips, decoded in
     30 s pieces.
   - **Beam width:** the narrower of 1 and 4 that passes the no-glossary
     criterion.
   - **On by default** only if all of these hold:
     - with no glossary, other-word errors are at most greedy + 0.3 points;
     - with the 20-phrase list, other-word errors are at most greedy + 1.5
       points;
     - with the 20-phrase list, recall gains at least 15 points;
     - no distractor is heard more than once in the 80 clips;
     - the 30 s RTF p95 is under 0.15.
   - **Not shipped** if the 20-phrase recall gain is under 10 points at
     both widths.
   - **Off by default** otherwise.
2. **One recogniser.**
   - **Setting on:**
     - `modified_beam_search` at the chosen width;
     - `hotwords_score = 1.5`;
     - `modeling_unit = "bpe"`, with a `bpe_vocab` generated at load
       under `XDG_RUNTIME_DIR`;
     - `create_stream_with_hotwords` when there are phrases, otherwise
       `create_stream`.
   - **Setting off:** greedy exactly as today, with no vocab.
3. **When a reload happens.**
   - The mode is read from the settings and passed in, with no global
     copy.
   - A changed mode reloads only at recording start and at the start of
     Transcribe again.
   - The old recogniser is dropped first.
   - A first load uses the current setting.
   - Live chunks and the dictation warm-up never reload.
4. **Phrases.**
   - In order: attendee names, corrected spans, profile terms.
   - Deduplicated case-insensitively.
   - At most 40, each at most 4 words and 40 characters.
   - Strip `/`, `:` and `#`, plus control characters including NUL.
   - Keep only characters found in `tokens.txt`; a phrase that loses
     any character is dropped.
   - Online engines keep `glossary`.
   - Transcribe again passes the phrases too.
5. **Setting:** `parakeet_hotwords` (bool) in settings and the Nix module.
   Its default comes from step 1.

## Plan-level decisions (the review should check them)

- **The mode travels with the phrases.**
  - `SttHints.hotwords: Option<Vec<String>>`:
    - `None` means the setting is off;
    - `Some(list)` means it is on, and the list may be empty.
  - `parakeet::transcribe(samples, rate, hotwords: Option<Vec<String>>)`:
    - with an empty slot, it loads in the mode `hotwords.is_some()`, which
      is the current setting;
    - with a decoder loaded, it uses that decoder whatever its mode, and
      never reloads;
    - a beam decoder given `None` or an empty list uses `create_stream`;
    - a greedy decoder ignores the phrases.
  - `parakeet::preload(hotwords_on: bool)` reloads when the loaded mode
    differs: it sets `*slot = None`, then loads.
  - **Callers:**
    - recording start, `preload_speech` at `session.rs:4991`, passes
      `g.settings.parakeet_hotwords`;
    - `retranscribe_run` calls `preload` on a blocking worker before its
      first piece;
    - the dictation warm-up at `session.rs:6686` calls a new
      `parakeet::warm()`, which loads only into an empty slot, in the
      current setting's mode, and never reloads.
- **The hotword string format is checked in step 1, not assumed.**
  - Phrases are joined with `/`, the believed C++ separator.
  - Step 1 runs the 20 names per stream against `hotwords_file`. Recall
    must match within 2 mentions, and stderr must have no `Cannot find ID`
    or `Encode hotwords failed` line.
  - If either check fails, try `\n` instead. The separator that works goes
    in Deviations.
- **Characters allowed in a phrase** are the set of characters found in
  `tokens.txt` pieces, minus `▁`, plus the space. The set is built once
  at load and kept with the decoder. A phrase containing any other
  character is dropped, not trimmed, so a name is never half-encoded.
- **The vocab file** is
  `$XDG_RUNTIME_DIR/nixarchy-meetingai/bpe.vocab`, in a directory created
  with mode 0700. There is no `/tmp` fallback: the daemon already refuses
  to start without `XDG_RUNTIME_DIR` (`src/daemon/mod.rs:33`). A missing
  variable is a load error.
- **Eval access:** examples are a separate crate.
  - `bpe_vocab` becomes `pub` in `parakeet.rs`, and the eval imports it
    from `nixarchy_meetingai::speech::stt::parakeet`.
  - The long run uses the eval's own `live_pieces` (`hotwords_eval.rs:202`),
    not the `pub(crate)` `split_points`.
- **The test hook carries the phrases.**
  - `RecogniseHook` (`session.rs:188`) takes `(Vec<f32>,
    Option<Vec<String>>)`.
  - Its three users are updated: `session.rs:15939`, `16048` and `16093`.
  - A fake decoder cannot show which stream type was used, so the
    plain-stream case is covered by step 5's real-model check.
- **Callers of the changed signatures**, all updated:
  - `transcribe_chunk` and `transcribe_with_prompt` take `hotwords:
    Option<&[String]>`:
    - `transcription.rs:155`, `422`, `1240`, `1243` and `1844`;
    - `session.rs:5663`;
    - `examples/accuracy_replay.rs:524` and `536`.
  - `parakeet::transcribe`: `tests/parakeet_decode.rs:20`, which passes
    `None`.
  - `SttHints { glossary }` at `examples/accuracy_replay.rs:544` gains
    `..Default::default()`.
- **The setting shows in the Library's generic settings list,** as every
  setting does. It gets a label at `shell/Library.qml:25` and no new
  control.

## Steps

1. **Extend the eval and measure** (`examples/hotwords_eval.rs`,
   `tools/hotwords/distractors.txt`, which holds 20 invented never-spoken
   names).
   - **Setups:**
     - beam 1 with no hotwords;
     - beam 1 and beam 4 with the 5, 20 and 40 lists at score 1.5;
     - beam 4 with the 20 names per stream (the separator check).
   - **Scoring:**
     - recall per list, over mentions of that list's spoken names;
     - a distractor false-name count;
     - the long run through `live_pieces` into 30 s pieces, for RTF and
       other-word errors.
   - **Run:**
     - generate the audio in this session's scratch directory with
       `tools/hotwords/make_audio.sh`, inside `nix shell
       nixpkgs#piper-tts nixpkgs#sox`;
     - run the eval once on p620, after checking that `ctl state.get`
       shows no recording.
   - **Record:**
     - apply the rule;
     - the decision, the width and the separator go in Deviations;
     - the numbers go in Evidence.
   - **Check:**
     ```bash
     timeout 1800 nix develop -c cargo test --example hotwords_eval
     nix develop -c cargo build --release --example hotwords_eval
     ```
     Then the single run.
   - **Traps:**
     - one run;
     - invented names only;
     - the stderr encode-failure check.

2. **`src/speech/stt/parakeet.rs`: modes, reload points and per-stream
   hotwords.**
   - The decoder signature becomes
     `FnMut(i32, &[f32], Option<&[String]>) -> String`. The slot keeps the
     loaded mode.
   - `load(on)`:
     - the vocab per the plan-level decision;
     - the beam config with the chosen width and `hotwords_score = 1.5`;
     - the allowed-character set.
   - Add `preload(on)`, `warm()`, and the new `transcribe` signature.
   - Make `bpe_vocab` `pub`, and remove the eval's copy.
   - Move the eval's `bpe_vocab` unit test here.
   - **Unit tests,** with fake loaders:
     - `preload` reloads exactly on a mode change and empties the slot
       first;
     - `warm` and `transcribe` never reload;
     - a first `transcribe` loads in the mode its argument implies.
   - **Red run:** the mode-change test fails before the reload logic.
   - **Check:**
     ```bash
     timeout 1800 nix develop -c cargo test parakeet
     ```
   - **Traps:**
     - keep the `DECODE`-then-`DECODER` lock order;
     - tests using the global fake take `DECODER_TESTS`
       (`transcription.rs:1835`).

3. **Phrases and plumbing**
   (`src/daemon/session.rs`, `src/speech/stt/transcription.rs`,
   `tests/parakeet_decode.rs`, `examples/accuracy_replay.rs`).
   - **`hotwords(g: &Glossary) -> Vec<String>`** goes next to `glossary()`
     at `session.rs:70`. It applies the order, dedupe, caps and syntax
     strip. The character check against `tokens.txt` runs in `parakeet.rs`
     at decode, from the set kept with the decoder.
   - **Live path:** fill `SttHints.hotwords` at `session.rs:5272`: `Some`
     when `parakeet_hotwords` is on, otherwise `None`.
   - **Signatures:** add the argument everywhere listed in the plan-level
     decision.
   - **Transcribe again:**
     - compute the phrases under the lock in `retranscribe`;
     - pass them through `retranscribe_run` to `recognise` and the hook;
     - call `preload(on)` before the first piece.
   - **Dictation warm-up:** `session.rs:6686` calls `warm()`.
   - **Tests:**
     - `hotwords()`:
       - order, dedupe, caps;
       - a calendar name containing `/`, `:1.5`, `#`, a newline and a NUL
         is cleaned;
       - an empty glossary gives `[]`.
     - **Parakeet:** a phrase with an emoji or a CJK character is dropped
       by the token-character check.
     - **Live batch path:** the fake decoder receives `Some(phrases)` with
       the setting on, and `None` with it off.
     - **Transcribe again:** the hook receives the meeting's phrases.
   - **Red run:** the sanitising test fails against an unsanitised first
     version.
   - **Check:**
     ```bash
     timeout 1800 nix develop -c cargo test hotwords
     timeout 1800 nix develop -c cargo test retranscribe
     timeout 1800 nix develop -c cargo test --test parakeet_decode --no-run
     nix develop -c cargo build --examples
     ```
   - **Traps:**
     - names in tests are invented;
     - never hold `inner` across `.await`.

4. **Setting `parakeet_hotwords`.** Follow commit 3da26d0's `keep_audio`
   pattern:
   - `src/core/models/settings.rs`: field, key, default from step 1, load,
     save and tests;
   - `src/daemon/nix_settings.rs`: boolean key and test;
   - `nix/hm-module.nix` and `flake.nix`;
   - `tests/fixtures/nix-settings.json`;
   - the `shell/Library.qml` label;
   - `shell/tests/fake-daemon.py`.

   The daemon reads it from `g.settings` where step 3 needs it. It applies
   after `apply_nix_settings` because it is read at use, never cached.
   - **Check:**
     ```bash
     timeout 1800 nix develop -c cargo test settings
     nix flake check
     nix develop .#shell -c bash shell/tests/smoke.sh
     ```
     The shell lint stays at 14 warnings.
   - **Traps:**
     - update the settings pair counts in the existing tests;
     - a merge with another settings branch keeps both sides.

5. **A real-model check of the daemon's own path,** with one run on p620,
   generated speech, and no recording active.
   - Add a `--daemon-path` mode to the eval. It decodes the clips through
     `parakeet::preload(true)`, then `transcribe(.., Some(20-phrase
     list))`. Then it runs `preload(false)` and `transcribe(.., None)`.
   - **Pass:**
     - the hotword recall matches step 1's own recogniser at the same
       width within 2 mentions;
     - the setting-off transcripts are identical to step 1's greedy
       transcripts.
   - **Check:**
     ```bash
     nix develop -c cargo build --release --example hotwords_eval
     ```
     Then the single run. The numbers go in Evidence.
   - **Traps:**
     - one run;
     - announce on the agent bus first.

6. **Docs.**
   - Add a "Glossary-shaped measurement (#168)" section to
     `docs/eval/2026-12-parakeet-hotwords.md`, with the step 1 numbers, the
     step 5 check and the decision.
   - If it ships, add a README paragraph on what the setting does and its
     default.
   - **Check:** read it through, plus the diff review.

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
nix flake check
nix develop .#shell -c bash shell/tests/smoke.sh
nix develop .#shell -c bash shell/tests/lint.sh
```

Expected: everything passes, the shell lint stays at 14 warnings, and the
known load flakes pass when rerun alone.

## Rollback

- Turn `parakeet_hotwords` off in the Nix module. The next recording
  reloads greedy decoding, as before.
- Or revert the merge commit.

## Deviations

- **Step 1 decision: ship off by default at beam 4 (owner's choice,
  2026-12-10).** Taken literally, the spec's rule picks beam 1: only beam 1
  keeps no-glossary other-word errors within greedy + 0.3 (4.4% against
  4.4%; beam 4 is 5.2%). But at beam 1 the 20-phrase recall gain is +4
  points. Under the rule that means "off by default", with a switch that
  does almost nothing. At beam 4 the gain is +16 (the 20-phrase list) to
  +23 (the 40-phrase list), at +0.4 to +1.3 points of other-word errors on
  the clips and +1.4 on the 5-minute run. Asked about this split, the owner
  chose opt-in at beam 4:
  - `parakeet_hotwords` defaults to `false`;
  - when on, `modified_beam_search` with 4 paths at score 1.5.
- **Separator:** `/` works. The 20 names per stream gave 41/156, the same
  as `hotwords_file`, with no encode-failure lines in stderr. `\n` was not
  needed.
- **Steps 3 and 4 swapped:** the setting (step 4) was committed before the
  plumbing (step 3), because step 3 reads `g.settings.parakeet_hotwords`.
- **`hotwords` keeps corrections:** the corrected spans of earlier
  transcript edits are also phrases (names, corrections, then terms, as
  the plan orders them). The Transcribe-again test checks that the attendee
  comes first rather than the whole list.

- **Signatures:** the decoder takes `&[String]` (empty when off) rather
  than `Option<&[String]>`, and `warm` takes the mode for a first load
  (`warm(on)`). Neither changes behaviour.
- **A hotword-mode load failure is not remembered for readiness** (diff
  review F1): it fails that preload with its reason, but turning the
  setting off lets the next recording load greedy without a restart, as
  the Rollback section says.
- **`@` is stripped too,** with `/ : #`.

## Evidence

- 1: examples/hotwords_eval.rs, tools/hotwords/distractors.txt
- 1: `timeout 1800 nix develop -c cargo test --example hotwords_eval` → 10 passed
- 1: `hotwords_eval --audio <80 #136 clips> --names tools/hotwords/names.txt --distractors tools/hotwords/distractors.txt --model-dir <daemon model>` (one run, p620, nothing recording) → no glossary: greedy 4.4% (long 3.4%), beam 1 4.4% (3.4%), beam 4 5.2% (3.8%); beam 1 lists: 5 names 0/38 (+0), 10+10 4/76 (+4, 5.0%, long 3.4%), 20+20 7/156 (+3, 5.0%); beam 4 lists: 5 names 4/38 (+11, 4.8%), 10+10 13/76 (+16, 4.8%, long 4.8%), 20+20 38/156 (+23, 5.7%); 20 names file 41/156 and per stream 41/156 (5.5%); distractors heard 0 and false names 0 everywhere; RTF p95 at most 0.104 (clips) and 0.096 (30 s); stderr has no "Cannot find ID" or "Encode hotwords failed" line

- 2: 86c01f2
- 2: `timeout 1800 nix develop -c cargo test --lib parakeet` → 11 passed (mode reload order, no reload in `ensure`, vocab, unspellable phrases dropped)
- 2 red: `cargo test --lib speech::stt::parakeet` with the mode check in `reload` removed → `preload_reloads_only_on_a_mode_change_and_empties_the_slot_first` failed (left: [], right: ["dropped", "loaded"])
- 4: src/core/models/settings.rs, src/daemon/nix_settings.rs, nix/hm-module.nix, tests/fixtures/nix-settings.json, shell/Library.qml
- 4: `timeout 1800 nix develop -c cargo test --lib settings` → 38 passed
- 4: `nix develop .#shell -c bash shell/tests/smoke.sh` → smoke ok
- 3: `timeout 1800 nix develop -c cargo test --lib hotword` → 4 passed (phrase builder, setting, live batch phrases, Transcribe again on and off)
- 3: `cargo clippy --all-targets -- -D warnings` → clean; `cargo test --no-fail-fast` → all pass except 4 load flakes (load average 45), each passing alone
- 3 red: `cargo test --lib hotwords_keep_whole_phrases` with the `/ : #` strip removed → failed (left kept "Ines/Okafor :1.5 #team" and ": / #")
- 3 red: `cargo test --lib retranscribe_passes_the_meetings_hotwords` with the hook given `None` → failed (on=true: [None, None, None])

- 4: `nix build .#checks.x86_64-linux.docs-match` → passed after pasting `nix build .#docs` into the README (the first `nix flake check` failed: README 'Nix options' is stale)
- 5: examples/hotwords_eval.rs
- 5: `hotwords_eval ... --daemon-path` (one run, p620, nothing recording) → through `parakeet::preload` + `transcribe`: hotwords on 41/156 against the example's own beam 4 + 20 names 41/156 (other-word errors 5.5%); setting off identical to greedy on 80 of 80 clips; PASS; the vocab dir `$XDG_RUNTIME_DIR/nixarchy-meetingai` is mode 700

- 6: docs/eval/2026-12-parakeet-hotwords.md, README.md (read through)

- 3: `cargo clippy --all-targets -- -D warnings` after merging origin/main (#174's examples/decode_contention.rs updated to the three-argument `transcribe`) → clean; `cargo test --no-fail-fast` → 834 passed, 1 load flake (concurrent_first_opens_share_one_key) passing alone

## Review triage

- claude r1: 12 findings (a fresh Claude reviewer in place of Codex, by the owner's choice; Codex is out of quota until 2026-12-10 23:52 and its sandbox fails on the ~/.npmrc symlink)
- claude r1 F1 tests/parakeet_decode.rs and accuracy_replay.rs:544 break on the signature changes => fixed (plan-level callers list, step 3 check builds both)
- claude r1 F2 no step does the spec's real-model check of the daemon path => fixed (step 5)
- claude r1 F3 the Transcribe again test cannot see phrases through recognise_hook => fixed (the hook carries the phrases; three users updated)
- claude r1 F4 session.rs:6686 is the dictation warm-up, not a settings hook; a reload there stalls live decoding => fixed (spec reopened: reload only at recording start and Transcribe again; dictation uses warm())
- claude r1 F5 examples cannot use pub(crate) items, and the crate path was wrong => fixed (bpe_vocab pub, long run uses live_pieces, nixarchy_meetingai path)
- claude r1 F6 hotwords_score defaults to 0, so nothing would be boosted => fixed (spec and step 2: 1.5)
- claude r1 F7 the default rule was not mechanical (width, baseline, list makeup) => fixed (spec reopened: exact lists, baseline and width rule)
- claude r1 F8 untokenisable characters may drop the whole hotword set; NUL panics CString; the separator check needs the stderr condition => fixed (token-character filter, NUL in the sanitising test, stderr check in step 1)
- claude r1 F9 the /tmp fallback is a fixed shared path => fixed (XDG_RUNTIME_DIR only)
- claude r1 F10 the global mode flag would miss Nix-forced settings and other write paths => fixed (the mode is passed in with the phrases, no global)
- claude r1 F11 a reload must empty the slot first, or two models are in memory => fixed (step 2 test)
- claude r1 F12 a fake decoder cannot show which stream was used => fixed (stated; covered by step 5)
- claude-diff r1: 6 findings
- claude-diff r1 F1 a failed hotword-mode load set FAILED and blocked Parakeet in both modes until restart, defeating the Rollback => fixed (only greedy failures set FAILED; test a_failed_load_is_an_error_and_reported_until_the_path_changes, red with the condition removed)
- claude-diff r1 F2 the setting is read twice (preload and SttHints) => rejected: a toggle between the two reads gives a beam decoder no phrases (plain stream) or a greedy decoder phrases it ignores; no wrong output
- claude-diff r1 F3 a recording of another meeting and Transcribe again can overlap, and a toggle in that window lets one preload switch the mode under the other => rejected: needs a toggle during the overlap; the DECODE lock keeps every decode whole, and only the mode of later pieces changes
- claude-diff r1 F4 dictation and other None callers load greedy into an empty slot even when the setting is on => rejected: costs one 2.5 s reload at the next recording start, no wrong output
- claude-diff r1 F5 '@' may be hotword syntax in sherpa-onnx => fixed (stripped; test hotwords_keep_whole_phrases_in_order_and_strip_hotword_syntax)
- claude-diff r1 F6 signature wording differs from the plan, not in Deviations => fixed (recorded in Deviations)
