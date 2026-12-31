---
status: approved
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
replay program sends. A small line, "Invented meeting, replayed by a test program", stays on screen in every scene with
the app.

Nothing private can reach the video, because the VM never has any: it is new for each run, made with no shared folder and
no credentials, and started with `--no-ssh-agent --no-gpg-agent`. Only the plugin, the replay program and the guest script
are copied in, and the recorder runs inside the VM. Notifications stay off there.

Scenes, about 60 seconds, no sound, one short caption each:

| Seconds | On screen | Caption |
|---|---|---|
| 0-4 | title card | nixarchy-meetingai: a meeting copilot for Omarchy on NixOS |
| 4-16 | the overlay opens and lines arrive | Follow the call as a live transcript |
| 16-24 | actions, decision and question | Actions, decisions and questions, collected as you talk |
| 24-38 | "What should I say?" is typed and answered | Ask while the call goes on |
| 38-45 | the compact view over the desktop | A small card when you need the screen |
| 45-56 | the library, then the notes of one meeting | Notes you can search later |
| 56-60 | end card with the repository address | github.com/olafkfreund/nixarchy-meetingai |

Settings, from a trial in such a VM on 2026-12-31:

- 1920x1080 at 30 frames a second, desktop scale 1.25, so the 900x760 card fills most of the height with sharp text. The
  VM draws without a graphics card: at 2560x1440 the picture changed only about 6 times a second, against about 11 here.
- Views change through the commands behind the keys (`omarchy-shell shell summon nixarchy.meetingai`,
  `omarchy-shell meetingai compact` and `meetings`). A simulated SUPER + ALT + M did nothing in the trial, because the
  keys were not installed there.
- The question is typed with `wtype`. The notes open with `omarchy-shell shell summon nixarchy.meetingai '{"meeting":"1"}'`,
  which the installed plugin supports (`Overlay.qml:229`).
- The transcript caption does not say "on your own machine": the names Maya and Jonas need a speech engine such as Deepgram.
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
| O1 a video of about a minute in the repository | `ffprobe` on the file: one H.264 stream, 1920x1080, no audio, 50 to 75 seconds, at most 10 MB; the whole video shows the desktop, arriving lines, the items, the typed question and its answer, the compact card and opened notes | pre-merge |
| O2 invented, throwaway and repeatable | the script makes the file from nothing; the list of files copied into the VM; every changed frame and the poster were looked at; no VM is left after a good run, a failed run or a name that is taken | pre-merge |
| O3 near the top of the README | the branch's README on GitHub shows the poster and its link opens the video | pre-merge |
| O4 plays on the GitHub page | the README on main shows a player that plays the video | post-merge |

## Steps

1. `shell/tests/showcase-video.sh` (host) and `shell/tests/showcase-video-guest.sh` (VM), and in
   `shell/tests/fake-daemon.py` only what the scenes need, behind `--showcase`. → verify with `shellcheck` on both
   scripts, one full run, one run made to fail after the VM
   exists (no VM left), one run with a name that is taken (refused, and that VM is still there), and `shell/tests/showcase.sh` into a scratch folder (its pictures must still work).
   Deps: none
   Traps: remove only the VM this run made, also when it fails. Share no folder of the owner's with the VM. Nothing may
   start quickshell on the owner's desktop. No stress load on p620.
   Skills: nixarchy-vm:microvm-sandbox
2. `docs/video/showcase.mp4` and `docs/video/poster.png`. → verify with `ffprobe`, and by looking at the poster and at
   every frame that differs from the one before (contact sheets), for private content, unreadable text and wrong captions.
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

- Step 1: `fake-daemon.py` got its own switch, `--showcase-video`, so the README pictures keep their timing.
- Step 1: behind the app is a terminal with invented release notes, not a calm wallpaper. It gives the small card
  something to sit on and hides the busy wallpaper.
- Step 1: the pointer moves to the question field before the question is typed. While recording, the app takes the keyboard
  only when the pointer is on it.
- Step 1: the small card is closed before the library opens. Going straight from one to the other stretches the app over the
  whole screen for about a tenth of a second. This is the app's own behaviour, and is not fixed here.
- Step 3: `demo.gif` moved down to "During the call", so that two similar pictures do not follow each other at the top.

## Evidence

- 1: `shellcheck shell/tests/showcase-video.sh shell/tests/showcase-video-guest.sh` → clean
- 1: `shell/tests/showcase-video.sh` → exit 0, VM removed
- 1: `shell/tests/showcase-video.sh` in four runs that failed after the VM was made (desktop not started, plugin not known,
  recorder stopped, wrong number format) → exit code not 0, VM removed each time, nothing written to the output folder
- 1: `VM_NAME=<existing VM> shell/tests/showcase-video.sh` → "already exists", exit 1, that VM still there
- 1: `shell/tests/showcase-video.sh` again after the review fixes, with a comma and a colon in `TMPDIR` → exit 0, same scenes,
  VM removed. The committed video is from the take before; the fixes do not change the picture
- 1: `shell/tests/showcase-video.sh` with a stand-in for `nixarchy` → name taken: exit 1 and nothing stopped or removed;
  removal refused: "is still there", exit 1; start fails: exit 1 and the VM is removed
- 1: `shell/tests/showcase.sh <scratch folder>` → exit 0, five files of the usual size
- 2: docs/video/showcase.mp4
- 2: docs/video/poster.png
- 3: README.md
- O1: `ffprobe docs/video/showcase.mp4` → one H.264 stream, 1920x1080, no audio, 67.8 seconds, 1.4 MB; all scenes are there
- O2: list of files the script copied into the VM → the plugin, fake-daemon.py, showcase-video-guest.sh, release-notes.md and
  the path of the recorder; `hostname` was put there by the VM tool. No shared folder, no agents
- O2: contact sheets of the final video (one frame per second, and the frames with a clear change) and the poster, looked at →
  invented content only
- O2: `ffmpeg` difference of every two frames of the final video, outside the app's card → only the small card (43 to 51
  seconds) and the clock of the bar change, so no notification appeared
- O3: README of the branch as GitHub renders it → the poster is there and links to the video; both files load (HTTP 200)

## Review triage

- codex-plan r1: 4 findings
- codex-plan r1 F1 [blocker] the checks do not prove where everything in the video comes from => fixed (plan/2026-12-31-264-showcase-video.md)
- codex-plan r1 F2 [blocker] the transcript caption claims more than the README => fixed (plan/2026-12-31-264-showcase-video.md)
- codex-plan r1 F3 [blocker] O1 could pass with scenes missing => fixed (plan/2026-12-31-264-showcase-video.md)
- codex-plan r1 F4 clean-up is checked only after a good run => fixed (plan/2026-12-31-264-showcase-video.md)
- codex-diff r1: 7 findings
- codex-diff r1 F1 [blocker] the VM is left behind when the temporary folder cannot be made => fixed (shell/tests/showcase-video.sh)
- codex-diff r1 F2 [blocker] exit 0 although the VM could not be removed => fixed (shell/tests/showcase-video.sh)
- codex-diff r1 F3 filming goes on when the plugin was not turned on => fixed (shell/tests/showcase-video-guest.sh)
- codex-diff r1 F4 filming goes on when the replay program did not start => fixed (shell/tests/showcase-video-guest.sh)
- codex-diff r1 F5 a comma or colon in the temporary path breaks the ffmpeg filter => fixed (shell/tests/showcase-video.sh)
- codex-diff r1 F6 a reconnect adds the open question twice => fixed (shell/tests/fake-daemon.py)
- codex-diff r1 F7 the checks of the final frames and of GitHub are not recorded => fixed (plan/2026-12-31-264-showcase-video.md)
