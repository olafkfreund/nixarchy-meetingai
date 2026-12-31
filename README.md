# nixarchy-meetingai

A meeting copilot for [Omarchy](https://omarchy.org) on NixOS (Nixarchy). It
listens to your calls, writes a live transcript, answers questions while you
talk, suggests what to ask next, and turns each meeting into notes you can
search later. It runs on your own machine: transcription is local
(Parakeet), and answers come from the AI subscriptions you already have,
or from local models.

[![The app during a team meeting, with the answer to "What should I say?"](docs/video/poster.png)](docs/video/showcase.mp4)

*[Watch the video](docs/video/showcase.mp4) (about a minute, no sound). The meeting is invented and played by a test program.*

- **Daemon:** `nixarchy-meetingai`, a Rust user service that records,
  transcribes, talks to the AI providers and keeps an encrypted local database.
- **UI:** the Omarchy shell plugin `nixarchy.meetingai` (an overlay and a bar
  widget), built with Quickshell and following your Omarchy theme.
- **Agents:** an MCP server, so Claude Code, Codex or agy can read and drive it.

## What it does

**During the call** it writes down what is said. Press **What should I say?** or type a question, and the answer uses
what the meeting has covered so far. Up to three follow-up questions come with it. In a [team meeting](#team-meetings) it also
collects the actions, decisions and open questions as they come up.

![A team meeting: Maya asks what is still open, and the answer appears while the call goes on](docs/images/demo.gif)

The actions, decisions and questions of the same meeting:

![Actions with an owner and a day, a decision and an open question, listed under the transcript](docs/images/items.png)

**When you need the screen**, the compact view keeps the latest question and its answer:

![The compact view: a small card with the last answer](docs/images/compact.png)

**After the call** you get notes you can edit, search and [export](#exporting-meetings), with links to the moments they
come from and how long each speaker talked:

![The library: past meetings on the left, the notes of one of them on the right](docs/images/notes.png)

**Settings** are in groups, and you can search them:

![The Settings tab: models, answers, recording and speech to text under their own headings](docs/images/settings.png)

The names Maya and Jonas in the transcript need a speech engine that tells speakers apart, such as Deepgram. With the
default local engine, everyone on the other side of the call is one speaker.

The app in these pictures is real, but the meeting and its answers are invented, so they
show how it looks and not how good the answers of your AI provider will be. `shell/tests/showcase.sh` makes them again, and
`shell/tests/showcase-video.sh` films the video again in a virtual machine.

## Getting started

### 1. Requirements

- NixOS with Nixarchy (Omarchy shell on Hyprland) and Home Manager.
- PipeWire (for the microphone and the call audio).
- At least one way to get answers (see [Providers](#providers)): a Claude or
  ChatGPT subscription CLI, Antigravity, OpenCode, an Ollama Cloud key, or a
  local [Ollama](https://ollama.com).
- About 1.1 GB of free RAM while Parakeet speech-to-text is loaded (CPU only, no GPU needed).

### 2. Add the flake

```nix
{
  inputs.nixarchy-meetingai = {
    url = "github:olafkfreund/nixarchy-meetingai";
    inputs.nixpkgs.follows = "nixpkgs";
    # Optional: only if you already have this input, so both share one copy.
    inputs.nixarchy-meeting-mode.follows = "nixarchy-meeting-mode";
  };
}
```

Then, in your Home Manager configuration:

```nix
{ inputs, ... }:
{
  imports = [ inputs.nixarchy-meetingai.homeManagerModules.default ];
  programs.nixarchy-meetingai.enable = true;
}
```

Rebuild. This installs the binary, the user service
`nixarchy-meetingai`, the shell plugin, the Parakeet speech model (about
640 MB, downloaded once at build time), the call-detection plugin and a keybinding fragment.

### 3. Two one-time steps

Nixarchy installs plugins but leaves turning them on to you, and your
`bindings.lua` is yours to edit:

```bash
omarchy plugin enable nixarchy.meetingai --section right
```

Add this line to `~/.config/hypr/bindings.lua`:

```lua
pcall(require, "hypr.meetingai-binds")
```

Home Manager prints this line once, at activation, while `bindings.lua`
lacks it.

### 4. Sign in to a provider

Sign in once with the CLI you want to use (details in [Providers](#providers)):

```bash
claude            # Claude subscription
codex login       # ChatGPT subscription
agy               # Antigravity (Google subscription)
opencode auth login
```

### 5. First run

Press `SUPER + ALT + M` to open the overlay. If something is missing (the
service is not running, no provider is ready, speech-to-text is down), a
**Finish setting up** card says what to do next. Then:

1. Pick a mode in the header (see [Modes](#modes)).
2. Press the record button (or `SUPER + ALT + R`). A red dot and **REC**
   show in the overlay, with the recording time on the line at its bottom. The
   bar shows a dot and the time while recording.
3. Ask anything in the composer at the bottom, or let the copilot answer the
   questions the other side asks.
4. Stop (`SUPER + ALT + SHIFT + R`). The notes are written when you stop.

What to press during a call is in [During a meeting](#during-a-meeting); what you get afterwards is in [After the meeting](#after-the-meeting).

## Before a meeting

With the calendar on (`settings.calendarEnabled`), a meeting with a Meet,
Teams or Zoom link gets a notification about 5 minutes before it starts:
"A meeting starts at 10:00", with **Open brief**. The notification names no
one and no title, since it can show on a shared screen. The brief shows the
meeting's title, time and who is invited. For a recurring meeting in a
series, it also shows the last meeting's notes and the open action items
(a local-only meeting shows its items but not its notes). Nothing is sent
to a provider. Set how early with `settings.briefMinutes` (0 to 10; 0 turns
it off). Starting to record closes the brief.

## During a meeting

These are the module's default keys; the overlay controls work too.

| Action | Key | In the overlay |
| --- | --- | --- |
| Open the overlay | `SUPER + ALT + M` | — |
| Start recording | `SUPER + ALT + R` | The record button in the header |
| Stop recording | `SUPER + ALT + SHIFT + R` | The record button again |
| Pause or resume | `SUPER + ALT + SHIFT + H` | — (**Pause/Resume** on the bar's dot) |
| Microphone on or off | `SUPER + ALT + SHIFT + M` | The microphone button in the header |
| System audio on or off | `SUPER + ALT + S` | The speaker button in the header |
| Compact or full view | `SUPER + ALT + SHIFT + W` | The compact button or `Ctrl+.`; **Full view** goes back |
| Ask a question | — | Type in the question box and press `Enter` |
| Get a suggested reply | — | **What should I say?** |
| Send a suggested follow-up | — | `1`, `2` or `3` with the question box empty (the **Ask next** list) |
| Ask about what was just said | `SUPER + ALT + SHIFT + Q` | — |
| Ask about one line | — | The line's **⋯**, then **Ask**; type a question or just press `Enter` |
| Write a typed note | — | A line starting with `-` in the question box |
| Run a recipe | — | `/` in the question box, or **Recipes** on a meeting's page |
| Region screenshot | `SUPER + ALT + SHIFT + S` | The camera button |
| Bookmark this moment | `SUPER + ALT + SHIFT + K` | The line's **⋯**, then **Bookmark** |
| Catch me up | `SUPER + ALT + SHIFT + U` | — |
| Show all keys | — | `F1` in the overlay |
| Copy | — | **Copy** beside **Now**, at the top of the answer, or a line's **⋯**, then **Copy** |

Click the bar's dot for **Start/Stop recording**, **Pause/Resume**, **Open
Meeting AI**, **Meetings** (past meetings), **New** (when not
recording) and **Quit Meeting AI…** (which stops the service, not just the recording). Beside the dot, one chip
at most says **Paused**, **Mic off**, **Sys off** or **Mic + Sys off**, that an answer is ready,
or **Cloud** when chat or speech leaves this machine.

**Copy** sits at the top of the live answer, on each transcript line and on the notes.
While recording, the screen does not blank or lock for idle.

**Compact view.** `SUPER + ALT + SHIFT + W`, the compact button in the
header or `Ctrl+.` shrinks the overlay to the latest question and its
answer (with Copy), top right, next to the call window. It is one thin row
while there is no answer, then as tall as the answer, up to the height you
drag its bottom edge to; a longer answer scrolls. It takes no
keyboard focus, so typing stays in the call, and clicks beside it reach the
call. The card is see-through (turn on `layerRules.blur` to blur what is
behind it), and while recording it shows two moving meters, **You** and
**Them**; a muted or paused side goes flat and grey, and with Reduce
motion each meter shows only the current level. Drag its top bar to move it (double-click resets it); it keeps its
own size and place, and the overlay reopens in the view you used last.
**Full view** (or the same key) goes back. Past meetings, a meeting from
Notes ready and Settings always open the full view.

**Not saved yet.** A transcript line with this mark could not be saved, for
example because the disk is full. The app tries again every few seconds and
removes the mark once the line is saved. Until then the line is only in
memory: quitting, a crash or a power cut loses it. If lines are still
waiting when the meeting ends, or are lost when the app quits, it tells you
how many.

**Typed notes.** While recording, a line that starts with `-` in the
question box is saved as your own note, not asked:
`- Dev 2 owns the migration`. The caption under the box says
"Noted · 12:34". If a file, a quoted line or a screenshot is attached, the
line is asked as usual.
- When the notes are written, each typed note is an anchor. It is
  covered and filled in from what was said around it, and your spelling
  of names and owners wins.
- A meeting's page in the Library lists them under **My notes**, where
  you can add, edit or delete them. After a change, press **Regenerate**.
- The export adds a `## My notes` section to `notes.md`.
- The compact view has no question box: open the full view to type a note.

**Recipes.** Type `/` in the question box to run a saved prompt on the
meeting. **Follow-up email** and **Status update** come built in, and while
recording **Catch me up** comes first. Typing after `/` filters the list;
the arrow keys and `Enter` run one, and `Escape` closes it and keeps your
text. A meeting's page in the Library has **Recipes** too: it opens that
meeting and runs one on it. A recipe sends the meeting's notes, open action
items and typed notes with its prompt, to the provider an ask would use.
Add, edit or delete recipes in the Library's **Prompts** tab under
**Recipes**; **Restore defaults** asks first, then brings the built-in ones
back. Your changes to those are replaced; your own recipes stay.

**Draft in Gmail.** With "Offer to save follow-up emails as Gmail drafts" on
(off by default; `settings.gmailDrafts`) and `gog` signed in, a finished
**Follow-up email** answer gets **Draft in Gmail**. It creates a draft in
your Gmail, addressed to the calendar invite's attendees (you left out),
titled "Follow-up: ‹meeting›". It is never sent: open Gmail, check it and send
it yourself. Agents cannot use it, and interviews are never drafted. If
`gog` cannot be reached or is not signed in, the app checks again about
every 5 minutes, so the button can appear a little later.

To change a key, see [Keybindings](#keybindings). To pick how the copilot behaves, see [Modes](#modes).

## After the meeting

A slow speech engine may still have speech to write down when you stop. It
goes on for up to 2 minutes while text keeps arriving, and gives up after 30
seconds without any. If another recording is waiting to start, it gets 15
seconds; if the app is closing, 60. A notice says when it was cut short, and
**Transcribe again** may then recover the rest if the audio was kept.

When you stop:

- **Notes ready.** A notification offers **Open** (the meeting's notes in
  the Library) and **Copy summary**. A local-only interview gets no Copy
  summary.
- **Not a meeting?** A session with no call app and no calendar event
  during it, and fewer than 10 lines or under 2 minutes, gets "‹title›
  looks like it wasn't a meeting" with **Discard** and **Keep**. Nothing is
  deleted unless you choose Discard; the Library shows the same offer on
  the notes. Interviews are never offered. A session with fewer than 3
  lines keeps its "Session · HH:MM" name instead of getting an AI title.
- **Fix the notes.** If the notes got something wrong, edit them in the
  Library (see **Correct the notes** below).

**The Library.** **Meetings** on the bar's dot, or `SUPER + ALT + SHIFT + L`, opens past meetings. A meeting's page shows its notes, **My notes**, items and bookmarks, with **Regenerate** when something changed and **Open transcript** to bring the meeting back.

**Correct the notes.** **Edit** on a meeting's final notes opens them as Markdown; **Save**
keeps your version, marked **Edited**. Search, "last time", Ask across meetings, the chat,
agents and the next export all use it. **Revert to generated** brings the generated notes
back. **Regenerate** on edited notes asks first, and **Undo** then restores your edit.
Agents cannot edit notes.

**Transcribe again.** With **Keep meeting audio** on, a meeting's page offers
**Transcribe again…** while its audio is kept. It runs the speech engine
chosen in Settings over the whole recording again, then writes the notes
again. Items are kept, with your edits and status, and each moves to the new
line nearest in time; they are not extracted a second time. Speaker names and
"someone in the room" carry over to the new lines that overlap the old ones.
The confirmation says what it costs: your transcript edits are lost,
bookmarks move to the nearest new line, and an online engine receives the
audio. It is not offered for interviews, or when the audio does not cover
the whole meeting (recorded partly without keeping). Until the new transcript
is there, the old transcript and the notes cannot be changed, because the
change would be lost. It is refused, and the
transcript stays as it was, when some lines have no kept audio (for example
after a crash) or when the engine does not support the meeting's language.
**Delete audio** removes the kept audio at once.

**Back-to-back meetings.** With the calendar on, a recording that started
for a call follows the calendar. When the next meeting with a Meet, Teams or
Zoom link starts, and it starts no later than 15 minutes after the current
one ends, a notification says "‹next meeting› started. It will be saved as a
separate meeting." When you stop, the recording becomes one meeting per
calendar event, each with its own title, invitees, series, notes and items.
**Keep as one** on the notification cancels that split. Nothing is split
without the calendar, in interviews, for a recording you started by hand or
chose to keep recording, or for an event you declined. A split meeting is
marked "Split from a longer recording" in the Library, and **Transcribe
again** is not offered for it.

**Ask across meetings.** Type a question in the Library's search field and
press **Ask** (`Enter` still searches). It finds meetings that contain the
question's words, across all meetings or, with a meeting selected, only its
series. The best six send their notes and matching lines to your chat
provider, and the answer cites them: each **Based on** chip opens that
meeting's notes, or the meeting at the cited line. The card says how many
meetings it used and which provider answered (with "cloud" when it left
this machine). Local-only interviews are never included, an answer drawn
from interviews keeps the interview limits (no scores or hiring advice),
and nothing is saved as a chat.

### Find a meeting from the Omarchy menu

`nixarchy-meetingai-menu` lists your recent meetings (up to 40, newest first) in the Omarchy menu's picker. Typing filters them by title and date; full-text search across notes and transcripts stays in the Library. Local-only interviews never appear. Picking one opens its notes in the overlay.

Add it as a row in the Omarchy menu with nixarchy's NixOS option, which leaves your own `~/.config/omarchy/extensions/omarchy-menu.jsonc` alone:

```nix
programs.nixarchy.menu.extraEntries.meetings = { icon = "󰍩"; label = "Meetings"; description = "Find a past meeting"; action = "nixarchy-meetingai-menu"; };
```

To write each meeting's notes to a folder, see [Exporting meetings](#exporting-meetings).

## Modes

Pick one from the mode menu in the header.

| Mode | For | What you get |
| --- | --- | --- |
| **Assist** | any call | answers to the questions asked, suggestions, notes |
| **Interview me** | you are the candidate | short talking points for each question you are asked |
| **Team** | recurring team meetings | actions, decisions and questions pulled out live, linked across a series |
| **Interview someone** | you are the interviewer | a question bank from the CV, follow-up probes, evidence notes |

### Team meetings

Each team meeting belongs to a **series** (for example "Weekly platform
sync"); choose or create one before you record: press the language button
above the question box to find the picker.

- **Items:** actions, decisions and questions appear as you talk, as
  drafts, and are settled when you stop. Edit, mark done, drop, or unlink.
- **Last time:** the previous meeting of the series, its recap and the items
  still open.
- **Earlier task?** When the talk returns to an open item from an earlier
  meeting, a callout offers Discussed, Done or Not related (at most one every
  three minutes).
- **Search:** recaps are searchable together with titles and transcripts.
  Upper and lower case make no difference, also for letters such as å, ø and ö.
- **Fewer, cleaner items.** When you stop, items that say the same thing
  are merged, an action that only restates a decision folds into it, and
  actions nobody took on go under a collapsed **Mentioned (n)** row (also
  in the export). A due phrase that resolves gets its date, as
  `2026-12-10 (next Wednesday)`. Nothing is deleted.
- **Names spelled one way.** Each meeting has a glossary: the calendar
  invite's attendees (through `gog`), the selected profile's terms and
  your transcript corrections. The notes and items prompts get it, and
  owners are written in its spelling. The transcript itself is not
  changed. Online speech engines get it as a hint. Parakeet gets it as
  hotwords only when **Help local transcription spell the meeting's
  names** is on (off by default; Nix `parakeetHotwords`): names then come
  out right more often (26% against 1% of invented names in our test) and
  other words slightly less often (about 1 more error in 100 words). The
  change applies from the next recording or Transcribe again.
- **Series from the calendar.** A recurring calendar meeting with no
  series shows **Make series "‹name›"** (or **Join "‹name›"**) on its
  notes, with "Also add N earlier meetings" from the last 90 days. Later
  occurrences then join the series by themselves when they start, which
  brings in Last time and the open items.

### Interviews you run

The copilot helps you ask; it never judges the candidate.

- **Before:** in Settings, Candidate, create the candidate, attach the CV and
  the job description, and generate a question bank. Every question quotes
  the CV or job text it came from; questions whose quote is not in the
  documents are dropped. Generating again replaces the generated questions you
  have not used yet, but only when at least one new question can be used.
  Edit, reorder, add and delete freely.
- **During:** a question you say aloud is marked asked; mark questions
  covered or skipped and keep an evidence note for each (**Note**). After each answer
  you get one to three follow-up probes that quote what the candidate said.
- **After:** the recap lists each question, what the candidate said and the
  gaps to verify.
- **Limits:** no scores, ratings, rankings, hire or no-hire advice, and no
  guesses about emotion, personality, confidence or honesty. The prompts
  forbid them, and a filter withholds any answer, title, note or generated
  question that contains one (quotes of the candidate's own words excepted).
  This also holds for a meeting recorded in Interviewer mode without a
  candidate.
- **Consent:** recording in this mode always asks you to confirm that the
  candidate has been told. Agents cannot give that consent.
- **Local-only:** switch it on per candidate. Speech-to-text then stays on
  Parakeet (or an OpenAI-compatible server on this machine) and every model call goes to a local Ollama on this machine;
  anything else is refused, and agents cannot read that interview.
- **Deletion:** "Delete candidate…" removes the candidate, their documents,
  questions, the interview's transcript, notes and chats, in one step.

You are responsible for using this lawfully: tell candidates, keep their data
only as long as you need it, and make hiring decisions yourself.

## Providers

| Provider | How to sign in | Live answers |
| --- | --- | --- |
| Claude (subscription) | run `claude` once and log in | yes |
| Antigravity (subscription) | run `agy` once and sign in with Google | typed questions and notes |
| OpenCode | `opencode auth login`; uses any model OpenCode can reach | yes |
| ChatGPT / Codex (subscription) | `codex login`, choose ChatGPT | typed questions and notes |
| Ollama Cloud | an API key (see [Configuration](#configuration)) | yes |
| Ollama (local) | none; uses `127.0.0.1:11434` | yes |
| Custom | presets for OpenRouter, Mistral, Groq, DeepSeek, Together, LM Studio and vLLM, plus your key | yes |

- **Settings, Providers** shows which providers are ready and the command
  to fix the ones that are not.
- **Add provider** (same tab) picks a preset (chat or speech; the local ones
  such as LM Studio and vLLM need no key), lets you change the name, endpoint
  and model, and saves the key in the vault. **Test connection** sends one
  short request to that provider with the key, only when you click it. Your
  providers are listed under **Your providers**, with **Use for chat** or
  **Use for speech** (**Use for chat** sets only the chat provider; the live-answer
  provider stays as it is), **Edit** and **Remove**. Removing the one in use falls
  back to the default; a provider fixed in your Nix settings is not changed.
  Several providers from one preset are allowed (for example two keys).
- **Fallback:** if the chosen provider fails, typed questions try Claude,
  Antigravity, OpenCode, Codex, Ollama Cloud, then Ollama. Live answers skip
  the slower Antigravity and Codex. Notes fall back too. A local Ollama model
  gets up to 5 minutes to load before the next provider is tried.
  A Claude command that sends nothing for 2 minutes, or a Codex or Antigravity
  command for 5 minutes, is stopped and counts as failed.
- **Pictures:** a question with a new picture goes only to providers that can
  read images. If your chosen provider can't, the question is refused and a
  waiting screenshot stays ready to send. Earlier pictures in the chat are left
  out.
- **Cut-off answers:** when an answer reaches the provider's length limit, the
  text stays and the chat says that the answer is incomplete. No other provider
  is asked.
- **Proxies and redirects:** a server at `localhost` or a loopback address is
  always contacted directly, also when `HTTP_PROXY` is set. Redirects are not
  followed: if a server moved, enter its final address.
- The subscription CLIs run without tools, MCP servers or saved sessions; the
  daemon only asks them for text. Keys live in the encrypted local vault and
  never cross the daemon's socket.
- Using a subscription CLI from another program is subject to that
  service's terms and limits.

### Speech-to-text

| Provider | Where it runs | Notes |
| --- | --- | --- |
| Parakeet (default, `parakeet-local`) | in the daemon, on the CPU | NVIDIA Parakeet TDT 0.6B v3; about 1.1 GB RAM while loaded; 25 European languages, detected automatically; optionally takes the meeting's names as hotwords (`settings.parakeetHotwords`) |
| Deepgram (`deepgram-stt`) | cloud | a key in Providers, or an agenix file: `deepgram.keyFile = config.age.secrets.api-deepgram.path;` (a key in Providers wins); `deepgram.region = "eu"` uses `api.eu.deepgram.com`; every request opts out of model improvement |
| OpenAI-compatible (`openai-compatible-stt`) | your server | any server with `/v1/audio/transcriptions` (a whisper server, vLLM, Groq, OpenAI): `settings.speechProvider = "openai-compatible-stt"`, `settings.speechBaseUrl` and `settings.speechModel` (required). whisper.cpp's `whisper-server` works when started with `--inference-path /v1/audio/transcriptions` |

A custom speech record sends only what you configured, so add
`mip_opt_out=true` to its URL to opt out with Deepgram.

OpenAI shuts `whisper-1` down on February 26, 2027. A `whisper-1` model that
points at OpenAI (a saved OpenAI speech provider, or `settings.speechModel`
with an `api.openai.com` `speechBaseUrl`) is moved to `gpt-transcribe` at start,
with a notice. Other servers keep their model. A `settings.speechModel` declared
in Nix must be changed in Nix.

whisper.cpp was removed in favour of Parakeet; the `whisper.*` options now
fail with a message saying so. A saved `whisper-local` choice becomes
`parakeet-local` once, with a notice. For Deepgram or OpenAI-compatible setups
only, set `parakeet.enable = false` to leave the model out of the closure.

### Languages

Parakeet detects the language itself and takes no language input. A meeting's
language (the button above the question box in the meeting view, right side) sets the language of
answers and notes, over the answer language setting, and steers engines that
accept a language. Choosing English clears the choice.

Parakeet has no Norwegian: a Norwegian call on Parakeet comes out wrong, as
Swedish-looking text, and Norwegian is not offered while Parakeet is the engine.
There are two ways to get it: your own NB-Whisper server, or Deepgram.

**Norwegian on your own machine.** Run NB-Whisper as a small server. It costs
nothing per minute and the audio stays on your machine. In your Home Manager
configuration:

<!-- nb-whisper:begin -->
```nix
{ pkgs, lib, ... }:
let
  # NbAiLab/nb-whisper-small, 488 MB, Apache 2.0
  model = pkgs.fetchurl {
    name = "nb-whisper-small.bin";
    url = "https://huggingface.co/NbAiLab/nb-whisper-small/resolve/e9bb5cb83cb74c96239fd506163aa97cff2fce4c/ggml-model.bin";
    hash = "sha256-oPwVVfW9UQRLDqiLubeJHh7jMagIft2wr8OgWDnbSKs=";
  };
in
{
  systemd.user.services.nb-whisper = {
    Unit.Description = "NB-Whisper speech server";
    Install.WantedBy = [ "default.target" ];
    Service = {
      ExecStart = "${lib.getExe' pkgs.whisper-cpp "whisper-server"} -m ${model} -t 16 -l no --host 127.0.0.1 --port 8391 --inference-path /v1/audio/transcriptions";
      Restart = "on-failure";
    };
  };
  programs.nixarchy-meetingai.settings = {
    speechProvider = "openai-compatible-stt";
    speechBaseUrl = "http://127.0.0.1:8391";
    speechModel = "nb-whisper-small";
    speechLanguage = "no";
  };
}
```
<!-- nb-whisper:end -->

Good to know:

- **Check the speech provider in Settings.** The four settings are first
  defaults: a speech provider you chose in the app before stays, and so does the
  place your audio goes to. Choose **OpenAI-compatible speech** there.
- Every call then goes to this Norwegian model. For other languages, choose your
  previous speech provider in Settings; removing the lines from Nix does not
  change it back.
- It got 16.7% of the words wrong on 20 test calls built from recordings of the
  Norwegian parliament ([measured](docs/eval/2026-11-online-speech.md)). The
  model was trained on speech from the same collection, so real calls may come
  out worse. It has not been tried in real calls yet.
- In one test call, with 16 threads on a fast desktop, half of the lines showed
  up within 3 seconds (the other side) or 5 seconds (you), and the server used up
  to 1.3 GB of memory. Change `-t 16` to fit your processor.

**Deepgram** can do Norwegian too, but it sends the audio to the cloud. If you use it,
set `deepgram.region = "eu"` to keep processing in the EU. Every request opts
out of model improvement.

**When the connection to Deepgram drops,** the recording goes on. **No transcript**
in the header shows that recognition is away. The app connects again by itself, and
speech from the time without a connection is added in its place, up to 5 minutes
of it. What could not be recognised is named with its times, for example "No
transcript from 12:40 to 13:55"; the message is not stored, and the notes do not
know about it. Good to know:

- After a drop Deepgram numbers the speakers anew, so give names again. Added
  speech has no speaker number.
- Deepgram may bill the seconds around a drop twice.
- After an error that trying again cannot solve, such as a refused key, the
  recording goes on only if **Keep meeting audio** is on. Otherwise it stops. At
  the start of a recording it always stops.

An own streaming service works the same way. If it takes no files at its address,
the time without a connection stays without a transcript.

The local Norwegian engine (NB-Whisper) was removed. A saved `whisper-nb-local`
choice becomes `parakeet-local` once, with a notice, and a saved Norwegian speech
language is cleared on Parakeet; it stays on Deepgram and other engines that accept
it. The `whisperNb.*` options now fail with a message saying so.

The global `speech_language` setting still exists, in Nix and in the settings search,
mainly for cloud engines. Choosing English in a meeting means "no override", so a global
language still applies, and the picker shows it. A language the engine cannot do, such
as `settings.speechLanguage = "nb"` on Parakeet, is refused when recording starts.
The measurements that led to its removal are in
[docs/eval/2026-11-norwegian-stt.md](docs/eval/2026-11-norwegian-stt.md).

### Fully offline

With Parakeet, transcription is local. Choose Ollama for answers and notes and
nothing leaves the machine while it works; if it fails, the next provider you
have set up is tried. **Local-only** on a candidate prevents that. Large local
models can take a while to load the first time; the answer card shows
"Loading model…" meanwhile.

## Configuration

### Home Manager options

Everything is configured under `programs.nixarchy-meetingai`: the services
(autostart, log level, the Parakeet model), the
Ollama Cloud key and the local Ollama address, the app's settings (as defaults,
or locked with `settings.enforce`), the plugin and call detection, and the
keybindings. The full list is in [Nix options](#nix-options).

Example with an agenix secret and a few settings:

```nix
programs.nixarchy-meetingai = {
  enable = true;
  ollamaCloud.keyFile = "/run/agenix/api-ollama";
  settings = {
    chatProvider = "ollama-cloud";
    chatModel = "gpt-oss:120b";
    speechProvider = "parakeet-local";
  };
};
```

Settings are defaults: applied once, and what you change in the app wins
afterwards (a value you change in Nix is applied once more). With
`settings.enforce = true` they are written at every start and the app shows
them locked with "Set in Nix". Profiles and prompts stay in the app.

### In the app (Settings)

The Settings tab has its settings under the headings Models, Answers and help,
Recording, Speech to text, Your voice, Export, AI agents and Window. The search
field finds a setting by the name you see. Prompts, Profiles and Providers have
tabs of their own.

- **Providers and models:** the provider and model for typed questions and
  for live answers, separately.
- **Pace:** how quickly the copilot answers what the other side asks.
- **Smart follow-ups:** suggested next questions, on or off.
- **Speech:** speech-to-text provider and model, microphone and output device.
  The language is chosen in the meeting view.
- **Help local transcription spell the meeting's names:** gives Parakeet the
  meeting's glossary as hotwords; off by default (see Team meetings).
- **Keep meeting audio** and **Hours to keep meeting audio:** for Transcribe
  again; off by default (see Privacy and data).
- **Text size**, and **Reduce motion**: no fading and no moving marks. The
  desktop's own setting for this counts too.
- **Auto-record calls:** start notes by itself when a call is detected
  (never in Interview someone mode).
- **Let AI agents start recording:** off by default.
- **Prompts:** every prompt per mode, editable, with a reset that asks first.
- **Profiles:** your role, context, documents and a project folder, reused
  across meetings (see below).
- **Research tools:** off by default (see below).
- **Export meetings** and **Export folder:** see below.

### Project folder

Each profile can point at one project folder: a repository, a docs folder,
runbooks. Pick it under **Profiles › Project folder › Choose…**; **Clear**
removes it. The row shows how many files are indexed.

- The folder is read, never changed. It is indexed into
  `project-index.sqlite` beside the database, and changed or deleted files
  are picked up when you select the profile, start a meeting, write the
  notes, or ask (at most once a minute). Lookups never wait for a scan.
  The index is not encrypted. After you choose another folder, nothing from
  the old one is used; the new one is used once it has been read.
- Indexed: text, Markdown, code, config and PDF files (text files up to
  1 MB, PDFs up to 10 MB), at most 5,000 files and 50 MB of text.
- Never indexed: likely secrets (`.env*`, `*.pem`, `*.key`, `*.p12`,
  `*.pfx`, `*.kdbx`, `id_rsa*`, `id_ed25519*`, `.netrc`, `.npmrc`,
  `.pypirc`, files and folders with `credential` or `secret` in the name,
  anything under `.ssh`, `.gnupg` or `.aws`), what `.gitignore` and `.ignore`
  exclude, hidden files, binary files, and `.git`, `target`, `node_modules`, `dist`,
  `build`, `.venv` and `__pycache__`.
- In a repository, `.gitignore` files above the project folder count too, up
  to the repository root. `.ignore` files count from every folder above, and a
  `!name` rule in one brings back a file that `.gitignore` excludes. A folder
  you choose is indexed even if the repository ignores that folder itself.
- In every mode, the best-matching excerpts are added to live answers,
  Ask, recipes and the notes, and the answer cites files as `[path]`.
  **The excerpts are sent to the AI provider you chose**, so keep a secret
  that sits inside an ordinary file out of the folder.
- AI agents can search and read the folder too, with the MCP tools
  `project_search` and `project_read` (`ctl --agent project.search` and
  `project.read`). They read only what the index holds.
- When you delete the profile or clear its folder, the folder's text is
  removed from the index files. What an earlier version left behind is removed
  when the app starts. After you choose another folder, the old one's text is
  removed once the new folder has been read.

### Research tools

With **Research tools** on and the Claude (subscription) provider, a
question you ask, or a recipe you run, may look things up itself. Automatic
live answers and the notes never do.

- Claude gets `project_search` and `project_read` for the project folder,
  your Claude Code skills, and the MCP tools you list in **MCP tools
  research may use**, as `server/tool`, comma separated (for example
  `llm-index/search`). Any other tool is refused.
- It gets no file, shell or edit tools: Claude Code cannot keep its file
  tools inside one folder, so the app gives it its own folder tools instead.
- List read-only tools only: the app cannot tell what a third-party tool
  does.
- A research turn stops after 90 seconds. Other providers ignore the
  setting.

### Exporting meetings

When a meeting finishes, it is written to a folder of plain files, and
written again whenever its notes are regenerated:

```text
<export folder>/2026-10-30 Staff platform interview/
├── notes.md        # summary, action items, decisions, open questions, transcript
├── screenshots/    # the screenshots taken during the meeting
└── documents/      # for an interview: the CV and job description as attached
```

- The first time, the overlay asks where to save them (**Choose folder…**
  or **Not now**). Change it later in Settings, or fix it with
  `settings.exportFolder`. Any folder works, including an Obsidian vault:
  the links are standard Markdown.
- In the Library's Meetings tab, select a meeting to read its notes. On a wide
  card they appear in a column to the right of the list; on a narrow one they
  replace the list, with **Back to sessions** (or Escape) to return. **Open**
  in the row's "⋯" menu brings a meeting or chat back into the live view; so do
  **Open transcript** and **Open chat** on its page.
- **Export now** in the Library exports any meeting on demand. Screenshots
  and original documents are only kept from this version on, so older
  meetings export without them (a document's text is exported as `.md`).
  It also works while notes for another meeting are being written. While the
  meeting itself is being stopped or its own notes are being written, try
  again in a moment; **Regenerate** does not block it.
- A renamed meeting's folder is renamed with it. If you replace the folder
  or restore it from a backup, the app treats it as yours: the next export
  makes a new one, such as `… (2)`, and deleting the meeting leaves the old
  one. The app rewrites `notes.md`, `screenshots/` and `documents/`; any
  other file you put in the folder is left alone.
- The export is the one place meeting data leaves the encrypted database.
  The files are readable by you only, but if the folder syncs, they sync.
  Interviews are exported too (`local_only: true` in the frontmatter marks
  a local-only one). Voice data, keys and settings are never exported.
- The frontmatter carries `attendees` (as `[[Name]]` links, from the
  calendar invite), `series` (`[[Series name]]`) and `tags` (`meetingai`,
  the mode and a series slug), so Obsidian links meetings to people and
  series. Interviews keep `candidate` and never list attendees.

### Automatic screenshots

While recording a call, press the language button above the question box and turn on **Auto screenshots**. It captures the meeting window only (`grim -T`), wherever it is and whatever covers it. It's off by default and has no global setting, so you choose it for each meeting. Auto-record never turns it on.

It needs a meeting-mode that names the call's window (state file schema 2). With an older one, or when there is no meeting window or several windows could be it, it is refused with the reason. While on, it pauses, and says why, when the call ends or a stop countdown runs, the window closes (press it again to pick up the new window), a browser window shows another tab, the window is hidden and not repainting, or the screen is locked. It never falls back to the screen or another window. The manual region screenshot key still lets you drag an area.

It captures every 5 minutes, starting 5 minutes after you turn it on, and twice (after 4 and 10 seconds) when either side says a phrase such as "share my screen", "here's the document" or "next slide". Frames that look almost the same as the last one aren't stored. It stops at 60 per meeting, and switching it off and on doesn't reset that.

The Library lists a meeting's screenshots beside its notes, where you can preview or delete each one.

**What to know before using it:**

- **It captures the meeting window even when you can't see it,** so watch the indicator. Anything shown inside that window is captured, such as a chat in the same Teams window. You also need to be allowed to capture what others share.
- **Automatic screenshots never go to a model.** Agents using MCP can't read or start them. The daemon can't stop other programs running as you, which can ask it for them or read the export folder.
- **A locked screen is never captured.** This relies on `hyprctl locked`, so it needs Hyprland. If the lock state can't be read, nothing is captured and the app warns you once.
- **Local-only interviews refuse it,** and interview mode needs recording consent. If a meeting turns Local-only or no longer has consent, capture stops and the app tells you. Screenshots already taken stay in that meeting and are still included if you export it.
- **Images are full resolution.** On a 2560×1440 screen we measured about 0.6 MB each, so a full 60 is about 40 MB in the database, or about 90 MB for an area across two monitors. Busy or video-heavy frames may be larger.
- **Exports are plain files** named `auto-NN`, and the export folder may sync elsewhere. Deleting a screenshot also removes the app's file from the meeting's export folder. If the app no longer recognises the folder, the picture stays there and the app tells you which folder it is. If the folder is on a disk that is not connected, the picture stays there without a message. Files you changed, or copied under another name, stay. With automatic export off, or if you've since changed the export folder, the notes there keep its caption, and the app tells you. Copies already synced elsewhere are not removed.

### Keybindings

| Action | Key |
| --- | --- |
| Overlay | `SUPER + ALT + M` |
| Start recording | `SUPER + ALT + R` |
| Stop recording | `SUPER + ALT + SHIFT + R` |
| Toggle microphone | `SUPER + ALT + SHIFT + M` |
| Toggle system audio | `SUPER + ALT + S` |
| Region screenshot | `SUPER + ALT + SHIFT + S` |
| Catch me up on the last 5 minutes | `SUPER + ALT + SHIFT + U` |
| Ask about what was just said | `SUPER + ALT + SHIFT + Q` |
| Bookmark this moment | `SUPER + ALT + SHIFT + K` |
| Past meetings | `SUPER + ALT + SHIFT + L` |
| Pause or resume recording | `SUPER + ALT + SHIFT + H` |
| Compact or full view | `SUPER + ALT + SHIFT + W` |

Catch-up and ask open the overlay at the answer. The catch-up window is
`settings.catchUpMinutes` (1 to 60). Each key runs
`omarchy-shell meetingai <catchUp|askRecent|bookmark|meetings|pause|compact>`, and
any key can be set to null under `keybindings`.

`layerRules.blur` and `layerRules.noAnimation` (both off by default) add
Hyprland layer rules for the overlay to the same generated binds file.
`layerRules.noScreenShare` (off by default) hides the overlay from screen
shares and screenshots. In the compact view only the card is hidden; while
the full view is open its whole monitor shows black, so use the compact view
while presenting ([measured](docs/eval/2026-12-screen-share-layer.md) on
Hyprland 0.57).

Inside the overlay: `F1` lists the keys; `1`, `2`, `3` send that suggestion
when there is one and the question box is empty; `Escape` closes a
dialog, then a drawer, then the overlay; everything is reachable with `Tab`.

The transcript is a log: time, speaker, text. Click a speaker's name to change
it; the line's **⋯** has the rest. The line at the bottom shows the state, the
recording time, the model and the keys that work now. The states are **Not
recording**, **Listening**, **Waiting** (asked, no words yet), **Writing**,
**Ready**, **Failed** and **Not connected**. While the service is away the
answer is hidden, unless a question just failed. An error has a red sign in
front.

### Calls

The [nixarchy-meeting-mode](https://github.com/olafkfreund/nixarchy-meeting-mode) plugin is the only
detector; the Home Manager option `callDetection.enable` (on by default) installs it. meetingai reads its
state file `$XDG_RUNTIME_DIR/meeting-mode.json` and reacts to the call state, never to whether Meeting
Mode is switched on (switching it on by hand is not a call).

- **Maybe** is a browser holding the microphone that nothing has confirmed yet. The bar shows a dim dot and
  nothing else.
- **Call** is a call app holding the microphone, or a browser call that a meeting window title, a screen
  share or one minute of continuous microphone confirms (a newer meeting-mode confirms a browser call only by
  its own window's title).
  The bar tooltip and the meeting view name the window taken as the meeting, or say "no meeting window" or
  "several possible windows". The bar shows an outlined dot and a **Take notes?**
  chip with the app's glyph, and a notification with a "Take notes" button. Click the chip to start (it
  names the session after the call window), right-click to dismiss it for this call. The record hotkey and
  `omarchy-shell meetingai offer` do the same. Auto-record calls
  (`settings.autoRecordOnCall`) starts the notes at once instead, except in interviewer mode, where
  consent stays manual and the offer is shown.
- **Call ends** while recording notes that belong to the call (started during it, or, with a newer meeting-mode, already running when it
  started): the bar shows **Notes stop in 30 s · Keep**, which Do Not Disturb cannot hide, and a
  notification with **Keep recording**, which it may. Keep lets the notes run on. If the call comes back within the 30 s, nothing
  stops. Notes that don't belong to the call get a "Stop notes" offer instead. The daemon decides this
  itself, so it works without the shell and from the CLI. If a call in a different app (another window
  class) starts while the notes still belong to the old call, the old notes stop at once; when they are
  saved, the new call gets its own notes, or the offer to start them. Two meetings in a row in the same
  app share one note.
- **No sound:** after `settings.inactivityStopMinutes` (default 10, 0 for off) with no microphone sound and
  no call, the same 30 s countdown stops the notes. During a call it only shows **No sound for N min · Stop
  notes**, and stops after three times that with no sound on either side, for apps that keep the microphone
  after the meeting.
- **No detector:** if the state file is still missing 30 seconds after start, Settings says "Call
  detection is off: enable the meeting-mode plugin" with the command. A state file whose writer has
  exited is ignored.

**Calendar (optional, off by default).** With `settings.calendarEnabled` the daemon runs
`gog calendar events` (read-only, with your own `gog` login) for now plus or minus ten minutes, every five
minutes while idle and whenever the call state changes. An event with a Meet, Teams or Zoom link names the
session, also when the answer comes after the recording began (unless you named it yourself), and is written to `$XDG_RUNTIME_DIR/nixarchy-meetingai/calendar.json` (mode 0600) for meeting-mode to
use as a confirmer. A missing or logged-out `gog` is silently skipped. If the
lookup of an event's attendees fails, it is tried again at the next check.

**Privacy.** Window and event titles stay in memory, the two runtime files and the session name. They are
never written to logs or notifications (log lines and notifications name only the app).

The old meeting-mode `onStart` and `onEnd` hooks that called `ctl record.start` are no longer needed: remove
them.

## Ask your agents

`programs.nixarchy-meetingai.skills.enable` (default on) installs a `meetingai`
skill for Claude Code, Codex and agy. Ask "show me my latest meeting notes",
"what did we agree about X" or "search my meetings for Y"; the agent reads them
through `nixarchy-meetingai ctl --agent`, which the app enforces: it refuses
every command except reads and never shows local-only interviews. What it reads goes to that agent's
own provider. An agent can find a meeting of any age by words in its title.

With "Let AI agents change items and speaker names" on in Settings (or
`settings.mcpAllowWrite = true`), an agent may also update and add action
items and name speakers. Ask "file my open action items as GitHub issues": the
agent files each one with its own tools and records the link on the item, which
then shows **Filed ↗** in the Library and the items panel. It skips items that
are already filed. The switch is off by default, and only you can turn it on. The skill links into `~/.claude/skills`, `~/.agents/skills` and
`~/.gemini/antigravity/skills`; an existing file at one of those paths makes
activation fail, so move it first or set `skills.enable = false`.
An agent's question never takes or sends an image.

An agent never gets your images. It can read the text around them: your
questions, the answers and follow-up suggestions, which can name an image's
file. That's what an agent can already read about anything else. Starting a new
session or reopening a meeting from an agent keeps a screenshot that's waiting
for your question.

The agent flag is chosen by the caller: any program running as you can reach
the daemon without it. It keeps an agent that follows the skill away from
local-only interviews, and to reads unless you turn on the switch above; it is
not a sandbox for software you do not trust.

## Nix options

Generated by `nix build .#docs` (a flake check keeps it current).

<!-- nix-options:begin -->
## programs\.nixarchy-meetingai\.enable



Whether to enable the nixarchy-meetingai daemon, its Quickshell plugin and local speech-to-text\.



*Type:*
boolean



*Default:*

```nix
false
```



*Example:*

```nix
true
```



## programs\.nixarchy-meetingai\.package



The nixarchy-meetingai package\.



*Type:*
package



*Default:*

```nix
nixarchy-meetingai.packages.${system}.default
```



## programs\.nixarchy-meetingai\.autostart

Start the services with the graphical session\.



*Type:*
boolean



*Default:*

```nix
true
```



## programs\.nixarchy-meetingai\.callDetection\.enable



Also install the nixarchy-meeting-mode plugin (call detection) through ` programs.nixarchy.plugins `,
unless you already declare a ` nixarchy.meeting-mode ` entry there\. Needs nixarchy; ignored without it\.



*Type:*
boolean



*Default:*

```nix
true
```



## programs\.nixarchy-meetingai\.deepgram\.keyFile



Path to a Deepgram key file, read by the daemon at runtime\. A vault key takes precedence\.



*Type:*
null or string



*Default:*

```nix
null
```



*Example:*

```nix
"/run/agenix/deepgram"
```



## programs\.nixarchy-meetingai\.deepgram\.region



Deepgram API region: ` eu ` processes audio in the EU\. Both regions opt out of model improvement\.



*Type:*
null or one of “us”, “eu”



*Default:*

```nix
null
```



## programs\.nixarchy-meetingai\.echoCancel\.enable



Load PipeWire’s WebRTC echo canceller with the default sink’s monitor as the reference and
expose the result as the ` meetingai-echo-cancel-source ` source, which the daemon records as the
microphone when present\. The system default source is not changed\.
It takes effect after PipeWire restarts or at the next login
(` systemctl --user restart pipewire pipewire-pulse wireplumber `)\.



*Type:*
boolean



*Default:*

```nix
true
```



## programs\.nixarchy-meetingai\.extraEnvironment



Extra environment for the daemon service\. Never put secrets here: it lands in the Nix store\.



*Type:*
attribute set of string



*Default:*

```nix
{ }
```



*Example:*

```nix
{
  HTTPS_PROXY = "http://proxy:3128";
}
```



## programs\.nixarchy-meetingai\.keybindings



Hyprland keys, written to ` ~/.config/hypr/meetingai-binds.lua `:
overlay, record, stop, mic, system, screenshot, catchup (catch me up on
the last minutes), ask (about what was just said), bookmark (this
moment), meetings (past meetings), pause (pause or resume) and compact
(switch between the compact answer view and the full overlay)\.
Load it from bindings\.lua with ` pcall(require, "hypr.meetingai-binds") `;
activation prints that line once when bindings\.lua lacks it\.
Set an entry to null to drop it\.



*Type:*
attribute set of (null or string)



*Default:*

```nix
{
  ask = "SUPER + ALT + SHIFT + Q";
  bookmark = "SUPER + ALT + SHIFT + K";
  catchup = "SUPER + ALT + SHIFT + U";
  compact = "SUPER + ALT + SHIFT + W";
  meetings = "SUPER + ALT + SHIFT + L";
  mic = "SUPER + ALT + SHIFT + M";
  overlay = "SUPER + ALT + M";
  pause = "SUPER + ALT + SHIFT + H";
  record = "SUPER + ALT + R";
  screenshot = "SUPER + ALT + SHIFT + S";
  stop = "SUPER + ALT + SHIFT + R";
  system = "SUPER + ALT + S";
}
```



## programs\.nixarchy-meetingai\.layerRules\.blur



Whether to enable blur behind the overlay (a Hyprland layer rule in ` ~/.config/hypr/meetingai-binds.lua `)\.



*Type:*
boolean



*Default:*

```nix
false
```



*Example:*

```nix
true
```



## programs\.nixarchy-meetingai\.layerRules\.noAnimation



Whether to enable no open or close animation for the overlay (a Hyprland layer rule in ` ~/.config/hypr/meetingai-binds.lua `)\.



*Type:*
boolean



*Default:*

```nix
false
```



*Example:*

```nix
true
```



## programs\.nixarchy-meetingai\.layerRules\.noScreenShare



Whether to enable hiding the overlay from screen shares and screenshots (a Hyprland ` no_screen_share ` layer rule in
` ~/.config/hypr/meetingai-binds.lua `, checked on Hyprland 0\.57)\. In the compact view only the
card is hidden\. While the full view is open, its whole monitor shows black in shares and
screenshots, because the full view’s surface covers the monitor: use the compact view while
presenting\.



*Type:*
boolean



*Default:*

```nix
false
```



*Example:*

```nix
true
```



## programs\.nixarchy-meetingai\.logLevel



Daemon log level (` RUST_LOG ` for the daemon’s own crate)\.



*Type:*
one of “error”, “warn”, “info”, “debug”, “trace”



*Default:*

```nix
"info"
```



## programs\.nixarchy-meetingai\.ollama\.url



Address of the Ollama server, ` https://... ` or ` http:// ` on localhost, 127\.0\.0\.1 or \[::1]
(anything else is refused by an assertion, since the app would hide the provider)\. It wins
over a base URL stored in the app\. Only a loopback address counts as local for
local-only interviews\.



*Type:*
string



*Default:*

```nix
"http://127.0.0.1:11434"
```



## programs\.nixarchy-meetingai\.ollamaCloud\.environmentFile



File with ` OLLAMA_API_KEY=... `, read by the daemon service (systemd ` EnvironmentFile `)\.
Give a path outside the Nix store; the key is never copied into the store\.
Without it, add the key in the Library, Providers tab\.



*Type:*
null or string



*Default:*

```nix
null
```



*Example:*

```nix
"/run/secrets/ollama-cloud.env"
```



## programs\.nixarchy-meetingai\.ollamaCloud\.keyFile



File holding only the Ollama Cloud key (for example an agenix secret)\. The daemon reads
this path itself (` NIXARCHY_MEETINGAI_OLLAMA_KEY_FILE `), so the key never enters the Nix
store; a missing file just means no key (logged once at warn)\. It wins over ` environmentFile `
and the key added in the app; do not set both options\.



*Type:*
null or string



*Default:*

```nix
null
```



*Example:*

```nix
"/run/agenix/ollama-cloud"
```



## programs\.nixarchy-meetingai\.parakeet\.enable



Give the daemon the local Parakeet speech model (640 MB in the closure)\. Turn off only for Deepgram or OpenAI-compatible setups; the daemon then reports Parakeet as not ready\.



*Type:*
boolean



*Default:*

```nix
true
```



## programs\.nixarchy-meetingai\.parakeet\.model



The Parakeet speech model for ` speechProvider = "parakeet-local" `: a directory with ` encoder.int8.onnx `, ` decoder.int8.onnx `, ` joiner.int8.onnx ` and ` tokens.txt ` (NVIDIA Parakeet TDT 0\.6B v3, CC-BY-4\.0)\. The daemon gets it as ` NIXARCHY_MEETINGAI_PARAKEET_DIR `\. Once Parakeet has been used the model stays loaded (about 1\.1 GB RAM) while the daemon runs\.



*Type:*
package



*Default:*

```nix
pkgs.callPackage ./nix/parakeet-model.nix { }
```



## programs\.nixarchy-meetingai\.plugin\.enable



Install the Quickshell plugin: through ` programs.nixarchy.plugins ` when nixarchy is imported,
else into ` ~/.config/omarchy/plugins `\. Enabling it in the shell and placing its bar
widget stay a one-time step (` omarchy plugin enable nixarchy.meetingai `)\.



*Type:*
boolean



*Default:*

```nix
true
```



## programs\.nixarchy-meetingai\.settings\.audioKeepHours



Hours kept meeting audio lives after its meeting (default 24)\.



*Type:*
null or integer between 1 and 168 (both inclusive)



*Default:*

```nix
null
```



## programs\.nixarchy-meetingai\.settings\.autoRecordOnCall



Start recording when a call begins\.



*Type:*
null or boolean



*Default:*

```nix
null
```



## programs\.nixarchy-meetingai\.settings\.autoResponse



Which utterances get an automatic answer\.



*Type:*
null or one of “off”, “questions”, “pauses”



*Default:*

```nix
null
```



## programs\.nixarchy-meetingai\.settings\.briefMinutes



Minutes before a calendar meeting with a call link that a brief is offered (default 5; 0 turns it off)\.



*Type:*
null or integer between 0 and 10 (both inclusive)



*Default:*

```nix
null
```



## programs\.nixarchy-meetingai\.settings\.calendarEnabled



Name sessions from the calendar (read-only, through ` gog `; off by default)\.



*Type:*
null or boolean



*Default:*

```nix
null
```



## programs\.nixarchy-meetingai\.settings\.captureExcludeApps



Apps whose audio is left out of system capture, comma-separated (default: Nixi, the voice assistant); empty records all\.



*Type:*
null or string



*Default:*

```nix
null
```



## programs\.nixarchy-meetingai\.settings\.catchUpMinutes



Minutes of the meeting the catch-up key summarises (default 5)\.



*Type:*
null or integer between 1 and 60 (both inclusive)



*Default:*

```nix
null
```



## programs\.nixarchy-meetingai\.settings\.chatModel



Model for chat answers\.



*Type:*
null or string



*Default:*

```nix
null
```



## programs\.nixarchy-meetingai\.settings\.chatProvider



Provider for chat answers\.



*Type:*
null or string



*Default:*

```nix
null
```



## programs\.nixarchy-meetingai\.settings\.enforce



Without this the values above are defaults: applied once, and the app wins afterwards
(a changed Nix value is applied once more)\. With it they are written at every start and
the app shows them locked with “Set in Nix”\.

A default that you remove and later add back with the same value is not applied again
(the app remembers a hash of each value it has applied)\. To force it, change the value
or set this option\.



*Type:*
boolean



*Default:*

```nix
false
```



## programs\.nixarchy-meetingai\.settings\.exportFolder



Folder for exported meeting notes, screenshots and documents (plain files; readable by you only)\.



*Type:*
null or string



*Default:*

```nix
null
```



## programs\.nixarchy-meetingai\.settings\.extra



Settings without a typed option, by key, as strings\. Never a secret (` api_key ` is refused)\.



*Type:*
attribute set of string



*Default:*

```nix
{ }
```



*Example:*

```nix
{
  capture_delay_seconds = "3";
}
```



## programs\.nixarchy-meetingai\.settings\.gmailDrafts



Offer to save a follow-up email as a Gmail draft through ` gog `; never sent (off by default)\.



*Type:*
null or boolean



*Default:*

```nix
null
```



## programs\.nixarchy-meetingai\.settings\.inactivityStopMinutes



Stop notes after this many minutes with no sound (0 is off)\.



*Type:*
null or integer between 0 and 240 (both inclusive)



*Default:*

```nix
null
```



## programs\.nixarchy-meetingai\.settings\.keepAudio



Keep meeting audio, encrypted, for a short time to transcribe again (off by default; about 230 MB per hour)\.



*Type:*
null or boolean



*Default:*

```nix
null
```



## programs\.nixarchy-meetingai\.settings\.liveModel



Model for automatic live answers\.



*Type:*
null or string



*Default:*

```nix
null
```



## programs\.nixarchy-meetingai\.settings\.liveProvider



Provider for automatic live answers\.



*Type:*
null or string



*Default:*

```nix
null
```



## programs\.nixarchy-meetingai\.settings\.mcpAllowRecord



Let MCP clients start recording\.



*Type:*
null or boolean



*Default:*

```nix
null
```



## programs\.nixarchy-meetingai\.settings\.mcpAllowWrite



Let AI agents change items and speaker names (default off)\.



*Type:*
null or boolean



*Default:*

```nix
null
```



## programs\.nixarchy-meetingai\.settings\.meetingMode



Meeting mode\.



*Type:*
null or one of “general”, “interview”, “team_meeting”, “interviewer”



*Default:*

```nix
null
```



## programs\.nixarchy-meetingai\.settings\.parakeetHotwords



Give local Parakeet the meeting’s names and terms as hotwords (off by default; names come out right more often, other words slightly less; applies from the next recording)\.



*Type:*
null or boolean



*Default:*

```nix
null
```



## programs\.nixarchy-meetingai\.settings\.reduceMotion



Reduce motion\.



*Type:*
null or boolean



*Default:*

```nix
null
```



## programs\.nixarchy-meetingai\.settings\.responseLanguage



Answer language (` Auto ` follows the question)\.



*Type:*
null or string



*Default:*

```nix
null
```



## programs\.nixarchy-meetingai\.settings\.responseLength



Answer length\.



*Type:*
null or one of “Short”, “Medium”, “Auto”



*Default:*

```nix
null
```



## programs\.nixarchy-meetingai\.settings\.responsePace



How soon automatic answers start\.



*Type:*
null or one of “Fast”, “Balanced”, “Relaxed”



*Default:*

```nix
null
```



## programs\.nixarchy-meetingai\.settings\.smartFollowUps



Suggest follow-up questions\.



*Type:*
null or boolean



*Default:*

```nix
null
```



## programs\.nixarchy-meetingai\.settings\.speechBaseUrl



Base URL for OpenAI-compatible speech; must be set for that provider\.



*Type:*
null or string



*Default:*

```nix
null
```



## programs\.nixarchy-meetingai\.settings\.speechLanguage



Speech language code; empty detects it\.



*Type:*
null or string



*Default:*

```nix
null
```



## programs\.nixarchy-meetingai\.settings\.speechModel



Speech-to-text model\.



*Type:*
null or string



*Default:*

```nix
null
```



## programs\.nixarchy-meetingai\.settings\.speechProvider



Speech-to-text provider (` parakeet-local ` (the default), ` deepgram-stt `, or ` openai-compatible-stt `)\.



*Type:*
null or string



*Default:*

```nix
null
```



## programs\.nixarchy-meetingai\.settings\.textScale



Overlay text size in percent\.



*Type:*
null or integer between 80 and 160 (both inclusive)



*Default:*

```nix
null
```



## programs\.nixarchy-meetingai\.skills\.enable



Link the ` meetingai ` agent skill into ` ~/.claude/skills `, ` ~/.agents/skills ` (Codex)
and ` ~/.gemini/antigravity/skills ` (agy), so they can read your meetings through ` ctl `\.
Existing files at those paths make activation fail\.



*Type:*
boolean



*Default:*

```nix
true
```



## programs\.nixarchy-meetingai\.speakerModel



The speaker-embedding model (3D-Speaker CAM++, Apache-2\.0, 28 MB) used to tell the owner’s voice from others in the room\. The daemon gets the file path as ` MEETINGAI_SPEAKER_MODEL `; it is only loaded once a voice sample exists\.



*Type:*
package



*Default:*

```nix
pkgs.callPackage ./nix/speaker-model.nix { }
```


<!-- nix-options:end -->

## Use from AI agents

`nixarchy-meetingai mcp` is an MCP server over stdio; the daemon must be
running. Register it once per client:

```bash
claude mcp add --scope user meetingai -- nixarchy-meetingai mcp
codex mcp add meetingai -- nixarchy-meetingai mcp
agy mcp add meetingai nixarchy-meetingai mcp
```

Tools: `meeting_status`, `transcript_get`, `current_answer`, `ask`,
`meetings_list`, `meeting_notes`, `meeting_items`, `series_list`,
`notes_regenerate`, `session_new`, `session_restore`, `record_start`,
`record_stop`, `settings_set`, `items_update`, `items_create`,
`speakers_rename`. Resources: `meeting://current/transcript`,
`meeting://{id}/transcript`, `meeting://{id}/notes`.

- `record_start` is refused unless you turn on "Let AI agents start
  recording"; agents cannot change that setting, the API key, or give
  interview consent.
- `settings_set` can switch Interviewer mode on, but only you can switch it off.
- `items_update`, `items_create` and `speakers_rename` are refused unless you
  turn on "Let AI agents change items and speaker names". They never delete,
  and in an interview they cannot write an assessment of the candidate, not
  even as a speaker name. While Interviewer mode is on, or a
  candidate is linked, this holds for every meeting, and a date such as 9/12
  counts as a score; agents should write 2026-12-09.
- Local-only interviews are invisible to agents. While one is open,
  `meeting_status` says only whether a recording is running.
- The overlay shows a quiet notice when an agent records or asks something.
- Whatever an agent reads goes to that agent's own provider.

The same commands work from a shell: `nixarchy-meetingai ctl state.get`.

## Privacy and data

- Audio is transcribed locally and not stored; transcripts, notes and keys are
  kept in an encrypted database in your data directory.
- **Links in answers.** A link in an answer opens only when it is a web
  address (`http` or `https`). Links to files or other apps do nothing,
  because the text comes from a model.
- **Apps left out of system audio.** The apps in "Leave out these apps' audio"
  (default `Nixi`, the voice assistant; `settings.captureExcludeApps`) are not
  recorded as the other side: system audio then records each other app's
  stream separately. If that cannot work, all system audio is recorded and a
  notice says so. Clear the setting to record the whole output as before.
- **Keep meeting audio** (off by default; Nix `keepAudio`) keeps a meeting's
  audio for a short time so it can be transcribed again. It is kept
  encrypted (AES-256-GCM, its own key beside the database key) in the data
  directory's `audio` folder, about 230 MB per hour of meeting. It is
  deleted after **Hours to keep meeting audio** (24 by default, 1–168; Nix
  `audioKeepHours`), counted from the meeting's end. It is also deleted when
  you delete the meeting, press **Delete audio**, or turn the setting off
  (which deletes all kept audio, after asking). Audio whose keep time runs
  out while it is being transcribed again is kept until that is done; turning
  the setting off deletes it at once. A local-only interview's
  audio is never kept, and turning local-only on deletes what was kept. The
  header shows **Audio kept** while a recording's audio is being kept.
- Text goes to a cloud provider only when you choose one; local-only
  interviews never do.
- Agents read only, unless you turn on "Let AI agents change items and speaker
  names". That switch covers an agent's own edits to items and speaker names
  in meetings that are not local-only. It does not cover what the app does
  itself, such as making the notes and items when an agent stops a recording
  or regenerates notes.
- Delete a meeting in the Library's Meetings tab, from its "⋯" menu. The names you gave its speakers go
  with it. Delete an interview's data with "Delete candidate…".
- A database from before encryption is converted once. The old unencrypted
  file is replaced, not wiped, so its contents can stay recoverable from
  free disk space. Use full-disk encryption if that matters to you.

### Back up and restore meeting history

A Markdown export is separate from a history backup. To keep searchable
transcripts, notes, and stored attachments, back up `nixarchy-meetingai.db`
and its matching `.db.key` inside an independently encrypted archive. Keep
the age identity needed to decrypt the archive somewhere you can recover.
The provider vault, settings, and plaintext exports are separate files.

Finish recording, stop the daemon with `systemctl --user stop nixarchy-meetingai`,
and close any manually started copy. Keep it stopped until the backup completes.
If the WAL is nonempty, open and stop the daemon cleanly before retrying. Use
an absolute, unused backup path and your own age public recipient.

```bash
meetingai_backup=/absolute/path/meeting-history.tar.age
meetingai_recipient=age1replace_with_your_public_recipient

(
  set -euo pipefail
  umask 077
  : "${XDG_RUNTIME_DIR:?Set XDG_RUNTIME_DIR to the active daemon runtime directory}"
  data="${XDG_DATA_HOME:-$HOME/.local/share}/nixarchy-meetingai"
  db=nixarchy-meetingai.db
  if nixarchy-meetingai ctl state.get >/dev/null 2>&1; then
    echo "The daemon is still running. Backup aborted." >&2
    exit 1
  fi
  for file in "$data/$db" "$data/$db.key"; do
    if [[ ! -f "$file" || -L "$file" ]]; then
      echo "Expected a regular file at $file. Backup aborted." >&2
      exit 1
    fi
  done
  test ! -s "$data/$db-wal" || { echo "The WAL is nonempty. Backup aborted." >&2; exit 1; }
  pending=$(mktemp -- "$meetingai_backup.XXXXXXXX") || exit 1
  trap 'rm -f -- "$pending"' EXIT
  tar -C "$data" -cf - -- "$db" "$db.key" |
    age -r "$meetingai_recipient" > "$pending" || exit 1
  ln -- "$pending" "$meetingai_backup"
)
```

Restore into a new private profile first. Set `meetingai_identity` to the
path of your age identity file. The extractor below accepts exactly the two
expected regular files, and a failed decryption or extraction discards the
staging profile.

```bash
meetingai_identity=/absolute/path/to/age-identity.txt
meetingai_stage=$(
  set -euo pipefail
  umask 077
  data_root="${XDG_DATA_HOME:-$HOME/.local/share}"
  mkdir -p -- "$data_root" || exit 1
  stage=$(mktemp -d -- "$data_root/meetingai-restore.XXXXXXXX") || exit 1
  trap 'rm -rf -- "$stage"' EXIT
  mkdir "$stage/nixarchy-meetingai" || exit 1
  age -d -i "$meetingai_identity" "$meetingai_backup" |
    python3 -c '
import pathlib, shutil, sys, tarfile

destination = pathlib.Path(sys.argv[1])
expected = {"nixarchy-meetingai.db", "nixarchy-meetingai.db.key"}
with tarfile.open(fileobj=sys.stdin.buffer, mode="r|") as archive:
    for member in archive:
        if member.name not in expected or not member.isfile():
            raise ValueError("unexpected archive member")
        if member.name.endswith(".key") and member.size != 32:
            raise ValueError("invalid database key length")
        if member.size == 0:
            raise ValueError("empty archive member")
        with (destination / member.name).open("xb") as output:
            shutil.copyfileobj(archive.extractfile(member), output)
        expected.remove(member.name)
if expected:
    raise ValueError("archive is missing the database or its key")
while sys.stdin.buffer.read(64 * 1024):
    pass
' "$stage/nixarchy-meetingai" || exit 1
  trap - EXIT
  printf '%s\n' "$stage"
) || unset meetingai_stage
```

To verify the pair, start a temporary daemon with
`XDG_DATA_HOME=$meetingai_stage` and a distinct private `XDG_RUNTIME_DIR`
created with `mktemp -d`. Use the same variables for
`nixarchy-meetingai ctl session.list` and confirm a known transcript or search
result in that profile. If the daemon cannot open the database, keep the
existing profile. Stop the temporary daemon with `ctl quit` and wait for it
to exit before using the staged files. Check that
`$meetingai_stage/nixarchy-meetingai/nixarchy-meetingai.db-wal` is absent or empty.
If it is nonempty, cleanly reopen and stop the temporary daemon or extract
the archive again. Keep the staged directory private.

For an in-place restore, stop the normal daemon again. Move only its database,
key, and any matching WAL/SHM files into a private rollback directory on the
same filesystem. Move the verified staged database and key into their place.
Leave other files in the original directory, including the provider vault.
Start the daemon once both files are installed. If interrupted or verification
fails, keep the daemon stopped, set aside the replacement files, and restore
the complete original database and matching key with their original sidecars.

## Troubleshooting

```bash
nixarchy-meetingai doctor
```

This checks the daemon, speech, the chosen AI providers, the calendar, the
overlay plugin and the keys, and says what to do about each problem. It changes
nothing, and ends with exit code 1 when it finds a problem. To look yourself:

```bash
systemctl --user status nixarchy-meetingai
journalctl --user -u nixarchy-meetingai -e
nixarchy-meetingai ctl providers.status
```

- **Overlay says the daemon is not running:** start the service with
  `systemctl --user start nixarchy-meetingai`.
- **A provider is "not logged in":** run its sign-in command from the table.
- **No bar widget:** run the `omarchy plugin enable` step again.
- **Keys do nothing:** check the `pcall` line in `bindings.lua`.

## Development

```bash
devenv shell -- cargo test --workspace
devenv shell -- bash shell/tests/smoke.sh
nix build .#default
```

The shell tests run in a private, invisible sway session, so they never open
windows on your desktop; set `MEETINGAI_ON_DESKTOP=1` to watch one.
`tools/provider-probe.py` asks every provider one question through a
throwaway daemon. Design notes live in `intent/`, `spec/` and `plan/`.

### Continuous integration

`.github/workflows/ci.yml` runs on every push and pull request, with three
jobs that need only Nix:

| Job | Runs |
|---|---|
| `rust` | `cargo test --workspace` (with `CI=1`), clippy with `-D warnings`, rustfmt check, in `nix develop` |
| `nix` | `nix flake check -L`: the Home Manager module checks, the package and plugin builds, the overlay against the real daemon (`shell-real`), and the README options match |
| `shell` | `nix build .#checks.x86_64-linux.shell -L`: lint, smoke, states, log, settings, keys, every `live-shots.sh` scenario at 100 % and 150 % with the geometry check, and contrast, in a headless sway |

Run the same things locally with `nix develop -c cargo test --workspace`,
`nix develop .#shell -c bash shell/tests/ci.sh` and `nix flake check`.
Requiring these checks on `main` is a follow-up once CI has been green for
two weeks.

`.github/workflows/audit.yml` runs `cargo audit` on `Cargo.lock` every Monday,
and on demand from the Actions tab. A red run means a dependency has a known
vulnerability, or the scan itself failed: the log says which, and names the
fixed version when there is one. It never runs on a pull request.

## License and history

MIT (see `LICENSE`).

The project started from lennette (AGPL-3.0) by parazeeknova. Every line of
that code has since been rewritten clean-room (issue #3): `tools/origin-lines.sh`
counts no line by its authors, so the AGPL no longer applies and the code is
MIT. Releases before the rewrite remain under AGPL-3.0.
