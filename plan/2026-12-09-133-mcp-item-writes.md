---
status: approved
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
  - src/ai/recap.rs
  - src/cli.rs
  - tests/mcp_flow.rs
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
  - It is owner-only: MCP's `settings.set` refuses keys outside
    `MCP_SETTINGS` (`session.rs:~8687`), and the `agent` allowlist has no
    `settings.set`.
  - The Settings label is "Let AI agents change items and speaker names".
- **Agents can read it:** `state.get` (allowed for agents) gains
  `agent_writes: bool`.
- **What the switch covers:** agents' direct edits through `items.update`,
  `items.create` and `speakers.rename`.
  - App-side changes that agents can already start (`record.stop`,
    `notes.regenerate`: extraction, the merge, finalizing) are unchanged.
  - The README says exactly this.
- **The gates, for `agent` and `mcp` origins, in this order and under one
  lock with the write:**
  1. the switch: "Changes by agents are disabled (setting
     mcp_allow_write)". This is checked before any lookup, so an unknown id
     also gets this refusal;
  2. the meeting is shareable (`!local_only_ids.contains(m) &&
     meeting_privacy(m) == Some(false)`): "This meeting is local-only";
  3. only the allowed fields: an unknown or forbidden field is refused;
  4. in a meeting with a candidate, the text, owner and due an agent writes
     pass `guard::assessment(_, said)`, where `said =
     candidates::said(c, meeting)` for the target meeting: refused with
     `guard::WITHHELD`.
- **Fields:**
  - **`items.update`** (agents): `{id, status?, owner?, due?, text?,
    filed?}`. Status is `open` or `done`; text 1–500 characters; owner and
    due up to 120 each, and empty clears them.
  - **The owner's `items.update`** is unchanged, apart from the `filed`
    rule, which applies to everyone.
  - **`items.create`** (owner and agents): `{meeting, kind, text, owner?,
    due?}`.
    - Kind is `action`, `decision` or `question`, and the agent limits
      apply.
    - The meeting must exist. The item gets the meeting's series, and
      `source_line` and `origin_item` stay null.
    - It is not a draft. The reply is the item as `items.list` shows it.
  - **`speakers.rename`** (agents): `{meeting, key, name}`, with `meeting`
    required.
- **Events and log:**
  - the existing `items.updated` and `speakers.renamed` events are sent;
  - `tracing::info!(event = "agent_write", cmd, origin)`, which may carry
    ids but never text, names or links.
- **The filed link:**
  - a column `meeting_items.filed TEXT`;
  - `ItemRecord.filed` and `ItemPatch.filed`. Empty clears it. Otherwise it
    must be `https://` or `obsidian://`, at most 2,000 characters, with no
    whitespace or control characters: "The filed link must be an https://
    or obsidian:// link."
- **The merge keeps filing** (`recap::reconcile`):
  - a filed item is never the one deleted;
  - two items with different links are never merged;
  - a blank link is filled from the other item.
- **Shown:**
  - **Filed ↗** in the Library and the items panel;
  - ` ([filed](link))` in the export.
- **MCP:**
  - `items_update`, `items_create` and `speakers_rename`, with
    `read_only_hint = false` and `destructive_hint = false`;
  - `meeting_items`' text shows `[status] kind (id …): text — filed: link`.
- **The skill:** "Filing items": check `agent_writes`, list the open items,
  file them, set `filed` (and `done` when the user says so), and skip items
  already filed.

## Plan-level decisions (the review should check them)

- **Gate and write in one locked function per command.** The checks do not
  run in `handle` before the dispatch, because the lock would be released
  in between. Each of the three commands gets an `agent: bool`:
  - `items.update` and `items.create` share `fn item_write(&self, origin,
    args) -> Result<Value, String>`;
  - `speakers_rename(args, agent)`.

  Each of these, with `g` locked once:
  1. if agent, checks the switch;
  2. resolves the meeting (from the item, or from `meeting`, required for
     agents);
  3. if agent, checks privacy, the keys and the guard;
  4. validates the values;
  5. writes.

  The lock is then released before the event is sent and the log line
  written. `dispatch` passes the origin through. The three commands join
  the `agent` and `mcp` allowlists in `handle`.
- **Keys for agents** are checked on the raw request JSON, before serde:
  - `items.update`: `id status owner due text filed`;
  - `items.create`: `meeting kind text owner due`;
  - `speakers.rename`: `meeting key name`.

  On the MCP side the argument structs use `#[serde(deny_unknown_fields)]`.
  So an unknown field fails at the MCP boundary too, instead of being
  dropped silently.
- **A final insert, done atomically:** `NewItem` gains `draft: bool`
  (`true` everywhere today). `items.create` passes `false`, so the row is
  inserted final in one statement. It does not use `items::finalize`,
  which finalizes every draft of the meeting.
- **The merge** (`src/ai/recap.rs`, `reconcile` at `:218`):
  - before merging `gone` into `keep`: if both have `filed` and the links
    differ, skip the merge;
  - if only `gone` is filed, swap the roles so the filed one survives;
  - the merged patch fills `filed` from the other item when it is blank.

  Tests:
  - an agent-created, filed item during a recording, then reconcile with a
    near-duplicate extracted item: the same id and link survive;
  - two near-duplicates with different links: both stay.
- **Agents can see the switch:** `state_value` (`session.rs:1745`) gains
  `"agent_writes": g.settings.mcp_allow_write`.
- **The skill, CLI help and README** each say "read-only" today:
  - the skill's Rules (`SKILL.md:40`) forbid `items.update`;
  - the CLI help says `--agent` is read-only (`src/cli.rs:45`);
  - the README says agents read read-only (`README.md:~559`).

  All three are updated to say: reads, plus item and speaker changes when
  the user turns on the switch. Deletes, settings and recording rules stay
  as they are. The trust boundary stays: a same-user client that omits
  `origin` is the owner.
- **The Library refreshes on agent edits:**
  - `Client.qml` emits two new signals: `itemsChangedFor(meeting)` on every
    `items.updated` event, and `speakerRenamedFor(meeting)` on every
    `speakers.renamed` event;
  - `Library.qml` refetches the selected meeting's items, and its meeting
    view on a rename, when the meeting is the selected one;
  - the live behaviour (`refreshItems` for the session's meeting) is kept.
- **MCP tests:**
  - `tests/mcp_flow.rs` grows from 16 tools to 19, and checks the three
    tools' annotations through `tools/list`;
  - a `tools/call` of each against the daemon with the switch on changes
    the item, and with it off returns the switch message;
  - an unknown field is rejected.

  The existing speaker test (`session.rs:~15695`) expects the old allowlist
  error for mcp. It changes to expect the switch error with the switch off.
- **Shell tests** (library mode):
  - the fake's `settings.search` gains the `mcp_allow_write` row;
  - one item in the fake meeting has `filed`;
  - the harness replaces the opener: `Client.qml`'s `openLink(url)` calls
    `root.opener(url)`, where `property var opener: function(u) {
    Qt.openUrlExternally(u); }`. The harness sets `opener` on the
    overlay's client to a recording function, so nothing reaches a real
    browser.
  - both the Library button and the items-panel button are clicked. They
    sit on their own line under the item text, so the text keeps its
    width.
  - an `items.updated` event cast for the selected meeting refreshes the
    Library's items; one for another meeting leaves the selection alone.

## Steps

1. Setting `mcp_allow_write`.
   - `src/core/models/settings.rs`, beside `mcp_allow_record`:
     - the field;
     - the default `false`;
     - `MCP_ALLOW_WRITE`;
     - `flag(...)` load;
     - its entry in the save `pairs` (the array grows by one);
     - the fixture `true`.
   - `src/daemon/nix_settings.rs:~59`: `| "mcp_allow_write"`.
   - `nix/hm-module.nix`: `mcp_allow_write = mcpAllowWrite;` and the option
     `mcpAllowWrite`.
   - `flake.nix`'s full example and `tests/fixtures/nix-settings.json`.
   - The README options block, regenerated with `nix build .#docs`.
   - `shell/Library.qml` `labelOverrides`.
   - `state_value`: `agent_writes`.

   → verify by `timeout 900 nix develop -c cargo test --lib settings`
   (with tests for the default, load and save, Nix validity, and `state.get`
   carrying `agent_writes`; settings.set of the key from agent and from mcp
   is refused), and `nix build .#checks.x86_64-linux.docs-match
   .#checks.x86_64-linux.hm-settings-file`.

   Traps:
   - the `pairs` length is a compile-time number;
   - regenerate the README block, never hand-edit it.

2. Daemon writes, the gate, the filed link and the merge rule.
   - `src/db/mod.rs:~150`: `("meeting_items", "filed", "TEXT")`.
   - `src/db/repos/items.rs`:
     - `ItemRecord.filed`, read in `list` and `get`;
     - `ItemPatch.filed`;
     - `NewItem.draft`, with every existing caller passing `true`.
   - `src/ai/recap.rs` `reconcile`: the merge rule.
   - `src/daemon/protocol.rs`: `ItemsCreate`.
   - `src/daemon/session.rs`:
     - `item_write` for `items.update` and `items.create`;
     - `speakers_rename` gains its agent path;
     - the allowlists;
     - the log line;
     - the owner's `items.update` keeps its old behaviour plus the `filed`
       rule.
   - `src/core/export.rs`: `Item.filed`, filled at `session.rs:~5566`.
     `item_line` appends ` ([filed](<link>))`, with the link in angle
     brackets so `)`, `]` or `_` in a URL keep one link.
   - Tests in `session.rs`:
     - **switch off:** each of the three is refused for agent and for mcp,
       an unknown id included; the owner's path works;
     - **switch on:**
       - an update of each field, and clearing a filed link;
       - a create that is final, with the series and null `source_line` and
         `origin_item`, whose reply equals the item's `items.list` row;
       - a create in an unknown meeting and an update of an unknown id are
         refused;
       - a rename with and without `meeting`;
     - **refusals:**
       - a local-only interview and an undecided meeting;
       - `origin_item`, an extra key, and status `dropped` from an agent;
       - a bad kind, and 501 characters of text;
       - filed `http://x`, `javascript:x` and `https://a b`;
     - **owner compatibility:** a 600-character text update by the owner
       still succeeds;
     - **interview guard:**
       - an agent writing "a strong candidate" as text, owner or due is
         refused;
       - a quote the candidate said in *that* meeting is allowed;
       - the same quote said only in another meeting is refused;
     - **lock:** the switch turned off from a second task while a write
       waits is honoured. A test holds `inner` while it spawns the write,
       turns the switch off, then releases the lock: the write is refused;
     - **migration:** a populated old row keeps its data and gains a null
       `filed`;
     - **export:** a link with `)` stays one link;
     - **merge:** both cases above;
     - **events:** each write sends its event.

   → verify by `timeout 900 nix develop -c cargo test --lib -- items agent
   filed reconcile rename`, then the full `cargo test` and clippy.

   Red runs (heavy), each failing its test:
   - without the switch check;
   - without the privacy check;
   - without the key check;
   - without the merge rule.

   Traps:
   - `record.start` reloads settings: store test settings with `store::set`
     plus `Settings::load`, or set them after it;
   - `git stash` is denied;
   - the known flaky lock test passes when rerun alone;
   - synthetic text only.

3. MCP tools, the skill, the CLI help and the agent docs.
   - `src/mcp/mod.rs`:
     - `ItemUpdateArgs`, `ItemCreateArgs` and `RenameArgs`, each with
       `#[serde(deny_unknown_fields)]`;
     - the three tools;
     - `meeting_items`' text with the id and link;
     - a unit test for the text line.
   - `tests/mcp_flow.rs`:
     - 19 tools, and the three annotations;
     - `tools/call` for each, with the switch on and off;
     - an unknown field rejected.
   - The existing speaker test's expectation for mcp (`session.rs:~15695`).
   - `skills/meetingai/SKILL.md`:
     - the Rules allow the three writes only when `state.get` shows
       `agent_writes: true`, and keep everything else read-only;
     - the "Filing items" section.
   - `src/cli.rs:45`: the `--agent` help line.

   → verify by `timeout 900 nix develop -c cargo test --test mcp_flow` and
   `--lib mcp`, and by reading the skill and help.

4. Shell: Filed ↗, the label, and live refresh in the Library.
   - `shell/Client.qml`:
     - `property var opener` and `openLink(url)`;
     - `signal itemsChangedFor(string meeting)` and `signal
       speakerRenamedFor(string meeting)`, emitted in the `items.updated`
       and `speakers.renamed` cases. The existing behaviour is kept.
   - `shell/Library.qml`:
     - **Filed ↗** under the item text (`objectName: "filed" + index`);
     - `Connections` on the client that refetch the selected meeting's
       items (`fetchMeetingView`) when the meeting matches;
     - the label override.
   - `shell/ItemsPanel.qml`: **Filed ↗** in `rowCmp`, through
     `root.daemon.openLink`.
   - `shell/tests/fake-daemon.py`: the `settings.search` row and a filed
     item in library mode.
   - `shell/tests/harness-library.qml`:
     - the Settings row with its label;
     - both buttons clicked, with the recording opener capturing the link;
     - an `items.updated` for the selected meeting refetches its items
       (`items.list` is seen again in the fake's log);
     - one for another meeting leaves the selection alone.

     The items panel's button is reached through the overlay in team mode,
     as `harness-desktop.qml` reaches `itemsPanel`. If library mode cannot
     show it, that check moves to the desktop harness, and this is noted
     under Deviations.
   - `shell/tests/smoke.sh`: the new fields.

   → verify by `smoke.sh`, `lint.sh` and `keys.sh`. Red run: without the
   Library's `Connections`, the refresh check fails.

5. `README.md`:
   - **Ask your agents** / **Use from AI agents:**
     - agents read, and with the switch also update and add items and
       rename speakers;
     - a filed item shows **Filed ↗**;
   - **Privacy and data:** one line that says what the switch covers and
     what it does not;
   - the `--agent` description no longer says only reads.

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
   one open item as a GitHub issue in the repository the owner names.
   - The item then shows **Filed ↗** with that issue's URL.
   - Asking again creates no second issue: the skill skips filed items.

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

- Step 2: `NewItem` gains `is_final: bool` (false by default) instead of `draft: bool` set to true by every caller. Same behaviour, and `..Default::default()` literals keep making drafts. Existing literals without `..Default` gain `is_final: false`, including `examples/glossary_eval.rs`, which is not in `files:`.
- Step 2: the existing speaker test's mcp and agent expectation (planned for step 3) changed here, because step 2's allowlist change broke it.
- Step 2: an agent's write to a meeting that does not exist gets "No such meeting." before the privacy check.
- Step 4: the items panel's Filed check runs in the library harness: after the Library closes, the harness switches the client to team mode and gives it the filed item, so no desktop-harness change was needed. The Library also refetches its notes on a rename, since speaker names show there.
- Step 4: `Client.qml`'s existing `speakerRenamed(ev)` function is kept; the new signal sits beside it.
- Diff review: `reconcile` runs as one immediate write transaction, so an agent's filing on the daemon's connection cannot land between its read and its delete.
- Diff review: two filed items are never merged, even with the same link, so every id an agent filed stays updatable (the plan said "different links").
- Diff review: an agent's gates (switch, meeting, privacy, keys, guard) read the raw request before any parsing or value check, so a value error never hides a refusal.
- Diff review: the export percent-encodes `<`, `>` and `\` in a filed link; the skill files only `kind: action` rows unless the user asks for more.

## Evidence

- 1: `timeout 900 nix develop -c cargo test --lib -- settings mcp_may_send mcp_allow_write` → 32 passed (default off and load, Nix bool validity, state.get agent_writes for agent and mcp, settings.set of the key refused for both)
- 1: `nix build .#checks.x86_64-linux.docs-match .#checks.x86_64-linux.hm-settings-file` → rc 0
- 2: `timeout 900 nix develop -c cargo test --lib -- agent_write agents_update filed reconcile rename` → 17 passed (switch off and on, refusals, owner compatibility, interview guard, lock, migration, export, merge, events)
- 2: `timeout 1800 nix develop -c cargo test` → lib 745 passed, all integration suites ok
- 2: `nix develop -c cargo clippy --all-targets -- -D warnings` → clean
- 2 red: `cargo test --lib -- agent_writes_are_refused_while_the_switch_is_off` without the switch check → FAILED, left: "No such item." right: the switch message
- 2 red: `cargo test --lib -- agent_writes_refuse_private` without the privacy check → FAILED
- 2 red: `cargo test --lib -- agent_writes_refuse_private` without the key check → FAILED
- 2 red: `cargo test --lib -- reconcile_keeps_filed` without the merge rule → FAILED, the extracted item's id survived instead of the filed one
- 3: `timeout 900 nix develop -c cargo test --test mcp_flow` → 1 passed (19 tools, the three annotations, each write refused with the switch off and working with it on, the id and filed link in the text, an unknown field rejected)
- 3: `timeout 900 nix develop -c cargo test --lib -- mcp cli` → 41 passed (item_text and given unit test)
- 3: skills/meetingai/SKILL.md and src/cli.rs read after the edit
- 4: `nix develop .#shell -c bash shell/tests/smoke.sh` → smoke ok (library: the Settings label, Filed in the Library and the items panel open the link through the stubbed opener, an items.updated for another meeting leaves the selection alone and one for the selected meeting refetches it)
- 4: `nix develop .#shell -c bash shell/tests/lint.sh` → rc 0, 14 warnings (baseline 14)
- 4: `nix develop .#shell -c bash shell/tests/keys.sh` → keys ok, 150 stops
- 4 red: `nix develop .#shell -c bash shell/tests/smoke.sh` without Library's onItemsChangedFor → FAIL (library): selectedRefreshed: want True, got False
- 5: README.md read after the edit; `nix build .#checks.x86_64-linux.docs-match` → rc 0
- 2: `timeout 900 nix develop -c cargo test --lib -- agent_write agents_update filed reconcile rename a_filing` → 19 passed after the diff-review fixes
- 2: `timeout 1800 nix develop -c cargo test` → lib 747 passed, all integration suites ok; clippy clean
- 2 red: `cargo test --lib -- a_filing` with reconcile outside a transaction → FAILED, the filed item was merged away

## Review triage

- codex r1: 10 findings
- codex r1 F1 [blocker] the end-of-meeting merge can delete a final, filed item and lose its link => fixed (spec and plan: the merge keeps filed items; tests)
- codex r1 F2 [blocker] the gate released its lock before the write => fixed (plan: gate and write in one locked function; a lock test)
- codex r1 F3 the switch's scope conflicts with existing agent-started item changes (notes.regenerate, record.stop) => fixed (spec: the switch covers direct edits; README says so)
- codex r1 F4 the skill cannot read the switch, and the skill, CLI help and README say read-only => fixed (spec: state.get agent_writes; plan updates all three)
- codex r1 F5 events do not refresh an open Library entry => fixed (plan: Client signals and Library Connections; harness checks)
- codex r1 F6 the interview guard's said source was unspecified => fixed (spec: the target meeting's candidate lines; tests for both meetings)
- codex r1 F7 the plan tightened the owner's items.update against the spec => fixed (plan: owner unchanged except filed; a compatibility test)
- codex r1 F8 mcp_flow asserts 16 tools; the old speaker refusal test; unknown fields dropped by serde => fixed (plan: 19 tools, deny_unknown_fields, tests updated)
- codex r1 F9 the harness did not prove the Settings row or both buttons, and lastOpened was not a stub => fixed (plan: settings.search row, an injectable opener, both buttons on their own line)
- codex r1 F10 missing checks (create reply, unknown ids, nulls, migration data, clearing a link, a Markdown-safe link, the post-deploy target) => fixed (plan)
- codex-diff r1: 6 findings
- codex-diff r1 F1 [blocker] reconcile reads and deletes outside a transaction on its own connection, so a concurrent filing can be merged away => fixed (reconcile is one immediate transaction; a two-connection test with a red run)
- codex-diff r1 F2 two items filed to the same link were merged, deleting a filed id => fixed (two filed items are never merged; test)
- codex-diff r1 F3 speakers.rename validated the key before the switch and privacy checks => fixed (agent gates first; tests)
- codex-diff r1 F4 items.update and items.create parsed and validated values before the privacy and key checks => fixed (gates read the raw request first; tests)
- codex-diff r1 F5 a filed link with <, > or \ breaks the Markdown export's destination => fixed (percent-encoded at export; test)
- codex-diff r1 F6 the skill would file open decisions and questions as tasks => fixed (skill keeps kind action unless asked)
