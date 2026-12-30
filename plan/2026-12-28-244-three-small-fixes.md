---
status: approved
issue: 244
tiers:
  1: "light — one line of documentation"
  2: "standard — a changed error path at record start, with a regression test"
  3: "standard — a changed error path in reply parsing, with regression tests"
reviewers:
  - codex (plan) # default plan review
  - codex (diff) # another provider than the implementer
files:
  - plan/2026-12-28-244-three-small-fixes.md
  - README.md
  - src/daemon/session.rs # the helper on Inner
  - src/daemon/session/recording.rs
  - src/daemon/session/calls.rs
  - src/daemon/session/settings.rs
  - src/daemon/session/command_tests.rs
  - src/speech/stt/transcription.rs
dependencies: []
---

# Plan: three small fixes

## Why

1. README, Troubleshooting, says to start the service "with the first command above". That command is `status`.
2. When reading the settings fails, the daemon silently uses the default settings. At record start the meeting mode and
   the speech provider can then differ from the user's choice, and an interview without a chosen candidate could start
   without its consent question. The calendar check and two settings paths replace the live settings the same way.
3. A speech server that answers with JSON but no text field counts as silence, so speech goes missing without a message.

All found by reading the code. How often they happen is not known.

## Proposed outcome

- **O1.** The README gives the command that starts the service.
- **O2.** When the settings cannot be read, recording does not start and the user is told why.
- **O3.** While the app runs, a failed settings read elsewhere keeps the settings in use instead of replacing them with the defaults.
- **O4.** A finished-recording reply from Deepgram or an OpenAI-compatible speech server that has no text field is an error; an empty text still counts as silence.

## Design

- Record start returns "Could not read the settings, so recording did not start: ..." in place of
  `unwrap_or_default()`. It happens before the consent question and before a slot or meeting is made, so a second try
  works. A start by an agent (MCP) still clears kept screenshots first, as every refused start does today.
- The three other places that replace `g.settings` this way (`calls.rs:119`, `settings.rs:43` and `:529`) call one new
  helper on `Inner`, `reload_settings`. It changes the settings only when the read works and logs a warning otherwise.
- `extract_transcript` returns a `Result`. OpenAI-compatible: `text` must be there; a string is the text, `null` or an
  empty string is silence, anything else is `SttError::Protocol`. Deepgram: `/results/channels/0/alternatives` must be a
  list; an empty list is silence; else the first `transcript` follows the same rule. In a live meeting the existing
  retry and "lost speech" notice then apply; dictation and transcribing again report the error their own way.

Left alone: `session.rs:2038`, the first read at startup, which has no earlier settings to keep; `recap.rs:1328` and
`:1449`, which read them for one job; custom speech providers, whose own parser already refuses a missing text; and
Deepgram's live connection, where messages without text are normal.

Risk: a server that leaves the text field out on silence now gives errors, and recording stops after 60 seconds of
them. No server is known to do that; `null` and empty stay silence for that reason.

## Done when

| Outcome | Proven by | When |
|---|---|---|
| O1 The README gives the command that starts the service | reading the changed line | pre-merge |
| O2 When the settings cannot be read, recording does not start and the user is told why | a new test in `command_tests.rs` | pre-merge |
| O3 While the app runs, a failed settings read elsewhere keeps the settings in use | a new test in `command_tests.rs` on the calendar check and on saving a prompt, and a search that finds no `g.settings = ` with `unwrap_or_default` in `src/` | pre-merge |
| O4 A finished-recording reply that has no text field is an error; an empty text still counts as silence | the parser test in `transcription.rs`, for both kinds of server | pre-merge |

## Steps

1. `README.md`, Troubleshooting: name `systemctl --user start nixarchy-meetingai` → verify by reading
   Deps: none
   Traps: PR #241 also changes `README.md`
   Skills: none
2. `src/daemon/session/recording.rs:144`, `calls.rs:119`, `settings.rs:43` and `:529`, as in Design → verify by two
   tests in `command_tests.rs`, red without the change:
   - Start: set interviewer mode, no candidate, as the owner (`handle(..., None)`), then rename the table `app_settings`.
     Expect the settings message, no recording and no new meeting. Rename it back and expect `consent_required`.
   - Keep: calendar and Gmail off, one setting not at its default. Store a BLOB as the value of another key, so reading
     all settings fails while writing one works. Run `calendar_refresh(false)`, then save a prompt, and expect the
     setting in `inner.settings` to be unchanged after each
   Deps: none
   Traps: daemon tests can be slow under load; run the two by name, the whole suite in CI
   Skills: none
3. `src/speech/stt/transcription.rs`, `extract_transcript` (line 356) and its callers (`:237`, `:529`), as in Design →
   verify by `catalog_and_reply_paths` with: no field, wrong type, `null`, empty, only spaces and normal text for both
   kinds of reply, and for Deepgram also an empty and a missing `alternatives`; red without the change
   Deps: none
   Traps: none
   Skills: none

## Tests

`cargo test` for the named tests, clippy and rustfmt here; the whole suite in CI.

## Rollback

Revert the commits; nothing stored changes.

## Deviations

None yet.

## Evidence

- 1: README.md
- 2 red: `cargo test --lib -- a_failed_settings_read` with the old behaviour → 2 failed; recording started in interviewer mode without the consent question, and `text_scale` went from 120 to 100
- 2: `cargo test --lib -- a_failed_settings_read` → 2 passed
- 3 red: `cargo test --lib -- catalog_and_reply_paths` with the old behaviour → failed, a wrong reply counted as empty text
- 3: `cargo test --lib -- catalog_and_reply_paths` → passed
- O1: README.md
- O2: `cargo test --lib -- a_failed_settings_read` → 2 passed
- O3: `cargo test --lib -- a_failed_settings_read` → 2 passed
- O3: `grep -rn 'g.settings = .*unwrap_or_default' src` → no match
- O4: `cargo test --lib -- catalog_and_reply_paths` → passed

## Review triage

- codex r1: 4 findings
- codex r1 F1 [blocker] O4 covers more providers and reply formats than step 3 changes => fixed (plan/2026-12-28-244-three-small-fixes.md)
- codex r1 F2 [blocker] the calendar test can pass while two other places still take the defaults => fixed (plan/2026-12-28-244-three-small-fixes.md)
- codex r1 F3 the second-try claim needs an entry point and exact checks => fixed (plan/2026-12-28-244-three-small-fixes.md)
- codex r1 F4 wrong reason for leaving the startup read alone => fixed (plan/2026-12-28-244-three-small-fixes.md)
- codex-diff r1: 0 findings
