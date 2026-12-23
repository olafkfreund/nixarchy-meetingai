---
status: draft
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
- **O2.** Behaviour is unchanged: the same tests exist under the same names, unedited, and pass.

## Design

`session.rs` stays where it is and gets child modules in `src/daemon/session/`. A child
module can use the private items of its parent, so fields, types and free functions keep
their visibility. Each child starts with `use super::*;` and holds one `impl Daemon` block.

The only permitted differences from the old text are:

- `mod` lines, the `use super::*;` and `impl Daemon {` wrappers, and one `//!` line per file;
- `pub(super)` on a private method that another file calls, which gives it the reach it has today;
- imports the compiler asks for or reports as unused;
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
2. **Move the areas of `impl Daemon` (O1, O2).** Cut at these method boundaries, in the current order, each method with its doc comment and attributes. → verify by the checks under Tests
   - `calls.rs`: `calendar_running` to `quit` (calendar, call detection, countdowns, meeting boundaries)
   - `config.rs`: `provider_config` to `sync_profile` (providers, privacy, prompts)
   - `chat.rs`: `interrupt` to `answer_pending_question`
   - `live.rs`: `inject_live` to `spawn_chunk`
   - `autoshots.rs`: `auto_allowed` to `auto_stop`
   - `recording.rs`: `record_start` to `meeting_error`
   - `artifacts.rs`: `delete_screenshot` to `write_meeting_artifacts` (screenshots, export, files)
   - `owner_voice.rs`: `embedder` to `enroll_samples`, and dictation (`dictate_start`, `dictate_stop`)
   - `library.rs`: `reset_session` to `delete_with_export` (sessions, series, briefs, search, delete)
   - `settings.rs`: `settings_map` to `profiles_attach` (settings, providers, prompts, profiles)
   - `interview.rs`: `set_candidate` to `cover_question`
   - `notes.rs`: `notes_summary` to `now_get` (notes, bookmarks, recipes, transcript, agent writes)
   - `dispatch.rs`: `handle` to `dispatch`

   `session.rs` keeps `auto_start_received` to `gmail_draft`. If a file name clashes with an import, rename the file, not the import, and record it under Deviations.
   Deps: 1
   Traps: as step 1; the build must not gain an `#[allow]`; methods marked `#[cfg(test)]` (3094, 7589) keep the mark
   Skills: none

## Tests

After each step, before its commit:

- `nix develop --command cargo test --lib -- --list`, sorted, is identical to the sorted baseline.
- Text comparison: a throwaway script puts the moved bodies back in the old order, drops the permitted wrappers and `pub(super)`, runs `rustfmt` on the result and on the old file, and compares them. Every remaining difference is listed in Evidence with its cause; anything beyond wrapping and imports is a failure.
- `nix develop --command cargo fmt --all -- --check` and `nix develop --command cargo clippy --workspace --all-targets -- -D warnings` pass.
- The whole workspace suite passes. The library suite runs in parts; `daemon_flow` runs without a changed `TMPDIR`.

On the PR: all four CI checks pass.

## Rollback

Revert the merge commit. No data, settings or protocol change.

## Deviations

None yet.

## Evidence

None yet.

## Review triage

None yet.
