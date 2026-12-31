---
status: draft
issue: 264
tiers:
  1: "standard — two new test-only scripts, checked by running them"
  2: "light — the video and its poster, made by step 1 and looked at"
  3: "light — documentation"
reviewers:
  - codex (plan) # default plan review
  - codex (diff) # default diff review; Claude Code implements every step
files:
  - plan/2026-12-31-264-showcase-video.md
  - shell/tests/showcase-video.sh
  - shell/tests/showcase-video-guest.sh
  - shell/tests/fake-daemon.py
  - docs/video/*
  - README.md
dependencies: []
---

# Plan: a showcase video, filmed in a virtual machine

## Why

The README has pictures and a 16-second clip of the app window. Nothing shows the app in use on a real desktop, from the
first key press to the finished notes, and there is no video to post elsewhere.

## Proposed outcome

- **O1.** The repository holds a showcase video of about a minute that shows the app on a real Nixarchy desktop.
- **O2.** The video shows only an invented meeting on a throwaway virtual machine, and one script films it again.
- **O3.** The README shows the video near the top.
- **O4.** The video plays directly on the repository's GitHub page.

## Design

One script on the host makes a new VM from the `nixarchy-desktop` template: the stock desktop with a user called `dev`
and nothing of the owner's. It copies in the plugin built from this checkout and `fake-daemon.py --showcase`, the
invented "Release planning" meeting of #240. A second script inside the VM turns the plugin on, drives it and records the
screen with `wf-recorder`. The host script then adds captions and title cards with `ffmpeg` and removes the VM.

What is real: the desktop, the plugin and every view. What is not: the meeting, its transcript and the answers, which the
replay program sends. The video says so on screen, as the README does for the pictures.

Scenes, about 60 seconds, no sound, one short caption each:

| Seconds | On screen | Caption |
|---|---|---|
| 0-4 | title card | nixarchy-meetingai: a meeting copilot for Omarchy on NixOS |
| 4-16 | the overlay opens and lines arrive | Live transcript, made on your own machine |
| 16-24 | actions, decision and question | Actions, decisions and questions, collected as you talk |
| 24-38 | "What should I say?" is typed and answered | Ask while the call goes on |
| 38-45 | the compact view over the desktop | A small card when you need the screen |
| 45-56 | the library, then the notes of one meeting | Notes you can search later |
| 56-60 | end card with the repository address | Invented meeting, replayed by a test program |

Settings, from a trial in such a VM on 2026-12-31:

- 1920x1080 at 30 frames a second, desktop scale 1.25, so the 900x760 card fills most of the height with sharp text. The
  VM draws without a graphics card: at 2560x1440 the picture changed only about 6 times a second, against about 11 here.
- Views change through the commands behind the keys (`omarchy-shell shell summon nixarchy.meetingai`,
  `omarchy-shell meetingai compact` and `meetings`). A simulated SUPER + ALT + M did nothing in the trial, because the
  keys were not installed there.
- A calm wallpaper from the stock theme. The compact card is see-through and hard to read over the default one.

The file is H.264 MP4, at most 10 MB (GitHub's limit for a video attachment on a free plan). GitHub does not play a video
file from the repository inside a README. The README therefore gets a poster picture that links to the file. Once the
owner has uploaded the file as an attachment, its address replaces the poster, and GitHub shows a player (O4).

Rejected: filming the owner's desktop or the `nixarchy-clone` VM (private data and logins); the real daemon with computer
voices (needs an AI login in the VM and a different result each time); a drawn mock-up (not the real app); narration and
music (can be added later); a separate website (more to maintain, already rejected in #240).

Risks: every new version of the video stays in the git history, so only the final one is committed. The VM takes 8 GB of
memory and 4 processor cores for a few minutes on p620.

## Done when

| Outcome | Proven by | When |
|---|---|---|
| O1 a video of about a minute in the repository | `ffprobe` on the file: H.264, 1920x1080, 50 to 75 seconds, at most 10 MB | pre-merge |
| O2 invented, throwaway and repeatable | the script makes the file from nothing; a frame of every second was looked at; the VM is gone afterwards | pre-merge |
| O3 near the top of the README | the branch's README on GitHub shows the poster and its link opens the video | pre-merge |
| O4 plays on the GitHub page | the README on main shows a player that plays the video | post-merge |

## Steps

1. `shell/tests/showcase-video.sh` (host) and `shell/tests/showcase-video-guest.sh` (VM), and in
   `shell/tests/fake-daemon.py` only what the scenes need, behind `--showcase`. → verify with `shellcheck` on both
   scripts, one full run, and `shell/tests/showcase.sh` into a scratch folder (its pictures must still work).
   Deps: none
   Traps: remove only the VM this run made, also when it fails. Share no folder of the owner's with the VM. Nothing may
   start quickshell on the owner's desktop. No stress load on p620.
   Skills: nixarchy-vm:microvm-sandbox
2. `docs/video/showcase.mp4` and `docs/video/poster.png`. → verify with `ffprobe`, and by looking at one frame for
   every second, for private content, unreadable text and wrong captions.
   Deps: 1
   Traps: public repository, invented content only. Commit the final version once.
   Skills: none
3. `README.md`: the poster with its link near the top, and one line on how to film it again. → verify on GitHub on the
   branch.
   Deps: 2
   Traps: captions and text must not claim more than the README does.
   Skills: humanizer

## Post-merge

1. The owner drags `docs/video/showcase.mp4` into a comment on issue #264. GitHub gives it an address.
2. A small pull request puts that address in the README in place of the poster. Check that it plays.

## Tests

`shellcheck` on both scripts, `shell/tests/showcase.sh` into a scratch folder, and the CI of the pull request: pass.

## Rollback

Revert the commit. The video stays in the git history.

## Deviations

None yet.

## Evidence

## Review triage
