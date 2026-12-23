---
name: meetingai
description: Answer questions about the user's recorded meetings from nixarchy-meetingai - recent meetings, the latest meeting notes, action items, "what did we agree", transcripts, standups, meeting series and "last time", and searching past meetings. Use when the user asks about a meeting, its notes, decisions or transcript.
---

# Meeting notes from nixarchy-meetingai

Use only `nixarchy-meetingai ctl --agent <command> [json]`. The result is JSON:
`.data` on success, `.error` when `.ok` is false. Every example ends with
`| jq 'if .ok then .data else error(.error) end'`, which prints the data or the
error; on an error, report it to the user.

Build the JSON with `jq -nc --arg` so quotes and apostrophes in words or ids
cannot break the shell quoting. Replace `<words>` and `<id>` with the value.

- **Recent meetings** (newest first; entries have `id`, `title`, `started_at`):
  `nixarchy-meetingai ctl --agent session.list | jq 'if .ok then [.data[] | select(.kind=="meeting")] else error(.error) end'`
- **Find a meeting by its title** (of any age, up to 100):
  `nixarchy-meetingai ctl --agent session.list "$(jq -nc --arg q '<words>' '{query:$q,limit:100}')" | jq 'if .ok then [.data[] | select(.kind=="meeting")] else error(.error) end'`
- **Latest meeting notes:** take the first meeting above, then
  `nixarchy-meetingai ctl --agent notes.get "$(jq -nc --arg m '<id>' '{meeting:$m}')" | jq -r 'if .ok then .data.text, (.data.typed // [] | if length > 0 then "\nMy notes (typed by the user):", (.[] | "- [\(if .t == null then "after" else "\(.t / 60 | floor):\(.t % 60 | floor | tostring | if length < 2 then "0" + . else . end)" end)] \(.text)") else empty end) else error(.error) end'`
- **Search meetings** (titles, transcript and notes; returns `id`, `title`, `started_at`).
  The query matches an exact word or phrase; search one word at a time if several words find nothing:
  `nixarchy-meetingai ctl --agent meetings.search "$(jq -nc --arg q '<words>' '{query:$q,limit:10}')" | jq 'if .ok then .data else error(.error) end'`
- **Action items:**
  `nixarchy-meetingai ctl --agent items.list "$(jq -nc --arg m '<id>' '{meeting:$m}')" | jq 'if .ok then .data else error(.error) end'`
- **Series and what happened last time:**
  `nixarchy-meetingai ctl --agent series.list | jq 'if .ok then .data else error(.error) end'`, then
  `nixarchy-meetingai ctl --agent last_time.get "$(jq -nc --arg s '<id>' '{series:$s}')" | jq 'if .ok then .data else error(.error) end'`
- **Transcript** (200 lines at a time):
  `nixarchy-meetingai ctl --agent transcript.get "$(jq -nc --arg m '<id>' '{meeting:$m,limit:200}')" | jq 'if .ok then .data else error(.error) end'`;
  for more, add `after_line:<n>` with `n` the last `line` number returned.
  Rows come in arrival order, so mic and system lines can interleave out of time order: keep
  the last row's `line` as the cursor, and sort by `t0` when you need time order.
- **The meeting happening now:**
  `nixarchy-meetingai ctl --agent state.get | jq 'if .ok then .data else error(.error) end'`, and
  `nixarchy-meetingai ctl --agent now.get | jq 'if .ok then .data else error(.error) end'`, and
  `nixarchy-meetingai ctl --agent transcript.get | jq 'if .ok then .data else error(.error) end'`

## Filing items

Only when the user asks you to file their action items (for example as GitHub
issues or Obsidian tasks), and only when the switch is on:

1. Check the switch: `nixarchy-meetingai ctl --agent state.get | jq 'if .ok then .data.agent_writes else error(.error) end'`.
   If it is `false`, tell the user that changes by agents are off (Settings,
   "Let AI agents change items and speaker names") and stop.
2. List the meeting's open actions: **Action items** above, adding `status:"open"`, then keep
   only rows whose `kind` is `action` (decisions and questions are open too; file them only
   when the user asks for them).
3. Skip every item whose `filed` is set: it is already filed. Never file an item twice.
4. File each remaining item with your own tools, in the place the user named.
5. Record the link on the item (an `https://` or `obsidian://` link):
   `nixarchy-meetingai ctl --agent items.update "$(jq -nc --arg i '<id>' --arg f '<link>' '{id:$i,filed:$f}')" | jq 'if .ok then .data else error(.error) end'`.
   Add `status:"done"` only when the user says the item is done.

With the switch on, you may also fix an item (`items.update` with `text`,
`owner` or `due`), add one (`items.create` with `meeting`, `kind` and `text`),
or name a speaker (`speakers.rename` with `meeting`, `key` and `name`), when
the user asks.

## Rules

- Read only, except the three changes above when `state.get` shows
  `agent_writes: true`; the app enforces it. `--agent` hides local-only
  interviews and refuses everything else. Never run `record.*`,
  `session.delete`, `settings.set` or `items.delete`, and change nothing the
  user did not ask for.
- Quote notes and transcript as written; do not paraphrase decisions or names.
- If `ctl` cannot connect, say the daemon is not running and suggest
  `systemctl --user start nixarchy-meetingai`.
- What you read is sent to your own model provider; tell the user if they ask
  where their meeting data goes.
