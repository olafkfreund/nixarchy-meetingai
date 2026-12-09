---
status: approved
issue: 133
intent: intent/2026-12-09-133-mcp-item-writes.md
---

# Spec: agents can file action items and fix speakers, behind a switch

## Design

### The switch `mcp_allow_write`

- **The setting:** a bool, default `false`, built exactly like
  `mcp_allow_record`:
  - `src/core/models/settings.rs`: the field, its default, the key
    `MCP_ALLOW_WRITE`, its `flag(…)` load and save, and the test fixture;
  - `src/daemon/nix_settings.rs`: valid as a bool, beside
    `mcp_allow_record`;
  - `nix/hm-module.nix`: `mcp_allow_write = mcpAllowWrite;` and the option
    `settings.mcpAllowWrite` (nullable bool, "Let AI agents change items
    and speaker names (default off)");
  - the flake's full example, the `nix-settings.json` fixture, and the
    README's generated options block.
- **Owner-only:**
  - `settings.set` of `mcp_allow_write` from an `agent` or `mcp` origin is
    refused, as for `mcp_allow_record`;
  - it is not added to `MCP_SETTINGS` (`src/mcp/mod.rs:36`);
  - in the app, Settings lists it with the label "Let AI agents change
    items and speaker names" (`Library.qml` `labelOverrides`).

- **Readable by agents:** `state.get`, which agents may already call,
  gains `agent_writes: bool`. The skill checks it before filing anything,
  since agents cannot call `settings.get`.
- **What the switch covers:** agents' direct edits only, through the three
  commands below. What the app does to items itself is unchanged, even when
  an agent starts it through commands agents already have (`record.stop`,
  `notes.regenerate`): extraction, the end-of-meeting merge and
  finalizing.

### Writes for agents (daemon)

Three commands are added to both the `agent` and the `mcp` allowlists in
`dispatch`:
- `items.update` (exists);
- `items.create` (new);
- `speakers.rename` (exists).

For those two origins, every one of them is gated, in this order:

1. **Switch:** with `mcp_allow_write` off, the command is refused with
   "Changes by agents are disabled (setting mcp_allow_write)".
2. **Meeting privacy:** the target meeting must be shareable. For an item,
   that is its meeting; for `items.create` and `speakers.rename`, the
   `meeting` argument, which is required for agents.
   - The rule is the one `meetings.ask` uses:
     `!local_only_ids.contains(m) && meeting_privacy(m) == Some(false)`.
   - Otherwise the command is refused with "This meeting is local-only".
3. **Fields:** agents may change only the fields listed below. Anything
   else in the request (`origin_item`, internal fields) is refused, not
   ignored.
4. **Interview guard:** if the meeting has a candidate, any text an agent
   writes (an item's text, owner or due) must pass
   `guard::assessment(text, said)`. Otherwise it is refused with
   `guard::WITHHELD`'s wording. `said` is that meeting's candidate lines
   (`candidates::said(c, meeting)`), not the live session's, so a quote is
   only allowed if the candidate said it in that meeting.

All four checks and the write happen under one daemon lock, so the switch
or the meeting's privacy cannot change between the check and the write.

The owner's path (no origin) is unchanged, apart from the new `filed`
field. Its rule applies to everyone. The text, owner and due limits below
apply to agents and to the new `items.create`, not to the owner's existing
`items.update`.

**`items.update`** (agents): `{id, status?, owner?, due?, text?, filed?}`.
- `status`: `open` or `done`.
- `text`: 1–500 characters.
- `owner` and `due`: up to 120 characters; empty clears them, as today.
- `filed`: see below.
- An unknown id gives "No such item." as today.

**`items.create`** (new, owner and agents):
`{meeting, kind, text, owner?, due?}`.
- `kind` is `action`, `decision` or `question`.
- `text`, `owner` and `due` follow the `items.update` limits.
- The meeting must exist. The item gets the meeting's series, and
  `source_line` and `origin_item` stay null.
- It is a final item, not a draft. A draft item is replaced by the
  meeting's next extraction pass, and an agent's item must not be.
- Reply: the new item, as `items.list` shows it.

**`speakers.rename`** (agents): `{meeting, key, name}`, with the existing
rules (key, 60-character name). `meeting` is required for agents, so an
agent never renames in whatever meeting happens to be open.

**After every write:** the event the owner's edit already sends
(`items.updated` with the meeting, or `speakers.renamed`), so the open
overlay and Library refresh live.

**The log:** `tracing::info!(event = "agent_write", cmd, origin)`. The
meeting and item ids may be logged; text, names and links never are.

### The filed link

- **Storage:** a new column `meeting_items.filed TEXT`, added by the
  existing column check in `src/db/mod.rs:150`, so older databases gain it
  on start. `ItemRecord` and `items.list` carry it.
- **`ItemPatch.filed`:** empty clears it. Otherwise the value is kept only
  when all of these hold:
  - it starts with `https://` or `obsidian://`;
  - it is at most 2,000 characters;
  - it has no whitespace or control characters.

  Anything else is refused with "The filed link must be an https:// or
  obsidian:// link." The same rule applies to the owner.
- **The end-of-meeting merge keeps filing intact** (`recap::reconcile`,
  `src/ai/recap.rs:218`):
  - a filed item is never the one deleted;
  - two items with different filed links are never merged;
  - a merge fills a blank link from the other item, as it already does for
    owner and due.
- **Shown:**
  - In the Library's item rows and the live items panel, a filed item gets
    a small **Filed ↗** button, with the link as its tooltip. It opens with
    `Qt.openUrlExternally`, so a browser opens `https` and Obsidian opens
    `obsidian`. Nothing runs it inside the app.
  - The Markdown export adds ` ([filed](link))` after the item.

### MCP tools (`src/mcp/mod.rs`)

Each tool calls the command above through the existing `request`. Its
description says it needs the user's switch.

- **`items_update`:** `{id, status?, owner?, due?, text?, filed?}`.
- **`items_create`:** `{meeting, kind, text, owner?, due?}`.
- **`speakers_rename`:** `{meeting, key, name}`.

Their annotations are `read_only_hint = false`, and `destructive_hint =
false`, since none of them deletes. `meeting_items`' text now shows each
item's id and its filed link, because an agent needs the id to update an
item: `[open] action (id …): text — filed: link`.

### The agent skill (`skills/meetingai/SKILL.md`)

A short "Filing items" section:
- check the switch with `settings.get`, and if it is off, tell the user it
  is off rather than trying;
- list the open items;
- file each in the user's tracker with the agent's own tools;
- then `items.update` with `filed` and, when the user says so,
  `status: done`;
- never file the same item twice: skip items whose `filed` is set.

## Alternatives rejected

- **A post-meeting hook command:** the owner chose tools only.
- **Writes without a switch:** the owner chose an owner-only setting, off
  by default.
- **Letting agents delete items or change any setting:** not asked for. A
  wrong item can be set to done instead.
- **Draft items for agents:** the next extraction pass would replace them.

## Risks

- **An agent with the switch on can change item text and owners** in every
  shareable meeting. The switch is off by default, the log records each
  write, and local-only interviews stay closed.
- **Agents already trigger app-side item changes** (`record.stop`,
  `notes.regenerate`). The switch does not change those. The merge rule
  above keeps filed items from being lost.
- **Prompt injection through meeting text** could ask an agent to write. The
  agent still needs the owner's switch, and the guard and field rules
  limit what it can write.
- **Migration:** one added nullable column, idempotent through the
  existing column check.
- **Hosts:** p620 only. The owner turns it on via Settings or
  `settings.mcpAllowWrite` in nixos_config.

## Verification

- **Rust tests:**
  - **The setting:** default off; it loads and saves; the Nix setting is
    valid as a bool; `settings.set` from agent or mcp is refused.
  - **With the switch off:** agent and mcp `items.update`, `items.create`
    and `speakers.rename` are refused with the setting's name. The owner's
    path still works.
  - **With it on:**
    - an agent updates status, owner, due, text and filed;
    - an agent creates an action in a finished meeting, which is final and
      carries the meeting's series;
    - an agent renames a speaker, with `meeting` required;
    - each sends its event.
  - **Refusals:**
    - a local-only interview, and a meeting of undecided privacy;
    - an extra field (`origin_item`);
    - a bad status or kind;
    - over-long text;
    - a filed link that is `http://`, `javascript:`, or has spaces;
    - an assessment in an interview meeting's item text.
  - **Migration:** a database without the column gains it, and its items
    keep their data.
  - **Export:** a filed item shows its link.
  - **The log line** carries no text.
- **MCP:** the three tools pass the right arguments through (unit-level, as
  existing tool tests do). `meeting_items` text shows the id and the filed
  link.
- **Shell (fake daemon):**
  - a filed item shows **Filed ↗** in the Library and the items panel, and
    clicking it calls `openUrlExternally` with the link (stubbed in the
    harness);
  - Settings shows the switch with its label.
- **Nix:** `docs-match` and `hm-settings-file` pass with the new option.
- **Suites:** `cargo test`, clippy, `smoke.sh`, `lint.sh`, `keys.sh`.
- **After deploy on p620:** the owner turns the switch on, then asks Claude
  Code to file one open item as a GitHub issue. The item shows **Filed ↗**,
  and asking again skips it.
