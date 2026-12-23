---
status: approved
issue: 216
intent: intent/2026-12-23-216-shell-refusals-and-links.md
---

# Spec: the overlay, the bar and the Library say what really happened

Code was read on `19350f8`. The plans of #208 and #209 change no file in `shell/` or `nix/`.

## Design

### S1. Links in answers (O1)

Three views draw model text with links you can click: `NowCard.qml`, `Transcript.qml` and the Ask
answer in `Library.qml`. Each calls `Qt.openUrlExternally` itself. `Client.qml` gets
`openAnswerLink(url)` next to `openLink`: it passes `http://` and `https://` addresses to
`openLink` and does nothing otherwise. The three views call it. `openLink` stays as it is, for
filed items, whose links the daemon has already limited.

`lint.sh` gets one more rule: `openUrlExternally` may appear only in `Client.qml`. So a later view
cannot bring the fault back.

### S2. Refused changes (O2)

`Client.qml` shows a changed setting, item or question before the daemon has answered. Without a
callback, a refusal only shows the error. The three functions `setSetting`, `updateItem` and
`updateQuestion` get a callback: on a refusal it shows the error, with the typed text if there is
any, and asks the daemon for the stored values. That covers every caller at once.

A text field on the Library's settings page keeps what was typed until its text is set again. It
uses the callback form of `setSetting` and, on a refusal, sets its own text back to the stored
value from `Client.qml`. Loading the list again would not help: the rows are the same as before, so
Qt rebuilds nothing. The field also sends only a changed value. Today it sends on every loss of
focus, so leaving the next, untouched field would succeed and wipe the error.

In the items list, Enter now leaves the field. Today the field keeps the focus, the refreshed items
wait, and the refused text is sent a second time when the field is left.

### S3. A late failure (O3)

`askReply(seq)` in `Client.qml` knows which question it belongs to but checks that only for a
cancel. It will check it for a failure too. An older question's failure becomes an error line in
the transcript. It is not dropped: that question never started an answer, so nothing else would
tell the user.

### S4. Ask first (O4)

The three buttons in `Library.qml` use the existing dialog (`confirmRequested`), as deleting a
profile does. What the action works on is stored before the dialog opens.

### S5. The prompt preview (O5)

`escapePressed` in `Overlay.qml` closes the preview first, but only when it is visible: the
compact view hides it, and there Escape must keep its other meaning. Closing the Library closes
the preview, because every button that opens it is in the Library. An empty mouse area behind the
text stops clicks.

### S6. Notifications (O6)

`offer` in `Service.qml` puts `--` before the texts. `notify-send` then reads nothing after it as
an option. All other notifications start with fixed text and stay as they are.

### S7. extraEnvironment (O7)

systemd splits an unquoted value at spaces and gives `%` a meaning. The module writes each entry as
a quoted text, with `%` doubled. `builtins.toJSON` makes the quotes in a form systemd reads.

### S8. The check (O8)

`lint.sh` runs `qmllint` with `--max-warnings 0`, after the present warnings are cleaned. Two files,
`BarState.qml` and `CallOffer.qml`, always give one warning about a missing `qmldir` file. It has no
line number, so a comment cannot switch it off. These two are checked one by one with exactly one
warning allowed. The script also checks a small wrong file first and fails if that one passes.

## Alternatives rejected

- **Let the daemon clean links out of answers.** The text is stored and exported as well; the fault is in the click.
- **Do nothing on screen until the daemon answers.** Every switch and slider would feel slow.
- **Limit the item field to 500 characters.** An older, longer item would be cut as soon as its field is opened and left.
- **Drop the late failure.** The first question would vanish without a word.
- **Keep old prompts and recipes for an undo.** It needs a change of the database.
- **Add a `qmldir` file to `shell/`.** It could change how the plugin loads.
- **Allow two warnings for all files together.** It is not known whether `qmllint` counts per file or in total.

## Risks

- A blocked link does nothing when clicked, also a relative link to a project file.
- A web link to a bad site is still possible, and its address can carry text. Only the click protects.
- A second quick change of a setting can be replaced for a moment by the answer to the refetch;
  the next `settings` event puts it right.
- After Enter in an item's text the cursor leaves the field; to go on typing, click it again.
- People who reset on purpose press one more button.
- A value in `extraEnvironment` with `%h`, `%%` or its own quotes changes its meaning. The daemon
  restarts once after the rebuild, because the text of its unit changes.
- An update of Qt, Quickshell or Omarchy can bring new warnings. That happens only with a new
  `flake.lock`, so it shows in that pull request.

## Verification

Everything runs headless, against the fake daemon.

- O1: `harness-images.qml` clicks a file, an Obsidian and a web link in each of the three views; only the web link arrives. The new rule in `lint.sh` fails on today's code.
- O2: `harness-lines.qml` lets the fake daemon refuse a setting, a number in the settings page and an item edited in its field; `harness-delete-export.qml`, which has a candidate, a note on a question.
- O3: `harness-lines.qml` answers an older question with an error while a newer one waits.
- O4: `harness-lines.qml` and `harness-library.qml` check the dialog, Cancel and the confirmation; `smoke.sh` counts the commands, so a Cancel that still acts is found.
- O5: `harness-live.qml`, scenario `show-prompt`, presses Escape twice, and closes the Library with the preview open. The click area is checked in the same place.
- O6: `harness-desktop.qml` with the title "- Planning"; `smoke.sh` compares the exact arguments.
- O7: the flake check `hm-service-options` with a space, a percent sign and a quote in one value.
- O8: `lint.sh` passes on the joined code, and its own wrong file is refused.
