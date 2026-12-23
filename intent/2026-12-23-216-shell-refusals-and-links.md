---
status: approved
issue: 216
author: olafkfreund
---

# Intent: the overlay, the bar and the Library say what really happened

## Problem

Eight small faults: six on screen, one in the Nix module and one in our own check. All were read
again on `19350f8` (main plus #207). That `notify-send` refuses a text starting with a dash was
tried by hand; the other faults on screen have not been reproduced yet.

**Links**

- A link in an answer opens whatever it points to: a web page, but also a local file or
  another app with a prepared command. The text comes from a model, which can be misled by a
  meeting, an attachment or a project folder. Links on filed items are already limited.

**What you see is not what is stored**

- When the daemon refuses a changed setting, action item or note on an interview question, an error
  shows, but the refused value stays on screen as if it were saved.
- When a slow first question fails after you asked a second one, the second shows the error of
  the first and stops showing that it waits.

**One wrong click or key**

- **Reset to default** on a prompt, **Delete** on a recipe and **Restore defaults** remove text
  you wrote at once. There is no way to get it back.
- With **Show prompt** open, `Escape` closes the Library behind it and leaves the prompt on top.
  It is still there the next time the overlay opens. Clicks on its empty parts reach the hidden
  buttons below.

**Lost without a word**

- When the next meeting's title starts with a dash, the notification with **Keep as one** never
  appears, and the recording is split without a question. The **Discard** offer has the same fault.
- A value in `extraEnvironment` with a space or a percent sign reaches the daemon cut or changed.

**Our own check**

- `lint.sh` prints warnings about the shell's code but never fails, so a misspelled name can
  reach users. Main shows 14 such warnings today.

## Proposed outcome

- **O1.** A link in an answer opens only when it is a web address (`http` or `https`).
- **O2.** After a refused change to a setting, an item, or the status or note of an interview question, the screen shows the stored value again, with the error. Refused text is repeated in the error, so it can be copied by hand.
- **O3.** The failure of an earlier question leaves the newer one alone and is still shown.
- **O4.** Resetting a prompt, deleting a recipe and restoring the shipped recipes ask first. Cancel changes nothing.
- **O5.** `Escape` closes the prompt preview first, the preview closes with the Library, and clicks on it reach nothing below.
- **O6.** The notifications with **Keep as one** and **Discard** appear for every title.
- **O7.** The daemon gets every value of `extraEnvironment` exactly as written.
- **O8.** The shell check in CI fails on any new warning in the shell's code.

## Affected users and systems

Everyone who uses the overlay, the bar or the Library, on every host; O7 only with
`extraEnvironment` set. The code is in `shell/`, `nix/hm-module.nix` and one check in `flake.nix`.

## Constraints

- No change to the daemon, the socket protocol, the database or the dependencies.
- Links on filed items keep working, also `obsidian://`.
- Typed text that #207 keeps must stay kept.
- No file is added to `shell/` that could change how the plugin loads.
- Each fix starts with a test that fails on today's code. Quickshell runs only through the
  scripts in `shell/tests/`, never on the desktop. No artificial load on p620.
- The repository is public: no real names or meeting content.

## Open questions

All answered with the safest choice.

1. Which links may an answer open? **Decided:** `http` and `https` only. `mailto:` is left out,
   because it starts another app with prepared text, and some mail programs accept attachments
   that way. `obsidian://` is left out, because it can also write notes.
2. Does a blocked link say anything? **Decided:** no. The README says which links open.
3. Does a refused item text stay in its field? **Decided:** no, the field shows the stored text
   again. The typed text is added to the error line.
4. Must there be an undo for prompts and recipes? **Decided:** no, a question is enough.
5. What about people who use systemd's own signs, such as `%h`, in `extraEnvironment`?
   **Decided:** the value is now passed on literally. This use was never documented; the pull
   request text says it.
