---
status: approved
issue: 218
author: olafkfreund
---

# Intent: an agent cannot switch Interviewer mode off

## Problem

In Interviewer mode the app holds back scores and hiring advice and asks for the candidate's consent
before it takes screenshots. An agent connected through MCP may change the meeting mode. When no
candidate is linked and the meeting was started in another mode, the mode alone carries these rules, so
an agent can switch them off. Found by reading the code.

## Proposed outcome

- **O1.** An agent cannot change the mode away from Interviewer, and is told that only the user can.
- **O2.** An agent can still change the mode in every other case, and the user can always change it.

## Affected users and systems

People who interview with an agent connected. The daemon's rules for requests that come from MCP.

## Constraints

No change to what the user can do in the app. The rule belongs in the daemon, not only in the MCP server.

## Open questions

None.
