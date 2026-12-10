---
status: approved
issue: 112
intent: intent/2026-12-10-112-calendar-boundary-split.md
---

# Spec: split back-to-back meetings in one app at the calendar boundary

## Design

A call-owned recording that runs from one linked calendar event into the
next is **marked at the boundary while it runs**, and **split into two
meeting records when it finishes**. One capture, one transcriber, no gap:
the recording itself never stops at the boundary.

### 1. Know the next event during the recording

Today the calendar refresh skips while recording (`session.rs:2085`).
- While a call-owned recording runs, the daemon fetches events once more
  when the current linked event (`g.calendar`, from `calendar::pick`) is
  within 2 minutes of its end. It uses
  `calendar::fetch_range(end - 5 min, end + 15 min)`.
- If gog fails, nothing is split.

`calendar::Event` gains `declined: bool`, read from the attendee with
`"self": true` and `"responseStatus": "declined"`. A declined event never
counts.

### 2. The boundary

**The rule.** A boundary is found when all of these hold:
- the recording is call-owned (`for_call`), not kept, not an interview,
  not local-only;
- the call is still in the same app (no handoff happened);
- a different linked event (`calendar::linked`: it has a conference
  link) that you have not declined starts at time **T**, with T after
  the recording's start and before the recording ends.

**Open question 2 (which next events count):** answered as *any next
event with a conference link*. Matching the link to the app (a Teams link
to the Teams window) is fragile, and the conference-link filter already
decides which events the app links to calls.

**At T:** the daemon emits a notice: "‹next event› started. It will be
saved as a separate meeting." The notice has **Keep as one**.
- **Keep as one** cancels this boundary.
- At most one boundary is pending at a time.
- A later event can add another boundary, so three back-to-back meetings
  give three records.

**Open question 3 (automatic or asked):** answered as *automatic, with
Keep as one*. No merge function is needed, because nothing is split until
the recording finishes.

**Where the split falls (open question 1):** exactly at T.
- A line that starts at or after T belongs to the second meeting, and a
  line that starts before T stays with the first.
- A meeting that runs over into T is split at T anyway. Keep as one is
  the remedy when the first meeting is still going.

The pending boundaries are stored on the meeting row, as a new nullable
JSON column `meetings.split_at`: a list of `{t_ms, event}`, where `event`
holds the event and calendar IDs, never the title. A crash before the
finish therefore keeps them, and the finish reads them.

### 3. The split, when the recording finishes

`finish_recording` (`session.rs:5969`) already finishes the audio and
writes the signal. Before it registers the notes job, with boundaries
pending, it calls a new `meetings::split_at(c, meeting, boundaries)`. In
one transaction, for each boundary in time order:
- **A new meeting row** for the part from T onward. It is named, linked,
  given attendees and glossary from its event (the same helpers
  `record_start` uses for a calendar-named recording), and joined to a
  series as at start.
  - Its start is T and its end is the next boundary or the recording's
    end.
  - It carries the recording's mode and signal.
- **Moved by start time ≥ T:**
  - lines (`meeting_lines`, rowids kept);
  - bookmarks;
  - typed notes;
  - screenshots;
  - the meeting chat's turns, with their time.
- **Items** move when their `source_line` moved. An item with no anchor
  stays with the first meeting.
- **`meeting_note_chunks` of the split meeting are deleted** (as #174
  does), so neither meeting keeps a rolling summary that spans both.
- **The first meeting's end becomes T.**

Then the notes job (`NotesJobKind::Finalize`) is registered for every
resulting meeting in order, so each gets its notes and items from its own
lines only.

**Kept audio (#131)** stays with the first meeting, but **Transcribe
again is not offered on a split meeting**: its audio would cover both.
- Keep meeting audio and Delete audio behave as before.
- The meeting view says "Split from a longer recording".

**Export:** each meeting exports as usual, after its notes.

### 4. What the intent said that this changes (for approval)

- **The first meeting's notes come when the call ends,** not at T. The
  intent said "as if it had been stopped".
- **Live help during the second meeting** uses the first meeting's
  glossary, profile and title until the call ends:
  - the live transcript hint;
  - Parakeet hotwords;
  - the overlay title.

  The stored record is still named and linked from its own event.

These are the price of not switching the live meeting at T. The
alternatives below cost more.

## Alternatives rejected

- **Reuse the different-app handoff** (`session.rs:2621`: stop, and the
  shell restarts after the old transcript drains). It loses the second
  meeting's opening speech for the whole drain time: seconds on Parakeet,
  more on a slow online engine. The intent rules out losing audio.
- **Switch the live meeting at T** (rotate `g.meeting_id` and route late
  lines by time). It meets the intent exactly, but `meeting_id` has about
  130 uses in `session.rs`, plus the audio writer, the live answer state
  and the rolling notes. That is a large, risky change for the two small
  gains in section 4. It can follow later if the delayed notes are a
  problem.
- **Two overlapping recordings** (start the second while the first
  drains). One capture device would need two readers, and there would be
  two decoders under one `DECODE` lock.
- **Meet code only** (the detector's `callTitle`): Meet only, and not
  where back-to-back calls happen.
- **A manual "Split here" in the Library:** it is useful, but it does
  not meet "a new record without asking". The `split_at` function here
  makes it a cheap follow-up.

## Risks

- **A wrong split** when a meeting overruns into a next event you never
  joined: you accepted the event but stayed in the first call.
  - Keep as one is the remedy, and the notice says what will happen.
  - A wrong split cannot be undone after the finish (there is no merge).
- **gog slow or failing during a call:** no boundary, so behaviour is
  unchanged.
- **Moving rows by time:** every table that holds a meeting ID must be
  covered. The plan lists them from the schema and adds a test for each
  table.
  - A missed table leaves rows on the first meeting: a wrong meeting, no
    data loss.
- **The second meeting's series** and Last time come from its event,
  after the finish rather than at T.
- **Recordings started before the upgrade** have no `split_at` and are
  unaffected. The column is added by a guarded ALTER, as before.

Host: p620 only (the owner's machine). No real recordings in testing.

## Verification

- **Unit tests** with fake calendar JSON and fake call readings:
  - a boundary is found only for a linked, non-declined, different
    event, for a call-owned, not-kept, non-interview, non-local
    recording;
  - Keep as one cancels it;
  - three events give two boundaries;
  - no gog means no boundary.
- **`split_at` tests:**
  - lines at T−1 ms and T go to the first and second meeting;
  - each listed table moves by time;
  - items follow their line;
  - chunks are dropped;
  - the first meeting's end is T;
  - a failure in the middle rolls back.
- **A daemon test:** a call-owned recording with synthetic lines on both
  sides of a fake boundary finishes into two meetings. Each gets its own
  notes job, and the stub provider sees only its lines.
- **Shell test:** the notice and Keep as one (fake daemon).
- **`cargo test`, clippy and `nix flake check`** stay green.
- **After deploy:** watch your next back-to-back meetings, and check them
  with `ctl meetings.list`.
