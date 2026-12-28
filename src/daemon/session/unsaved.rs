//! Transcript lines that could not be saved yet (#242). They wait here, in memory only, in the
//! order they were spoken, and are saved when saving works again.

use super::*;
use std::collections::VecDeque;

const MAX_LINES: usize = 2000;
const MAX_BYTES: usize = 8_000_000;
/// One hold of the session lock: this many lines, or this long.
const PART_LINES: usize = 200;
const PART_TIME: Duration = Duration::from_millis(250);
/// The wait for a busy database during a try, instead of `BUSY_WAIT`.
const TRY_WAIT: Duration = Duration::from_millis(100);
#[cfg(not(test))]
const RETRY_EVERY: Duration = Duration::from_secs(5);
#[cfg(test)]
const RETRY_EVERY: Duration = Duration::from_millis(50);
/// All tries together when a recording finishes or the app quits.
const LAST_TRIES: Duration = Duration::from_secs(3);
const NOTIFY_WAIT: Duration = Duration::from_secs(2);

const SHORTENED: &str = "\n[Line shortened in the live view; the complete original is saved.]";
const SHORTENED_UNSAVED: &str =
    "\n[Line shortened in the live view; the complete original is not saved yet.]";
const SHORTENED_LOST: &str =
    "\n[Line shortened in the live view; the complete original could not be saved.]";

/// A finished line, as it is stored. The id is made once, so no try can store it twice.
pub(super) struct NewLine {
    pub id: String,
    pub meeting: String,
    pub who: &'static str,
    pub speaker: Option<i64>,
    pub text: String,
    pub start: f64,
    pub end: f64,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) enum Kept {
    Saved,
    Waits,
    /// Not even in the queue: gone for good.
    Lost,
}

#[derive(Default)]
pub(super) struct Unsaved {
    queue: VecDeque<NewLine>,
    bytes: usize,
    /// Lines of each meeting that did not fit in the queue: gone for good.
    lost: BTreeMap<String, usize>,
    retrying: bool,
    warned: bool,
    warned_lost: bool,
}

impl Unsaved {
    pub fn of<'a>(&'a self, meeting: &'a str) -> impl Iterator<Item = &'a NewLine> {
        self.queue.iter().filter(move |l| l.meeting == meeting)
    }

    pub fn waiting(&self, meeting: &str) -> bool {
        self.of(meeting).next().is_some()
    }

    /// Lines of the meeting that are not stored: waiting and lost.
    pub fn count(&self, meeting: &str) -> usize {
        self.of(meeting).count() + self.lost.get(meeting).copied().unwrap_or(0)
    }

    fn total(&self) -> usize {
        self.queue.len() + self.lost.values().sum::<usize>()
    }

    /// The end of the meeting's last waiting line and the first speaker number above them all.
    pub fn after(&self, meeting: &str) -> (f64, i64) {
        self.of(meeting).fold((0.0, 0), |(end, next), l| {
            (l.end.max(end), l.speaker.map_or(next, |s| next.max(s + 1)))
        })
    }

    /// The meeting was deleted, or its lines were replaced.
    pub fn forget(&mut self, meeting: &str) {
        self.queue.retain(|l| l.meeting != meeting);
        self.bytes = self.queue.iter().map(|l| l.text.len()).sum();
        self.lost.remove(meeting);
    }

    /// False when it does not fit.
    fn add(&mut self, line: NewLine) -> bool {
        if self.queue.len() >= MAX_LINES || self.bytes + line.text.len() > MAX_BYTES {
            *self.lost.entry(line.meeting).or_default() += 1;
            return false;
        }
        self.bytes += line.text.len();
        self.queue.push_back(line);
        true
    }
}

fn lines(count: usize) -> String {
    format!("{count} line{}", if count == 1 { " was" } else { "s were" })
}

/// The text of a line in the live view, and whether it was shortened.
pub(super) fn shown(text: &str, kept: Kept) -> (String, bool) {
    if text.len() <= 32_000 {
        return (text.to_owned(), false);
    }
    let mut out: String = text.chars().take(8000).collect();
    out.push_str(match kept {
        Kept::Saved => SHORTENED,
        Kept::Waits => SHORTENED_UNSAVED,
        Kept::Lost => SHORTENED_LOST,
    });
    (out, true)
}

fn store(c: &rusqlite::Connection, l: &NewLine) -> crate::db::Result<()> {
    meetings::add_line_as(
        c, &l.id, &l.meeting, l.who, l.speaker, &l.text, l.start, l.end,
    )
}

impl Daemon {
    /// Save a line, or keep it for later. Older lines that wait go first.
    pub(super) fn save_line(self: &Arc<Self>, g: &mut Inner, line: NewLine) -> Kept {
        if g.unsaved.queue.is_empty() {
            match store(g.db.connection(), &line) {
                Ok(()) => {
                    self.saving_again(g);
                    return Kept::Saved;
                }
                Err(error) => tracing::warn!(%error, "could not save a transcript line"),
            }
        }
        if !g.unsaved.add(line) {
            g.unsaved.warned = true;
            if !g.unsaved.warned_lost {
                g.unsaved.warned_lost = true;
                self.error("Too much of the transcript waits to be saved. New lines are lost until saving works again: check available disk space and local storage access.");
            }
            return Kept::Lost;
        }
        if !g.unsaved.warned {
            g.unsaved.warned = true;
            self.error("Could not save the transcript. Check available disk space and local storage access. The app keeps trying, but lines that are not saved are lost when it quits.");
        }
        if !g.unsaved.retrying {
            g.unsaved.retrying = true;
            let me = self.clone();
            tokio::spawn(async move {
                loop {
                    tokio::time::sleep(RETRY_EVERY).await;
                    me.save_all_unsaved().await;
                    let mut g = me.inner.lock();
                    if g.unsaved.queue.is_empty() {
                        g.unsaved.retrying = false;
                        return;
                    }
                }
            });
        }
        Kept::Waits
    }

    /// Try the waiting lines from the front. False when none is left or saving still fails.
    fn save_unsaved(&self, g: &mut Inner) -> bool {
        if g.unsaved.queue.is_empty() {
            return false;
        }
        let c = g.db.connection();
        let until = Instant::now() + PART_TIME;
        let _ = c.busy_timeout(TRY_WAIT);
        let mut saved: BTreeMap<String, Vec<String>> = BTreeMap::new();
        let mut more = true;
        for _ in 0..PART_LINES {
            let Some(line) = g.unsaved.queue.front() else {
                more = false;
                break;
            };
            match store(c, line) {
                Ok(()) => saved
                    .entry(line.meeting.clone())
                    .or_default()
                    .push(line.id.clone()),
                Err(error) => {
                    if !matches!(meetings::get(c, &line.meeting), Ok(None)) {
                        tracing::debug!(%error, waiting = g.unsaved.queue.len(), "transcript lines still wait");
                        more = false;
                        break;
                    }
                    // Its meeting was deleted: nothing to save it to.
                    let gone = line.meeting.clone();
                    g.unsaved.forget(&gone);
                    continue;
                }
            }
            if let Some(line) = g.unsaved.queue.pop_front() {
                g.unsaved.bytes -= line.text.len();
            }
            if Instant::now() >= until {
                break;
            }
        }
        if let Err(error) = c.busy_timeout(crate::db::BUSY_WAIT) {
            tracing::warn!(%error, "could not restore the database wait");
        }
        if !saved.is_empty() {
            for entry in &mut g.transcript {
                if entry
                    .pending
                    .as_ref()
                    .is_some_and(|id| saved.values().any(|ids| ids.contains(id)))
                {
                    entry.id = entry.pending.take();
                    if let Some(text) = entry.text.strip_suffix(SHORTENED_UNSAVED) {
                        entry.text = format!("{text}{SHORTENED}");
                    }
                }
            }
            for (meeting, ids) in saved {
                self.emit("transcript.saved", json!({"meeting": meeting, "ids": ids}));
            }
            self.saving_again(g);
        }
        more
    }

    /// Say once that saving works again, after a save that leaves nothing waiting.
    fn saving_again(&self, g: &mut Inner) {
        if !g.unsaved.warned || !g.unsaved.queue.is_empty() {
            return;
        }
        g.unsaved.warned = false;
        g.unsaved.warned_lost = false;
        let lost: usize = g.unsaved.lost.values().sum();
        let mut text = "The transcript is being saved again.".to_owned();
        if lost > 0 {
            text.push_str(&format!(" {} lost.", lines(lost)));
        }
        self.emit("notice", json!({"text": text}));
    }

    /// Try the waiting lines until none is left or saving fails, for at most `LAST_TRIES`.
    pub(super) async fn save_all_unsaved(&self) {
        let until = Instant::now() + LAST_TRIES;
        loop {
            let more = {
                let mut g = self.inner.lock();
                self.save_unsaved(&mut g)
            };
            if !more || Instant::now() >= until {
                return;
            }
            tokio::task::yield_now().await;
        }
    }

    /// The meeting ended with lines that are not stored.
    pub(super) fn tell_unsaved(&self, g: &Inner, meeting: &str) {
        let count = g.unsaved.count(meeting);
        if count > 0 {
            self.meeting_error(
                meeting,
                format!(
                    "{} not saved when the meeting ended. {} may be missing from its notes.",
                    lines(count),
                    if count == 1 { "It" } else { "They" }
                ),
            );
        }
    }

    /// The last try before the app exits. What is left is lost: say how many lines.
    pub(super) async fn quit_unsaved(&self) {
        self.save_all_unsaved().await;
        // Taken out under one lock: the background task can no longer save or report them.
        let count = std::mem::take(&mut self.inner.lock().unsaved).total();
        if count == 0 {
            return;
        }
        tracing::error!(count, "transcript lines were lost: they could not be saved");
        let sent = tokio::process::Command::new(&self.notify_program)
            .args(["-a", "nixarchy-meetingai", "nixarchy-meetingai"])
            .arg(format!(
                "{} lost: the transcript could not be saved before the app closed.",
                lines(count)
            ))
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status();
        if !matches!(tokio::time::timeout(NOTIFY_WAIT, sent).await, Ok(Ok(s)) if s.success()) {
            tracing::warn!("could not show the notification about lost lines");
        }
    }

    /// A waiting line as the live view and `transcript.get` show it: no id yet, so no actions.
    pub(super) fn unsaved_row(names: &BTreeMap<String, String>, line: &NewLine) -> Value {
        let (who, speaker, key) = Self::who(names, line.who, line.speaker);
        let (text, shortened) = shown(&line.text, Kept::Waits);
        json!({"who": who, "speaker": speaker, "speaker_key": key, "text": text, "t0": line.start, "t1": line.end, "id": null, "unsaved": line.id, "edited": false, "bookmarked": false, "shortened": shortened})
    }
}
