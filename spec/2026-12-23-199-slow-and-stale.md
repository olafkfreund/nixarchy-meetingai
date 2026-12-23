---
status: approved
issue: 199
intent: intent/2026-12-23-199-slow-and-stale.md
---

# Spec: slow work never holds up Stop or replaces a newer session

Line numbers are for `438bd2d`; `session.rs` and `server.rs` are in `src/daemon/`.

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

### S2. The shell shows them (O2)

- The daemon already sends `transcript.replaced` with the meeting's id (`:6804`). No
  part of the shell listens to it. `Client.qml` now does, for the open meeting only.
- It removes the transcript rows, keeps the questions and answers, and loads the new
  lines with `transcript.get`. Chat rows then come before the lines, as they do today
  when a meeting is reopened. A reply that arrives after a session change is ignored.
- Earlier answers get the "transcript changed" mark, as after editing a line. A quoted
  line waiting in the composer is removed, because its line no longer exists. The items
  are fetched again, because they moved to new lines.

### S3. The slow list gets the missing commands (O3)

- `server.rs:97` also runs these at the same time as later commands: `series.suggest`,
  `series.accept`, `screenshot.capture`, `gmail.draft`, `providers.status`,
  `chat.catch_up`, `chat.ask_recent` and `recipes.run`.
- All other commands stay in order.

### S4. A slow command belongs to the moment it was received (O3, O4)

A slow command may start after a later Cancel or New has already run. So the server
takes a receipt when it reads the command, before the next one, as `autoshots.start`
does today (`server.rs:96`).

- **Questions** (`chat.send`, catch up, ask about the last minutes, recipes): the receipt
  is `send_epoch`, which Cancel and every session change raise. If it has changed, the
  question is cancelled with the reply that exists today. This also closes the same gap
  for `chat.send`, which is on the list already.
- **Screenshots**: the receipt is a new counter, raised by each `screenshot.capture`, by
  `capture.clear` and by a session change. A finished screenshot is kept only if the
  counter still matches; if not, the reply is `{"capture": false}`. With two requests,
  the later one wins. The check for a pause stays.
- When an agent starts or opens a session, a screenshot the owner is still picking is
  kept, like one that is already waiting (`:8129`).
- `handle` keeps its signature and takes the receipt itself, so the CLI, MCP and
  existing tests do not change. The server uses a variant that accepts a receipt.

### S5. A question waits for the screenshot requested before it (O5)

- The connection remembers its last `screenshot.capture`. A question received after it
  waits for it to finish, then starts. Stop, Pause and Cancel do not wait.
- Cancel or New during that wait cancels the question, through the receipt in S4.
- This covers one connection, which is what order means today.

### S6. Results that arrive out of order

- **Series:** the shell already drops a suggestion that is not the latest
  (`Library.qml:344`). Accepting checks everything again in one transaction
  (`session.rs:8227`), so a second accept is refused and no series is made twice.
- **Provider status:** the Library gets the same "latest request only" check at
  `Library.qml:662`, so an older status cannot replace a newer one.
- **Gmail draft:** the text and recipients are read before the wait, as today. Asking
  twice makes two drafts today and still does.

## Alternatives rejected

- **Check that the meeting is still open just before `session_restore`**, as the review
  proposed: fixes O1, but not O2, because the reload still stops the answer.
- **Run every command at the same time:** quick commands rely on their order, such as
  adding a provider and then selecting it.
- **A separate connection for Stop:** each shell view would need it, and other clients
  would keep the problem.
- **Only shorter time limits:** Stop would still wait, and picking a region has no
  sensible limit.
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
  source, with the answer, source and screenshot kept. A shell test sends
  `transcript.replaced` and checks rows, chat rows, the composer quote, and a late reply.
- O3: over a real socket, for each of the eight commands: hold it, send Stop, Pause or
  Cancel, and require that reply first. A question received before a Cancel never starts,
  even when its task runs later.
- O4: hold a screenshot, then clear, press New, or request another; the held one is
  dropped. Guards: an agent's reset keeps it, and a pause still refuses it.
- O5 (guard): hold a screenshot and send a question; the question goes out once, with
  the screenshot. With a Cancel in between, it does not go out.
- Whole library suite, `tests/daemon_flow.rs`, and the shell tests through `headless.sh`.
- After the merge, by the owner: Stop from the overlay while a region is being picked,
  and "Transcribe again" with a question asked while the notes are being written.

## Open questions

None.
