---
status: draft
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
- **O3.** A failed settings read elsewhere keeps the settings in use instead of replacing them with the defaults.
- **O4.** A speech reply without a text field is reported as an error, and an empty text still counts as silence.

## Design

- Record start returns "Could not read the settings, so recording did not start: ..." in place of
  `unwrap_or_default()`. It happens before anything is reserved, so a second try works.
- The three other places that set `g.settings` (`calls.rs:119`, `settings.rs:43` and `:529`) change it only when the
  read works, and log a warning otherwise.
- `extract_transcript` returns a `Result`. OpenAI-compatible: `text` must be there; a string is the text, `null` or an
  empty string is silence, anything else is `SttError::Protocol`. Deepgram: `/results/channels/0/alternatives` must be a
  list; an empty list is silence; else the first `transcript` follows the same rule. The existing retry and "lost
  speech" notice then apply.

Left alone: `session.rs:2038` and `recap.rs:1328` and `:1449`. They read settings for one job and do not replace the
live ones.

Risk: a server that leaves the text field out on silence now gives errors, and recording stops after 60 seconds of
them. No server is known to do that; `null` and empty stay silence for that reason.

## Done when

| Outcome | Proven by | When |
|---|---|---|
| O1 The README gives the command that starts the service | reading the changed line | pre-merge |
| O2 When the settings cannot be read, recording does not start and the user is told why | a new test in `command_tests.rs` | pre-merge |
| O3 A failed settings read elsewhere keeps the settings in use | a new test in `command_tests.rs` on the calendar check | pre-merge |
| O4 A speech reply without a text field is reported as an error, and an empty text still counts as silence | the parser test in `transcription.rs` | pre-merge |

## Steps

1. `README.md`, Troubleshooting: name `systemctl --user start nixarchy-meetingai` → verify by reading
   Deps: none
   Traps: PR #241 also changes `README.md`
   Skills: none
2. `src/daemon/session/recording.rs:144`, `calls.rs:119`, `settings.rs:43` and `:529`, as in Design → verify by two
   tests in `command_tests.rs`, red without the change. Both rename the table `app_settings` to make the read fail. One
   starts an interview and expects the message, no recording and no meeting, then renames the table back and expects the
   consent question. The other runs the calendar check and expects a setting that is not the default to be kept
   Deps: none
   Traps: daemon tests can be slow under load; run the two by name, the whole suite in CI
   Skills: none
3. `src/speech/stt/transcription.rs`, `extract_transcript` (line 356) and its callers (`:237`, `:529`), as in Design →
   verify by `catalog_and_reply_paths` with: no field, wrong type, `null`, empty and normal text, for both kinds of
   reply; red without the change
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

## Review triage
