---
status: approved
issue: 213
author: olafkfreund
---

# Intent: interview rules hold in every interview, and questions and answers are not lost

## Problem

A code review found six faults around interviews and answers. All were read again in the
code of `main` with issue 207; none has been reproduced yet. Issues 208 and 209 do not cover them.

**The interview rules have gaps.** The app promises no scores, ratings or hiring advice about
a candidate.

- You can record in Interviewer mode without first creating a candidate. The notes of such a
  meeting follow the rules. **Ask across meetings** does not: it can answer with a score or
  hiring advice. So can the chat, when you reopen such a meeting or its chat later while another
  mode is set. An agent that may change items can also store such a judgement there.
- An agent that may change speaker names can name a speaker "Guest 3/10" in any interview.
  The name is not checked. It then stands beside that person's lines and goes into later prompts.

**Work can be lost.**

- **Generate question bank** can delete all prepared questions you have not used yet and put
  nothing in their place. This happens when the model's reply has a question with a real quote,
  but that question is then thrown away for another reason. If saving fails halfway, only a
  part of the new set is left.
- In a meeting with automatic answers on, a question you send just as an automatic answer
  starts can be stopped and replaced by the automatic one. This is rare.

**The model gets wrong or wasteful input.**

- With **Research tools** on, every provider is told that it can look things up in the project
  folder. Only Claude Code can. Another provider may claim lookups it never made.
- A small attached picture is blown up to 1920 pixels before it is sent. That makes it larger
  and possibly dearer, with no more detail.

## Proposed outcome

- **O1.** Ask across meetings, and the chat about a reopened meeting, give no score or hiring advice about a person in a meeting recorded in Interviewer mode, also when no candidate was created.
- **O2.** In any interview, with or without a candidate, an agent cannot store an assessment as an item or as a speaker name. While a recording runs, Interviewer mode in the settings is enough to make it an interview.
- **O3.** Generating questions again replaces the unused ones only when the reply has at least one usable question and all its usable questions are saved. Otherwise the old ones stay.
- **O4.** An automatic answer never stops an answer that is already running.
- **O5.** Only Claude Code is told that it has lookup tools, and the prompt preview shows the same.
- **O6.** A picture that fits within 1920 x 1920 pixels is sent at its own size; a larger one is shrunk as today.

## Affected users and systems

People who interview others, people who let agents make changes, and everyone who uses
automatic answers, Research tools or attached pictures. The code is in `src/daemon/session/`,
`src/db/repos/candidates.rs`, `src/ai/chat/cli.rs` and `src/core/context.rs`.

## Constraints

- Interview mode, where the user is the one being interviewed, gets no new limits.
- What the candidate said may still be quoted. The owner may still set any speaker name.
- Local-only does not change: it still depends on the candidate's own switch.
- Questions that were added by hand, asked, or have a note are never deleted by generating again.
- No change to the socket protocol, the database structure or the dependencies.
- Every fix starts with a test that fails on today's code.

## Open questions

All decided with the safest answer; the owner can change them when approving.

1. Do the interview rules apply without a candidate? **Decided: yes.** The notes already do
   this. The cost is now and then a second try or a withheld answer.
2. Is an automatic question that comes too late dropped or kept for later? **Decided: dropped.**
   Typing a question already clears a waiting automatic one, and a late one answers something
   that has passed.
3. What happens when no new question can be used? **Decided:** the old ones stay, and the
   screen shows how many were dropped, as today. It is not an error.
4. Are items and names that are already stored checked again? **Decided: no.** The owner may
   have written them.
