//! Dual-channel capture coordinator for live meeting transcription.
//!
//! Pairs microphone audio (left channel) with optional system monitor audio
//! (right channel) into 50 ms stereo frames at 16 kHz and routes them through
//! the optional [`EchoGate`].

use std::collections::VecDeque;
use std::sync::Arc;
use std::time::{Duration, Instant};

use base64::Engine;
use base64::engine::general_purpose::STANDARD;

use crate::ai::providers::ProviderConfig;
use crate::audio::echo_gate::{EchoGate, FRAME};
use crate::audio::microphone::{AudioError, Microphone, PauseGate};
use crate::audio::system_audio::{SystemAudio, SystemAudioError};
use crate::audio::{SAMPLE_RATE, rms};
use crate::speech::transcription::{self, TranscriptLine};

/// Maximum samples buffered per channel (2 seconds at 16 kHz).
const MAX_CHANNEL_SAMPLES: usize = (SAMPLE_RATE as usize) * 2;

/// Silence duration after which a capture channel is treated as quiet.
const QUIET_AFTER: Duration = Duration::from_millis(250);

/// Minimum interval between non-fatal audio gap notices.
const GAP_NOTICE_INTERVAL: Duration = Duration::from_secs(60);

/// Notice emitted when the user picked a microphone that bypasses echo cancellation.
const ECHO_CANCEL_NOTICE: &str = "Echo cancelling is off for the chosen microphone. Pick \"Meeting AI echo-cancelled mic\" in Settings → Audio to turn it on.";

/// Events produced by a [`ListenSession`] lifecycle step.
#[derive(Debug, Clone, PartialEq)]
pub enum SessionEvent {
    /// Capture is active on the named device(s).
    Started { device: String },
    /// Interleaved 16 kHz stereo samples: microphone on left, system on right.
    Audio(Vec<f32>),
    /// A transcript segment from the speech engine.
    Transcript(TranscriptLine),
    /// Peak RMS loudness observed during the latest pump cycle.
    Level(f32),
    /// Capture has ended with the session's final elapsed duration.
    Stopped { elapsed: Duration },
    /// Non-fatal warning message shown to the user while capture continues.
    Notice(String),
    /// Fatal capture error shown to the user; capture has stopped.
    Failed(String),
}

/// Configuration for opening a [`ListenSession`].
#[derive(Debug, Clone, Default)]
pub struct SessionConfig {
    /// Which input to open; `None` lets the capture layer pick (echo-cancelled source first).
    pub device: Option<String>,
    /// Also record what the speakers play (the remote side) on the right channel.
    pub system_audio: bool,
    /// Monitor source identifier for system audio, or `None` for the default output.
    pub output_device: Option<String>,
    /// Lower-cased application names left out of system audio (#141); empty records the sink.
    pub capture_exclude: Vec<String>,
    /// Speech provider settings carried for the daemon's live stream.
    pub speech: Option<ProviderConfig>,
    /// Suppress system audio leaking into an un-cancelled microphone.
    pub echo_gate: bool,
    /// The recording's pause, applied by the capture producers themselves.
    pub pause: Option<Arc<PauseGate>>,
}

/// Pairs mono 16 kHz queues from microphone and system audio into stereo frames.
struct StereoAssembler {
    mic_queue: VecDeque<f32>,
    sys_queue: VecDeque<f32>,
    sys_enabled: bool,
}

impl StereoAssembler {
    fn new(sys_enabled: bool) -> Self {
        Self {
            mic_queue: VecDeque::with_capacity(MAX_CHANNEL_SAMPLES),
            sys_queue: VecDeque::with_capacity(MAX_CHANNEL_SAMPLES),
            sys_enabled,
        }
    }

    /// After a system recorder swap, pad the system channel with silence up to the
    /// microphone's backlog, so new system audio pairs with current microphone audio.
    fn align_system(&mut self) {
        if self.sys_enabled && self.sys_queue.len() < self.mic_queue.len() {
            self.sys_queue.resize(self.mic_queue.len(), 0.0);
        }
    }

    fn configure_system(&mut self, enabled: bool) {
        self.sys_enabled = enabled;
        self.sys_queue.clear();
    }

    fn ingest(&mut self, mic_samples: &[f32], sys_samples: &[f32]) -> bool {
        if self.mic_queue.len() + mic_samples.len() > MAX_CHANNEL_SAMPLES {
            return false;
        }
        if self.sys_enabled && self.sys_queue.len() + sys_samples.len() > MAX_CHANNEL_SAMPLES {
            return false;
        }
        self.mic_queue.extend(mic_samples.iter().copied());
        if self.sys_enabled {
            self.sys_queue.extend(sys_samples.iter().copied());
        }
        true
    }

    fn drop_overflow_frame(&mut self, mic_samples: &[f32], sys_samples: &[f32]) -> bool {
        let mut dropped = false;
        if self.mic_queue.len() + mic_samples.len() > MAX_CHANNEL_SAMPLES
            && !self.mic_queue.is_empty()
        {
            let n = FRAME.min(self.mic_queue.len());
            self.mic_queue.drain(..n);
            dropped = true;
        }
        if self.sys_enabled
            && self.sys_queue.len() + sys_samples.len() > MAX_CHANNEL_SAMPLES
            && !self.sys_queue.is_empty()
        {
            let n = FRAME.min(self.sys_queue.len());
            self.sys_queue.drain(..n);
            dropped = true;
        }
        dropped
    }

    fn pull_live(&mut self, mic_quiet: bool, sys_quiet: bool) -> Option<Vec<f32>> {
        let mic_ready = self.mic_queue.len() >= FRAME || mic_quiet;
        let sys_ready = !self.sys_enabled || self.sys_queue.len() >= FRAME || sys_quiet;
        if !mic_ready || !sys_ready {
            return None;
        }
        let mut stereo = Vec::with_capacity(FRAME * 2);
        for _ in 0..FRAME {
            let left = self.mic_queue.pop_front().unwrap_or(0.0);
            let right = if self.sys_enabled {
                self.sys_queue.pop_front().unwrap_or(0.0)
            } else {
                0.0
            };
            stereo.push(left);
            stereo.push(right);
        }
        Some(stereo)
    }

    fn pull_finishing(&mut self) -> Option<Vec<f32>> {
        let sys_len = if self.sys_enabled {
            self.sys_queue.len()
        } else {
            0
        };
        let pairs = self.mic_queue.len().max(sys_len).min(FRAME);
        if pairs == 0 {
            return None;
        }
        let mut stereo = Vec::with_capacity(pairs * 2);
        for _ in 0..pairs {
            let left = self.mic_queue.pop_front().unwrap_or(0.0);
            let right = if self.sys_enabled {
                self.sys_queue.pop_front().unwrap_or(0.0)
            } else {
                0.0
            };
            stereo.push(left);
            stereo.push(right);
        }
        Some(stereo)
    }
}

fn describe_mic_error(err: &AudioError) -> String {
    match err {
        AudioError::NoDevice => {
            "No audio input device was detected. Plug in a microphone or choose one under Settings → Audio."
                .to_owned()
        }
        AudioError::DeviceMissing(name) => format!(
            "Microphone '{name}' is not available. Select another input device in Settings → Audio."
        ),
        AudioError::Config(detail) => format!(
            "Could not configure the selected microphone ({detail}). Try a different input in Settings → Audio."
        ),
        AudioError::Format(detail) => format!(
            "This microphone delivers audio in a format that cannot be used ({detail}). Pick a different input under Settings → Audio."
        ),
        AudioError::Startup(detail) => format!(
            "Could not start the microphone ({detail}). Check your input choice in Settings → Audio."
        ),
        AudioError::Stream(detail) => {
            format!("The microphone audio stream failed: {detail}.")
        }
        AudioError::NotRunning => "The microphone is not currently capturing audio.".to_owned(),
    }
}

fn format_combined_device(mic_name: &str, sys_source: &str) -> String {
    format!("{mic_name} + {sys_source}")
}

fn format_mic_only_notice(err: &SystemAudioError) -> String {
    format!(
        "Only your microphone is being recorded: the speaker output could not be opened ({err})."
    )
}

fn format_interrupted_failure() -> String {
    "Audio capture lost data, so the recording was stopped. Start a new recording to continue."
        .to_owned()
}

fn format_lost_notice(samples: u64) -> String {
    format!(
        "System audio opened slowly, so about {} s of your microphone audio are missing.",
        samples.div_ceil(u64::from(SAMPLE_RATE))
    )
}

fn format_gap_notice(gap_frames: u64) -> String {
    format!("Audio capture adjusted for clock drift ({gap_frames} frames).")
}

fn format_mic_stopped(reason: Option<&str>) -> String {
    match reason {
        Some(detail) if !detail.is_empty() => {
            format!("Microphone capture stopped unexpectedly: {detail}")
        }
        _ => "Microphone capture stopped unexpectedly.".to_owned(),
    }
}

/// Active audio capture session driven by periodic [`ListenSession::pump`] calls.
pub struct ListenSession {
    mic: Option<Microphone>,
    sys: Option<SystemAudio>,
    output_device: Option<String>,
    capture_exclude: Vec<String>,
    /// The fallback notice of per-stream capture is shown once per recording (#141).
    exclude_notice_sent: bool,
    /// Whole-sink samples for the echo gate while per-stream capture leaves apps out (#141).
    reference: std::collections::VecDeque<f32>,
    /// Whether the system recorder supplies that reference.
    use_reference: bool,
    assembler: StereoAssembler,
    echo_gate: Option<EchoGate>,
    pending_audio: Option<(Vec<f32>, Vec<f32>)>,
    started_at: Instant,
    elapsed: Duration,
    emitted_samples: usize,
    last_mic_delivery: Instant,
    last_sys_delivery: Instant,
    last_gap_notice: Option<Instant>,
    gap_frames: u64,
    paused: bool,
    pause_gate: Option<Arc<PauseGate>>,
    /// System audio was turned on while paused: it opens on resume, not before.
    system_wanted: bool,
    /// Microphone samples lost so far that do not end the recording.
    mic_lost: u64,
    /// System audio was opened: the next pump sends on what waited meanwhile.
    catch_up_due: bool,
    /// Microphone samples lost during that open; silence takes their place.
    lost_in_open: u64,
}

impl ListenSession {
    /// Open the configured capture devices and start the session clock.
    pub fn start(config: &SessionConfig) -> (Self, Vec<SessionEvent>) {
        let mut events = Vec::new();
        let echo_gate = config.echo_gate.then(EchoGate::default);
        let mic = match Microphone::start(config.device.as_deref()) {
            Ok(handle) => {
                events.extend(Self::microphone_opened(&handle));
                Some(handle)
            }
            Err(err) => {
                events.push(SessionEvent::Failed(describe_mic_error(&err)));
                None
            }
        };

        let sys = if let Some(ref mic_handle) = mic
            && config.system_audio
        {
            match SystemAudio::start(
                config.output_device.as_deref(),
                &config.capture_exclude,
                config.echo_gate,
            ) {
                Ok(sys_handle) => {
                    events.push(SessionEvent::Started {
                        device: format_combined_device(
                            mic_handle.device_name(),
                            sys_handle.source(),
                        ),
                    });
                    Some(sys_handle)
                }
                Err(err) => {
                    events.push(SessionEvent::Notice(format_mic_only_notice(&err)));
                    None
                }
            }
        } else {
            None
        };

        if let Some(gate) = &config.pause {
            if let Some(mic_handle) = &mic {
                mic_handle.attach_pause(gate);
            }
            if let Some(sys_handle) = &sys {
                sys_handle.attach_pause(gate);
            }
        }
        let mic_lost = mic.as_ref().map_or(0, Self::discard_opening);
        if let Some(ref sys_handle) = sys {
            let _ = sys_handle.take(usize::MAX);
        }

        let now = Instant::now();
        let session = Self {
            assembler: StereoAssembler::new(sys.is_some()),
            mic,
            sys,
            output_device: config.output_device.clone(),
            capture_exclude: config.capture_exclude.clone(),
            exclude_notice_sent: false,
            reference: std::collections::VecDeque::new(),
            use_reference: false,
            echo_gate,
            pending_audio: None,
            started_at: now,
            elapsed: Duration::ZERO,
            emitted_samples: 0,
            last_mic_delivery: now,
            last_sys_delivery: now,
            last_gap_notice: None,
            gap_frames: 0,
            paused: false,
            pause_gate: config.pause.clone(),
            system_wanted: false,
            mic_lost,
            catch_up_due: false,
            lost_in_open: 0,
        };
        (session, events)
    }

    fn microphone_opened(mic: &Microphone) -> Vec<SessionEvent> {
        let mut events = vec![SessionEvent::Started {
            device: mic.device_name().to_owned(),
        }];
        if mic.echo_cancel_bypassed() {
            events.push(SessionEvent::Notice(ECHO_CANCEL_NOTICE.to_owned()));
        }
        if let Some(name) = mic.replaced() {
            events.push(SessionEvent::Notice(format!(
                "{name} gave no sound, so the default microphone is used"
            )));
        }
        events
    }

    /// The recording begins now: drop what the microphone captured while the sources opened.
    /// Returns the samples it had already lost, which are not part of the recording either.
    fn discard_opening(mic: &Microphone) -> u64 {
        let _ = mic.take(usize::MAX);
        mic.dropped()
    }

    /// Enable or disable system audio capture while keeping the microphone running.
    pub fn set_system_audio(&mut self, enabled: bool) -> Vec<SessionEvent> {
        self.system_wanted = false;
        if !enabled {
            let mut events = Vec::new();
            if let Some(flushed) = self.flush_audio() {
                events.push(flushed);
            }
            self.assembler.configure_system(false);
            if let Some(gate) = &mut self.echo_gate {
                gate.reset();
            }
            self.sys = None;
            let device = self
                .mic
                .as_ref()
                .map(|m| m.device_name().to_owned())
                .unwrap_or_default();
            events.push(SessionEvent::Started { device });
            return events;
        }

        if self.sys.is_some() {
            return Vec::new();
        }
        let Some(gate) = self.pause_gate.clone() else {
            return self.open_system(None);
        };
        // Under the transition lock: a pause cannot begin between deciding to open and
        // registering the new source, and while paused nothing is opened at all.
        gate.with_lock(|t| {
            if t.paused() || t.closed() {
                self.system_wanted = !t.closed();
                return Vec::new();
            }
            self.open_system(Some((t, &gate)))
        })
    }

    /// System audio was turned on during a pause and the recording has resumed: open it now.
    pub fn system_pending(&self) -> bool {
        self.system_wanted && !self.paused && self.pause_gate.as_ref().is_some_and(|g| !g.paused())
    }

    fn open_system(
        &mut self,
        lock: Option<(&mut crate::audio::microphone::Transition, &Arc<PauseGate>)>,
    ) -> Vec<SessionEvent> {
        self.open_system_with(lock, |session| {
            SystemAudio::start(
                session.output_device.as_deref(),
                &session.capture_exclude,
                session.echo_gate.is_some(),
            )
        })
    }

    /// `open_system`, with the opening itself given.
    fn open_system_with(
        &mut self,
        lock: Option<(&mut crate::audio::microphone::Transition, &Arc<PauseGate>)>,
        open: impl FnOnce(&Self) -> Result<SystemAudio, SystemAudioError>,
    ) -> Vec<SessionEvent> {
        let lost_before = self.mic_dropped();
        let opened = open(self);
        // Only what this open cost is accepted; any other loss still ends the recording.
        let lost = self.mic_dropped().saturating_sub(lost_before);
        self.mic_lost += lost;
        self.lost_in_open += lost;
        self.catch_up_due = true;
        let mut events = match opened {
            Ok(sys_handle) => {
                if let Some((t, gate)) = lock {
                    let (queue, hook) = sys_handle.pause_link(gate);
                    t.attach(gate, &queue, hook);
                }
                let sys_name = sys_handle.source().to_owned();
                self.sys = Some(sys_handle);
                self.assembler.configure_system(true);
                self.last_sys_delivery = Instant::now();
                if let Some(gate) = &mut self.echo_gate {
                    gate.reset();
                }
                let mic_name = self
                    .mic
                    .as_ref()
                    .map(Microphone::device_name)
                    .unwrap_or_default();
                vec![SessionEvent::Started {
                    device: format_combined_device(mic_name, &sys_name),
                }]
            }
            Err(err) => vec![SessionEvent::Notice(format_mic_only_notice(&err))],
        };
        if lost > 0 {
            events.push(SessionEvent::Notice(format_lost_notice(lost)));
        }
        events
    }

    fn mic_dropped(&self) -> u64 {
        self.mic.as_ref().map_or(0, Microphone::dropped)
    }

    /// Pause or resume: while paused, captured audio is dropped here, before the echo gate
    /// and the assembler, so nothing said during the pause reaches the speech engine.
    pub fn set_paused(&mut self, on: bool) {
        self.set_paused_at(on, Instant::now());
    }

    fn set_paused_at(&mut self, on: bool, now: Instant) {
        if on {
            // Also when already paused: an open can fall between a resume and the next pause.
            self.catch_up_due = false;
            self.lost_in_open = 0;
        }
        if on == self.paused {
            return;
        }
        self.paused = on;
        // The device queues are the pause gate's: it empties them when capture stops and starts.
        if on {
            self.pending_audio = None;
            self.assembler.mic_queue.clear();
            self.assembler.sys_queue.clear();
            if let Some(gate) = &mut self.echo_gate {
                gate.reset();
            }
        } else {
            self.reanchor_at(now);
        }
    }

    /// Whether this session holds back audio for a pause.
    pub fn is_paused(&self) -> bool {
        self.paused
    }

    /// After a pause this session never saw: keep what was captured since the resume, only
    /// re-anchor the clock so the gap is not filled with a burst of silence frames.
    pub fn reanchor(&mut self) {
        self.reanchor_at(Instant::now());
    }

    fn reanchor_at(&mut self, now: Instant) {
        self.emitted_samples = Self::due_samples(now.duration_since(self.started_at));
        self.last_mic_delivery = now;
        self.last_sys_delivery = now;
    }

    fn due_samples(elapsed: Duration) -> usize {
        (elapsed.as_micros() * u128::from(SAMPLE_RATE) / 1_000_000) as usize
    }

    /// True when a microphone handle is present and its capture worker is alive.
    pub fn is_capturing(&self) -> bool {
        self.mic.as_ref().is_some_and(Microphone::is_running)
    }

    /// Drain newly captured audio and emit ready 50 ms frames plus a meter reading.
    pub fn pump(&mut self) -> Vec<SessionEvent> {
        if self.mic.is_none() {
            return Vec::new();
        }

        if self.mic_dropped() > self.mic_lost {
            self.abort_captures();
            return vec![SessionEvent::Failed(format_interrupted_failure())];
        }

        let mut events = Vec::new();
        if self.sys.as_ref().is_some_and(SystemAudio::take_swapped) {
            self.assembler.align_system();
            self.reference.clear();
        }
        if let Some(notice) = self.sys.as_ref().and_then(SystemAudio::take_notice)
            && !std::mem::replace(&mut self.exclude_notice_sent, true)
        {
            events.push(SessionEvent::Notice(notice));
        }
        if let Some(name) = self.sys.as_ref().and_then(SystemAudio::take_moved) {
            events.push(SessionEvent::Notice(format!(
                "System audio now records {name}"
            )));
            if let Some(gate) = &mut self.echo_gate {
                gate.reset();
            }
        }
        events.extend(self.drop_failed_system());

        let mut mic_samples = self
            .mic
            .as_ref()
            .map(|m| m.take(usize::MAX))
            .unwrap_or_default();
        let mut sys_samples = self
            .sys
            .as_ref()
            .map(|s| s.take(MAX_CHANNEL_SAMPLES))
            .unwrap_or_default();
        let reference = self
            .sys
            .as_ref()
            .and_then(|s| s.take_reference(MAX_CHANNEL_SAMPLES));
        self.use_reference = reference.is_some();
        if let Some(reference) = reference {
            self.reference.extend(reference);
            let excess = self.reference.len().saturating_sub(MAX_CHANNEL_SAMPLES);
            self.reference.drain(..excess);
        } else {
            self.reference.clear();
        }

        let now = Instant::now();
        let waiting = self.assembler.mic_queue.len() + mic_samples.len();
        if !self.paused && (self.catch_up_due || waiting > MAX_CHANNEL_SAMPLES) {
            events.extend(self.catch_up(
                now,
                std::mem::take(&mut mic_samples),
                std::mem::take(&mut sys_samples),
            ));
        }
        events.extend(self.feed(now, &mic_samples, &sys_samples));

        if self.mic.as_ref().is_some_and(|m| !m.is_running()) {
            let reason = self.mic.as_ref().and_then(Microphone::failure);
            self.abort_captures();
            events.push(SessionEvent::Failed(format_mic_stopped(reason.as_deref())));
        }

        events
    }

    /// Send on everything that waited, before [`Self::feed`] fills the gap with silence. System
    /// audio still in the assembler starts the stretch, newly captured system audio ends it.
    fn catch_up(
        &mut self,
        now: Instant,
        mic_samples: Vec<f32>,
        sys_samples: Vec<f32>,
    ) -> Vec<SessionEvent> {
        self.catch_up_due = false;
        self.reference.clear();
        let mut mic = Vec::from(std::mem::take(&mut self.assembler.mic_queue));
        mic.resize(
            mic.len() + std::mem::take(&mut self.lost_in_open) as usize,
            0.0,
        );
        mic.extend(mic_samples);
        let mut sys = Vec::from(std::mem::take(&mut self.assembler.sys_queue));
        let total = mic.len().max(sys.len() + sys_samples.len());
        mic.resize(total, 0.0);
        sys.resize(total - sys_samples.len(), 0.0);
        sys.extend(sys_samples);

        let mut events = Vec::new();
        let whole = total - total % FRAME;
        for (left, right) in mic[..whole].chunks(FRAME).zip(sys[..whole].chunks(FRAME)) {
            let frame = left.iter().zip(right).flat_map(|(&l, &r)| [l, r]).collect();
            if let Some(ready) =
                Self::queue_audio(&mut self.echo_gate, &mut self.pending_audio, frame, None)
            {
                events.push(SessionEvent::Audio(ready));
            }
        }
        self.assembler.mic_queue.extend(&mic[whole..]);
        if self.assembler.sys_enabled {
            self.assembler.sys_queue.extend(&sys[whole..]);
        }
        let due = Self::due_samples(now.duration_since(self.started_at));
        self.emitted_samples = (self.emitted_samples + whole).min(due);
        self.last_mic_delivery = now;
        self.last_sys_delivery = now;
        events
    }

    fn drop_failed_system(&mut self) -> Vec<SessionEvent> {
        if !self
            .sys
            .as_ref()
            .is_some_and(|s| s.dropped() > 0 || !s.is_running())
        {
            return Vec::new();
        }
        let mut events = self.set_system_audio(false);
        events.push(SessionEvent::Notice(format_mic_only_notice(
            &SystemAudioError::Stopped,
        )));
        events
    }

    fn feed(
        &mut self,
        now: Instant,
        mic_samples: &[f32],
        sys_samples: &[f32],
    ) -> Vec<SessionEvent> {
        let current_elapsed = now.duration_since(self.started_at);
        if self.paused {
            self.elapsed = current_elapsed;
            self.reference.clear();
            return Vec::new();
        }
        let due_samples = Self::due_samples(current_elapsed);

        let mut events = Vec::new();
        while due_samples.saturating_sub(self.emitted_samples) > MAX_CHANNEL_SAMPLES {
            self.emitted_samples += FRAME;
            self.record_gap(now, &mut events);
            if let Some(ready) = Self::queue_audio(
                &mut self.echo_gate,
                &mut self.pending_audio,
                vec![0.0; FRAME * 2],
                None,
            ) {
                events.push(SessionEvent::Audio(ready));
            }
        }

        while !self.assembler.ingest(mic_samples, sys_samples) {
            if !self.assembler.drop_overflow_frame(mic_samples, sys_samples) {
                break;
            }
            self.record_gap(now, &mut events);
        }

        if !mic_samples.is_empty() {
            self.last_mic_delivery = now;
        }
        if !sys_samples.is_empty() {
            self.last_sys_delivery = now;
        }

        let mic_quiet = now.duration_since(self.last_mic_delivery) >= QUIET_AFTER;
        let sys_quiet = now.duration_since(self.last_sys_delivery) >= QUIET_AFTER;

        while self.emitted_samples + FRAME <= due_samples {
            let Some(frame) = self.assembler.pull_live(mic_quiet, sys_quiet) else {
                break;
            };
            self.emitted_samples += FRAME;
            let reference = self.reference_frame();
            if let Some(ready) = Self::queue_audio(
                &mut self.echo_gate,
                &mut self.pending_audio,
                frame,
                reference,
            ) {
                events.push(SessionEvent::Audio(ready));
            }
        }

        let peak_rms = rms(mic_samples).max(rms(sys_samples));
        events.push(SessionEvent::Level(peak_rms));
        self.elapsed = current_elapsed;
        events
    }

    fn record_gap(&mut self, now: Instant, events: &mut Vec<SessionEvent>) {
        self.gap_frames += 1;
        if self
            .last_gap_notice
            .is_none_or(|last| now.saturating_duration_since(last) >= GAP_NOTICE_INTERVAL)
        {
            self.last_gap_notice = Some(now);
            events.push(SessionEvent::Notice(format_gap_notice(self.gap_frames)));
        }
    }

    /// Flush remaining buffered audio, stop capture handles, and emit `Stopped`.
    pub fn stop(&mut self) -> Vec<SessionEvent> {
        let mut events = self.pump();
        if let Some(mic_handle) = self.mic.take() {
            let rem_mic = mic_handle.take(MAX_CHANNEL_SAMPLES);
            let rem_sys = self
                .sys
                .as_ref()
                .map(|s| s.take(MAX_CHANNEL_SAMPLES))
                .unwrap_or_default();
            if self.paused {
                // Paused: the remaining samples were captured during the pause.
            } else if !self.assembler.ingest(&rem_mic, &rem_sys) {
                events.push(SessionEvent::Failed(
                    "Remaining audio at the end of capture exceeded the buffer limit.".to_owned(),
                ));
            }
            while let Some(frame) = self.assembler.pull_finishing() {
                let reference = self.reference_frame();
                if let Some(ready) = Self::queue_audio(
                    &mut self.echo_gate,
                    &mut self.pending_audio,
                    frame,
                    reference,
                ) {
                    events.push(SessionEvent::Audio(ready));
                }
            }
            mic_handle.stop();
        }
        if let Some(flushed) = self.flush_audio() {
            events.push(flushed);
        }
        self.sys = None;
        self.assembler.configure_system(false);
        events.push(SessionEvent::Stopped {
            elapsed: self.elapsed,
        });
        events
    }

    fn abort_captures(&mut self) {
        if let Some(mic_handle) = self.mic.take() {
            mic_handle.stop();
        }
        self.sys = None;
        self.assembler.configure_system(false);
    }

    /// One frame of the echo gate's reference; None without a reference or a full frame of it,
    /// so the gate then judges the mix rather than padding that would make the reference late.
    /// A backlog beyond two frames is dropped from its oldest end, so it never lags the mic.
    fn reference_frame(&mut self) -> Option<Vec<f32>> {
        if !self.use_reference || self.echo_gate.is_none() || self.reference.len() < FRAME {
            return None;
        }
        let excess = self.reference.len().saturating_sub(2 * FRAME);
        self.reference.drain(..excess);
        Some(self.reference.drain(..FRAME).collect())
    }

    /// With `reference` (#141), the gate judges the mic against that whole-sink signal and only
    /// its mic decision is kept: the system channel the frame carries is never replaced.
    fn queue_audio(
        gate: &mut Option<EchoGate>,
        pending: &mut Option<(Vec<f32>, Vec<f32>)>,
        mut samples: Vec<f32>,
        reference: Option<Vec<f32>>,
    ) -> Option<Vec<f32>> {
        let Some(gate) = gate else {
            return Some(samples);
        };
        let original = samples.clone();
        match reference {
            Some(reference) => {
                let mut judged = samples.clone();
                for (pair, sample) in judged.as_chunks_mut::<2>().0.iter_mut().zip(reference) {
                    pair[1] = sample;
                }
                gate.process(&mut judged);
                for (pair, decided) in samples
                    .as_chunks_mut::<2>()
                    .0
                    .iter_mut()
                    .zip(judged.as_chunks::<2>().0.iter())
                {
                    pair[0] = decided[0];
                }
            }
            None => gate.process(&mut samples),
        }
        let previous = pending.replace((samples, original));
        previous.map(|(mut gated, raw)| {
            if gate.protecting() {
                for (pair, original) in gated
                    .as_chunks_mut::<2>()
                    .0
                    .iter_mut()
                    .zip(raw.as_chunks::<2>().0.iter())
                {
                    pair[0] = original[0];
                }
            }
            gated
        })
    }

    fn flush_audio(&mut self) -> Option<SessionEvent> {
        self.pending_audio
            .take()
            .map(|(_, original)| SessionEvent::Audio(original))
    }
}

#[cfg(test)]
impl ListenSession {
    /// A session with no capture devices, driven by [`ListenSession::feed_at`].
    pub(crate) fn for_test(echo_gate: bool) -> Self {
        let now = Instant::now();
        Self {
            mic: None,
            sys: None,
            output_device: None,
            capture_exclude: Vec::new(),
            exclude_notice_sent: false,
            reference: std::collections::VecDeque::new(),
            use_reference: false,
            assembler: StereoAssembler::new(false),
            echo_gate: echo_gate.then(EchoGate::default),
            pending_audio: None,
            started_at: now,
            elapsed: Duration::ZERO,
            emitted_samples: 0,
            last_mic_delivery: now,
            last_sys_delivery: now,
            last_gap_notice: None,
            gap_frames: 0,
            paused: false,
            pause_gate: None,
            system_wanted: false,
            mic_lost: 0,
            catch_up_due: false,
            lost_in_open: 0,
        }
    }

    /// A session with a fake microphone whose producer queue is returned, gated by `pause`.
    pub(crate) fn with_test_mic(
        pause: Option<&Arc<PauseGate>>,
    ) -> (
        Self,
        Arc<std::sync::Mutex<crate::audio::microphone::SampleQueue>>,
    ) {
        let mut session = Self::for_test(false);
        let mic = Microphone::running_for_test();
        if let Some(gate) = pause {
            mic.attach_pause(gate);
        }
        session.pause_gate = pause.cloned();
        let queue = mic.queue_handle_for_test();
        session.mic = Some(mic);
        (session, queue)
    }

    /// Feed microphone samples as if they arrived `ms` after the start.
    pub(crate) fn feed_at(&mut self, ms: u64, mic: &[f32]) -> Vec<SessionEvent> {
        self.feed(self.started_at + Duration::from_millis(ms), mic, &[])
    }

    /// Both sides at the current time. Returns how much system audio waits to be sent on.
    pub(crate) fn feed_both_now(&mut self, mic: &[f32], sys: &[f32]) -> usize {
        if !self.assembler.sys_enabled {
            self.assembler.configure_system(true);
        }
        self.feed(Instant::now(), mic, sys);
        self.assembler.sys_queue.len()
    }
}

/// Decode a base64 WAV recording and transcribe it with the given provider.
pub async fn transcribe_utterance(
    config: &ProviderConfig,
    wav_base64: &str,
    language: Option<&str>,
) -> Result<String, String> {
    let wav_bytes = STANDARD
        .decode(wav_base64)
        .map_err(|err| format!("Could not decode base64 audio payload: {err}"))?;
    transcription::transcribe(config, wav_bytes, language)
        .await
        .map_err(|err| err.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn idle_session(echo_gate: bool) -> ListenSession {
        ListenSession::for_test(echo_gate)
    }

    fn audio(events: &[SessionEvent]) -> Vec<f32> {
        events
            .iter()
            .filter_map(|e| match e {
                SessionEvent::Audio(a) => Some(a.clone()),
                _ => None,
            })
            .flatten()
            .collect()
    }

    #[test]
    fn paused_audio_never_reaches_the_engine_and_resume_adds_no_silence_burst() {
        const PAUSED: f32 = 0.777;
        let mut session = idle_session(true);
        let t0 = session.started_at;
        let at = |ms: u64| t0 + Duration::from_millis(ms);
        let mut before = session.feed(at(100), &vec![0.1; 2 * FRAME], &[]);
        // The frame retained by the echo gate and a partial frame in the assembler,
        // both captured right at the pause point.
        before.extend(session.feed(at(150), &vec![PAUSED; FRAME + FRAME / 2], &[]));
        assert!(session.pending_audio.is_some());
        session.set_paused_at(true, at(160));
        let during = session.feed(at(5_000), &vec![PAUSED; 2 * FRAME], &[]);
        assert!(during.is_empty(), "{during:?}");
        session.set_paused_at(false, at(10_000));
        let mut after = session.feed(at(10_100), &vec![0.2; 2 * FRAME], &[]);
        after.extend(session.flush_audio());
        let after = audio(&after);
        assert!(!after.contains(&PAUSED), "paused audio leaked after resume");
        // Two frames of new audio, not ten seconds of silence.
        assert!(after.len() <= 2 * FRAME * 2, "{} samples", after.len());
        assert!(!after.is_empty());
        let _ = before;
    }

    #[test]
    fn system_audio_turned_on_while_paused_opens_nothing_until_resume() {
        let gate = PauseGate::new();
        let mut session = idle_session(false);
        session.pause_gate = Some(Arc::clone(&gate));
        gate.set(true).unwrap();
        session.set_paused(true);
        let events = session.set_system_audio(true);
        assert!(events.is_empty(), "{events:?}");
        assert!(session.sys.is_none(), "a source was opened while paused");
        assert!(!session.system_pending());
        gate.set(false).unwrap();
        session.set_paused(false);
        assert!(session.system_pending(), "resume must open it");
    }

    #[test]
    fn stop_while_paused_flushes_nothing_captured_during_the_pause() {
        let mut session = idle_session(true);
        session.mic = Some(Microphone::running_for_test());
        let t0 = session.started_at;
        session.feed(
            t0 + Duration::from_millis(100),
            &vec![0.777; 2 * FRAME],
            &[],
        );
        session.set_paused_at(true, t0 + Duration::from_millis(120));
        let events = session.stop();
        assert!(!audio(&events).contains(&0.777), "{events:?}");
        assert!(matches!(events.last(), Some(SessionEvent::Stopped { .. })));
    }

    #[test]
    fn a_stopped_system_source_gives_a_notice_and_mic_frames_keep_coming() {
        let mut session = idle_session(false);
        session.sys = Some(SystemAudio::stopped_for_test());
        session.assembler.configure_system(true);
        let events = session.drop_failed_system();
        assert!(
            events.iter().any(|e| matches!(e, SessionEvent::Notice(_))),
            "{events:?}"
        );
        assert!(!events.iter().any(|e| matches!(e, SessionEvent::Failed(_))));
        assert!(session.sys.is_none());
        assert!(session.drop_failed_system().is_empty());
        let later = session.started_at + Duration::from_millis(100);
        let events = session.feed(later, &vec![0.1; 2 * FRAME], &[]);
        let frames = events
            .iter()
            .filter(|e| matches!(e, SessionEvent::Audio(_)))
            .count();
        assert_eq!(frames, 2, "{events:?}");
        assert!(!events.iter().any(|e| matches!(e, SessionEvent::Failed(_))));
    }

    #[test]
    fn the_capture_fallback_notice_shows_once_per_recording() {
        let mut session = idle_session(true);
        session.mic = Some(Microphone::running_for_test());
        session.assembler.configure_system(true);
        let notices = |events: Vec<SessionEvent>| {
            events
                .into_iter()
                .filter(|event| matches!(event, SessionEvent::Notice(_)))
                .count()
        };
        session.sys = Some(SystemAudio::fell_back_for_test());
        assert_eq!(notices(session.pump()), 1);
        // System capture turned off and on: a new recorder falls back again, but stays quiet.
        session.sys = Some(SystemAudio::fell_back_for_test());
        assert_eq!(notices(session.pump()), 0);
    }

    #[test]
    fn moved_system_source_gives_one_notice() {
        let mut session = idle_session(true);
        session.mic = Some(Microphone::running_for_test());
        session.sys = Some(SystemAudio::moved_for_test("new output"));
        session.assembler.configure_system(true);
        // Microphone audio buffered while the system recorder was being replaced.
        session.assembler.mic_queue.extend([0.1; 1200]);

        let notices = |events: Vec<SessionEvent>| {
            events
                .into_iter()
                .filter(|event| matches!(event, SessionEvent::Notice(_)))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            notices(session.pump()),
            vec![SessionEvent::Notice(
                "System audio now records new output".to_owned()
            )]
        );
        assert!(notices(session.pump()).is_empty());
        // The swap padded the system channel up to the microphone's backlog.
        assert_eq!(
            session.assembler.sys_queue.len(),
            session.assembler.mic_queue.len()
        );
    }

    /// As if `ms` more had passed since the session's last step.
    fn pass(session: &mut ListenSession, ms: u64) {
        let ms = Duration::from_millis(ms);
        session.started_at -= ms;
        session.last_mic_delivery -= ms;
        session.last_sys_delivery -= ms;
    }

    /// `ms` of near silence, with `marker` as the sample at each of `at`.
    fn marked(ms: usize, at: &[usize], marker: f32) -> Vec<f32> {
        let mut samples = vec![0.01; ms * 16];
        for &i in at {
            samples[i] = marker;
        }
        samples
    }

    /// Where `marker` is in one channel (0 microphone, 1 system) of everything sent.
    fn positions(events: &[SessionEvent], channel: usize, marker: f32) -> Vec<usize> {
        audio(events)
            .as_chunks::<2>()
            .0
            .iter()
            .enumerate()
            .filter(|(_, pair)| pair[channel] == marker)
            .map(|(i, _)| i)
            .collect()
    }

    fn notices(events: &[SessionEvent]) -> Vec<&str> {
        events
            .iter()
            .filter_map(|e| match e {
                SessionEvent::Notice(text) => Some(text.as_str()),
                _ => None,
            })
            .collect()
    }

    fn failed(events: &[SessionEvent]) -> bool {
        events.iter().any(|e| matches!(e, SessionEvent::Failed(_)))
    }

    type Queue = Arc<std::sync::Mutex<crate::audio::microphone::SampleQueue>>;

    /// A session one second and 300 samples into its recording, the 300 not sent yet.
    fn running_session() -> (ListenSession, Queue, Vec<SessionEvent>) {
        let (mut session, queue) = ListenSession::with_test_mic(None);
        pass(&mut session, 1_000);
        queue.lock().unwrap().push(&vec![0.01; 16_300]);
        let events = session.pump();
        assert_eq!(session.assembler.mic_queue.len(), 300);
        (session, queue, events)
    }

    /// The marker in the system audio that arrives during [`open_for`].
    const EARLY_SYSTEM: f32 = 0.7;

    /// Opening system audio takes `ms`, while the microphone delivers `mic`.
    fn open_for(
        session: &mut ListenSession,
        queue: &Queue,
        ms: u64,
        mic: &[f32],
        works: bool,
    ) -> Vec<SessionEvent> {
        let events = session.open_system_with(None, |_| {
            for chunk in mic.chunks(320) {
                queue.lock().unwrap().push_live(chunk);
            }
            if !works {
                return Err(SystemAudioError::NoMonitor);
            }
            let sys = SystemAudio::moved_for_test("");
            sys.take_moved();
            sys.take_swapped();
            let early = sys.queue_handle_for_test();
            early.lock().unwrap().hold_for_test(2);
            // A recorder already delivers while its start is still being checked.
            early
                .lock()
                .unwrap()
                .push(&marked(100, &[200], EARLY_SYSTEM));
            Ok(sys)
        });
        pass(session, ms);
        events
    }

    /// Opens system audio for `ms` in a running session, with 100 ms of it at the end, then
    /// pumps unless `stop_at_once`, and stops. The markers are 0.5 (microphone) and 0.7 (system).
    fn slow_open(ms: usize, stop_at_once: bool) -> Vec<SessionEvent> {
        let (mut session, queue, mut events) = running_session();
        let mic = marked(ms, &[1_000, ms * 16 - 700], 0.5);
        events.extend(open_for(&mut session, &queue, ms as u64, &mic, true));
        if !stop_at_once {
            events.extend(session.pump());
            assert!(session.is_capturing());
        }
        events.extend(session.stop());
        events
    }

    #[test]
    fn a_slow_open_of_system_audio_keeps_every_sample_in_its_place() {
        for (ms, stop_at_once) in [(1_500, false), (5_000, false), (5_000, true)] {
            let events = slow_open(ms, stop_at_once);
            let end = 16_300 + ms * 16;
            assert!(!failed(&events), "{ms} ms");
            assert_eq!(notices(&events), Vec::<&str>::new(), "{ms} ms");
            assert_eq!(positions(&events, 0, 0.5), [17_300, end - 700], "{ms} ms");
            // The system audio that arrived meanwhile is the end of the stretch.
            assert_eq!(positions(&events, 1, 0.7), [end - 1_600 + 200], "{ms} ms");
            assert_eq!(audio(&events).len(), 2 * end, "{ms} ms");
        }
    }

    #[test]
    fn audio_lost_during_an_open_becomes_silence_and_one_notice() {
        let events = slow_open(35_000, false);
        assert!(!failed(&events));
        assert_eq!(notices(&events), [format_lost_notice(5 * 16_000)]);
        // The first marker was in the five seconds the queue could not hold.
        let end = 16_300 + 35_000 * 16;
        assert_eq!(positions(&events, 0, 0.5), [end - 700]);
        assert_eq!(positions(&events, 1, 0.7), [end - 1_600 + 200]);
        assert_eq!(audio(&events).len(), 2 * end);
        let left = audio(&events);
        let lost = &left.as_chunks::<2>().0[16_300..16_300 + 5_000 * 16];
        assert!(lost.iter().all(|pair| pair[0] == 0.0));
    }

    #[test]
    fn a_slow_open_that_fails_keeps_the_microphone_in_its_place() {
        let (mut session, queue, mut events) = running_session();
        let mic = marked(5_000, &[1_000, 79_000], 0.5);
        events.extend(open_for(&mut session, &queue, 5_000, &mic, false));
        events.extend(session.pump());
        events.extend(session.stop());
        assert!(!failed(&events));
        assert_eq!(
            notices(&events),
            [format_mic_only_notice(&SystemAudioError::NoMonitor)]
        );
        assert_eq!(positions(&events, 0, 0.5), [17_300, 95_300]);
        assert_eq!(audio(&events).len(), 2 * (16_300 + 80_000));
    }

    #[test]
    fn a_loss_next_to_an_open_still_ends_the_recording() {
        let too_much = vec![0.1; 31 * 16_000];
        for before in [true, false] {
            let (mut session, queue, _) = running_session();
            if before {
                queue.lock().unwrap().push(&too_much);
            }
            let opened = open_for(&mut session, &queue, 100, &[0.1; 1_600], true);
            if !before {
                queue.lock().unwrap().push(&too_much);
            }
            assert!(!failed(&opened));
            assert!(failed(&session.pump()), "before: {before}");
            assert!(!session.is_capturing());
        }
    }

    #[test]
    fn a_loss_while_the_sources_open_is_not_part_of_the_recording() {
        let (mut session, queue) = ListenSession::with_test_mic(None);
        queue.lock().unwrap().push(&vec![0.5; 31 * 16_000]);
        session.mic_lost = ListenSession::discard_opening(session.mic.as_ref().unwrap());
        let mut events = session.pump();
        assert!(session.is_capturing());
        events.extend(session.stop());
        assert!(
            !failed(&events) && notices(&events).is_empty(),
            "{events:?}"
        );
        assert!(positions(&events, 0, 0.5).is_empty());
    }

    #[test]
    fn a_pause_that_ended_before_a_slow_open_adds_no_time() {
        let gate = PauseGate::new();
        let (mut session, queue, mut events) = running_session();
        // Not seen by the session yet, as when the daemon was busy.
        gate.set(true).unwrap();
        pass(&mut session, 20_000);
        gate.set(false).unwrap();
        let mic = marked(5_000, &[1_000, 79_000], 0.5);
        events.extend(open_for(&mut session, &queue, 5_000, &mic, true));
        session.reanchor(); // the daemon's `sync_pause`
        events.extend(session.pump());
        events.extend(session.stop());
        assert!(!failed(&events) && notices(&events).is_empty());
        assert_eq!(positions(&events, 0, 0.5), [17_300, 95_300]);
        assert_eq!(audio(&events).len(), 2 * (16_300 + 80_000));
    }

    #[test]
    fn a_pause_right_after_an_open_forgets_what_waited() {
        let (mut session, queue, _) = running_session();
        open_for(
            &mut session,
            &queue,
            35_000,
            &marked(35_000, &[], 0.5),
            true,
        );
        session.set_paused(true);
        let _ = queue.lock().unwrap().take(usize::MAX); // the pause gate empties it
        assert!(audio(&session.pump()).is_empty());
        session.set_paused(false);
        queue.lock().unwrap().push(&marked(100, &[400], 0.5));
        let mut events = session.pump();
        events.extend(session.stop());
        assert_eq!(positions(&events, 0, 0.5), [400]);
        assert_eq!(audio(&events).len(), 2 * 1_600);
    }

    #[test]
    fn an_open_between_a_resume_and_the_next_pause_is_forgotten_too() {
        let (mut session, queue, _) = running_session();
        session.set_paused(true);
        // Resumed, opened and paused again before the session heard of the resume.
        open_for(
            &mut session,
            &queue,
            35_000,
            &marked(35_000, &[], 0.5),
            true,
        );
        session.set_paused(true);
        let _ = queue.lock().unwrap().take(usize::MAX);
        session.set_paused(false);
        queue.lock().unwrap().push(&marked(100, &[400], 0.5));
        let mut events = session.pump();
        events.extend(session.stop());
        assert_eq!(positions(&events, 0, 0.5), [400]);
    }

    #[test]
    fn a_wait_of_just_under_two_seconds_loses_nothing() {
        let (mut session, queue, mut events) = running_session();
        pass(&mut session, 1_990);
        queue
            .lock()
            .unwrap()
            .push(&marked(1_990, &[10, 31_000], 0.5));
        events.extend(session.pump());
        events.extend(session.stop());
        assert!(!failed(&events) && notices(&events).is_empty());
        assert_eq!(positions(&events, 0, 0.5), [16_310, 47_300]);
    }

    #[test]
    fn a_long_wait_without_an_open_keeps_the_microphone_in_its_place() {
        let (mut session, queue, mut events) = running_session();
        pass(&mut session, 10_000);
        queue
            .lock()
            .unwrap()
            .push(&marked(10_000, &[1_000, 159_000], 0.5));
        events.extend(session.pump());
        events.extend(session.stop());
        assert!(!failed(&events) && notices(&events).is_empty());
        assert_eq!(positions(&events, 0, 0.5), [17_300, 175_300]);
    }

    #[test]
    fn a_replaced_microphone_gives_a_notice() {
        let mut mic = Microphone::running_for_test();
        assert_eq!(
            ListenSession::microphone_opened(&mic),
            [SessionEvent::Started {
                device: "fake microphone".to_owned()
            }]
        );
        mic.replace_for_test("Desk Microphone");
        assert_eq!(
            notices(&ListenSession::microphone_opened(&mic)),
            ["Desk Microphone gave no sound, so the default microphone is used"]
        );
    }

    /// Runs `minutes` of 50 ms pumps where the microphone delivers `per_tick` samples.
    fn run_feed(per_tick: usize, minutes: u64) -> Vec<SessionEvent> {
        let mut session = idle_session(false);
        let ticks = minutes * 60 * 20;
        let mut events = Vec::new();
        let mut owed = 0.0_f64;
        for tick in 1..=ticks {
            owed += per_tick as f64 / 100.0;
            let count = owed as usize;
            owed -= count as f64;
            let now = session.started_at + Duration::from_millis(50 * tick);
            events.extend(session.feed(now, &vec![0.1; count], &[]));
        }
        events
    }

    #[test]
    fn a_feed_one_percent_fast_never_aborts() {
        // 808 samples per 50 ms instead of 800.
        let events = run_feed(80_800, 5);
        assert!(!events.iter().any(|e| matches!(e, SessionEvent::Failed(_))));
        let notices = events
            .iter()
            .filter(|e| matches!(e, SessionEvent::Notice(_)))
            .count();
        assert!((1..=5).contains(&notices), "{notices} notices");
    }

    #[test]
    fn a_feed_one_percent_slow_never_aborts() {
        // 792 samples per 50 ms instead of 800.
        let events = run_feed(79_200, 5);
        assert!(!events.iter().any(|e| matches!(e, SessionEvent::Failed(_))));
        let notices = events
            .iter()
            .filter(|e| matches!(e, SessionEvent::Notice(_)))
            .count();
        assert!(notices <= 5, "{notices} notices");
    }

    #[test]
    fn unaligned_channel_packets_keep_every_sample_in_order() {
        let mut assembler = StereoAssembler::new(true);
        let total = 2_150usize;
        let left_in: Vec<f32> = (0..total).map(|i| (i as f32) + 1.0).collect();
        let right_in: Vec<f32> = (0..total).map(|i| -((i as f32) + 1.0)).collect();

        let mut left_cursor = 0;
        let mut right_cursor = 0;
        let mut output = Vec::new();

        while left_cursor < total || right_cursor < total {
            let next_left = (left_cursor + 317).min(total);
            let next_right = (right_cursor + 503).min(total);
            assert!(assembler.ingest(
                &left_in[left_cursor..next_left],
                &right_in[right_cursor..next_right],
            ));
            left_cursor = next_left;
            right_cursor = next_right;

            while let Some(frame) = assembler.pull_live(false, false) {
                output.extend(frame);
            }
        }
        while let Some(frame) = assembler.pull_finishing() {
            output.extend(frame);
        }

        let expected: Vec<f32> = left_in
            .iter()
            .zip(right_in.iter())
            .flat_map(|(&l, &r)| [l, r])
            .collect();
        assert_eq!(output, expected);
    }

    #[test]
    fn live_mode_waits_for_short_system_channel_and_finishing_pads_tail() {
        let mut assembler = StereoAssembler::new(true);
        assert!(assembler.ingest(&vec![0.12; 850], &vec![0.57; 400]));
        assert!(assembler.pull_live(false, false).is_none());

        assert!(assembler.ingest(&[], &vec![0.57; 430]));
        let full = assembler
            .pull_live(false, false)
            .expect("full frame should be emitted once system catches up");
        assert_eq!(full.len(), FRAME * 2);
        assert!(
            full.as_chunks::<2>()
                .0
                .iter()
                .all(|pair| pair == &[0.12, 0.57])
        );

        // 50 mic samples and 30 system samples remain: too short for live mode.
        assert!(assembler.pull_live(false, false).is_none());

        let tail = assembler
            .pull_finishing()
            .expect("finishing should emit padded tail");
        assert_eq!(tail.len(), 50 * 2);
        for (idx, pair) in tail.as_chunks::<2>().0.iter().enumerate() {
            assert_eq!(pair[0], 0.12);
            assert_eq!(pair[1], if idx < 30 { 0.57 } else { 0.0 });
        }
        assert!(assembler.pull_finishing().is_none());
    }

    #[test]
    fn quiet_system_channel_fills_right_with_zeros_until_active_again() {
        let mut assembler = StereoAssembler::new(true);
        assert!(assembler.ingest(&vec![0.21; FRAME], &[]));
        assert!(assembler.pull_live(false, false).is_none());

        let quiet_frame = assembler
            .pull_live(false, true)
            .expect("quiet system channel should allow mic frame out");
        assert_eq!(quiet_frame.len(), FRAME * 2);
        assert!(
            quiet_frame
                .as_chunks::<2>()
                .0
                .iter()
                .all(|pair| pair == &[0.21, 0.0])
        );

        assert!(assembler.ingest(&vec![0.66; FRAME], &vec![0.48; FRAME]));
        let resumed_frame = assembler
            .pull_live(false, false)
            .expect("both channels have a full frame");
        assert!(
            resumed_frame
                .as_chunks::<2>()
                .0
                .iter()
                .all(|pair| pair == &[0.66, 0.48])
        );
    }

    #[test]
    fn full_queue_rejects_addition_until_system_disabled() {
        let mut assembler = StereoAssembler::new(true);
        assert!(assembler.ingest(&vec![0.25; MAX_CHANNEL_SAMPLES], &vec![0.75; 120]));
        assert!(!assembler.ingest(&[0.5], &[]));

        assembler.configure_system(false);
        assert!(assembler.sys_queue.is_empty());

        let mut frames_pulled = 0;
        while let Some(frame) = assembler.pull_live(false, false) {
            assert_eq!(frame.len(), FRAME * 2);
            assert!(
                frame
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .all(|pair| pair == &[0.25, 0.0])
            );
            frames_pulled += 1;
        }
        assert_eq!(frames_pulled, MAX_CHANNEL_SAMPLES / FRAME);
    }

    /// Noise whose level changes every 10 ms, as the echo gate's own tests use (#141).
    fn varying_noise(frames: usize, mut state: u32) -> Vec<f32> {
        let mut level = 0.0;
        (0..frames * FRAME)
            .map(|i| {
                if i % 160 == 0 {
                    state ^= state << 13;
                    state ^= state >> 17;
                    state ^= state << 5;
                    level = 0.2 + (state % 800) as f32 / 1_000.0;
                }
                state ^= state << 13;
                state ^= state >> 17;
                state ^= state << 5;
                level * (state as f32 / u32::MAX as f32 * 2.0 - 1.0)
            })
            .collect()
    }

    /// Frames whose mic hears the assistant (`reference`, at 0.55) and whose system channel is
    /// the allowed mix (a constant 0.05); returns the emitted mic and system samples.
    fn gate_with(reference: bool) -> (Vec<f32>, Vec<f32>) {
        let assistant = varying_noise(40, 1);
        let mut gate = Some(EchoGate::default());
        let mut pending = None;
        let mut emitted = Vec::new();
        for chunk in assistant.as_chunks::<FRAME>().0 {
            let frame: Vec<f32> = chunk.iter().flat_map(|&a| [0.55 * a, 0.05]).collect();
            let r = reference.then(|| chunk.to_vec());
            if let Some(out) = ListenSession::queue_audio(&mut gate, &mut pending, frame, r) {
                emitted.extend(out);
            }
        }
        if let Some((_, original)) = pending.take() {
            emitted.extend(original);
        }
        let pairs = emitted.as_chunks::<2>().0;
        (
            pairs.iter().map(|p| p[0]).collect(),
            pairs.iter().map(|p| p[1]).collect(),
        )
    }

    fn zeroed_frames(mic: &[f32], from: usize) -> usize {
        mic.as_chunks::<FRAME>().0[from..]
            .iter()
            .filter(|f| f.iter().all(|s| *s == 0.0))
            .count()
    }

    #[test]
    fn the_reference_lets_the_gate_see_the_assistant_and_never_reaches_the_system_channel() {
        let (mic, system) = gate_with(true);
        assert_eq!(mic.len(), 40 * FRAME);
        // The emitted system channel is the allowed mix, sample for sample, flush included.
        assert!(system.iter().all(|s| *s == 0.05));
        assert!(
            zeroed_frames(&mic, 10) >= 24,
            "{} of 30 frames gated",
            zeroed_frames(&mic, 10)
        );
        // Without the reference the gate compares the mic with the mix and keeps the assistant.
        let (mic, system) = gate_with(false);
        assert!(system.iter().all(|s| *s == 0.05));
        assert_eq!(zeroed_frames(&mic, 10), 0);
    }

    #[test]
    fn the_reference_is_cleared_on_a_swap_and_on_a_pause() {
        let mut session = idle_session(true);
        session.mic = Some(Microphone::running_for_test());
        session.assembler.configure_system(true);
        session.reference.extend([0.5; 1600]);
        session.sys = Some(SystemAudio::moved_for_test("new output"));
        let _ = session.pump();
        assert!(
            session.reference.is_empty(),
            "a swap realigns the reference with the system queue"
        );
        session.reference.extend([0.5; 1600]);
        session.paused = true;
        let _ = session.feed(Instant::now(), &[], &[]);
        assert!(session.reference.is_empty(), "a pause drops the reference");
    }

    #[test]
    fn disabled_echo_gate_returns_frame_without_buffering() {
        let mut gate = None;
        let mut pending = None;
        let input: Vec<f32> = (0..(FRAME * 2)).map(|i| (i as f32) * 0.001).collect();
        let out = ListenSession::queue_audio(&mut gate, &mut pending, input.clone(), None);
        assert_eq!(out, Some(input));
        assert!(pending.is_none());
    }

    #[test]
    fn enabled_echo_gate_holds_one_frame_and_flushes_on_stop() {
        let mut session = idle_session(true);
        // Silent system channel: nothing for the gate to treat as echo, so frames pass unchanged.
        let first: Vec<f32> = (0..FRAME).flat_map(|_| [0.15, 0.0]).collect();
        let second: Vec<f32> = (0..FRAME).flat_map(|_| [0.35, 0.0]).collect();

        let first_out = ListenSession::queue_audio(
            &mut session.echo_gate,
            &mut session.pending_audio,
            first.clone(),
            None,
        );
        assert!(first_out.is_none());

        let second_out = ListenSession::queue_audio(
            &mut session.echo_gate,
            &mut session.pending_audio,
            second.clone(),
            None,
        );
        assert_eq!(second_out, Some(first));

        let flushed = session.flush_audio();
        assert_eq!(flushed, Some(SessionEvent::Audio(second)));
        assert!(session.flush_audio().is_none());
    }

    #[test]
    fn missing_device_id_fails_cleanly_and_names_device() {
        let missing_id = "cpal:id:nonexistent-device-id-987654";
        let config = SessionConfig {
            device: Some(missing_id.to_owned()),
            ..Default::default()
        };
        let (session, events) = ListenSession::start(&config);
        assert!(!session.is_capturing());
        let failure = events.iter().find_map(|event| match event {
            SessionEvent::Failed(text) => Some(text),
            _ => None,
        });
        let message = failure.expect("expected a Failed event");
        assert!(
            message.contains(missing_id),
            "unexpected message: {message}"
        );
    }

    #[test]
    fn stop_without_microphone_emits_stopped_and_is_idempotent() {
        let mut session = idle_session(false);
        assert_eq!(
            session.stop(),
            vec![SessionEvent::Stopped {
                elapsed: Duration::ZERO
            }]
        );
        assert_eq!(
            session.stop(),
            vec![SessionEvent::Stopped {
                elapsed: Duration::ZERO
            }]
        );
    }

    #[test]
    fn pump_without_microphone_returns_no_events() {
        let mut session = idle_session(false);
        assert!(session.pump().is_empty());
    }

    #[tokio::test]
    async fn transcribe_utterance_rejects_malformed_base64() {
        let config = ProviderConfig::new("deepgram-stt", "unused-key", "nova-3");
        let err = transcribe_utterance(&config, "***not-valid-base64***", None)
            .await
            .expect_err("malformed base64 must fail before calling provider");
        assert!(err.to_lowercase().contains("base64") || err.to_lowercase().contains("decode"));
    }
}
