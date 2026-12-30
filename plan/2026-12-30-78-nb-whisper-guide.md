---
status: approved
issue: 78
tiers:
  1: "light — documentation in one file, checked by building and running the snippet itself"
reviewers:
  - codex (diff) # another provider than the implementer
files:
  - plan/2026-12-30-78-nb-whisper-guide.md
  - README.md # section "Languages"
dependencies: []
---

# Plan: a guide for Norwegian speech on your own machine

## Why

The best measured way to transcribe Norwegian is NB-Whisper on your own machine: 16.7% word errors on 20 test calls, no
cost per minute, and the audio stays local (`docs/eval/2026-11-online-speech.md`). The app already works with it, but
the README does not say so. It says that Parakeet has no Norwegian, and then names only Deepgram, which sends the audio
to the cloud. The owner's decision of 2026-11-06 was to try NB-Whisper first, and nobody can try it from the README.

## Proposed outcome

- **O1.** A reader can set up NB-Whisper from the README by copying one Home Manager snippet.
- **O2.** The README states the limits: how it was measured, how much of the computer it uses, and that it was not yet
  tried in real calls.

## Design

README only, in "Languages", before the Deepgram paragraph:

- A Home Manager snippet: the model file through `pkgs.fetchurl` with its checksum, a user service that runs
  `whisper-server` on 127.0.0.1:8391, and the four settings (`speechProvider`, `speechBaseUrl`, `speechModel`,
  `speechLanguage`). The server's flags are the ones that were measured.
- Three sentences with the limits, linked to the measurement.

Rejected:

- An option in the Nix module that runs the server. The own NB-Whisper engine and its `whisperNb.*` options were removed
  on purpose, and nobody has used this in a real call yet. If the owner keeps using it, an option is a small next step.
- Measuring Groq or Deepgram. It needs sign-ups, and the owner put that on hold.

Risks: the setting is global, so every call is then transcribed as Norwegian until the provider is changed back. The
README must say it. The server uses up to 16 threads while it works.

## Done when

| Outcome | Proven by | When |
|---|---|---|
| O1 the snippet works as written | the snippet from the README is built, and its server transcribes one test file | pre-merge |
| O2 the limits are there | each number is compared with the evaluation document | pre-merge |

## Steps

1. `README.md`, "Languages": the snippet and the limits. → verify: take the snippet out of the README, build it as a Home
   Manager configuration with the flake's module, start the built server command once on 127.0.0.1, and send it one
   short Norwegian test file through `/v1/audio/transcriptions`. The answer has Norwegian text.
   Deps: none
   Traps: public repository, so test audio from the public NPSC set only and no text of it in the PR. One short file, no
   load test on p620. Do not touch the owner's running daemon or settings.
   Skills: humanizer

## Post-merge

1. The owner tries it on a real Norwegian call. #78 stays open until then, as decided on 2026-11-06.

## Tests

The CI of the pull request, which also checks that the README's options match the module.

## Rollback

Revert the commit.

## Deviations

None yet.

## Evidence

None yet.

## Review triage

None yet.
