---
status: approved
issue: 201
tiers:
  1: "standard — mechanical move, but far over 40 lines; checked by the test list, the suite and a text comparison"
  2: "standard — mechanical move, but far over 40 lines; checked by the compiler, the suite and a text comparison"
reviewers:
  - codex       # agent-team plan review of this draft
  - codex-diff  # agent-team diff review by a fresh run, given only this plan, git diff and the reviewer contract
files:
  - plan/2026-12-23-201-split-session.md
  - src/daemon/session.rs
  - src/daemon/session/*.rs
dependencies: []
---

# Plan: split `src/daemon/session.rs` into modules (#201)

Code is moved and nothing else. The manager does both steps in one session, because step 2
builds on step 1. Line numbers are for `48e4459`.

## Why

`src/daemon/session.rs` is 30,296 lines. About 18,200 are tests in six modules, and 9,990 are
one `impl Daemon` block. It is slow to read, review and edit, and unrelated fixes keep
landing in the same file. Batch 5 (the remaining bugs) would add to it.

## Proposed outcome

- **O1.** `session.rs` holds the types, the shared state and the free helpers, in under 3,000 lines; the tests and each area of `impl Daemon` have their own file under `src/daemon/session/`.
- **O2.** Behaviour is unchanged: the same tests exist under the same names, unedited, and pass. One exception: log lines carry the new module path and source line.

## Design

`session.rs` stays where it is and gets child modules in `src/daemon/session/`. A child
module can use the private items of its parent, so fields, types and free functions keep
their visibility. Each child starts with `use super::*;` and holds one `impl Daemon` block.

The only permitted differences from the old text are:

- `mod` lines, the `use super::*;` and `impl Daemon {` wrappers, and one `//!` line per file;
- `pub(super)` on a private method that another file calls, which gives it the reach it has today;
- `pub(super)` becomes `pub(in crate::daemon)` on `on_call_reading` (3205) and `auto_poll_lock` (5522), which `mod.rs` calls;
- `tap` and `nix_settings` join the `use super::{...}` list in `session.rs`, so that `super::tap::` and `super::nix_settings::` in the moved methods still resolve (`super::calendar` already does);
- other imports the compiler asks for or reports as unused, each listed in Evidence;
- line wrapping by `cargo fmt`, because the tests lose one level of indentation.

Public methods keep `pub`. Test modules keep their names, because two tests start
themselves by full path (`daemon::session::command_tests::...`, lines 14954 and 23174).

Rejected:

- Turning areas into separate types with their own state: a redesign of the locking, not a move.
- Splitting `command_tests` (357 tests, 98 helpers) by area: its tests share helpers and are not in area order. It becomes a 15,500-line file of its own. It can be split later.
- Moving the free functions (lines 58-1998): several areas share them, and it is not needed for O1.
- Fixing bugs on the way: that would hide a behaviour change in a large move. They stay in batch 5.

Risks:

- An edit slips in with the move. The text comparison below is there to catch it.
- A multi-line string changes when tests lose their indentation. `cargo fmt` does the re-indenting and does not touch string contents; no `sed` on indentation.
- Log lines show the new module path. The default filter is `nixarchy_meetingai=info`, a prefix, so the same lines are logged. A user's own filter on `daemon::session` also still matches the children.
- Any branch that edits `session.rs` will conflict. `feat/112-provider-call-identity` has only documents so far; the line numbers in its plan become stale.

## Done when

| Outcome | Proven by | When |
|---|---|---|
| O1 `session.rs` is under 3,000 lines, with tests and areas in their own files | `wc -l src/daemon/session.rs src/daemon/session/*.rs` | pre-merge |
| O2 Same tests, same names, unedited, all passing | the test list comparison, the text comparison, the full suite and CI | pre-merge |

## Steps

1. **Move the test modules (O1, O2).** Before the edit, save the output of `cargo test --lib -- --list` as the baseline. Move the bodies of `citation_tests` (12107), `levels_tests` (12367), `routing_tests` (12385), `glossary_tests` (12795), `command_tests` (12850) and `autoshots_tests` (28329) to `src/daemon/session/<name>.rs`. Leave `#[cfg(test)] mod <name>;` in `session.rs`. Run `cargo fmt`. → verify by the checks under Tests
   Deps: none
   Traps: `git add` the new files before any nix build, or the flake does not see them; if the build says "Permission denied" on a sherpa-onnx library, `chmod u+w target/debug/**/lib*.so*`
   Skills: none
2. **Move the areas of `impl Daemon` (O1, O2).** Cut at these method boundaries, in the current order, each method with its doc comment and attributes. Four methods in the first range go elsewhere, as listed. → verify by the checks under Tests
   - `calls.rs`: `calendar_running` to `quit` (calendar, call detection, countdowns, meeting boundaries), without the four methods named below
   - `config.rs`: `provider_config` to `sync_profile` (providers, privacy, prompts)
   - `chat.rs`: `interrupt` to `answer_pending_question`, plus `catch_up` and `ask_recent`
   - `live.rs`: `inject_live` to `spawn_chunk`
   - `autoshots.rs`: `auto_allowed` to `auto_stop`
   - `recording.rs`: `record_start` to `meeting_error`, plus `record_pause`
   - `artifacts.rs`: `delete_screenshot` to `write_meeting_artifacts` (screenshots, export, files)
   - `owner_voice.rs`: `embedder` to `enroll_samples`, and dictation (`dictate_start`, `dictate_stop`)
   - `library.rs`: `reset_session` to `delete_with_export` (sessions, series, briefs, search, delete)
   - `settings.rs`: `settings_map` to `profiles_attach` (settings, providers, prompts, profiles)
   - `interview.rs`: `set_candidate` to `cover_question`
   - `notes.rs`: `notes_summary` to `now_get` (notes, bookmarks, recipes, transcript, agent writes), plus `bookmark_now`
   - `dispatch.rs`: `handle` to `dispatch`

   `session.rs` keeps `auto_start_received` to `gmail_draft`. If a file name clashes with an import, rename the file, not the import, and record it under Deviations.
   Deps: 1
   Traps: as step 1; the build must not gain an `#[allow]`; methods marked `#[cfg(test)]` (3094, 7589) keep the mark
   Skills: none

## Tests

After each step, before its commit:

- `nix develop --command cargo test --lib -- --list`, sorted, is identical to the sorted baseline.
- Text comparison, by a throwaway script, in this order:
  1. Structure, before anything is normalised: each of the 251 methods is in exactly the file step 2 names; each test module has its `#[cfg(test)]`; every changed visibility and every changed import is printed and matches the permitted list. A `pub(super)` that no other file needs is removed.
  2. Bodies: each method, with its doc comment and attributes, equals the old text byte for byte apart from the visibility word. Each test module, wrapped in `mod <name> { }` again and run through `rustfmt --edition 2024`, equals the old text; any difference is listed in Evidence with its cause, and only line wrapping is accepted.
  3. String literals of the test modules, multi-line ones included, are equal byte for byte and in the same order.
  4. What stays in `session.rs` equals the old text apart from the `mod` and `use` lines.
- `nix develop --command cargo fmt --all -- --check` and `nix develop --command cargo clippy --workspace --all-targets -- -D warnings` pass.
- The whole workspace suite passes. The library suite runs in parts; `daemon_flow` runs without a changed `TMPDIR`.

On the PR: all four CI checks pass.

## Rollback

Revert the merge commit. No data, settings or protocol change.

## Deviations

- Step 2: the added `pub(super)` made 11 signatures too long for one line, so `cargo fmt` wrapped them (`meetings_ask`, `delete_preview`, `auto_eligible`, `auto_window`, `finish_turn`, `candidate_attach`, `recipes_run`, `stop_locked`, `retranscribe`, `settle_lookup`, `prompts_preview`). The plan asked for byte-for-byte equality apart from the visibility word. Their doc comments and bodies are byte-identical; the signatures differ in wrapping and a trailing comma only.

## Evidence

- 1: `cargo test --lib -- --list`, sorted, against the baseline of 48e4459 → identical, 1002 tests
- 1: `text comparison of the six test modules and session.rs` → 7,072 string literals equal; the rest of session.rs equal; four modules round-trip without a difference; five statements in command_tests and routing_tests differ in line wrapping only (long literals that now fit, and one trailing comma)
- 1: `cargo test --workspace, in parts; cargo clippy --workspace --all-targets -- -D warnings; cargo fmt --all -- --check` → 0 failed, exit 0
- 2: `text comparison of impl Daemon` → 251 methods, each in the file the plan names; 240 byte-identical apart from visibility, 11 with a wrapped signature (see Deviations)
- 2: `visibility comparison` → 182 private methods became pub(super), each called from another file; on_call_reading and auto_poll_lock became pub(in crate::daemon); no other change
- 2: `diff of session.rs outside impl Daemon` → 13 mod lines, and nix_settings and tap in the use list; no other import changed
- 2: `cargo test --workspace, in parts; cargo clippy --workspace --all-targets -- -D warnings; cargo fmt --all -- --check` → 0 failed, exit 0
- O1: `wc -l src/daemon/session.rs` → 2709
- O2: `cargo test --lib -- --list`, sorted, against the baseline of 48e4459 → identical, 1002 tests; all passed or ignored as before

## Review triage

- codex r1: 5 findings
- codex r1 F1 [blocker] `on_call_reading` and `auto_poll_lock` are `pub(super)` today and would lose their caller in `mod.rs` => fixed (plan/2026-12-23-201-split-session.md)
- codex r1 F2 [blocker] `super::tap` and `super::nix_settings` do not resolve from a child module => fixed (plan/2026-12-23-201-split-session.md)
- codex r1 F3 the text comparison could hide a misplaced method, a wider visibility, a lost cfg or a changed string => fixed (plan/2026-12-23-201-split-session.md)
- codex r1 F4 O2 needs an exception for the module path in log lines => fixed (plan/2026-12-23-201-split-session.md)
- codex r1 F5 `calls.rs` also took four methods of other areas => fixed (plan/2026-12-23-201-split-session.md)
- codex-diff r1: 0 findings
