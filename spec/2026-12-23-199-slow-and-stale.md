---
status: approved
issue: 199
intent: intent/2026-12-23-199-slow-and-stale.md
---

# Spec: slow work never holds up Stop or replaces a newer session

Line numbers are for `438bd2d`; `session.rs` and `server.rs` are in `src/daemon/`.

**Revised on 2026-12-23** after Codex reviewed the plan: S2, S4 and S5 are new designs,
S6, the rejected alternatives, risks and verification follow from them. S1 changes only
in how the shell gets the lines.

## Design

### S1. New lines are shown when they are saved, not after the notes (O1, O2)

Today `retranscribe_run` (`session.rs:6796-6815`) saves the new lines, waits for the
notes, then reopens the meeting with `session_restore`. The reopen goes.

- Under the lock that saves the lines, if `resume_meeting` is this meeting, the daemon
  replaces only what comes from the lines: `transcript`, `speaker_names`,
  `meeting_offset`, `last_elapsed`, `speaker_offset` and the "Restored meeting" source
  (`refresh_restored_source`, `:8612`). `session_restore` uses the same helper for its
  lines, so there is one copy of that code.
- Nothing about the open session is read before the wait and used after it, so there is
  no stale value left to check.
- The chat, answer, attached sources, waiting screenshot, series and candidate are not
  touched, and no `session.reset` is sent.
- When the notes are ready, the existing call at `:7635` puts the new recap in the
  source, and only if that meeting is still open.
- Side effect: the new lines appear before the notes are done, not minutes later.

### S2. The shell gets the lines the way it does on reopening (O2)

- Under the same lock, the daemon sends `transcript.replaced` and then the new lines as
  `transcript.final` events, the last 500, as `session_restore` does. Today
  `transcript.replaced` is sent alone and no part of the shell listens to it. For a
  meeting that is not open, it is still sent alone.
- `Client.qml` handles it for the open meeting: it removes every row except questions,
  answers, notices and errors, and the new lines follow. There is no request, so there
  is no late reply or half-loaded page to sort out.
- What points at an old line is cleared: the quoted line in the composer and in Retry,
  and the "earlier item" card. Earlier answers get the "transcript changed" mark, as
  after editing a line, and the items are fetched again.
- A transcript page that was requested before the change is ignored when it arrives.
- Chat rows come before the lines and share the limit of 500 rows, as on reopening.

### S3. The slow list gets the missing commands (O3)

- `server.rs:97` also runs these at the same time as later commands: `series.suggest`,
  `series.accept`, `screenshot.capture`, `gmail.draft`, `providers.status`,
  `chat.catch_up`, `chat.ask_recent` and `recipes.run`.
- All other commands stay in order.

### S4. A slow command starts in order and only its waiting overlaps (O3, O4, O5)

- The server runs each command on the slow list **up to its first wait** before it reads
  the next line; the rest continues in its own task. So the checks, and everything a
  command reads before it waits, happen in the order the commands were sent: the turn of
  a Gmail draft, the text of a recipe, the lines for catch up, the pause state for a
  screenshot, and the number that Cancel and New raise. A refused command changes nothing.
- This also closes a gap in `chat.send` today: a Cancel sent right after it can run
  first and miss it.
- A question checks that number again, under the lock, before each change it makes:
  adding its attachments, storing a screenshot, starting. Today a question cancelled
  while its file is being read still adds the file to the new session.
- A screenshot taken for the question itself (the "screenshot with each question"
  setting) stays with that question and no longer passes through the waiting screenshot.

### S5. One region picker, and questions in line behind it (O4, O5)

- The daemon knows whether a picker is open and whether its result is still wanted.
  Clear and a change of session make it unwanted; an agent's change does not, like for a
  screenshot that is already waiting (`:8129`). An unwanted result is dropped.
- A second request while a picker is open does not open another. It makes the open one
  wanted again and shares its result.
- The owner's questions start one at a time, in the order they came. The first one waits
  while a picker is open and wanted, and gets the screenshot. The last one has the answer
  on screen, as today.
- Cancel, New and Clear end that wait at once, even when the picker is still open.
  Stop and Pause never wait.
- This holds for the daemon, not for one connection: a spoken question or one from a
  shortcut also waits for an open picker, and includes the screenshot. An agent's
  question does not wait and never gets the owner's screenshot.

### S6. Results that arrive out of order

- **Series:** the shell already drops a suggestion that is not the latest
  (`Library.qml:344`). Accepting checks everything again in one transaction
  (`session.rs:8227`), so a second accept is refused and no series is made twice.
- **Provider status:** the Library (`Library.qml:662`) and the overlay
  (`Overlay.qml:370`) use only the reply to their latest request.
- **Cancelled question:** when another client cancels a typed question before it starts,
  the overlay stops showing it as waiting. Catch up and recipes do this already
  (`Client.qml:270`).
- **Gmail draft:** asking twice makes two drafts today and still does.

## Alternatives rejected

- **Check that the meeting is still open just before `session_restore`**, as the review
  proposed: fixes O1, but not O2, because the reload still stops the answer.
- **Run every command at the same time:** quick commands rely on their order, such as
  adding a provider and then selecting it.
- **A separate connection for Stop:** each shell view would need it, and other clients
  would keep the problem.
- **Only shorter time limits:** Stop would still wait, and picking a region has no
  sensible limit.
- **A receipt number taken when a command is read**, the first version of S4: it must be
  taken before a command is checked, so a refused command could discard the owner's
  screenshot, and it does not keep the order of what a command reads.
- **Load the new lines from the shell page by page**, the first version of S2: pages can
  mix with live lines, another window of lines, or another meeting.
- **End the region picker on Clear or New:** more code, for a picker that Escape closes.

## Risks

- **Accept a series, then remove it at once.** If the calendar lookup is still running,
  the removal can come first and the series ends up set. The user sees it and can remove
  it again. Likewise, accepting and then starting a recording can refuse the accept with
  "Recording in progress."
- **An answer that is running while lines are replaced** can cite lines that no longer
  exist, so its links do nothing. This is already true of every earlier answer.
- **Daemon and shell of different versions:** a new daemon with an old shell still
  running shows the old lines until the meeting is reopened. Restarting the shell after
  the update avoids it.
- **A forgotten region picker** holds the owner's questions until it is used, closed with
  Escape, or Cancel, Clear or New is pressed. Today it holds everything, Stop included.
- **Two questions within the screenshot delay** each wait their own delay, one after the
  other. Today the delays overlap.
- **Part of a slow command now runs in the read loop.** It is the part before its first
  wait, which is database and memory work like that of any quick command.
- **More work at once:** the calendar lookups keep their gate (`:8184`), so they still
  run one at a time.

No protocol, database or dependency change: the event, replies and fields exist.

## Verification

Each test is written first and must fail on `438bd2d`, unless marked as a guard. Slow
commands are held by a test hook or a stub, never by load.

- O1: transcribe again with the notes held; open another meeting, press New, and choose
  a local-only candidate, each with a running answer, a source and a screenshot; release
  the notes and compare the whole session state. No `session.reset` is sent.
- O2: the same, staying in the meeting: new lines in `transcript` and the restored
  source, with the answer, source and screenshot kept, and the events in order. A shell
  test plays those events and checks the rows, the chat rows and the composer quote.
- O3: over a real socket, for each of the eight commands: hold it at its real wait, send
  Stop, Pause or Cancel, and require that reply first, within a deadline. A question
  followed by Cancel never starts, and adds no attachment to the next session.
- O4: with the picker open, clear, press New, or open another meeting; its result is
  dropped. Guards: an agent's change keeps it, a refused agent request changes nothing,
  and a pause and resume still refuses it.
- O5: with the picker open, send two questions; the first goes out with the screenshot,
  the second has the answer. Cancel, New and Clear end the wait with the picker open.
- Whole library suite, `tests/daemon_flow.rs`, and the shell tests through `headless.sh`.
- After the merge, by the owner: Stop from the overlay while a region is being picked,
  and "Transcribe again" with a question asked while the notes are being written.

## Open questions

None.
