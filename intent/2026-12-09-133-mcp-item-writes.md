---
status: approved
issue: 133
author: olafkfreund
---

# Intent: agents can file action items and fix speakers, behind a switch

## Problem

After a meeting, the action items stay inside the app. The user wants
them in their trackers: GitHub or Linear issues, Obsidian tasks. They
already ask a coding agent (Claude Code, Codex) to do such work.

The agents can read meetings through MCP (`meetings_list`, `meeting_items`
and the rest, `src/mcp/mod.rs`), but they cannot write anything back:
- they cannot mark an item done, set its owner or due date, or record
  that it was filed and where;
- they cannot add an item that the extraction missed;
- they cannot fix a speaker's name, which the owner can do in the app
  (`speakers.rename`).

So an agent can file an issue from an item, but the app never learns it
was filed. Doing it twice is easy, and "open" items keep showing in
**Last time** and the brief (#130).

The daemon already has the owner commands: `items.update`
(`session.rs:8927`, `items::ItemPatch`) and `speakers.rename`. Agents and
MCP are kept to a read-only allowlist. The one exception is recording,
which sits behind the owner-only setting `mcp_allow_record`.

## Proposed outcome

- **A write switch:** an owner-only setting `mcp_allow_write`, off by
  default, with a Nix option `settings.mcpAllowWrite`. Agents and MCP
  cannot change it, as with `mcp_allow_record`.
- **With the switch on, three MCP tools:**
  - **`items_update`:** set an item's status (open or done), owner, due
    date and text, and a **filed** link (for example the URL of the GitHub
    issue made from it).
  - **`items_create`:** add an item (action, decision or question) to a
    meeting.
  - **`speakers_rename`:** rename a speaker in a meeting, as the owner can.
- **The app shows what agents did:**
  - a filed item shows its link in the Library and in the export;
  - changes reach the open overlay and Library live, as the owner's own
    edits do.
- **Nothing runs on its own:** the user asks their agent to file the items.
  There is no hook and no automatic filing.

## Affected users and systems

- Daemon: the settings, the MCP allowlist and gate, `items.update` and a
  new create command, `speakers.rename`; the database, for the filed link
  on an item.
- MCP server (`src/mcp/mod.rs`): three new tools, and the agent skill
  (`skills/meetingai/SKILL.md`), which teaches the filing flow.
- Shell: the filed link on an item; Settings shows the switch.
- Nix: `settings.mcpAllowWrite` in `nix/hm-module.nix`, the docs and the
  `hm-settings-file` check.
- p620 only. nixos_config gets the lock bump, plus the option if the owner
  wants it on.

## Constraints

- **Off by default.** With the switch off, every write is refused with a
  message that names the setting.
- **Privacy and interviews:**
  - local-only interviews can never be written by agents, whatever the
    switch says;
  - interviews keep the no-assessment rule: an item's text from an agent
    passes the same verdict guard as other interviewer text.
- **Integrity:** an item from an agent belongs to an existing, finished or
  recording meeting. Text and owner keep the existing limits. A filed link
  must be `https://` or an `obsidian://` link, and is shown as a link,
  never run.
- **Agents never change settings** beyond today's `MCP_SETTINGS`, and
  never delete.
- Public repo: no meeting content in tests, docs or commits.

## Open questions

Settled with the owner (2026-12-09):

1. **How items leave the app:** MCP write tools only. No post-meeting hook
   command.
2. **Which writes:** `items_update`, `items_create` and `speakers_rename`.
3. **The switch:** the setting `mcp_allow_write`, off by default and
   owner-only, with a Nix option.
