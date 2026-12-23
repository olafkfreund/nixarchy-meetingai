---
status: approved
issue: 208
author: olafkfreund
---

# Intent: answers end, arrive whole, and see the picture they were asked about

## Problem

A code review found four ways in which an answer hangs, is cut off or misses its picture,
mostly without telling the user. All were read in the code at `a4de27e`; none has been
reproduced yet. One change is heavy work: the clean-up after a stopped OpenCode answer can
run at the same time as the next answer.

**The picture is lost**

- A question with a picture can go to a provider (the AI service that answers) that only
  reads text. The picture is dropped without a word, and the model can invent a description.
  This happens when the chosen provider is text-only and the picture is a screenshot. It
  also happens when Claude fails and Antigravity or OpenCode takes over.
- When a screenshot is sent without any text and taking it fails, the user sees an error,
  but the model is still asked to describe a screenshot that does not exist.

**The answer is cut off**

- With an Anthropic API key, the app asks for at most 4096 tokens (pieces of words) per
  answer. A longer answer, or long meeting notes, stops there and is saved as if finished.
  Other API providers can stop at their own limit in the same way. The provider reports
  this, but the app ignores it. The Claude subscription does not use this path.

**The answer hangs or keeps running**

- If the Claude or Codex command starts and then goes silent, a normal chat answer waits
  until the user presses stop or asks something else. No other provider is tried. During a
  recording, automatic answers stop meanwhile, without a message.
- With OpenCode, an answer that is stopped, replaced or out of time is not cancelled on the
  OpenCode server. It can go on in the background and use quota. The meeting text sent with
  it stays in the server's private temporary folder until that server stops, normally after
  10 idle minutes.

## Proposed outcome

- **O1.** A question with a picture is answered only by a provider marked as able to read images. If the chosen provider is not, the question is refused with a clear message before anything is sent, and a waiting screenshot is kept.
- **O2.** When a screenshot is sent without text and no picture could be taken, no question is sent, and the user sees why.
- **O3.** When a provider reports that it reached its length limit, the chat keeps the text so far and marks it as stopped early. Cut-off meeting notes are never saved as finished.
- **O4.** When an OpenCode answer is stopped, replaced or out of time, the app also cancels it on the OpenCode server and deletes its session there, whichever part of the app asked.
- **O5.** When the Claude or Codex command stays silent for too long, the answer ends with a clear message. If no text was shown yet, the next provider is tried. Automatic answers can then run again.

## Affected users and systems

Everyone who uses chat, automatic answers or meeting notes, on every host. O3 concerns API
providers, O4 OpenCode, and O5 the Claude and Codex commands. The code is in the daemon's
chat part (`src/daemon/session/chat.rs`) and the provider code (`src/ai/chat/engine.rs`,
`src/ai/chat/cli.rs`, `src/ai/chat/opencode.rs`).

## Constraints

- A question without a picture still works with a text-only provider.
- Questions from agents never carry the user's pictures, and are not refused because of them.
- The app never replaces a text-only chosen provider with another one just to get a picture read. Only the existing fallback order is used, with text-only providers skipped. So a question with a picture has fewer fallbacks and can end in an error where today it gets an answer without the picture.
- A refused question uses up no waiting screenshot and adds none to the meeting, also when the user tries again.
- The silence limit counts from the last output, not from the start, so a long answer that keeps arriving is not cut.
- Reaching the length limit does not send the question to another provider.
- Cancelling on the OpenCode server never blocks the user and gives up after a short time.
- Local-only never becomes weaker. No change to the socket protocol or the database schema, and no new dependency.
- Each fix starts with a test that fails on today's code. No artificial load on p620.

## Open questions

1. **What happens to a screenshot question when the chosen provider is text-only?**
   Proposed: refuse it, and say in the message to choose another provider or send no picture.
   With "use image on send" on (it is off by default), every typed question is then refused
   until the user changes one of the two. The alternative is to answer without the picture
   and say so; that keeps the chat going, but the answer may miss the point.
2. **Raise the Anthropic limit of 4096 tokens?** Proposed: yes, to 8192. Otherwise notes that
   are too long fail on every retry once O3 is in place. Very old Anthropic models may refuse
   the higher number. Much higher makes little sense now, because a notes request normally
   has to finish within 120 seconds.
3. **Should cut-off notes fail, or be saved with a warning?** Proposed: fail, with the reason
   and the option to retry, because the missing end can hold decisions and action items.
   Titles, suggestions and questions across meetings then also give an error instead of cut
   text. Interview answers that are checked before they are shown give only the error.
4. **How long may a command be silent?** Proposed: 120 seconds for Claude and 300 seconds for
   Codex, which sends its whole answer at once and can be silent while it works. These are
   estimates, not measurements. A healthy answer that is silent for longer would be stopped.
5. **Leave these out?** Proposed: yes, as separate tasks if they turn out to matter:
   - Image support is known per provider, not per model. A text-only model in Ollama can
     still lose a picture.
   - A command that keeps printing status lines but never answers is not caught.
   - Automatic questions that wait more than 20 seconds behind another answer are still
     dropped without a message.
   - Custom providers set to plain-text replies cannot report that they were cut off.
