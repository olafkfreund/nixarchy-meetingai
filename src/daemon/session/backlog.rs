//! The audio a streaming speech service has not given text for yet (#251): what a dropped
//! connection missed is taken from here. No locks and no tasks; the recording loop owns it.

use std::{
    collections::VecDeque,
    time::{Duration, Instant},
};

use crate::{
    audio::SAMPLE_RATE,
    speech::stt::transcription::{BatchChunks, pcm16},
};

const RATE: usize = SAMPLE_RATE as usize;

/// Most audio kept, in seconds, with what waits to be sent as files.
#[cfg(not(test))]
const KEEP: usize = 5 * 60;
#[cfg(test)]
const KEEP: usize = 12;
/// Audio over the limit goes in steps this long, so speech in it can be recognised as such.
const STEP: usize = RATE * KEEP / 30;
/// Most audio handed to a connection at once: 100 ms.
const BLOCK: usize = RATE / 10;

/// Places are counted in sample pairs since the start of the recording.
pub(super) struct Backlog {
    /// Left (you) and right (the others) in turn, from `start` on.
    pcm: VecDeque<i16>,
    start: usize,
    /// Up to where each side has its final text, or is given up.
    covered: [usize; 2],
    /// Where the current connection began, and what it gets next.
    origin: usize,
    next: usize,
}

/// Audio that is not coming back through a connection; a side that has its text is silent.
pub(super) struct Missed {
    start: usize,
    pcm: Vec<i16>,
}

/// Speech of one side to send as a file, with its time in the recording.
pub(super) struct Piece {
    pub channel: u8,
    pub start: f64,
    pub end: f64,
    /// 16-bit like the backlog: one second of one side is half a second of it in memory.
    pub pcm: Vec<i16>,
    /// How often it came back unrecognised.
    pub failed: usize,
}

impl Missed {
    /// The speech in it.
    pub fn pieces(&self) -> Vec<Piece> {
        let mut splitter = BatchChunks::default();
        let mut pieces = splitter.push(&self.pcm);
        pieces.extend(splitter.finish());
        let at = seconds(self.start);
        let piece = |(channel, start, end, samples): (u8, f64, f64, Vec<f32>)| Piece {
            channel,
            start: start + at,
            end: end + at,
            pcm: pcm16(&samples).collect(),
            failed: 0,
        };
        pieces.into_iter().map(piece).collect()
    }
}

fn seconds(place: usize) -> f64 {
    place as f64 / RATE as f64
}

impl Backlog {
    pub fn new() -> Self {
        Self {
            pcm: VecDeque::new(),
            start: 0,
            covered: [0; 2],
            origin: 0,
            next: 0,
        }
    }

    fn end(&self) -> usize {
        self.start + self.pcm.len() / 2
    }

    /// The time in the recording at which the current connection's clock is zero.
    pub fn origin(&self) -> f64 {
        seconds(self.origin)
    }

    pub fn push(&mut self, samples: &[f32]) {
        self.pcm.extend(pcm16(samples));
    }

    /// What the current connection gets next; [`Self::sent`] once it has taken it.
    pub fn next_block(&mut self) -> Option<Vec<i16>> {
        let from = (self.next - self.start) * 2;
        let to = self.pcm.len().min(from + BLOCK * 2);
        (to > from).then(|| self.pcm.range(from..to).copied().collect())
    }

    pub fn sent(&mut self, block: &[i16]) {
        self.next += block.len() / 2;
    }

    /// The current connection gave all final text of `channel` before `until`, in its own time.
    pub fn cover(&mut self, channel: u8, until: f64) {
        if !until.is_finite() || until <= 0.0 {
            return;
        }
        // It cannot know more than it was sent.
        let place = self
            .origin
            .saturating_add((until * RATE as f64) as usize)
            .min(self.next);
        let side = &mut self.covered[usize::from(channel.min(1))];
        *side = place.max(*side);
        let done = self.covered[0].min(self.covered[1]);
        if done > self.start {
            self.pcm.drain(..(done - self.start) * 2);
            self.start = done;
        }
    }

    /// Take the audio from the start up to `to`.
    fn take(&mut self, to: usize) -> Missed {
        let start = self.start;
        let mut pcm: Vec<i16> = self.pcm.drain(..(to - start) * 2).collect();
        for (side, covered) in self.covered.iter_mut().enumerate() {
            for pair in pcm.as_chunks_mut::<2>().0.iter_mut().take(*covered - start) {
                pair[side] = 0;
            }
            *covered = to.max(*covered);
        }
        self.start = to;
        self.next = self.next.max(to);
        Missed { start, pcm }
    }

    /// Everything without text; a connection that opens now starts after it.
    pub fn reconnect(&mut self) -> Missed {
        let missed = self.take(self.end());
        self.origin = self.start;
        self.next = self.start;
        missed
    }

    /// The start of the audio without text, in seconds.
    pub fn uncovered(&self) -> f64 {
        seconds(self.start)
    }

    /// Whether there is more than may be kept, with `waiting` samples of one side in pieces.
    pub fn is_over(&self, waiting: usize) -> bool {
        (self.pcm.len() + waiting) / 2 >= RATE * KEEP + STEP
    }

    /// Whether the oldest audio reaches into what the current connection was not sent. Its clock
    /// would be wrong after that.
    pub fn oldest_is_unsent(&self) -> bool {
        self.next < self.start + STEP
    }

    /// Give up the oldest audio.
    pub fn drop_oldest(&mut self) -> Missed {
        self.take(self.end().min(self.start + STEP))
    }
}

/// When to try again: after 1, 2, 4, 8 and then every 15 seconds, and from 1 again once a
/// connection has worked for 30.
#[derive(Default)]
pub(super) struct Retry {
    failures: usize,
    opened: Option<Instant>,
}

#[cfg(not(test))]
const SECOND: Duration = Duration::from_secs(1);
#[cfg(test)]
const SECOND: Duration = Duration::from_millis(20);

/// The wait after this many failures.
pub(super) fn wait(failures: usize) -> Duration {
    SECOND * [1, 2, 4, 8, 15][failures.min(4)]
}

impl Retry {
    pub fn opened(&mut self, now: Instant) {
        self.opened = Some(now);
    }

    /// The connection, or the attempt, failed at `now`: when to try again.
    pub fn failed(&mut self, now: Instant) -> Instant {
        if self
            .opened
            .take()
            .is_some_and(|at| now.duration_since(at) >= SECOND * 30)
        {
            self.failures = 0;
        }
        let at = now + wait(self.failures);
        self.failures += 1;
        at
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `seconds` of a tone, or of silence, for each side.
    fn sound(seconds: f64, you: bool, others: bool) -> Vec<f32> {
        (0..(seconds * RATE as f64) as usize)
            .flat_map(|i| {
                let tone = if i / 40 % 2 == 0 { 0.4 } else { -0.4 };
                [you, others].map(|on| if on { tone } else { 0.0 })
            })
            .collect()
    }

    fn send_all(b: &mut Backlog) -> usize {
        let mut sent = 0;
        while let Some(block) = b.next_block() {
            b.sent(&block);
            sent += block.len() / 2;
        }
        sent
    }

    fn times(missed: &Missed) -> Vec<(u8, f64, f64)> {
        let round = |t: f64| (t * 10.0).round() / 10.0;
        let pieces = missed.pieces();
        pieces
            .iter()
            .map(|p| (p.channel, round(p.start), round(p.end)))
            .collect()
    }

    #[test]
    fn each_side_misses_what_has_no_text() {
        let mut b = Backlog::new();
        b.push(&sound(4.0, true, true));
        assert_eq!(send_all(&mut b), 4 * RATE);
        b.cover(0, 3.0);
        b.cover(1, 1.0);
        // An older or impossible time changes nothing.
        for until in [0.5, -1.0, f64::NAN, f64::INFINITY] {
            b.cover(0, until);
        }
        let missed = b.reconnect();
        let found = times(&missed);
        assert_eq!(found.len(), 2, "{found:?}");
        for (channel, start, end) in found {
            let from = if channel == 0 { 3.0 } else { 1.0 };
            assert!((start - from).abs() <= 0.1, "{channel} {start}");
            assert!((end - 4.0).abs() <= 0.1, "{channel} {end}");
        }
        assert!((b.origin() - 4.0).abs() < 1e-9);
        assert!(b.next_block().is_none());
    }

    #[test]
    fn a_new_connection_counts_from_its_own_start() {
        let mut b = Backlog::new();
        b.push(&sound(2.0, true, true));
        send_all(&mut b);
        b.reconnect();
        b.push(&sound(2.0, true, true));
        send_all(&mut b);
        // One second into the second connection is the third second of the recording.
        b.cover(0, 1.0);
        b.cover(1, 99.0);
        let found = times(&b.reconnect());
        assert_eq!(found.len(), 1, "{found:?}");
        assert!(
            found[0].0 == 0 && (found[0].1 - 3.0).abs() <= 0.1,
            "{found:?}"
        );
    }

    #[test]
    fn audio_that_was_not_sent_is_missed_too_and_silence_is_not() {
        let mut b = Backlog::new();
        b.push(&sound(1.0, false, false));
        b.push(&sound(1.0, false, true));
        let block = b.next_block().unwrap();
        assert_eq!(block.len(), BLOCK * 2);
        // Not taken: the same block comes again.
        assert_eq!(b.next_block().unwrap(), block);
        let found = times(&b.reconnect());
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0].0, 1);
    }

    #[test]
    fn only_the_oldest_goes_at_the_limit() {
        let mut b = Backlog::new();
        b.push(&sound(KEEP as f64, true, false));
        assert!(!b.is_over(0));
        b.push(&sound(1.0, true, false));
        assert!(b.is_over(0) && b.oldest_is_unsent());
        send_all(&mut b);
        assert!(!b.oldest_is_unsent());
        let lost = b.drop_oldest();
        assert_eq!((lost.start, lost.pcm.len()), (0, STEP * 2));
        assert_eq!(lost.pieces().len(), 1, "speech, so the user is told");
        while b.is_over(0) {
            b.drop_oldest();
        }
        assert!(b.pcm.len() / 2 < RATE * KEEP + STEP);
        assert!(b.pcm.len() / 2 > RATE * KEEP - STEP);
        // Pieces that wait take up room.
        assert!(b.is_over(RATE * 4));
        // A silent side is nothing to tell.
        let mut quiet = Backlog::new();
        quiet.push(&sound(KEEP as f64 + 1.0, false, false));
        assert!(quiet.drop_oldest().pieces().is_empty());
    }

    #[test]
    fn waits_grow_until_a_connection_has_worked() {
        let now = Instant::now();
        let mut r = Retry::default();
        let mut waits = || {
            r.opened(now);
            (r.failed(now + SECOND) - now - SECOND).as_millis() / SECOND.as_millis()
        };
        assert_eq!([(); 6].map(|()| waits()), [1, 2, 4, 8, 15, 15]);
        r.opened(now);
        assert_eq!(r.failed(now + SECOND * 30), now + SECOND * 31);
        // An attempt that never opened keeps growing.
        assert_eq!(r.failed(now), now + SECOND * 2);
    }
}
