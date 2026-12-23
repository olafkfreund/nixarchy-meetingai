---
status: approved
issue: 226
author: olafkfreund
---

# Intent: no assessment by an agent after an interview either

## Problem

An agent that may change items must not write an assessment of a candidate. When the user switches to
Interviewer mode during a recording and links no candidate, this rule ends with the recording: the
meeting keeps the mode it was started in. An agent may stop the recording itself and then write the
assessment. Found by reading the code; an existing test shows the behaviour.

## Proposed outcome

- **O1.** While Interviewer mode is on, an agent cannot write an assessment into any meeting.
- **O2.** Other texts from an agent, and everything the user writes, are saved as before.

## Affected users and systems

People who interview with an agent connected that may change items and speaker names.

## Constraints

No change to stored meetings, their notes or their series.

## Open questions

None.
