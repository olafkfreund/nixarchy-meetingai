---
status: draft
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
| Your voice | the owner voice block (c), voice_commands, voice_command_phrase |
| Export | export_meetings, export_folder, gmail_drafts |
| AI agents | mcp_allow_record, mcp_allow_write |
| Window | text size (c), reduce_motion, capture_delay_seconds, use_image_on_send |
| Other | every key that is in no group |

The groups are one list in `Library.qml`: name, keys, and search words for its controls. `Overlay.qml` splits
`settingsControls` into one component per group and hands them over by name. The rows `text_scale` and
`inactivity_stop_minutes` go, because their sliders stay. Labels of the rows stay as they are.

The tab becomes a `Flickable` with a `Column`: per group a heading, its controls and its rows. The rows are made again only
when the list of keys changes, not when a value changes; that is what keeps the place and the keyboard (O4).

**Motion.** A small `FadeIn` runs the opacity from 0 to 1 in 120 ms. It is used for the answer's text when a new answer
begins, for the answer and the items panel when they open, and for the Library when it opens. Sizes and places never move.

**Rejected:**
- A page per group: one more click for each setting, and search would have to cross pages.
- Headings through the list's own `section`: it needs a real model, and the controls could not stand under their heading.
- Groups from the daemon: it would need a protocol change for something only this window uses.
- Moving or growing panels: the text jumps while you read it.

**Risks:**
- A field that was typed in no longer follows a value changed elsewhere, because its row now lives on. Step 2 covers it.
- All rows exist at once, about 45. That is small, but the opening time is checked in step 2.

## Done when

| Outcome | Proven by | When |
|---|---|---|
| O1 | new `settings.sh` and the changed `smoke.sh` and `keys.sh` checks | pre-merge |
| O2 | `settings.sh`, and a lint that compares the groups with the daemon's list of keys | pre-merge |
| O3 | `settings.sh` | pre-merge |
| O4 | `settings.sh`; the same check fails on the old code | pre-merge |
| O5 | `settings.sh` with motion on, with the app's setting and with the desktop's setting | pre-merge |

## Steps

1. `shell/Library.qml:794` (label), `:1043` (row button), `:1076` ff. (menu), `:1174` (chat page), `:1724` (tooltip): the tab says "Meetings", "Open" stands in the row menu, "Open chat" on the chat page; both send `session.restore` and show a refusal. Take `restore` out of `ALLOWED` in `shell/tests/buttons.py`. → verify by `smoke.sh` (library part), `keys.sh`, `lint.sh`
   Deps: none
   Traps: `harness-library.qml:395` clicks the row's button and `smoke.sh:292`, `:325` demand the old words: change them to the new way, do not drop them.
   Skills: none
2. `shell/Library.qml:2498-2592` and `:694`, `shell/Overlay.qml:984-1216`: groups, controls by group, search over keys, labels and control words, rows that live on; new `shell/tests/settings.sh` with `harness-settings.qml`, in `ci.sh`; new `shell/tests/settings.py` in `lint.sh`: each key of `Settings::pairs` is in exactly one group, or in a short list of keys shown elsewhere with the reason. → verify by `settings.sh`, `lint.sh`, `smoke.sh`, `live-shots.sh` with the geometry check at 100 and 150%
   Deps: 1
   Traps: the daemon hides managed keys (`src/daemon/session.rs:187`) and the shell hides `overlay_`, `compact_` and `voice_check_paused`; keep both. A field without the keyboard takes a value changed elsewhere; one that is being typed in does not. Locked settings keep their label and stay off. `keep_audio` still asks before it deletes.
   Skills: none
3. new `shell/FadeIn.qml`; `shell/NowCard.qml:79`, `:101`, `shell/ItemsPanel.qml`, `shell/Overlay.qml` (Library): fade in, and one rule for "no motion" that knows both settings. → verify by `settings.sh`, `states.sh`, `log.sh`, `contrast.py --all`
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

None yet.

## Evidence

## Review triage
