---
status: approved
issue: 255
tiers:
  1: "light — one label, one moved button and one new button in one file, with existing checks to change"
  2: "standard — a new layout of the Settings tab in two files, with new checks and a lint"
  3: "standard — new motion in three places, checked with and without Reduce motion"
  4: "light — README text"
reviewers:
  - codex (plan) # default plan review
  - codex (diff) # another provider than the implementer
files:
  - plan/2026-12-30-255-settings-groups.md
  - shell/*.qml # Library, Overlay, NowCard, ItemsPanel; FadeIn.qml is new
  - shell/tests/*
  - README.md # the tab's name, how to open a meeting, the headings
dependencies: []
---

# Plan: settings in groups, a Meetings tab, calm motion

## Why

- The Settings tab is one long list: about 40 rows in no order a reader can use, under a block of controls that has no
  headings either. Text size and "stop after silence" are there twice, as a slider and as a row with a number.
- The first tab is called "Restore", and every row repeats a "Restore" button. The bar menu calls the same place
  "Meetings". "Restore" says nothing about opening a meeting.
- Answers and panels appear at once. The "waiting" bar in **Now** moves even when the app's own **Reduce motion** is on:
  `NowCard.qml:79` asks only the desktop's setting.

## Proposed outcome

- **O1.** The first tab is called "Meetings". No row has a "Restore" button, and every meeting and chat can still be opened with the mouse and with the keyboard.
- **O2.** Every setting stands once, under a heading, and a setting nobody has sorted yet is still shown.
- **O3.** Search in Settings finds the controls too, such as "text size" or "chat model", and shows only headings that have a match.
- **O4.** After a switch is changed, the list stays where it was and the switch keeps the keyboard.
- **O5.** A new answer and a panel that opens fade in within 150 ms, without anything changing its place. With Reduce motion, of the app or of the desktop, nothing fades and the waiting bar stands still.

## Design

**Meetings.** Only the label changes: the tab's internal name stays `restore`, so key bindings, the bar menu and
`showLibrary("restore")` keep working. The row's button moves into its "⋯" menu as "Open". The page of a chat, which today
says "Use Restore to open this one", gets an "Open chat" button, as a meeting has "Open transcript". A refused "Open" shows
its reason; today the row's button drops it. A chat then takes two clicks in place of one.

**Groups.** The order, with the controls (c) that stand in the block at the top today:

| Heading | Contents |
|---|---|
| Models | chat provider and model (c), other model id (c), live answers provider and model (c), why a model list is empty (c) |
| Answers and help | pace (c), no context (c), the two prompt buttons (c), response_length, response_language, auto_response, smart_follow_ups, catch_up_minutes, brief_minutes, calendar_enabled, research_tools, research_allowed |
| Recording | stop after silence (c), auto_record_on_call, input_device, output_device, capture_exclude_apps, echo_gate, keep_audio, audio_keep_hours |
| Speech to text | speech_provider, speech_model, speech_language, speech_base_url, deepgram_region, parakeet_hotwords |
| Your voice | the owner voice block with its own switch and phrase field for voice commands (c) |
| Export | export_meetings, export_folder, gmail_drafts |
| AI agents | mcp_allow_record, mcp_allow_write |
| Window | text size (c), reduce_motion, capture_delay_seconds, use_image_on_send |
| Other | every key that is in no group |

The groups are one list in `Library.qml`: name, keys, and search words for its controls. `Overlay.qml` splits
`settingsControls` into one component per group and hands them over by name. Four rows go, because
the same setting has a better control: `text_scale`, `inactivity_stop_minutes`, `voice_commands` and `voice_command_phrase`.
The sliders move in steps of 10% and 5 minutes, so 115% or 7 minutes can no longer be typed there; a value stored earlier
stays until the slider is moved. "Other model id" becomes locked together with the chat model; today it stays open.

The tab becomes a `Flickable` with a `Column`: per group a heading, its controls and its rows. The rows are made again only
when the list of keys changes, not when a value changes; that is what keeps the place and the keyboard (O4).
Each row reads its value from `client.settings`, the one place that a change, a refusal and an event from elsewhere all
update. A text field shows that value whenever it has no keyboard; while it is typed in, the draft stays. After a refusal it
shows the stored value again and follows later changes.

**Search.** The shell asks the daemon once for all settings (empty query) and filters itself, over the shown label, the key
and the group's words for its controls. Today the daemon filters on its own label, so "AI agents" does not find
"Let AI agents start recording". No match at all says so in one line.

**Motion.** A small `FadeIn` runs the opacity from 0 to 1 in 120 ms. It is used for the answer's text when a new answer
shows its first words (not when it is asked, or the fade would be over before any text is there), for the answer and the items panel when they open, and for the Library when it opens. Sizes and places never move.

**Rejected:**
- A page per group: one more click for each setting, and search would have to cross pages.
- Headings through the list's own `section`: it needs a real model, and the controls could not stand under their heading.
- Groups from the daemon: it would need a protocol change for something only this window uses.
- Moving or growing panels: the text jumps while you read it.

**Risks:**
- A field that was typed in could stop following its setting, because its row now lives on. Step 2 has a check for it.
- All rows, about 30, exist at once in place of only the visible ones. How long the tab takes to open is not measured.

## Done when

| Outcome | Proven by | When |
|---|---|---|
| O1 | `settings.sh`: a meeting and a chat, each opened by mouse and by keys; the daemon's log has the right id and the live window shows it; a refusal is readable. Changed `smoke.sh` checks | pre-merge |
| O2 | `settings.sh` counts the controls drawn per setting and adds an unknown key, which must stand under Other; a lint compares the groups with the daemon's list of keys | pre-merge |
| O3 | `settings.sh`: a match by shown label only, by control only, and no match | pre-merge |
| O4 | `settings.sh`: scrolled down, a switch changed by key; after the reply the value, the focus and the place are right. The same check runs on the old code first | pre-merge |
| O5 | `settings.sh`: a late first word, an opacity between 0 and 1 seen after it, no new fade on later words, same places during the fade; then with only the app's setting and with only the desktop's setting: always 1, and the waiting bar still | pre-merge |

## Steps

1. `shell/Library.qml:794` (label), `:1043` (row button), `:1076` ff. (menu), `:1174` (chat page), `:1724` (tooltip), `:521` (`openMeeting`, reused): the tab says "Meetings", "Open" stands in the row menu, "Open chat" on the chat page; both send `session.restore` and show a refusal. Take `restore` out of `ALLOWED` in `shell/tests/buttons.py`. → verify by `smoke.sh` (library part), `keys.sh`, `lint.sh`
   Deps: none
   Traps: `harness-library.qml:395` clicks the row's button and `smoke.sh:281`, `:292`, `:325` demand it or the old words: change them to the new way, do not drop them.
   Skills: none
2. `shell/Library.qml:2498-2592` and `:694`, `shell/Overlay.qml:984-1276`: groups, controls by group, search in the shell, rows that live on, the four double rows gone, the lock on "Other model id"; new `shell/tests/settings.sh` with `harness-settings.qml`, in `ci.sh`; new `shell/tests/settings.py` in `lint.sh`: each key of `Settings::pairs` is in exactly one group, or in a short list of keys shown elsewhere with the reason. The fixture `fake-daemon.py:212` gets the voice keys, a key with a slider and an unknown key, and refuses one value. → verify by `settings.sh`, `lint.sh`, `smoke.sh`, `live-shots.sh` with the geometry check at 100 and 150%
   Deps: 1
   Traps: the daemon hides managed keys (`src/daemon/session.rs:187`) and the shell hides `overlay_`, `compact_` and `voice_check_paused`; keep both. A field without the keyboard takes a value changed elsewhere; one that is being typed in does not. Locked settings keep their label and stay off. The voice switch stays off until a voice is enrolled. `harness-lines.qml:565`, `:633-649` and `smoke.sh:621`, `:919`, `:990` find controls by name and check refusals: they must pass unchanged. `keep_audio` still asks before it deletes.
   Skills: none
3. new `shell/FadeIn.qml`; `shell/NowCard.qml:79`, `:101`, `shell/ItemsPanel.qml`, `shell/Overlay.qml` (Library): fade in, and one rule for "no motion" that knows both settings. `shell/tests/bin/hyprctl:8` always says that animations are on: it gets a switch for the desktop's setting. → verify by `settings.sh`, `states.sh`, `log.sh`, `contrast.py --all`
   Deps: 2
   Traps: more words of the same answer do not fade again; an answer replaced while it fades ends at full opacity.
   Skills: none
4. `README.md:599-602`, `:2047` and the parts that name settings: "Meetings", "Open", the headings. → verify by `grep -n "Restore" README.md` and reading each hit
   Deps: 1, 2, 3
   Traps: "Restore defaults" of the recipes and the restore of a backup stay.
   Skills: none

## Tests

`nix develop .#shell -c bash shell/tests/<name>.sh` for settings, smoke, keys, states, log and lint; `contrast.py --all`;
all scenarios of `live-shots.sh` with the geometry check. Pictures of the Settings tab at 100 and 150% in two themes are looked at.

## Rollback

Revert the merge. No stored data and no daemon code changes.

## Deviations

- Step 2: `flake.nix`, not in `files:`, also gives the `shell` check the two Rust files that say which settings there are;
  without them the new lint cannot run in CI. The voice test looks its controls up by search, as they stand further down now.
- Step 3: the test sets the desktop's switch (`Style.reduceMotion`) itself, so the `hyprctl` stand-in stays as it is.
- Step 1: while a recording runs, "Open transcript" did nothing at all; it now asks the daemon too, and shows its refusal.
- Step 2: `Client.qml` keeps the value the daemon stored when it differs from the one sent; needed for O4's fields.

## Evidence

- 1: 3d526da
- 1: `nix develop .#shell -c bash shell/tests/settings.sh` → settings ok: meeting and chat opened by pointer and by keys, the right one shown, a refusal readable
- 2: 3d526da
- 2: b77013f
- 2: `python3 shell/tests/settings.py` → settings lint ok (30 rows)
- 2: `smoke.sh` in five parts, `keys.sh`, `states.sh`, `log.sh`, `lint.sh` → all ok
- 2: `live-shots.sh` with the geometry check → ok for 6 scenarios at 100% and 11 at 150%
- 3: 3d526da
- 3: b77013f
- 3: `nix develop .#shell -c python3 shell/tests/contrast.py --all` → exit 0 (run on 3d526da; no colour changed after it)
- 4: README.md
- O1: `nix develop .#shell -c bash shell/tests/settings.sh` → opened 2,1,2,1,2 and the refusal of a sixth
- O2: `nix develop .#shell -c bash shell/tests/settings.sh` → nine headings, no setting twice, the unknown key under Other
- O3: `nix develop .#shell -c bash shell/tests/settings.sh` → found by shown label, by control and by key; no match says so
- O4: `nix develop .#shell -c bash shell/tests/settings.sh` → switch, focus and place kept; on `151e098` the same steps switch it but lose focus and place
- O5: `nix develop .#shell -c bash shell/tests/settings.sh` → fades once and in place; no fade and a still bar with either setting. `settings.py` holds the 120 ms under 150

## Review triage

- codex-plan r1: 7 findings
- codex-plan r1 F1 [blocker] O2: the voice block already has a switch and a phrase field, so two settings stand twice => fixed (plan/2026-12-30-255-settings-groups.md)
- codex-plan r1 F2 [blocker] O4: how a row that lives on follows changes, refusals and events is not said => fixed (plan/2026-12-30-255-settings-groups.md)
- codex-plan r1 F3 [blocker] O5: no way to switch the desktop's setting in the tests, and a fade at the question ends before the text => fixed (plan/2026-12-30-255-settings-groups.md)
- codex-plan r1 F4 [blocker] O1: the named checks do not prove opening by keyboard, the id or a refusal => fixed (plan/2026-12-30-255-settings-groups.md)
- codex-plan r1 F5 O3: the daemon filters on other labels than the ones shown => fixed (plan/2026-12-30-255-settings-groups.md)
- codex-plan r1 F6 the sliders have coarser steps than the rows that go, and one field ignores the lock => fixed (plan/2026-12-30-255-settings-groups.md)
- codex-plan r1 F7 the opening time is promised but not measured => fixed (plan/2026-12-30-255-settings-groups.md)
- codex-diff r1: 6 findings
- codex-diff r1 F1 a saved field shows what was typed, not the value the daemon kept => fixed (b77013f)
- codex-diff r1 F2 O3: the keys of controls are no longer found => fixed (b77013f)
- codex-diff r1 F3 O5: an answer taken up after a reconnect fades twice => fixed (b77013f)
- codex-diff r1 F4 O1: the check cannot tell which session is shown, and does not use the pointer => fixed (b77013f)
- codex-diff r1 F5 O5: no check of the 150 ms, of the Library and of the answer card opening => fixed (b77013f)
- codex-diff r1 F6 O4: the result on the old code is not recorded => fixed (b77013f)
