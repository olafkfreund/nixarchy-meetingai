//! A streaming speech service over a whole recording (#251): it connects, connects again after a
//! drop, and sends what a dropped connection missed as files. The recording loop calls it and is
//! never kept waiting by the network.

use super::{
    backlog::{Backlog, Piece, Retry, wait},
    *,
};
use crate::ai::recap::mmss;
use std::{collections::HashMap, collections::VecDeque, pin::Pin, task::Poll};

type Connection = Pin<Box<dyn Future<Output = Result<LiveTranscriber, SttError>> + Send>>;

/// How often a piece is sent before its speech counts as lost; how often it may wait for the
/// connection to come back when that failed.
const TRIES: usize = 3;
/// Pieces on their way at the same time.
const AT_ONCE: usize = 2;
/// A service that takes no audio for this long is gone.
const FULL_LIMIT: Duration = Duration::from_secs(10);
/// Gaps closer than this, in seconds, are one gap to the user.
const ONE_GAP: f64 = 2.0;

/// Whether `connection` is there, without waiting for it.
pub(super) async fn ready<T>(connection: &mut Pin<Box<T>>) -> Option<T::Output>
where
    T: Future + ?Sized,
{
    match std::future::poll_fn(|cx| Poll::Ready(connection.as_mut().poll(cx))).await {
        Poll::Ready(result) => Some(result),
        Poll::Pending => None,
    }
}

pub(super) struct Stream {
    /// What this recording was allowed to use when it started.
    config: ProviderConfig,
    meeting: String,
    /// Where the recording starts in the meeting, in seconds.
    offset: f64,
    backlog: Backlog,
    live: Option<LiveTranscriber>,
    connecting: Option<Connection>,
    /// The first attempt is still to come back.
    first: bool,
    retry: Retry,
    again: Option<Instant>,
    /// Between a drop and the next working connection.
    away: bool,
    /// Recognition is over; what comes is not kept.
    over: bool,
    /// Since when the service takes no audio.
    full: Option<Instant>,
    /// Speaker numbers of this connection start here; the next free one.
    speakers: (i64, i64),
    waiting: VecDeque<Piece>,
    files: tokio::task::JoinSet<Result<String, String>>,
    flying: HashMap<tokio::task::Id, Piece>,
    finished: u64,
    /// Lost speech, in seconds of the recording, that the user is still to be told of.
    gaps: Vec<(f64, f64)>,
    /// Speech given up while this connection still had it: its text can come yet.
    pending: Vec<(u8, f64, f64)>,
    /// The service answers but gives no text; the user knows.
    mute: bool,
}

impl Stream {
    pub fn new(config: ProviderConfig, meeting: &str, offset: f64) -> Self {
        let mut stream = Self {
            config,
            meeting: meeting.to_owned(),
            offset,
            backlog: Backlog::new(),
            live: None,
            connecting: None,
            first: true,
            retry: Retry::default(),
            again: None,
            away: false,
            over: false,
            full: None,
            speakers: (0, 0),
            waiting: VecDeque::new(),
            files: tokio::task::JoinSet::new(),
            flying: HashMap::new(),
            finished: 0,
            gaps: Vec::new(),
            pending: Vec::new(),
            mute: false,
        };
        stream.connect();
        stream
    }

    fn connect(&mut self) {
        let config = self.config.clone();
        self.connecting = Some(Box::pin(async move {
            LiveTranscriber::connect_config_with(&config, SttHints::default()).await
        }));
    }

    pub fn push(&mut self, samples: &[f32]) {
        if !self.over {
            self.backlog.push(samples);
        }
    }

    /// Counts finished pieces, for the limits after Stop.
    pub fn finished(&self) -> u64 {
        self.finished
    }

    /// Nothing is left to wait for once the recording has stopped.
    pub fn done(&self) -> bool {
        self.live.is_none()
            && self.connecting.is_none()
            && self.waiting.is_empty()
            && self.flying.is_empty()
    }

    fn lost(&mut self, pieces: impl IntoIterator<Item = Piece>) {
        self.gaps
            .extend(pieces.into_iter().map(|p| (p.start, p.end)));
    }

    /// The parts without text since the last connection worked, as files to send.
    fn miss(&mut self) {
        self.settle();
        let missed = self.backlog.reconnect();
        self.waiting.extend(missed.pieces());
        self.waiting
            .make_contiguous()
            .sort_by(|a, b| a.start.total_cmp(&b.start));
    }

    /// The connection is gone: what it still owed is lost.
    fn settle(&mut self) {
        let pending = self.pending.drain(..).map(|p| (p.1, p.2));
        self.gaps.extend(pending);
    }

    /// Where the current connection began, in seconds of the recording.
    #[cfg(test)]
    pub fn origin(&self) -> f64 {
        self.backlog.origin()
    }
}

/// "12:40 to 13:55, 14:10 to 14:20" for the gaps, joined where they touch.
fn spans(gaps: &mut Vec<(f64, f64)>, offset: f64) -> Option<String> {
    let mut gaps = std::mem::take(gaps);
    gaps.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut joined: Vec<(f64, f64)> = Vec::new();
    for (from, to) in gaps {
        match joined.last_mut() {
            Some(last) if from <= last.1 + ONE_GAP => last.1 = last.1.max(to),
            _ => joined.push((from, to)),
        }
    }
    let text = |(from, to): &(f64, f64)| {
        format!("{} to {}", mmss(from + offset), mmss((to + offset).ceil()))
    };
    let parts: Vec<_> = joined.iter().map(text).collect();
    (!parts.is_empty()).then(|| parts.join(", "))
}

impl Daemon {
    /// One round of the recording loop: `closing` once the recording has stopped.
    pub(super) async fn run_stream(self: &Arc<Self>, s: &mut Stream, closing: bool) {
        // Local-only turned on meanwhile: nothing new may leave this computer.
        if !s.over && s.live.is_none() && {
            let g = self.inner.lock();
            self.local_for(g.db.connection(), Some(&s.meeting))
        } {
            self.end_stream(s, "This meeting is local-only now", false);
            s.files.abort_all();
            let waiting = std::mem::take(&mut s.waiting);
            s.lost(waiting);
        }
        // Without recognition the kept audio is all there is.
        if s.over && !closing && self.inner.lock().audio_writer.is_none() {
            self.error("Recording stopped: there is no speech recognition, and its audio is not kept any more.");
            self.stop_recording_of(&s.meeting);
        }
        if let Some(connection) = &mut s.connecting {
            // The first connection is worth waiting for after Stop; it gets all the audio.
            if closing && !s.first {
                s.connecting = None;
            } else if let Some(result) = ready(connection).await {
                s.connecting = None;
                match result {
                    Ok(live) => self.stream_opened(s, live),
                    Err(error) if error.lasting() => {
                        let first = std::mem::take(&mut s.first);
                        self.end_stream(s, &error.to_string(), first);
                    }
                    Err(error) => self.stream_dropped(s, closing, &error.to_string()),
                }
            }
        }
        if closing {
            s.again = None;
        } else if s.again.is_some_and(|at| Instant::now() >= at) {
            s.again = None;
            s.connect();
        }
        self.feed_stream(s, closing);
        self.drain_stream(s, closing);
        self.keep_to_limit(s, closing);
        // After Stop there is no other connection: what this one left goes as files.
        if closing && s.live.is_none() && s.connecting.is_none() && !s.over {
            s.miss();
        }
        self.send_files(s, closing);
        if !s.away && s.waiting.is_empty() && s.flying.is_empty() {
            self.tell_gaps(s);
        }
    }

    fn stream_opened(self: &Arc<Self>, s: &mut Stream, live: LiveTranscriber) {
        s.live = Some(live);
        s.retry.opened(Instant::now());
        s.full = None;
        if !std::mem::take(&mut s.first) {
            s.miss();
            s.speakers.0 = s.speakers.1;
        }
        if std::mem::take(&mut s.away) {
            self.set_speech_away(false);
            self.emit(
                "notice",
                json!({"text": "Speech recognition is back. Speech from the time without it is added as it is recognised."}),
            );
        }
    }

    /// The connection or the attempt is gone; another one can help.
    fn stream_dropped(self: &Arc<Self>, s: &mut Stream, closing: bool, reason: &str) {
        tracing::warn!(event = "speech_dropped", reason, closing);
        s.live = None;
        s.first = false;
        if closing {
            return;
        }
        s.again = Some(s.retry.failed(Instant::now()));
        if !std::mem::replace(&mut s.away, true) {
            self.end_turns();
            self.set_speech_away(true);
            self.emit(
                "notice",
                json!({"text": "Speech recognition lost its connection. Recording goes on, trying again."}),
            );
        }
    }

    /// Recognition is over for this recording, which goes on when its audio is kept; at the
    /// start (`first`) it ends in any case, while the user is still there to see why.
    fn end_stream(self: &Arc<Self>, s: &mut Stream, reason: &str, first: bool) {
        tracing::warn!(event = "speech_ended", reason);
        s.live = None;
        s.connecting = None;
        s.again = None;
        s.first = false;
        s.over = true;
        // Not known to be lost before now; the end is open when the recording goes on.
        let from = s.backlog.uncovered();
        let missed = s.backlog.reconnect();
        s.settle();
        self.end_turns();
        let (kept, recoverable, stopping) = {
            let g = self.inner.lock();
            let stopping = g
                .recording
                .as_ref()
                .is_none_or(|r| r.stop.load(Ordering::Relaxed));
            (g.audio_writer.is_some(), self.recoverable(&g), stopping)
        };
        if stopping || first || !kept {
            s.lost(missed.pieces());
            self.error(reason);
            self.stop_recording_of(&s.meeting);
            return;
        }
        s.away = false;
        self.set_speech_away(true);
        let mut text = format!(
            "{reason}. Recording goes on, but there is no transcript from {} on.",
            mmss(from + s.offset)
        );
        if recoverable {
            text.push_str(" Transcribe again on the meeting's page can add it later.");
        }
        self.error(text);
    }

    fn stop_recording_of(&self, meeting: &str) {
        let g = self.inner.lock();
        if g.meeting_id.as_deref() == Some(meeting)
            && let Some(r) = &g.recording
        {
            r.stop.store(true, Ordering::Relaxed);
        }
    }

    fn set_speech_away(&self, away: bool) {
        let mut g = self.inner.lock();
        if g.speech_away != away {
            g.speech_away = away;
            self.emit_state(&g);
        }
    }

    /// Nobody will finish these sentences: an answer must not wait for them.
    fn end_turns(&self) {
        let mut g = self.inner.lock();
        let g = &mut *g;
        for channel in [0, 1] {
            let turn = g.live_turns.finish(channel, f64::INFINITY);
            Self::completed_turn(g, channel, turn);
        }
    }

    fn feed_stream(self: &Arc<Self>, s: &mut Stream, closing: bool) {
        // A few at a time, so a backlog never keeps the microphone waiting.
        for _ in 0..32 {
            let Some(live) = &s.live else { return };
            let Some(block) = s.backlog.next_block() else {
                if closing {
                    live.finish();
                }
                return;
            };
            match live.try_push(&block) {
                Ok(true) => {
                    s.backlog.sent(&block);
                    s.full = None;
                }
                Ok(false) => {
                    let since = *s.full.get_or_insert_with(Instant::now);
                    if since.elapsed() >= FULL_LIMIT {
                        self.last_events(s, closing, "Speech service stopped accepting audio");
                    }
                    return;
                }
                // Its own last event says why; read next.
                Err(_) => return,
            }
        }
    }

    fn drain_stream(self: &Arc<Self>, s: &mut Stream, closing: bool) {
        while let Some(live) = &mut s.live {
            match live.try_event() {
                Ok(event) => self.stream_event(s, closing, event),
                Err(mpsc::error::TryRecvError::Empty) => return,
                Err(mpsc::error::TryRecvError::Disconnected) => {
                    self.stream_dropped(s, closing, transcription::STREAM_ENDED);
                }
            }
        }
    }

    /// Give up a connection that still runs, after what it has already said.
    fn last_events(self: &Arc<Self>, s: &mut Stream, closing: bool, reason: &str) {
        while let Some(live) = &mut s.live {
            match live.try_event() {
                Ok(event) => self.stream_event(s, closing, event),
                Err(_) => self.stream_dropped(s, closing, reason),
            }
        }
    }

    fn stream_event(self: &Arc<Self>, s: &mut Stream, closing: bool, event: LiveEvent) {
        let origin = s.backlog.origin();
        let event = match event {
            LiveEvent::Dropped(reason) => return self.stream_dropped(s, closing, &reason),
            LiveEvent::Failed(reason) => return self.end_stream(s, &reason, false),
            LiveEvent::Covered { channel, until } => {
                s.backlog.cover(channel, until);
                s.mute = false;
                s.pending
                    .retain(|p| p.0 != channel || p.2 > until + origin + 0.1);
                return;
            }
            LiveEvent::Transcript(mut line) => {
                if line.is_final {
                    s.backlog.cover(line.channel, line.end);
                }
                line.start += origin;
                line.end += origin;
                line.speaker = line.speaker.map(|n| n + s.speakers.0);
                if line.is_final
                    && let Some(n) = line.speaker
                {
                    s.speakers.1 = s.speakers.1.max(n + 1);
                }
                LiveEvent::Transcript(line)
            }
            LiveEvent::UtteranceEnd {
                channel,
                last_word_end,
            } => LiveEvent::UtteranceEnd {
                channel,
                last_word_end: last_word_end + origin,
            },
            other => other,
        };
        self.handle_live_event(event);
    }

    /// Drop the oldest audio over the limit: first what waits as pieces, then what has no text.
    fn keep_to_limit(self: &Arc<Self>, s: &mut Stream, closing: bool) {
        loop {
            let pieces = s.waiting.iter().chain(s.flying.values());
            let waiting = pieces.map(|p| p.pcm.len()).sum::<usize>();
            if !s.backlog.is_over(waiting) {
                return;
            }
            if let Some(piece) = s.waiting.pop_front() {
                s.lost([piece]);
                continue;
            }
            if s.live.is_some() && s.backlog.oldest_is_unsent() {
                self.last_events(s, closing, "Speech service is far behind");
            }
            let pieces = s.backlog.drop_oldest().pieces();
            if s.live.is_none() {
                s.lost(pieces);
                continue;
            }
            let speech = pieces.iter().map(|p| (p.channel, p.start, p.end));
            s.pending.extend(speech);
            if !pieces.is_empty() && !std::mem::replace(&mut s.mute, true) {
                self.emit(
                    "notice",
                    json!({"text": "The speech service is connected but gives no text."}),
                );
            }
        }
    }

    /// Send what a connection missed, and take in what came back.
    fn send_files(self: &Arc<Self>, s: &mut Stream, closing: bool) {
        while let Some(back) = s.files.try_join_next_with_id() {
            let (id, text) = match back {
                Ok((id, text)) => (id, text),
                Err(error) => (error.id(), Err(error.to_string())),
            };
            let Some(mut piece) = s.flying.remove(&id) else {
                continue;
            };
            match text {
                Ok(text) => {
                    s.finished += 1;
                    let text = text.trim();
                    if !text.is_empty() {
                        let times = (piece.start + s.offset, piece.end + s.offset);
                        self.push_late(&s.meeting, piece.channel, times, text);
                    }
                }
                // The network is gone again: wait for it like the rest.
                Err(_) if s.away && !closing && piece.failed + 1 < TRIES => {
                    piece.failed += 1;
                    s.waiting.push_front(piece);
                }
                Err(error) => {
                    tracing::warn!(event = "speech_piece_lost", error);
                    s.finished += 1;
                    s.lost([piece]);
                }
            }
        }
        // While it is away and may come back, a try is wasted.
        while s.flying.len() < AT_ONCE
            && (!s.away || closing)
            && let Some(piece) = s.waiting.pop_front()
        {
            let (me, config) = (self.clone(), s.config.clone());
            let samples: Vec<f32> = piece.pcm.iter().map(|x| f32::from(*x) / 32767.0).collect();
            let task = s.files.spawn(async move {
                let mut tried = 0;
                loop {
                    match me.recognise(&config, samples.clone(), None).await {
                        Err(_) if tried + 1 < TRIES => {
                            tokio::time::sleep(wait(tried)).await;
                            tried += 1;
                        }
                        result => return result,
                    }
                }
            });
            s.flying.insert(task.id(), piece);
        }
    }

    fn tell_gaps(&self, s: &mut Stream) {
        if let Some(spans) = spans(&mut s.gaps, s.offset) {
            tracing::warn!(event = "transcript_gap", spans);
            self.emit(
                "notice",
                json!({"text": format!("No transcript from {spans}: the speech service could not be reached.")}),
            );
        }
    }

    /// The recording is over: no request outlives it, and what is not done is a gap.
    pub(super) async fn close_stream(self: &Arc<Self>, mut s: Stream) {
        self.last_events(&mut s, true, "The recording ended");
        s.files.shutdown().await;
        let open: Vec<_> = s.flying.drain().map(|(_, piece)| piece).collect();
        s.lost(open);
        if !s.over {
            s.miss();
        }
        let waiting = std::mem::take(&mut s.waiting);
        s.lost(waiting);
        self.tell_gaps(&mut s);
        self.set_speech_away(false);
    }
}
