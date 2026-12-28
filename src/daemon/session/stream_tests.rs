//! Tests for recording through a speech connection that drops (#251). The fake service hears
//! numbered sounds, live and as files, and answers with their numbers.

use super::{stream::Stream, *};
use futures_util::{SinkExt, StreamExt};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
};
use tokio_tungstenite::tungstenite::{
    Message as Frame,
    protocol::{CloseFrame, frame::coding::CloseCode},
};

const RATE: usize = audio::SAMPLE_RATE as usize;

fn level(n: u32) -> f32 {
    if n == 0 { 0.0 } else { (n + 4) as f32 / 64.0 }
}

fn number(sample: i16) -> u32 {
    let n = (f32::from(sample) / 32767.0 * 64.0).round() as u32;
    n.saturating_sub(4)
}

/// What the fake service does with one connection.
#[derive(Clone, Copy)]
enum Conn {
    /// Refuse it with this status.
    Status(u16),
    /// Give text, and close with this code as soon as this number is heard.
    Until(u32, CloseCode),
    /// Take audio, answer pings, give no text.
    Mute,
    /// Give no text until this number is heard, then all of it.
    Slow(u32),
    /// Give text, but at the end close without the last of it.
    Curt,
    /// Open it and never read or answer again.
    Dead,
    Talk,
}

#[derive(Default)]
struct Heard {
    /// Connections asked for.
    dials: usize,
    live: Vec<u32>,
    files: Vec<u32>,
    requests: usize,
}

struct Service {
    config: ProviderConfig,
    heard: Arc<Mutex<Heard>>,
    files_work: Arc<AtomicBool>,
    files_answer: Arc<AtomicBool>,
}

impl Service {
    /// Goes through `script`, then gives text on every further connection.
    async fn start(script: Vec<Conn>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mut config = ProviderConfig::new("deepgram-stt", "test-key", "nova-3");
        config.base_url = format!("http://{}/v1/listen", listener.local_addr().unwrap());
        let heard = Arc::new(Mutex::new(Heard::default()));
        let files_work = Arc::new(AtomicBool::new(true));
        let files_answer = Arc::new(AtomicBool::new(true));
        let (h, work, answer) = (heard.clone(), files_work.clone(), files_answer.clone());
        tokio::spawn(async move {
            let mut script = script.into_iter();
            while let Ok((tcp, _)) = listener.accept().await {
                let mut first = [0; 4];
                while tcp.peek(&mut first).await.is_ok_and(|n| n > 0 && n < 4) {}
                if &first == b"POST" {
                    tokio::spawn(file(tcp, h.clone(), work.clone(), answer.clone()));
                } else {
                    h.lock().dials += 1;
                    let conn = script.next().unwrap_or(Conn::Talk);
                    tokio::spawn(talk(tcp, conn, h.clone()));
                }
            }
        });
        Self {
            config,
            heard,
            files_work,
            files_answer,
        }
    }
}

async fn file(
    mut tcp: TcpStream,
    heard: Arc<Mutex<Heard>>,
    work: Arc<AtomicBool>,
    answer: Arc<AtomicBool>,
) {
    let mut request = Vec::new();
    let body = loop {
        let mut part = vec![0; 65536];
        let n = tcp.read(&mut part).await.unwrap_or(0);
        if n == 0 {
            return;
        }
        request.extend_from_slice(&part[..n]);
        let Some(end) = request.windows(4).position(|w| w == b"\r\n\r\n") else {
            continue;
        };
        let head = String::from_utf8_lossy(&request[..end]).to_lowercase();
        let length: usize = head
            .lines()
            .find_map(|l| l.strip_prefix("content-length: "))
            .unwrap()
            .parse()
            .unwrap();
        if request.len() >= end + 4 + length {
            break request.split_off(end + 4);
        }
    };
    heard.lock().requests += 1;
    while !answer.load(Ordering::Relaxed) {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    let mut numbers: Vec<u32> = body[44..]
        .as_chunks::<2>()
        .0
        .iter()
        .map(|b| number(i16::from_le_bytes(*b)))
        .collect();
    numbers.dedup();
    numbers.retain(|n| *n > 0);
    let (status, body) = if work.load(Ordering::Relaxed) {
        heard.lock().files.extend(&numbers);
        let text: Vec<_> = numbers.iter().map(u32::to_string).collect();
        let reply =
            json!({"results": {"channels": [{"alternatives": [{"transcript": text.join(" ")}]}]}});
        (200, reply.to_string())
    } else {
        (500, String::new())
    };
    let head = format!(
        "HTTP/1.1 {status} x\r\ncontent-type: application/json\r\nconnection: close\r\ncontent-length: {}\r\n\r\n",
        body.len()
    );
    let _ = tcp.write_all((head + &body).as_bytes()).await;
}

async fn talk(mut tcp: TcpStream, conn: Conn, heard: Arc<Mutex<Heard>>) {
    if let Conn::Status(status) = conn {
        let _ = tcp.read(&mut [0; 4096]).await;
        let head = format!("HTTP/1.1 {status} x\r\ncontent-length: 0\r\n\r\n");
        let _ = tcp.write_all(head.as_bytes()).await;
        return;
    }
    let mut ws = tokio_tungstenite::accept_async(tcp).await.unwrap();
    if matches!(conn, Conn::Dead) {
        std::future::pending::<()>().await;
    }
    // One result: `n` was said on `side` between two frames of this connection. 0 is silence.
    let result = |side: usize, n: u32, from: usize, to: usize| {
        let text = if n == 0 { String::new() } else { n.to_string() };
        let words = if n == 0 {
            json!([])
        } else {
            json!([{"word": text, "speaker": 0}])
        };
        let (from, to) = (from as f64 / RATE as f64, to as f64 / RATE as f64);
        Frame::text(
            json!({"type": "Results", "channel_index": [side, 2], "start": from, "duration": to - from,
                "is_final": true, "speech_final": n > 0,
                "channel": {"alternatives": [{"transcript": text, "words": words}]}})
            .to_string(),
        )
    };
    let (mut at, mut open) = (0, [(0, 0); 2]);
    let (mut held, mut slow) = (Vec::new(), matches!(conn, Conn::Slow(_)));
    while let Some(Ok(message)) = ws.next().await {
        match message {
            Frame::Binary(pcm) => {
                for frame in pcm.as_chunks::<4>().0 {
                    for side in 0..2 {
                        let n = number(i16::from_le_bytes([frame[side * 2], frame[side * 2 + 1]]));
                        let (was, from) = open[side];
                        if n == was {
                            continue;
                        }
                        open[side] = (n, at);
                        if n > 0 {
                            heard.lock().live.push(n);
                        }
                        slow &= !matches!(conn, Conn::Slow(last) if n >= last);
                        if slow {
                            held.push(result(side, was, from, at));
                            continue;
                        }
                        for frame in held.drain(..) {
                            let _ = ws.send(frame).await;
                        }
                        if !matches!(conn, Conn::Mute)
                            && ws.send(result(side, was, from, at)).await.is_err()
                        {
                            return;
                        }
                        if let Conn::Until(last, code) = conn
                            && n == last
                        {
                            let reason = CloseFrame {
                                code,
                                reason: "".into(),
                            };
                            let _ = ws.close(Some(reason)).await;
                            while let Some(Ok(_)) = ws.next().await {}
                            return;
                        }
                    }
                    at += 1;
                }
            }
            Frame::Text(t) if t.contains("CloseStream") => {
                if !matches!(conn, Conn::Mute | Conn::Curt) {
                    for (side, (n, from)) in open.into_iter().enumerate() {
                        let _ = ws.send(result(side, n, from, at)).await;
                    }
                }
                let _ = ws.close(None).await;
                while let Some(Ok(_)) = ws.next().await {}
                return;
            }
            _ => {}
        }
    }
}

/// A meeting that is being recorded.
async fn meeting(d: &Arc<Daemon>, keep: bool, offset: f64) -> (String, Arc<AtomicBool>) {
    d.handle(
        "settings.set",
        json!({"key": "keep_audio", "value": keep}),
        None,
    )
    .await
    .unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    let mut g = d.inner.lock();
    let m = meetings::start(
        g.db.connection(),
        "t",
        "meeting",
        "",
        None,
        MeetingMode::General,
    )
    .unwrap();
    g.meeting_id = Some(m.clone());
    g.meeting_offset = offset;
    g.recording = Some(Recording {
        started: Instant::now(),
        since_ms: now_ms(),
        stop: stop.clone(),
        speech: None,
        local: false,
        for_call: false,
        call_class: String::new(),
        call_identity: None,
        kept: false,
        handled_since: None,
        paused_at: None,
        paused: Duration::ZERO,
        pause: crate::audio::microphone::PauseGate::new(),
        signal: false,
        pre: None,
        ended: None,
        start_waiting: false,
    });
    d.open_audio_writer(&mut g, &m);
    (m, stop)
}

/// The stored lines of a meeting by time: who, speaker, text and start.
fn stored(d: &Daemon, meeting: &str) -> Vec<(String, Option<i64>, String, f64)> {
    let g = d.inner.lock();
    let mut query = g
        .db
        .connection()
        .prepare("SELECT who,speaker,text,start_time FROM meeting_lines WHERE meeting_id=?1 ORDER BY start_time")
        .unwrap();
    let rows = query.query_map([meeting], |r| {
        Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
    });
    rows.unwrap().map(Result::unwrap).collect()
}

/// The stream of one recording, fed by the test in place of a microphone.
struct Bench {
    d: Arc<Daemon>,
    service: Service,
    s: Option<Stream>,
    meeting: String,
    stop: Arc<AtomicBool>,
    offset: f64,
    at: usize,
    /// Number, side and start of what was said.
    said: Vec<(u32, usize, f64)>,
    /// Where connections began: only there may a sound be cut in two.
    cuts: Vec<f64>,
    events: broadcast::Receiver<Value>,
    told: Vec<Value>,
}

impl Bench {
    async fn start(script: Vec<Conn>) -> Self {
        Self::with(script, true, 0.0).await
    }

    async fn with(script: Vec<Conn>, keep: bool, offset: f64) -> Self {
        let d = super::command_tests::daemon();
        let service = Service::start(script).await;
        let (meeting, stop) = meeting(&d, keep, offset).await;
        let events = d.subscribe();
        let s = Some(Stream::new(service.config.clone(), &meeting, offset));
        Self {
            d,
            service,
            s,
            meeting,
            stop,
            offset,
            at: 0,
            said: Vec::new(),
            cuts: Vec::new(),
            events,
            told: Vec::new(),
        }
    }

    async fn step(&mut self) {
        let closing = self.stop.load(Ordering::Relaxed);
        let s = self.s.as_mut().unwrap();
        self.d.run_stream(s, closing).await;
        self.cuts.push(s.origin() + self.offset);
        self.cuts.dedup();
        while let Ok(event) = self.events.try_recv() {
            self.told.push(event);
        }
        tokio::time::sleep(Duration::from_millis(2)).await;
    }

    /// Both sides for `tenths` of a second, a number or silence each.
    async fn mix(&mut self, sides: [u32; 2], tenths: usize) {
        for (side, n) in sides.into_iter().enumerate() {
            if n > 0 && !self.said.iter().any(|s| s.0 == n) {
                self.said
                    .push((n, side, self.at as f64 / RATE as f64 + self.offset));
            }
        }
        for _ in 0..tenths {
            let block = sides.map(level).repeat(RATE / 10);
            self.s.as_mut().unwrap().push(&block);
            self.at += RATE / 10;
            self.step().await;
        }
    }

    /// Odd numbers are yours, even ones the others'.
    async fn say(&mut self, numbers: impl IntoIterator<Item = u32>) {
        for n in numbers {
            let sides = if n % 2 == 1 { [n, 0] } else { [0, n] };
            self.mix(sides, 4).await;
            self.mix([0, 0], 1).await;
        }
    }

    async fn until(&mut self, what: &str, done: impl Fn(&Self) -> bool) {
        let began = Instant::now();
        while !done(self) {
            assert!(began.elapsed() < Duration::from_secs(30), "waiting: {what}");
            self.step().await;
        }
    }

    async fn end(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        self.step().await;
        self.until("the end", |b| b.s.as_ref().unwrap().done())
            .await;
        self.close().await;
    }

    async fn close(&mut self) {
        let s = self.s.take().unwrap();
        self.d.close_stream(s).await;
        while let Ok(event) = self.events.try_recv() {
            self.told.push(event);
        }
    }

    fn away(&self) -> bool {
        self.d.inner.lock().speech_away
    }

    /// The texts of the notices and errors so far that contain `part`.
    fn messages(&self, part: &str) -> Vec<String> {
        self.told
            .iter()
            .filter_map(|e| e["text"].as_str().or(e["message"].as_str()))
            .filter(|t| t.contains(part))
            .map(str::to_owned)
            .collect()
    }

    /// The numbers with a line; each once, on its side and at its time. Only a sound that a new
    /// connection cut in two may have a line for each part.
    fn lines(&self) -> Vec<u32> {
        let mut all: Vec<u32> = Vec::new();
        for (who, _, text, start) in stored(&self.d, &self.meeting) {
            let numbers: Vec<u32> = text.split(' ').map(|n| n.parse().unwrap()).collect();
            for n in &numbers {
                let said = self.said.iter().find(|s| s.0 == *n).unwrap();
                assert_eq!(who, ["me", "them"][said.1], "{n}");
            }
            let said = self.said.iter().find(|s| s.0 == numbers[0]).unwrap();
            let late = start - said.2;
            assert!(
                (-0.15..0.4).contains(&late),
                "{numbers:?}: {start} {said:?}"
            );
            for n in numbers {
                let from = self.said.iter().find(|s| s.0 == n).unwrap().2;
                let cut = self.cuts.iter().any(|c| *c > from && *c < from + 0.4);
                if !(cut && all.contains(&n)) {
                    all.push(n);
                }
            }
        }
        all.sort_unstable();
        all
    }

    fn assert_complete(&self) {
        let mut said: Vec<u32> = self.said.iter().map(|s| s.0).collect();
        said.sort_unstable();
        assert_eq!(self.lines(), said);
        assert_eq!(self.messages("No transcript"), Vec::<String>::new());
    }
}

const LOST: &str = "lost its connection";
const BACK: &str = "is back";

#[tokio::test]
async fn dropped_connection_loses_no_speech() {
    let mut b = Bench::start(vec![Conn::Until(5, CloseCode::Error)]).await;
    b.say(1..=6).await;
    b.until("the new connection", |b| !b.messages(BACK).is_empty())
        .await;
    b.say(7..=12).await;
    b.end().await;
    b.assert_complete();
    assert_eq!((b.messages(LOST).len(), b.messages(BACK).len()), (1, 1));
    assert!(!b.away());
    // Seen in the live view in the order of speaking.
    let g = b.d.inner.lock();
    assert!(g.transcript.is_sorted_by_key(|e| e.t0));
}

#[tokio::test]
async fn dropped_connection_in_a_resumed_meeting_keeps_times_and_speakers_apart() {
    let script = vec![
        Conn::Until(4, CloseCode::Error),
        Conn::Until(10, CloseCode::Error),
    ];
    let mut b = Bench::with(script, true, 100.0).await;
    b.d.inner.lock().speaker_offset = 3;
    b.say(1..=6).await;
    b.until("the second connection", |b| b.messages(BACK).len() == 1)
        .await;
    b.say(7..=12).await;
    b.until("the third connection", |b| b.messages(BACK).len() == 2)
        .await;
    b.say(13..=16).await;
    b.end().await;
    b.assert_complete();
    let speaker = |n: &str| {
        let lines = stored(&b.d, &b.meeting);
        lines.iter().find(|l| l.2 == n).unwrap().1
    };
    // Every connection counts its speakers from zero again.
    assert_eq!(speaker("2"), Some(3));
    assert_eq!(speaker("8"), Some(4));
    assert_eq!(speaker("14"), Some(5));
}

#[tokio::test]
async fn dropped_connection_sends_only_what_each_side_misses() {
    let mut b = Bench::start(vec![Conn::Until(34, CloseCode::Error)]).await;
    // One long sentence of yours, while the others say three things.
    for n in [30, 32, 34] {
        b.mix([1, n], 4).await;
        b.mix([1, 0], 1).await;
    }
    b.mix([0, 0], 8).await;
    b.end().await;
    b.assert_complete();
    let files = b.service.heard.lock().files.clone();
    assert!(!files.contains(&30) && !files.contains(&32), "{files:?}");
    assert!(files.contains(&1) && files.contains(&34), "{files:?}");
}

#[tokio::test]
async fn dropped_connection_at_the_start_is_tried_again_with_one_message() {
    let mut b = Bench::start(vec![Conn::Status(503); 10]).await;
    b.say(1..=6).await;
    assert!(b.away());
    b.until("a connection", |b| !b.away()).await;
    b.say(7..=8).await;
    b.end().await;
    b.assert_complete();
    assert_eq!(b.service.heard.lock().dials, 11);
    assert_eq!((b.messages(LOST).len(), b.messages(BACK).len()), (1, 1));
}

#[tokio::test]
async fn dropped_connection_after_a_dead_silence_loses_no_speech() {
    let mut b = Bench::start(vec![Conn::Dead]).await;
    b.say(1..=6).await;
    b.until("the new connection", |b| !b.messages(BACK).is_empty())
        .await;
    b.say(7..=8).await;
    b.end().await;
    b.assert_complete();
}

#[tokio::test]
async fn dropped_connection_at_stop_sends_the_rest_as_files() {
    let mut script = vec![Conn::Until(3, CloseCode::Error)];
    script.extend([Conn::Status(503); 40]);
    let mut b = Bench::start(script).await;
    b.say(1..=10).await;
    assert!(b.away());
    b.end().await;
    b.assert_complete();
    // The connection never came back, so nobody is told so.
    assert!(b.messages(BACK).is_empty());
    assert!(!b.away());

    // A service that closes in good order but keeps the last text to itself.
    let mut b = Bench::start(vec![Conn::Curt]).await;
    b.say(1..=4).await;
    b.mix([5, 0], 4).await;
    b.end().await;
    b.assert_complete();
    assert_eq!(b.service.heard.lock().files, [5]);
}

#[tokio::test]
async fn dropped_connection_names_the_gap_that_no_file_filled() {
    let mut b = Bench::with(vec![Conn::Until(5, CloseCode::Error)], true, 60.0).await;
    b.service.files_work.store(false, Ordering::Relaxed);
    b.say(1..=6).await;
    b.until("the message", |b| !b.messages("No transcript").is_empty())
        .await;
    b.say(7..=8).await;
    b.end().await;
    let lines = b.lines();
    assert!(
        lines.starts_with(&[1, 2, 3, 4]) && lines.ends_with(&[7, 8]),
        "{lines:?}"
    );
    assert!(!lines.contains(&5));
    let gaps = b.messages("No transcript");
    assert_eq!(gaps.len(), 1, "{gaps:?}");
    // Number 5 begins two seconds into this part of the meeting.
    assert!(gaps[0].contains("from 01:02 to 01:03"), "{gaps:?}");
}

#[tokio::test]
async fn dropped_connection_beyond_the_limit_is_a_named_gap() {
    let mut script = vec![Conn::Until(3, CloseCode::Error)];
    script.extend([Conn::Status(503); 60]);
    let mut b = Bench::start(script).await;
    // 18 seconds; the tests keep 12.
    b.say(1..=36).await;
    b.end().await;
    let lines = b.lines();
    assert!(
        lines.starts_with(&[1, 2]) && lines.ends_with(&[35, 36]),
        "{lines:?}"
    );
    assert!(!lines.contains(&3) && lines.len() > 20, "{lines:?}");
    let gaps = b.messages("No transcript");
    assert_eq!(gaps.len(), 1, "{gaps:?}");
    assert!(gaps[0].contains("from 00:01 to 00:0"), "{gaps:?}");
}

#[tokio::test]
async fn dropped_connection_is_not_needed_to_report_a_service_without_text() {
    let mut b = Bench::start(vec![Conn::Mute]).await;
    b.say(1..=36).await;
    assert!(!b.away());
    assert_eq!(b.messages("gives no text").len(), 1);
    b.end().await;
    let lines = b.lines();
    assert!(
        !lines.contains(&1) && lines.ends_with(&[35, 36]),
        "{lines:?}"
    );
    let gaps = b.messages("No transcript");
    assert_eq!(gaps.len(), 1, "{gaps:?}");
    assert!(gaps[0].contains("from 00:00 to 00:0"), "{gaps:?}");
}

#[tokio::test]
async fn dropped_connection_is_not_what_late_text_means() {
    let mut b = Bench::start(vec![Conn::Slow(33)]).await;
    b.say(1..=36).await;
    b.end().await;
    b.assert_complete();
    assert_eq!(b.messages("gives no text").len(), 1);
}

#[tokio::test]
async fn dropped_connection_ends_in_time_when_no_file_is_answered() {
    let mut script = vec![Conn::Until(3, CloseCode::Error)];
    script.extend([Conn::Status(503); 40]);
    let mut b = Bench::start(script).await;
    b.service.files_answer.store(false, Ordering::Relaxed);
    b.say(1..=6).await;
    b.stop.store(true, Ordering::Relaxed);
    b.until("a file on its way", |b| b.service.heard.lock().requests > 0)
        .await;
    b.close().await;
    assert_eq!(b.messages("No transcript").len(), 1);
    // Nothing goes on after the recording, and no line comes later.
    b.service.files_answer.store(true, Ordering::Relaxed);
    let before = b.service.heard.lock().requests;
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(b.service.heard.lock().requests, before);
    assert_eq!(b.lines(), [1, 2]);
}

#[tokio::test]
async fn dropped_connection_with_a_final_error_goes_on_only_with_kept_audio() {
    let script = || vec![Conn::Until(3, CloseCode::Error), Conn::Status(401)];
    let refused = "refused the key";
    for interview in [false, true] {
        let mut b = Bench::start(script()).await;
        if interview {
            let g = b.d.inner.lock();
            g.db.connection()
                .execute(
                    "UPDATE meetings SET mode='interviewer' WHERE id=?1",
                    [&b.meeting],
                )
                .unwrap();
            assert!(!b.d.recoverable(&g));
        }
        b.say(1..=8).await;
        assert!(!b.stop.load(Ordering::Relaxed) && b.away());
        assert_eq!(b.service.heard.lock().dials, 2, "tried once");
        let told = b.messages(refused);
        assert_eq!(told.len(), 1, "{told:?}");
        assert!(told[0].contains("no transcript from 00:00 on"), "{told:?}");
        assert_eq!(told[0].contains("Transcribe again"), !interview, "{told:?}");
        b.end().await;
        assert_eq!(b.lines(), [1, 2]);
    }
    let mut b = Bench::with(script(), false, 0.0).await;
    b.say(1..=8).await;
    assert!(
        b.stop.load(Ordering::Relaxed),
        "nothing is kept, so it ends"
    );
    b.end().await;
    assert_eq!(b.messages(refused).len(), 1);
    assert_eq!(b.messages("No transcript").len(), 1);

    // Audio that the service cannot read is as final as a wrong key.
    let mut b = Bench::start(vec![Conn::Until(3, CloseCode::Policy)]).await;
    b.say(1..=8).await;
    assert_eq!(b.messages("cannot read this audio").len(), 1);
    assert_eq!(b.service.heard.lock().dials, 1);
    b.end().await;

    // Once the audio cannot be kept either, nothing is left to record for.
    let mut b = Bench::start(script()).await;
    b.say(1..=8).await;
    assert!(!b.stop.load(Ordering::Relaxed));
    b.d.inner.lock().audio_writer = None;
    b.step().await;
    assert!(b.stop.load(Ordering::Relaxed));
    b.end().await;
    assert_eq!(b.messages("Recording stopped").len(), 1);

    // At the start the recording ends, kept or not.
    let mut b = Bench::start(vec![Conn::Status(401)]).await;
    b.until("the end", |b| b.stop.load(Ordering::Relaxed)).await;
    assert_eq!(b.messages(refused).len(), 1);
    b.end().await;
}

#[tokio::test]
async fn dropped_connection_sends_nothing_once_the_meeting_is_local_only() {
    let mut script = vec![Conn::Until(3, CloseCode::Error)];
    script.extend([Conn::Status(503); 40]);
    let mut b = Bench::start(script).await;
    b.say(1..=6).await;
    b.d.local_only.store(true, Ordering::Relaxed);
    b.step().await;
    let dials = b.service.heard.lock().dials;
    b.say(7..=12).await;
    b.end().await;
    let heard = b.service.heard.lock();
    assert_eq!((heard.requests, heard.dials), (0, dials));
}

/// The whole recording loop, with a microphone queue and the real pause.
struct Room {
    d: Arc<Daemon>,
    service: Service,
    meeting: String,
    stop: Arc<AtomicBool>,
    queue: Arc<std::sync::Mutex<crate::audio::microphone::SampleQueue>>,
    task: tokio::task::JoinHandle<()>,
}

impl Room {
    async fn start(script: Vec<Conn>) -> Self {
        let d = super::command_tests::daemon();
        let service = Service::start(script).await;
        let (meeting, stop) = meeting(&d, true, 0.0).await;
        d.inner.lock().system = false;
        // The recording's own pause gate empties the queue, as with a real microphone; there is
        // only no device to close and open.
        let (capture, queue) = ListenSession::with_test_mic(None);
        let gate = d.inner.lock().recording.as_ref().unwrap().pause.clone();
        gate.attach(&queue, Box::new(|_| Ok(())));
        let task = tokio::spawn(d.clone().recording_task(
            Some(capture),
            Some(service.config.clone()),
            stop.clone(),
            meeting.clone(),
        ));
        Self {
            d,
            service,
            meeting,
            stop,
            queue,
            task,
        }
    }

    async fn say(&self, numbers: impl IntoIterator<Item = u32>) {
        for n in numbers {
            for level in [level(n), level(n), level(n), level(n), 0.0] {
                self.queue.lock().unwrap().push(&vec![level; RATE / 10]);
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
        }
    }

    async fn pause(&self, on: bool) {
        self.d
            .handle("record.pause", json!({"on": on}), None)
            .await
            .unwrap();
    }

    async fn end(self) -> (Vec<u32>, Vec<u32>) {
        self.stop.store(true, Ordering::Relaxed);
        tokio::time::timeout(Duration::from_secs(30), self.task)
            .await
            .expect("the recording ends")
            .unwrap();
        let mut lines: Vec<u32> = stored(&self.d, &self.meeting)
            .iter()
            .flat_map(|l| {
                l.2.split(' ')
                    .map(|n| n.parse().unwrap())
                    .collect::<Vec<_>>()
            })
            .collect();
        lines.sort_unstable();
        // A sound can be cut in two by the new connection.
        lines.dedup();
        let heard = self.service.heard.lock();
        let mut all = [heard.live.clone(), heard.files.clone()].concat();
        all.sort_unstable();
        all.dedup();
        (lines, all)
    }
}

#[tokio::test]
async fn dropped_connection_does_not_end_the_recording() {
    let r = Room::start(vec![Conn::Until(3, CloseCode::Error)]).await;
    r.say(1..=8).await;
    assert!(!r.stop.load(Ordering::Relaxed), "the recording ended");
    let (lines, _) = r.end().await;
    assert_eq!(lines, (1..=8).collect::<Vec<_>>());
}

#[tokio::test]
async fn dropped_connection_does_not_hold_up_the_end_of_the_recording() {
    let mut script = vec![Conn::Until(3, CloseCode::Error)];
    script.extend([Conn::Status(503); 60]);
    let r = Room::start(script).await;
    r.service.files_answer.store(false, Ordering::Relaxed);
    *r.d.drain.lock() = DrainLimits {
        total: Duration::from_secs(60),
        stalled: Duration::from_secs(1),
        quitting: Duration::from_secs(60),
        waiting: Duration::from_secs(60),
    };
    let mut events = r.d.subscribe();
    r.say(1..=5).await;
    let (lines, _) = r.end().await;
    assert_eq!(lines, [1, 2]);
    let mut gaps = 0;
    while let Ok(e) = events.try_recv() {
        gaps += usize::from(
            e["text"]
                .as_str()
                .is_some_and(|t| t.contains("No transcript")),
        );
    }
    assert_eq!(gaps, 1);
}

#[tokio::test]
async fn dropped_connection_never_sends_what_was_said_in_a_pause() {
    let mut script = vec![Conn::Until(3, CloseCode::Error)];
    script.extend([Conn::Status(503); 6]);
    let r = Room::start(script).await;
    r.say(1..=4).await;
    r.pause(true).await;
    r.say(20..=22).await;
    r.pause(false).await;
    r.say(5..=6).await;
    // A pause that comes and goes before the loop looks again.
    r.pause(true).await;
    r.queue.lock().unwrap().push(&vec![level(23); RATE / 5]);
    r.pause(false).await;
    r.say(7..=8).await;
    let (lines, heard) = r.end().await;
    assert_eq!(lines, (1..=8).collect::<Vec<_>>());
    assert_eq!(heard, (1..=8).collect::<Vec<_>>());
}

#[tokio::test]
async fn late_line_takes_its_place_and_starts_nothing() {
    let d = super::command_tests::daemon();
    let (m, _) = meeting(&d, false, 0.0).await;
    d.inner.lock().settings.auto_response = AutoResponse::Questions;
    let line = |text: &str, start: f64| {
        LiveEvent::Transcript(crate::speech::stt::transcription::TranscriptLine {
            channel: 1,
            speaker: None,
            text: text.into(),
            is_final: true,
            speech_final: true,
            start,
            end: start + 1.0,
        })
    };
    d.inject_live(line("first.", 0.0));
    d.inject_live(line("third.", 20.0));
    d.inner.lock().pending_question = None;
    let mut events = d.subscribe();
    d.push_late(&m, 1, (10.0, 11.0), "What is the second?");
    let g = d.inner.lock();
    let texts: Vec<_> = g.transcript.iter().map(|e| e.text.as_str()).collect();
    assert_eq!(texts, ["first.", "What is the second?", "third."]);
    assert!(g.pending_question.is_none(), "no answer to a late question");
    drop(g);
    let event = events.try_recv().unwrap();
    assert_eq!(event["late"], true, "{event}");
    assert_eq!(stored(&d, &m).len(), 3);
}

#[tokio::test]
async fn late_line_stays_out_of_the_next_meeting() {
    let d = super::command_tests::daemon();
    let (old, _) = meeting(&d, false, 0.0).await;
    let (new, _) = meeting(&d, false, 0.0).await;
    let mut events = d.subscribe();
    d.push_late(&old, 1, (10.0, 11.0), "for the old one");
    assert_eq!(stored(&d, &old).len(), 1);
    assert!(stored(&d, &new).is_empty() && d.inner.lock().transcript.is_empty());
    assert!(events.try_recv().is_err());
}
