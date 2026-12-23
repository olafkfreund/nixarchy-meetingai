---
status: approved
issue: 213
intent: intent/2026-12-23-213-interview-rules-and-answers.md
---

# Spec: interview rules hold in every interview, and questions and answers are not lost

Code was read on `9b03267` (main with issue 207). Everything here comes from reading; the plan
starts each step with a failing test. Issues 208 and 209 are merged first.

## Design

### S1. One answer to "is this an interview?" (O1, O2)

The notes check two things: the meeting was recorded in Interviewer mode, or it has a
candidate. `meetings_ask` (`src/daemon/session/library.rs`) and `agent_write_gate`
(`src/daemon/session/notes.rs`) check only the candidate. The chat uses `guarded`
(`src/daemon/session/config.rs`): the mode in the settings now, or the candidate of the session.
It does not look at the mode a reopened meeting was recorded in.

- New in `src/db/repos/candidates.rs`, beside `for_meeting`: `is_interview(c, meeting)`, true
  for either.
- `meetings_ask` uses it. The existing rule text and the existing check of the answer (the
  "verdict guard": one retry, then the answer is withheld) then apply.
- `agent_write_gate` uses it. For the running meeting it also uses `guarded`, in place of the
  candidate alone, so switching to Interviewer mode during a recording counts.
- New in `config.rs`, beside `guarded`: `answers_guarded`. It is true when `guarded` is, when the
  open meeting is an interview, or when the open chat belongs to a meeting recorded in
  Interviewer mode. Answers, suggestions and chat titles (`src/daemon/session/chat.rs`) use it.
- A question about a line of another meeting is refused when that meeting is an interview
  ("Open that interview…"). That check in `begin_send` uses `is_interview` too.
- `guarded` itself does not change: screenshots and call detection use it for consent.
- What the candidate said may still be quoted: `candidates::said` reads the meeting's lines and
  needs no candidate.

### S2. An agent's speaker name is checked (O2)

`speakers_rename` (`notes.rs`) calls the gate without any text. It will pass the name. The
gate already runs before other checks, only for agents, and gives the usual refusal.

### S3. Unused questions are replaced all at once or not at all (O3)

`questions_generate` (`src/daemon/session/interview.rs`) deletes the old questions as soon as
one reply entry has a real quote, and only then applies the other rules. New order:

1. Choose the usable entries from the first 12, with the same three rules as today: some text,
   a real quote, no judging words.
2. None left: change nothing.
3. Otherwise delete and insert in one database transaction: either everything is saved or
   nothing changes.

The reply (`questions`, `dropped`) and the event stay the same.

### S4. An automatic answer does not start over a running one (O4)

`answer_pending_question` (`src/daemon/session/chat.rs`) checks that nothing is running, lets
go of the lock to search the project folder, and then calls `begin_send`, which stops whatever
runs. `begin_send` will check again under its own lock: an automatic question that finds an
answer running returns `Ok(None)` and changes nothing. The only automatic caller ignores that value.

### S5. The lookup text goes where the tools are (O5)

`begin_send` adds the sentence "You have read-only research tools…" for every provider. It moves
to `src/ai/chat/cli.rs`, to the branch that starts Claude Code and gives it the tools. Each
provider in the fallback order builds its own prompt there, so fallback is right too.
One small function in `cli.rs` decides: it takes the provider's id and whether the tools are on,
and gives the sentence only for Claude Code (`claude-sub`). `prompts_preview`
(`src/daemon/session/settings.rs`) asks the same function about the first provider.

### S6. Small pictures keep their size (O6)

`encode_image` (`src/core/context.rs`) always calls `thumbnail(1920, 1920)`. In image 0.25.10
that also enlarges: a 3x1 picture becomes 1920x640. It will be called only when the width or
height is over 1920. The conversion to PNG stays.

## Alternatives rejected

- **Create a candidate automatically in Interviewer mode:** adds a record about a person that
  nobody asked for.
- **Make `guarded` itself look at the meeting:** it also decides about consent for screenshots
  and calls, which must not change here.
- **Change the notes code to the new helper too:** it is already right; more to review for no effect.
- **Put the old questions back after a failed insert:** a transaction does this without extra code.
- **Hold the lock while the project folder is searched:** blocks everything else meanwhile.
- **Keep the late automatic question for later:** needs new rules about when it is too old.
- **Remove the lookup text per provider in `run_chain`:** that code would have to know which
  provider has tools; the Claude branch already does.

## Risks

- Answers that use an Interviewer-mode meeting, also in the chat of a reopened one, are shown
  only when complete, and words such as "hire" can cost a retry or a withheld answer. Linked
  interviews already work this way.
- The saved mode of a meeting does not change when the user switches mode during a recording.
  After such a recording the saved mode decides, for the notes as well as here.
- An agent cannot give a speaker a name that contains a listed word, such as "Hire", in an
  interview. The owner can.
- The preview shows the first provider's prompt. If another one answers, its prompt differs.
- `meetings::mode` gives the default mode when the row cannot be read. The notes have the same
  limit.
- 208 changes `begin_send` and `cli.rs`, and 209 changes `library.rs` and `notes.rs`. This work
  therefore starts only when both are on `main`.

## Verification

Each test must fail before its fix.

- O1: ask over an Interviewer-mode meeting without a candidate: withheld, and the rule is in the
  request. The same meeting in Interview mode is answered normally. The chat about such a meeting,
  reopened in General mode, withholds an assessment too.
- O2: an agent's item with an assessment in such a meeting, and the name "Guest 3/10" in a linked
  interview, are refused. So is an item in a running General meeting after a switch to
  Interviewer mode. An ordinary name, and any name from the owner, are accepted.
- O3: three unusable replies keep the old question; a good reply replaces it; a save that fails
  on the second question changes nothing.
- O4: an automatic `begin_send` while an answer runs returns `Ok(None)` and the answer goes on.
- O5: the request to another provider and its preview do not have the text; a unit test of the
  shared function shows that only Claude Code gets it, and only with the tools on. The preview
  with Claude Code is also checked by hand after the merge, because tests cannot use the real CLI.
- O6: 3x1 stays 3x1; 2000x1000 becomes 1920x960.
- All: the full test suite, clippy and fmt. After the merge, the owner tries it.
