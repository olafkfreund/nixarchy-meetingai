---
status: approved
issue: 208
intent: intent/2026-12-23-208-answers-end-whole.md
---

# Spec: answers end, arrive whole, and see the picture they were asked about

Code was read on `b92d0f9`. Everything here comes from reading; the plan starts each step
with a failing test. The proposed answers to the intent's five questions are accepted.

## Design

### S1. A picture goes only to a provider that can read it (O1)

Today `begin_send` (`src/daemon/session/chat.rs`) checks only attached pictures and only the
first provider. A screenshot is added later, without a check.

- **What counts as the question's picture:** the screenshot just taken, the waiting
  screenshot, and pictures attached to this question. An automatic answer has none. A
  question from an agent never carries a picture, so nothing changes for it.
- **The chosen provider is first in line and reads only text:** the question is refused. The
  message says that this provider cannot read images, and to choose another one or ask
  without a picture (remove the waiting screenshot, or turn off "use image on send").
- **Otherwise:** text-only providers are taken out of the fallback order for this question.
  This also covers a chosen provider that is not installed or not signed in, whose place
  a fallback already takes today. If nobody is left, the question is refused in the same way.
- **Pictures from earlier questions** stay in the chat's sources (`g.sources`) and go along
  with later questions, as today, also when an agent attached them. They never cause a
  refusal: where a new picture would, the earlier ones are left out of the request and of the
  list of sources in the prompt, and the full order is kept. Otherwise they count as pictures,
  so text-only fallbacks are skipped. The same holds for automatic answers.
- Questions without a picture, notes, titles and suggestions keep the full order. Local-only
  is applied before this step, which only removes providers.

**A refusal changes nothing in the daemon.** Today `chat_send` adds the attached files to the
sources, takes the waiting screenshot and adds it to the meeting before `begin_send` can
refuse. All three move into `begin_send`, under its one lock, in this order: all checks,
including the size limits for attached files; stop the running answer; store the question;
then add the files, take the waiting screenshot and add its row. The project excerpts are
chosen before that, so their size limit (`project_block`) must count the new files too. So
after any refusal:

- the daemon goes on with the running answer, because it is stopped only once the new question
  has passed every check, as today (for what the app shows, see "Accepted limits");
- attached files are not in the sources, so the next question is free of them. Retry in the
  app sends the same files again;
- the waiting screenshot still waits, and the meeting has no new row, however often the user
  tries again;
- a screenshot taken for the refused question itself is thrown away. The next try takes a new
  one. It does not become a waiting screenshot, because then it would also go with a later
  question that should have no picture.

This also covers the other refusals in `begin_send`, such as an open dictation. Recipes and
catch-up use the same path and follow the same rules.

### S2. No picture, no picture question (O2)

When a question is only a screenshot, `chat_send` replaces the empty text with "Describe what
this screenshot shows". If taking it fails, that text is sent anyway. Now:

- a failed capture ends such a question with the capture's own error, shown once;
- a capture dropped because recording was paused or resumed meanwhile ends it with that reason;
- if the waiting screenshot was removed in the meantime, `begin_send` refuses and says so.

A question with its own text still goes out without the picture, with the error shown, as today.

### S3. A cut-off answer is an error, with its text kept (O3)

The provider code (`src/ai/chat/engine.rs`) reads the reason the provider gives for stopping:
`finish_reason: "length"` from OpenAI-style providers, and `stop_reason: "max_tokens"` or
`"model_context_window_exceeded"` from Anthropic. It does so for streamed and for whole
replies. It first passes on the text it has, then ends with a new error, `ChatError::CutOff`:
"the answer was cut off at the provider's length limit". That error is not in `moves_on`, so
no other provider is asked. The Anthropic limit goes from 4096 to 8192.

| Who asked | What happens with a cut-off answer |
| --- | --- |
| Chat, and automatic answers shown while they are written | The text stays. The mark below is added. |
| Interview answers that are checked first | Only the error. The unchecked text is not shown. |
| Final notes | Status "failed" with the reason, and retry. Earlier notes stay. |
| Notes written during the meeting | The piece is not saved. The next try comes after 5 minutes at the earliest. |
| Titles and suggestions | Dropped without a message, as after any failure. The old title stays. |
| Questions across meetings, and written interview questions | The error instead of an answer. |
| The provider's connection test | Passes, as today: a cut reply proves that the connection works. |

**Two callers need a change for this.** The connection test (`providers.test` in
`src/daemon/session/settings.rs`) treats every error as a failed test, so it must accept
`CutOff`. During a meeting, `spawn_chunk` (`src/daemon/session/live.rs`) runs after every
finished line, and an unsaved piece stays due. Without a pause, the same piece would be sent
again and again, each time up to the length limit. So after a cut-off piece it waits
`CHUNK_SECONDS` (5 minutes), the normal time between two pieces. Errors arrive there as
text, so it compares the text, as `recap.rs` does for `guard::WITHHELD`. Other failures are
tried again as today, and the final notes do not wait.

**The mark in the chat** uses what exists. `ChatSession::fail` already adds "[Answer stopped
before completion: reason]" to the saved text, and the existing `answer.error` event shows the
reason under the text. One wording changes in `finish_turn`: when text is already shown, the
event says "The answer is incomplete: reason" instead of "Couldn't get an answer: reason".
No field, event or column is added.

### S4. OpenCode clean-up always runs, in the background (O4)

`turn` (`src/ai/chat/opencode.rs`) cancels and deletes the session in code after the answer.
When the caller drops the answer, that code never runs.

- As soon as the session has an id, a small guard holds it. When the guard goes away, for any
  reason, it starts one background task that sends the cancel and then the delete. The
  existing code after the answer is removed, so there is one path and each is sent once.
- Each of the two requests gives up after 5 seconds. The delete is sent even if the
  cancel fails. Nobody waits for them, so a finished answer is not held up either.
- All callers go through `turn`, so none of them changes. `ask_once`
  (`src/daemon/session/library.rs`) only gets a corrected comment.

**When the next answer starts at once,** it runs beside the clean-up of the old one. This is
safe: each answer has its own session, the clean-up names only the old id, and an answer
already ignores events that name another session. The one exception is an error that names no
session: it ends every running answer (`step`), and that stays, because it means the server
itself has a problem. In the program code of OpenCode 1.18.31 only a skill or plugin that
fails to load sends such an error; errors from a session, its cancel included, name the
session. So no extra rule is needed. For a moment both answers can use quota.

**At shutdown** the clean-up is not waited for. The app stops its private OpenCode server
anyway (`opencode::shutdown`), which ends all answers and removes the folder with the meeting
text. The guard starts a task only if the runtime still exists, so it cannot crash the exit.

### S5. A silent command ends (O5)

`run` (`src/ai/chat/cli.rs`) waits for the next line of output without a limit. It gets one,
counted again from each line, whatever the line says. Time spent showing text does not count.

| Command | Silence limit | Why |
| --- | --- | --- |
| Claude | 120 s | It prints while it works. |
| Codex | 300 s | It sends the whole answer at once. |
| Antigravity | 300 s | It stops itself after 120 s; its own message should come first. |

- After the limit the command and its helpers are killed, and the answer ends with
  "`claude` sent nothing for 120 s". This is a `ChatError::Cli`, so the existing rule applies:
  no text shown yet means the next provider is tried; otherwise the text stays with the mark
  from S3. The chat is then free, so automatic answers run again.
- After the kill, `run` also waits for the command's error output. That wait gets 1 second,
  because a helper that escaped the kill could hold it open for ever.
- Shorter limits stay in force: 90 seconds in total for Claude with research tools, and those
  of notes, titles and suggestions. OpenCode keeps its 300 seconds, counted from the moment
  the question has been sent to its server.

## Alternatives rejected

- **S1, let any provider that reads images take over:** the picture could go to a service the
  user did not choose.
- **S1, answer without the picture and say so:** rejected in the intent; the answer may miss
  the point.
- **S1, check in `chat_send` before the screenshot is taken:** saves a useless capture, but
  needs the same check twice, because settings can change in between.
- **S1, let earlier pictures cause a refusal too:** one picture would block every later question
  and automatic answer, because the app has no way to remove it from the chat.
- **S3, return the text with a "cut" flag:** every caller would have to look at it, and one
  that forgets saves cut text as finished. An error is safe by default.
- **S3, a new event or column for the mark:** not needed, and the intent forbids it.
- **S4, keep waiting after a normal answer and use the guard only for a dropped one:** two paths,
  and a server that hangs would hold back a finished answer.
- **S4, let every caller cancel and wait:** six callers to change, and stop would block.
- **S5, a limit on total time:** cuts long answers that keep arriving.
- **S5, 120 seconds for all:** would stop healthy Codex answers.

## Accepted limits

- A refusal can come only after the capture delay the user has set (0 seconds by default).
- After a refusal the app shows the refusal in place of the running answer, as for every
  refusal today. The text so far stays in the transcript, the rest is only in the saved chat,
  and automatic answers wait until that answer ends. Bringing it back would mean fetching the
  text missed meanwhile and finding a second place for the message.
- A text-only provider does not see pictures from earlier questions, and the app does not say
  so. With a provider that reads images, such a picture means fewer fallbacks for the rest of
  the chat.
- If the database cannot store a question that passed all checks, the running answer has
  already stopped, as today. The screenshot still waits.
- An agent whose question is cut off gets the error, not the partial text, as with other
  errors. The text is in the chat.
- Source links are not kept for a cut-off answer, as for any answer that ends in an error.
- If a stop falls in the moment the session is being created, its id is not known yet. An
  empty session, without meeting text, then stays until the server stops.
- A stuck command still blocks automatic answers until its limit is reached.
- The points in the intent's question 5 are left out.

## Risks

- **S1:** with "use image on send" on and a text-only provider, every typed question is
  refused until one of the two changes. With a picture, fewer fallbacks are left.
- **S3:** notes longer than 8192 tokens fail on every retry. Old Anthropic models may refuse
  the higher limit. A server that wrongly reports "length" gives the mark on a whole answer.
- **S4** is the heavy part, because it runs beside the next answer. That a cancelled answer
  really stops using quota depends on OpenCode; the tests use a fake server. If another
  OpenCode version answers a cancel or delete with an error that names no session, the next
  answer ends with that error, or moves to the next provider if it has shown no text yet.
- **S5:** the limits are estimates. A healthy command that is silent for longer is stopped,
  and the question can go to the next provider. The privacy check still runs before each try.
- All of this is the same on every host. The protocol, schema and dependencies stay the same.

## Verification

Each new behaviour gets a test that fails on today's code. Tests are in
`src/daemon/session/command_tests.rs` unless another file is named.

- **O1:** `chat_capture`, `local_custom` and `fallback_server`, with the custom provider set to
  text-only. A question with a fresh screenshot and one with a waiting screenshot are refused,
  twice each: no request, the screenshot still waits, no meeting row, and an answer that was
  running goes on. After switching to a provider that reads images, the waiting one is sent and
  gives one row. The fallback order is tested as a list: Claude, Antigravity, OpenCode, Codex
  becomes Claude, Codex; with Antigravity chosen and first it is refused. An attached picture
  is refused and is not in the sources; a plain question to the same provider is then answered.
  With a picture from an earlier question in the sources, a plain question and an automatic one
  are answered by the text-only provider, and the request does not mention the picture. Checks
  that must keep passing: the existing agent tests, and the one in which an earlier picture
  goes along to a provider that reads images.
- **O2:** `chat_capture` returns an error. An empty question with `screenshot: true` gives that
  error, no request and no chat row. The same with text is still sent. A capture that changes
  `pause_gen` while it runs ends the empty question with that reason. `begin_send`, called
  directly for a screenshot-only question with no screenshot waiting, refuses.
- **O3:** in `engine.rs`, a local server ends a streamed and a whole reply with each length
  reason: the text arrives, then `CutOff`. "stop" and "end_turn" still succeed. In the daemon,
  `fallback_server` gets a way to send its body as given: the saved chat text ends with the
  mark, the event says "incomplete", the second provider gets no request, final notes are
  "failed" with earlier notes kept, and a checked interview answer shows no partial text. With
  `fallback_rolling_meeting`, a cut-off piece is not saved, several calls of `spawn_chunk`
  make one request, and once the 5 minutes are over the next call makes a second one.
  `providers.test` against a server that replies with `finish_reason: "length"` gives
  `ok: true`; this passes today and must keep passing. The existing test for the
  Anthropic request expects 8192.
- **O4:** in `opencode.rs`, with `fake_server("STALL")`: drop a running answer as
  `dropping_the_future_kills_the_group` does, and see one cancel and one delete for its session.
  The fake server then numbers its sessions, so that a second answer started at once is seen
  to run on untouched. A finished answer returns at once when the server never replies to the
  cancel, and the delete still follows. The existing clean-up test waits briefly for the two
  requests, because they now come after the answer.
- **O5:** in `cli.rs`, `run` with `sh` and a limit of 300 ms: a silent script ends with "sent
  nothing" and an error for which `moves_on` is true. A script that prints a line every 100 ms
  for longer than its limit succeeds. A helper that escaped the kill and holds the error output
  open does not delay the end by more than about a second.
- **All:** the full suite, clippy, fmt and `smoke.sh`. After the merge, the owner sends a
  screenshot with a text-only provider chosen, and stops an OpenCode answer.
