---
status: draft
issue: 133
spec: spec/2026-12-09-133-mcp-item-writes.md
tiers:
  1: "standard — a new bool setting through Rust, Nix validation, the HM module, the flake example, the fixture and the generated docs; existing settings tests"
  2: "heavy — opens write commands to agents and MCP: the switch, privacy, field and interview gates, a schema column, link validation; red runs required"
  3: "standard — three MCP tools mapping to existing commands, the items text with ids, the skill section"
  4: "standard — a Filed link on item rows in two views, the Settings label, fake-daemon and harness checks"
  5: "light — README paragraphs, checked by reading and the diff review"
reviewers:
  - codex      # plan reviewer (manager is Claude): read-only second-opinion on this draft
  - codex-diff # diff reviewer: Claude implements every step; a fresh Codex review gets only the plan, the diff and the contract
files:
  - plan/2026-12-09-133-mcp-item-writes.md
  - src/core/models/settings.rs
  - src/daemon/nix_settings.rs
  - src/daemon/session.rs
  - src/daemon/protocol.rs
  - src/db/mod.rs
  - src/db/repos/items.rs
  - src/core/export.rs
  - src/mcp/mod.rs
  - skills/meetingai/SKILL.md
  - nix/hm-module.nix
  - flake.nix
  - tests/fixtures/nix-settings.json
  - shell/Client.qml
  - shell/Library.qml
  - shell/ItemsPanel.qml
  - shell/tests/fake-daemon.py
  - shell/tests/harness-library.qml
  - shell/tests/smoke.sh
  - README.md
dependencies: []
---

# Plan: agents can file action items and fix speakers, behind a switch

All steps stay with the manager. They are sequential: 2 needs 1's
setting, 3 and 4 need 2's commands and fields, and 5 describes them all. So
`coders:` is empty.

## Approved decisions (from the spec)

- **The switch:** `mcp_allow_write`, a bool, off by default.
  - It is built like `mcp_allow_record`, with the Nix option
    `settings.mcpAllowWrite`.
  - Owner-only: `settings.set` from agent or mcp is refused. The MCP
    `settings.set` gate already refuses any key outside `MCP_SETTINGS`
    (`session.rs:~8687`), and the `agent` allowlist has no `settings.set`.
  - The Settings label is "Let AI agents change items and speaker names".
- **Writes for agent and mcp origins:** `items.update`, `items.create`
  (new) and `speakers.rename` join both allowlists. For those origins they
  are gated in this order:
  1. the switch: refused with "Changes by agents are disabled (setting
     mcp_allow_write)";
  2. the meeting is shareable (`!local_only_ids.contains(m) &&
     meeting_privacy(m) == Some(false)`): refused with "This meeting is
     local-only";
  3. only the allowed fields: an unknown or forbidden field is refused;
  4. in a meeting with a candidate, the text an agent writes (text, owner,
     due) passes `guard::assessment(_, said)`: refused with
     `guard::WITHHELD`.
- **The fields agents may write:**
  - `items.update`: `{id, status?, owner?, due?, text?, filed?}`. Status is
    `open` or `done`; text 1–500 characters; owner and due up to 120 each,
    and empty clears them.
  - `items.create`: `{meeting, kind, text, owner?, due?}`. Kind is
    `action`, `decision` or `question`. The item gets the meeting's series
    and is not a draft.
  - `speakers.rename`: `{meeting, key, name}`, with `meeting` required for
    agents.
- **Events and log:**
  - the existing `items.updated` and `speakers.renamed` events are sent;
  - `tracing::info!(event = "agent_write", cmd, origin)`, which may carry
    ids but never text, names or links.
- **The filed link:**
  - a column `meeting_items.filed TEXT`, added by the column check in
    `src/db/mod.rs:~150`;
  - `ItemRecord.filed`, and `items.list` carries it;
  - `ItemPatch.filed`: empty clears; otherwise it must be `https://` or
    `obsidian://`, at most 2,000 characters, with no whitespace or control
    characters, or it is refused with "The filed link must be an https://
    or obsidian:// link." The owner gets the same rule.
  - It is shown as **Filed ↗** (`Qt.openUrlExternally`) in the Library and
    the items panel, and in the export as ` ([filed](link))`.
- **MCP:**
  - the tools `items_update`, `items_create` and `speakers_rename`, with
    `read_only_hint = false` and `destructive_hint = false`;
  - `meeting_items`' text shows `[status] kind (id …): text — filed: link`.
- **The skill:** a "Filing items" section: check the switch, list open
  items, file them, set `filed` (and `done` when the user says so), and
  skip items already filed.

## Plan-level decisions (the review should check them)

- **One gate function** `fn agent_write_gate(&self, origin, cmd, args) ->
  Result<(), String>` in `session.rs`, called from `handle` right after the
  allowlist checks (`session.rs:~8647`–`8700`) when origin is `agent` or
  `mcp` and cmd is one of the three.
  - It resolves the meeting: for `items.update`, `items::get(id)`'s
    meeting; otherwise `args.meeting`, which is required.
  - It then applies the four checks in order. The owner's calls never
    reach it.
- **Field checking for agents** is a key allowlist on the request JSON:
  - `items.update`: `id status owner due text filed`;
  - `items.create`: `meeting kind text owner due`;
  - `speakers.rename`: `meeting key name`.

  `ItemPatch`'s serde already skips `source_line` and `minor`. The key
  check also stops `origin_item`, which agents must not set.
- **Value limits sit in the commands, for every caller,** so the owner's
  path is checked too:
  - status in `open|done|dropped` (the owner may still drop; agents only
    `open|done`);
  - text 1–500;
  - owner and due up to 120;
  - the filed rule.

  Today `items.update` has no length checks. Adding them for the owner is
  a tightening that the shell's own edits never exceed (its fields are
  short). It is noted under Risks in the PR.
- **`items.create` uses `items::insert`, then sets `draft = 0`** on that one
  item (a small `items::finalize_one(c, id)`, or an `UPDATE` in `insert`
  through a new `NewItem.final_item: bool`). It does not use
  `items::finalize(meeting)`, which would finalize every draft in a live
  meeting.
- **The protocol:** `protocol::ItemsCreate { meeting: String, kind: String,
  text: String, owner: Option<String>, due: Option<String> }`, and
  `SpeakersRename.meeting` stays `Option` (the owner may omit it). The gate
  requires it for agents.
- **Shell tests:** `harness-library.qml` and the fake daemon's library
  mode. One fake item carries `filed: "https://example.invalid/i/1"`. The
  harness stubs `Qt.openUrlExternally` by checking a `Client.openLink`
  wrapper, not the global. So both views call `root.client.openLink(url)`
  (`daemon.openLink` in ItemsPanel), a new one-line Client function the
  harness can observe through a recorded `lastOpened` property.

## Steps

1. Setting `mcp_allow_write`.
   - `src/core/models/settings.rs`, beside `mcp_allow_record`:
     - the field;
     - the default `false`;
     - the key `MCP_ALLOW_WRITE`;
     - `flag(keys::MCP_ALLOW_WRITE, defaults.mcp_allow_write)`;
     - its entry in the save `pairs` (the array length grows by one);
     - the test fixture `true`.
   - `src/daemon/nix_settings.rs:~59`: `| "mcp_allow_write"` in the bool
     arm.
   - `nix/hm-module.nix`: `mcp_allow_write = mcpAllowWrite;` and the
     option `mcpAllowWrite = nullable lib.types.bool "Let AI agents change
     items and speaker names (default off).";`.
   - `flake.nix`: `mcpAllowWrite = false;` in the full example.
     `tests/fixtures/nix-settings.json`: `"mcp_allow_write": "false"`.
   - The README options block, regenerated from `nix build .#docs`.
   - `shell/Library.qml:25` `labelOverrides` gains `"mcp_allow_write":
     "Let AI agents change items and speaker names"`.

   → verify by `timeout 900 nix develop -c cargo test --lib settings`
   (with tests for the default, load and save, and Nix validity) and
   `timeout 900 nix build .#checks.x86_64-linux.docs-match
   .#checks.x86_64-linux.hm-settings-file`.

   Traps:
   - the `pairs` array length is a compile-time number;
   - regenerate the README block from `nix build .#docs`, do not hand-edit.

2. Daemon writes, the gate and the filed link.
   - `src/db/mod.rs:~150`: `("meeting_items", "filed", "TEXT")` in the
     column list.
   - `src/db/repos/items.rs`:
     - `ItemRecord.filed: Option<String>`, read in `list` and `get`;
     - `ItemPatch.filed: Option<String>`, written by `update`;
     - a way to insert a final item (see the decisions above);
     - a test for the migration (a database without the column gains it).
   - `src/daemon/protocol.rs`: `ItemsCreate`.
   - `src/daemon/session.rs`:
     - the value checks in `items.update`, and a new `items.create`
       command (owner and agents) that sends `items.updated`;
     - `agent_write_gate` and its call in `handle`;
     - the three commands added to the `agent` (`~8647`) and `mcp`
       (`~8667`) allowlists;
     - the log line.
   - `src/core/export.rs`: `Item.filed: Option<String>`, filled where
     export items are built (`session.rs:~5566`). `item_line` appends
     ` ([filed](link))`.
   - Tests in `session.rs`, using the `ask_meeting` style of fixtures from
     #132 if present on main, or local ones:
     - with the switch off, each of the three is refused for agent and for
       mcp, and the owner's path works;
     - with it on: an update of each field; a create that is final and
       carries the series; a rename with and without `meeting` (refused
       without);
     - refusals: a local-only interview, an undecided meeting, an
       `origin_item` field, status `dropped` from an agent, a bad kind,
       501 characters of text, filed `http://x`, `javascript:x` and
       `https://a b`;
     - an interview meeting with the text "strong candidate, hire" from an
       agent is refused;
     - the events are sent; the log line has no text (by reading the call
       site);
     - the export shows the filed link.

   → verify by `timeout 900 nix develop -c cargo test --lib -- items
   agent_write filed`, then the full `cargo test` and clippy.

   Red runs (heavy):
   - without the switch check, an agent update succeeds with the switch off;
   - without the privacy check, a local-only item is updated;
   - without the key allowlist, `origin_item` is accepted.

   Traps:
   - `record.start` reloads settings: store test settings with `store::set`
     plus `Settings::load`, or set them after it;
   - `git stash` is denied;
   - the known flaky lock test passes when rerun alone;
   - synthetic text only.

3. MCP tools and the skill.
   - `src/mcp/mod.rs`:
     - argument structs `ItemUpdateArgs`, `ItemCreateArgs` and
       `RenameArgs` (`#[derive(Deserialize, JsonSchema)]` as the
       neighbours);
     - the three `#[tool]` functions calling `request("items.update" |
       "items.create" | "speakers.rename", …)`, each saying it needs the
       user's switch;
     - `meeting_items`' text line gains ` (id {id})` and ` — filed: {link}`
       when set;
     - unit tests for the text line, as the existing
       `line_text_shows_the_rowid_agents_poll_with` does.
   - `skills/meetingai/SKILL.md`: the "Filing items" section, using
     `nixarchy-meetingai ctl --agent items.list | items.update | items.create`.
     It states that the switch is the user's and how to tell them it is off.

   → verify by `timeout 900 nix develop -c cargo test --lib mcp` and by
   reading the skill. The `docs-match` check covers the skill if it is part
   of it (`nix build .#checks.x86_64-linux.docs-match`).

4. Shell: Filed ↗ and the label.
   - `shell/Client.qml`: `property string lastOpened: ""` and `function
     openLink(url) { root.lastOpened = String(url);
     Qt.openUrlExternally(url); }`.
   - `shell/Library.qml`, the item row (`~1255`–`1262`): after the text,
     `IconButton { objectName: "filed" + irow.index; visible:
     !!irow.modelData.filed; text: "Filed ↗"; tooltipText:
     String(irow.modelData.filed); onClicked:
     root.client.openLink(irow.modelData.filed) }`.
   - `shell/ItemsPanel.qml`, the item row (`rowCmp`): the same button,
     with `root.daemon.openLink(...)`.
   - `shell/tests/fake-daemon.py` (library mode): one item of the fake
     meeting carries `filed`. In library mode, `settings.get` lists
     `mcp_allow_write`.
   - `shell/tests/harness-library.qml`: phases that check:
     - `filed0` is visible with the link as tooltip;
     - a click sets the client's `lastOpened` to the link (the harness's
       `Qt.openUrlExternally` call reaches no browser on the private bus);
     - Settings shows "Let AI agents change items and speaker names".
   - `shell/tests/smoke.sh`: assert the new library fields.

   → verify by `smoke.sh`, `lint.sh` and `keys.sh`. Red run: the smoke
   without the Library button fails.

   Traps:
   - `Qt.openUrlExternally` under the test's private bus opens nothing;
     check `lastOpened`;
   - shell probes use headless.sh.

5. `README.md`:
   - in **Ask your agents** / **Use from AI agents**, a paragraph on
     filing: the switch, the three tools, and that a filed item shows
     **Filed ↗**;
   - in **Privacy and data**, one line: agents can change items and
     speaker names only with the switch on, and never in local-only
     interviews.

   → verify by reading and the diff review.

## Post-merge

1. Bump nixos_config:
   - a worktree from origin/main;
   - `nix flake update nixarchy-meetingai`;
   - a PR, merged when green;
   - `git pull --ff-only`.

   The option `settings.mcpAllowWrite` is not set there unless the owner
   asks.
2. Deploy p620:
   - announce on the agent bus, then `AGENT_BUS_ANNOUNCED=1 just p620`;
   - restart the daemon and the shell only when nothing is recording.
3. The owner turns the switch on in Settings and asks Claude Code to file
   one open item. The item then shows **Filed ↗**, and asking again skips
   it.

## Tests

- `cargo test` (lib and integration) → pass; clippy clean.
- `nix build .#checks.x86_64-linux.docs-match
  .#checks.x86_64-linux.hm-settings-file` → pass.
- `smoke.sh`, `lint.sh`, `keys.sh` → pass.

## Rollback

Revert the merge commit and bump nixos_config. The added column stays,
nullable and unused, and is harmless. The setting key stays in the
database, ignored.

## Deviations

None yet.

## Evidence

## Review triage
