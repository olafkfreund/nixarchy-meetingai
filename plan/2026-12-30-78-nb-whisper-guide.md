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

- The test file is ten seconds of the public clip `audio/king.mp3` from the NbAiLab/nb-whisper repository, because the
  NPSC test set is no longer on p620.
- The build check covers what the snippet adds (the evaluated Home Manager configuration, the server and the model). The
  app itself is built by the CI.
- The guide says how to check and change the speech provider in the app: the four settings are first defaults, not fixed.

## Evidence

- 1: the snippet taken out of the README, evaluated with the flake's Home Manager module → no failed assertion, the four
  settings are set, and the model was fetched with the stated checksum
- 1, O1: the server of the snippet, with its flags and its model, started once on p620; one request to
  `/v1/audio/transcriptions` with ten seconds of audio → Norwegian text in 3.8 s, 0.7 GB of memory
- O2: the numbers compared with `docs/eval/2026-11-online-speech.md`, by Codex and by the manager → they agree after F5 and F6

## Review triage

- codex-diff r1: 8 findings (the diff of #78 and #240, and the text of the news post)
- codex-diff r1 F1 [blocker] the post says a local model keeps text local, but a fallback can be a cloud provider => fixed (post)
- codex-diff r1 F2 [blocker] an earlier choice in the app wins over the snippet, and removing the snippet does not switch back => fixed (README.md)
- codex-diff r1 F3 the post promises that unsaved lines are always recovered => fixed (post)
- codex-diff r1 F4 the post does not say which recordings are split => fixed (post)
- codex-diff r1 F5 3 to 5 seconds are medians of one test call => fixed (README.md)
- codex-diff r1 F6 the test calls come from a collection the model was trained on => fixed (README.md)
- codex-diff r1 F7 talk time and names need an engine that tells speakers apart; not every item has a time => fixed (README.md, post)
- codex-diff r1 F8 no record that the pictures render on GitHub => fixed (plan/2026-12-27-240-showcase.md)
