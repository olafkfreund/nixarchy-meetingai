//! Captures a Pulse or PipeWire source with `parec`, including call audio monitors.

use std::io::{BufReader, Read};
use std::process::{Child, Command, Stdio};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use super::devices::{is_speaker_monitor, label};
use super::microphone::SampleQueue;

/// Problems encountered while opening a server source.
#[derive(Debug, thiserror::Error)]
pub enum SystemAudioError {
    #[error("no audio server or parec recorder is available")]
    NoServer,
    #[error("no output monitor source is available")]
    NoMonitor,
    #[error("could not launch audio recorder: {0}")]
    Spawn(String),
    #[error("server audio capture requires Linux")]
    Unsupported,
    #[error("the speaker recording stopped")]
    Stopped,
}

struct Recorder {
    /// None for the idle slot of a per-stream capture, which records through its streams (#141).
    child: Option<Child>,
    reader: Option<JoinHandle<()>>,
    /// Only the recorder in use feeds the queue; a replacement stays muted until the old one is gone.
    live: Arc<AtomicBool>,
    /// Stopped by a recording's pause: not a failure, and the follower must not respawn it.
    /// Read with the child's health under the recorder lock.
    held: bool,
}

impl Recorder {
    fn stop(&mut self) {
        if let Some(child) = self.child.as_mut() {
            let _ = child.kill();
            let _ = child.wait();
        }
        if let Some(reader) = self.reader.take() {
            let _ = reader.join();
        }
    }
}

impl Recorder {
    /// A slot with no process: per-stream capture keeps its recorders elsewhere.
    fn idle() -> Self {
        Self {
            child: None,
            reader: None,
            live: Arc::new(AtomicBool::new(false)),
            held: false,
        }
    }

    /// Whether the process is still running (an idle slot never is).
    fn running(&mut self) -> bool {
        self.child
            .as_mut()
            .is_some_and(|child| child.try_wait().is_ok_and(|status| status.is_none()))
    }
}

impl Drop for Recorder {
    /// No path leaves a `parec` running: whoever drops the last recorder ends its process.
    fn drop(&mut self) {
        self.stop();
    }
}

struct Follow {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

/// A running `parec` process and its buffered samples.
pub struct SystemAudio {
    source: String,
    samples: Arc<Mutex<SampleQueue>>,
    recorder: Arc<Mutex<Recorder>>,
    exited: AtomicBool,
    follow: Option<Follow>,
    moved: Arc<Mutex<Option<String>>>,
    /// Set on every recorder swap, so the session can realign the system channel.
    swapped: Arc<AtomicBool>,
    /// The recorder program and the device it records now (the follower updates it).
    program: String,
    device: Arc<Mutex<String>>,
    /// The recording's pause gate, once attached: the default-output watcher replaces the
    /// recorder only under its transition lock.
    gate: Arc<Mutex<Option<std::sync::Weak<super::microphone::PauseGate>>>>,
    /// Per-stream capture leaving out excluded applications (#141); None records the whole sink.
    mix: Option<Mix>,
    /// A notice for the session, once: per-stream capture fell back to the whole sink.
    notice: Arc<Mutex<Option<String>>>,
}

fn spawn_recorder(
    program: &str,
    device: &str,
    queue: Arc<Mutex<SampleQueue>>,
    live: bool,
) -> Result<Recorder, SystemAudioError> {
    spawn_recording(program, &["--device", device], queue, live)
}

/// One application's stream (a sink input) only, for per-stream capture (#141).
fn spawn_stream_recorder(
    program: &str,
    index: u32,
    queue: Arc<Mutex<SampleQueue>>,
) -> Result<Recorder, SystemAudioError> {
    spawn_recording(
        program,
        &[&format!("--monitor-stream={index}")],
        queue,
        true,
    )
}

fn spawn_recording(
    program: &str,
    target: &[&str],
    queue: Arc<Mutex<SampleQueue>>,
    live: bool,
) -> Result<Recorder, SystemAudioError> {
    let mut child = Command::new(program)
        .args([
            "--latency-msec=50",
            "--format=float32le",
            "--rate=16000",
            "--channels=1",
        ])
        .args(target)
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|error| {
            if error.kind() == std::io::ErrorKind::NotFound {
                SystemAudioError::NoServer
            } else {
                SystemAudioError::Spawn(format!("{program} could not start: {error}"))
            }
        })?;
    let Some(stdout) = child.stdout.take() else {
        let _ = child.kill();
        let _ = child.wait();
        return Err(SystemAudioError::Spawn(format!(
            "{program} did not provide an output pipe"
        )));
    };
    let live = Arc::new(AtomicBool::new(live));
    let feeding = Arc::clone(&live);
    // Ends at EOF, which killing the child (see Drop) or its own exit produces.
    let reader = thread::spawn(move || {
        let mut input = BufReader::with_capacity(16 * 1024, stdout);
        let mut frame = [0_u8; 2048];
        let mut carry = Vec::new();
        let mut decoded = Vec::with_capacity(frame.len() / 4);
        loop {
            // Checked before the read: a block read while muted overlaps the old recorder's audio.
            let was_live = feeding.load(Ordering::Acquire);
            match input.read(&mut frame) {
                Ok(0) | Err(_) => break,
                Ok(count) => {
                    decoded.clear();
                    decode_samples(&mut carry, &frame[..count], &mut decoded);
                    if !was_live {
                        continue;
                    }
                    if let Ok(mut queue) = queue.lock() {
                        queue.push_live(&decoded);
                    }
                }
            }
        }
    });
    let deadline = Instant::now() + Duration::from_millis(200);
    let verdict = loop {
        match child.try_wait() {
            Ok(Some(_)) => break Err(SystemAudioError::NoServer),
            Ok(None) if Instant::now() < deadline => thread::sleep(Duration::from_millis(25)),
            Ok(None) => break Ok(()),
            Err(error) => {
                break Err(SystemAudioError::Spawn(format!(
                    "could not inspect {program}: {error}"
                )));
            }
        }
    };
    if let Err(error) = verdict {
        Recorder {
            child: Some(child),
            reader: Some(reader),
            live,
            held: false,
        }
        .stop();
        return Err(error);
    }
    Ok(Recorder {
        child: Some(child),
        reader: Some(reader),
        live,
        held: false,
    })
}

/// The server's readable name for a sink's monitor, or the sink id when it can't be listed.
fn describe(sink: &str) -> String {
    let device = monitor_id(sink);
    super::devices::pactl(&["--format=json", "list", "sources"])
        .ok()
        .and_then(|text| {
            monitor_sources(&text)
                .into_iter()
                .find(|(id, _)| *id == device)
        })
        .map_or_else(|| sink.to_owned(), |(_, name)| name)
}

impl SystemAudio {
    /// Start recording a selected output sink or the best available monitor. With `exclude`
    /// (lower-cased application names), record each other stream on that sink instead (#141).
    /// `echo_reference` (the echo gate is on) also records the whole sink, for the gate only.
    pub fn start(
        source: Option<&str>,
        exclude: &[String],
        echo_reference: bool,
    ) -> Result<Self, SystemAudioError> {
        if !cfg!(target_os = "linux") {
            return Err(SystemAudioError::Unsupported);
        }
        let named = source
            .filter(|id| !id.trim().is_empty())
            .map(|id| sink_name(id).to_owned());
        if !exclude.is_empty() {
            let ops = MixOps {
                inputs: Box::new(|| {
                    super::devices::pactl(&["--format=json", "list", "sink-inputs"])
                }),
                sink: Box::new(move || {
                    let name = named.clone().or_else(|| {
                        super::devices::pactl(&["get-default-sink"])
                            .ok()
                            .and_then(|t| t.lines().next().map(str::trim).map(str::to_owned))
                            .filter(|s| !s.is_empty())
                    })?;
                    let sinks = super::devices::pactl(&["--format=json", "list", "sinks"]).ok()?;
                    sink_index(&sinks, &name).map(|i| (i, name))
                }),
                subscribe: Some(("pactl".to_owned(), vec!["subscribe".to_owned()])),
                poll: Duration::from_secs(2),
            };
            return Self::start_excluding("parec", exclude.to_vec(), ops, echo_reference);
        }
        if let Some(id) = source.filter(|id| !id.trim().is_empty()) {
            return Self::launch("parec", &monitor_id(id), id);
        }
        Self::start_following("parec", || {
            super::devices::pactl(&["get-default-sink"])
                .ok()
                .and_then(|text| text.lines().next().map(str::trim).map(str::to_owned))
                .filter(|sink| !sink.is_empty())
        })
    }

    fn start_following(
        program: &str,
        probe: impl Fn() -> Option<String> + Send + 'static,
    ) -> Result<Self, SystemAudioError> {
        let preferred = probe();
        let monitors = super::devices::pactl(&["--format=json", "list", "sources"])
            .ok()
            .map(|text| monitor_sources(&text))
            .unwrap_or_default();
        let (device, name, current_sink) = if let Some(sink) = preferred {
            let device = monitor_id(&sink);
            let name = monitors
                .iter()
                .find(|(id, _)| id == &device)
                .map_or_else(|| sink.clone(), |(_, name)| name.clone());
            (device, name, sink)
        } else {
            let (device, name) = monitors.first().ok_or(SystemAudioError::NoMonitor)?;
            let sink = device.strip_suffix(".monitor").unwrap_or(device).to_owned();
            (device.clone(), name.clone(), sink)
        };
        let mut audio = Self::launch(program, &device, &name)?;
        let stop = Arc::new(AtomicBool::new(false));
        let recorder = Arc::clone(&audio.recorder);
        let recorded = Arc::clone(&audio.device);
        let gate_slot = Arc::clone(&audio.gate);
        let samples = Arc::clone(&audio.samples);
        let moved = Arc::clone(&audio.moved);
        let swapped = Arc::clone(&audio.swapped);
        let thread_stop = Arc::clone(&stop);
        let program = program.to_owned();
        let thread = thread::spawn(move || {
            let mut current_sink = current_sink;
            let mut next_probe = Instant::now() + Duration::from_secs(2);
            'watch: while !thread_stop.load(Ordering::Relaxed) {
                // 250 ms between checks, in slices, so Drop waits at most about 50 ms for a quiet watcher.
                for _ in 0..5 {
                    thread::sleep(Duration::from_millis(50));
                    if thread_stop.load(Ordering::Relaxed) {
                        break 'watch;
                    }
                }
                let held = recorder.lock().is_ok_and(|recorder| recorder.held);
                let alive = held || recorder.lock().is_ok_and(|mut recorder| recorder.running());
                // A dead recorder usually means its sink vanished: ask for the new default at once.
                let due = !alive || Instant::now() >= next_probe;
                let selected = if due {
                    next_probe = Instant::now() + Duration::from_secs(2);
                    probe().filter(|sink| !sink.trim().is_empty())
                } else {
                    None
                };
                let target = selected.unwrap_or_else(|| current_sink.clone());
                let follow_paused = |current_sink: &mut String| {
                    // Paused: follow the default output without recording it; resume opens it.
                    if target != *current_sink {
                        *recorded
                            .lock()
                            .unwrap_or_else(std::sync::PoisonError::into_inner) =
                            monitor_id(&target);
                        current_sink.clone_from(&target);
                    }
                };
                if held {
                    follow_paused(&mut current_sink);
                    continue;
                }
                if alive && target == current_sink {
                    continue;
                }
                let replace = |current_sink: &mut String| -> bool {
                    match spawn_recorder(
                        &program,
                        &monitor_id(&target),
                        Arc::clone(&samples),
                        false,
                    ) {
                        Ok(new) => {
                            // Before the handover, so a slow lookup cannot delay the notice (and its echo-gate reset).
                            let label = (target != *current_sink).then(|| describe(&target));
                            let live = Arc::clone(&new.live);
                            let old = {
                                let mut recorder = recorder
                                    .lock()
                                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                                if recorder.held {
                                    drop(recorder);
                                    drop(new); // a paused recorder is never replaced by a live one
                                    return true;
                                }
                                *recorded
                                    .lock()
                                    .unwrap_or_else(std::sync::PoisonError::into_inner) =
                                    monitor_id(&target);
                                std::mem::replace(&mut *recorder, new)
                            };
                            drop(old);
                            if let Some(label) = label {
                                *moved
                                    .lock()
                                    .unwrap_or_else(std::sync::PoisonError::into_inner) =
                                    Some(label);
                                current_sink.clone_from(&target);
                            }
                            swapped.store(true, Ordering::Release);
                            live.store(true, Ordering::Release);
                            true
                        }
                        Err(_) => alive,
                    }
                };
                let gate = gate_slot
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .as_ref()
                    .and_then(std::sync::Weak::upgrade);
                // Under the recording's transition lock: a pause cannot complete between this
                // check and the new recorder starting, and while paused nothing is started.
                let keep_watching = match gate {
                    Some(gate) => gate.with_lock(|t| {
                        if t.paused() || t.closed() {
                            follow_paused(&mut current_sink);
                            true
                        } else {
                            replace(&mut current_sink)
                        }
                    }),
                    None => replace(&mut current_sink),
                };
                if !keep_watching {
                    break;
                }
            }
        });
        audio.follow = Some(Follow {
            stop,
            thread: Some(thread),
        });
        Ok(audio)
    }

    fn start_excluding(
        program: &str,
        exclude: Vec<String>,
        ops: MixOps,
        echo_reference: bool,
    ) -> Result<Self, SystemAudioError> {
        let samples = Arc::new(Mutex::new(SampleQueue::new(
            crate::audio::SAMPLE_RATE as usize * 2,
        )));
        let moved = Arc::new(Mutex::new(None));
        let notice = Arc::new(Mutex::new(None));
        let (mix, shown) = Mix::start(
            program,
            exclude,
            ops,
            Arc::clone(&samples),
            Arc::clone(&moved),
            Arc::clone(&notice),
            echo_reference,
        )?;
        let monitor = mix.monitor.clone();
        Ok(Self {
            source: shown,
            samples,
            recorder: Arc::new(Mutex::new(Recorder::idle())),
            exited: AtomicBool::new(false),
            follow: None,
            moved,
            swapped: Arc::new(AtomicBool::new(false)),
            program: program.to_owned(),
            device: Arc::new(Mutex::new(monitor)),
            gate: Arc::new(Mutex::new(None)),
            mix: Some(mix),
            notice,
        })
    }

    /// Whole-sink samples for the echo gate while per-stream capture leaves apps out (#141);
    /// None when there is no separate reference (the system channel is the whole sink).
    pub fn take_reference(&self, limit: usize) -> Option<Vec<f32>> {
        let queue = self.mix.as_ref()?.reference.as_ref()?;
        Some(SampleQueue::take_from(queue, limit))
    }

    /// A notice to show once: per-stream capture fell back to the whole sink (#141).
    pub fn take_notice(&self) -> Option<String> {
        self.notice.lock().ok().and_then(|mut n| n.take())
    }

    /// Record one input source exactly as named by the server.
    pub fn start_input(source: &str) -> Result<Self, SystemAudioError> {
        if !cfg!(target_os = "linux") {
            return Err(SystemAudioError::Unsupported);
        }
        Self::launch("parec", source, source)
    }

    /// Run `program` (normally `parec`) on `device` and wait briefly to see that it stays up.
    fn launch(program: &str, device: &str, shown: &str) -> Result<Self, SystemAudioError> {
        let samples = Arc::new(Mutex::new(SampleQueue::new(
            crate::audio::SAMPLE_RATE as usize * 2,
        )));
        let recorder = spawn_recorder(program, device, Arc::clone(&samples), true)?;
        Ok(Self {
            source: shown.to_owned(),
            samples,
            recorder: Arc::new(Mutex::new(recorder)),
            exited: AtomicBool::new(false),
            follow: None,
            moved: Arc::new(Mutex::new(None)),
            swapped: Arc::new(AtomicBool::new(false)),
            program: program.to_owned(),
            device: Arc::new(Mutex::new(device.to_owned())),
            gate: Arc::new(Mutex::new(None)),
            mix: None,
            notice: Arc::new(Mutex::new(None)),
        })
    }

    /// The chosen sink label or exact input source.
    pub fn source(&self) -> &str {
        &self.source
    }

    /// Let a recording's pause stop this recorder (the process and its pipe) and start a fresh one.
    pub fn attach_pause(&self, gate: &Arc<super::microphone::PauseGate>) {
        let (queue, hook) = self.pause_link(gate);
        gate.attach(&queue, hook);
    }

    /// This recorder's queue and pause hook, for registering under a held transition lock.
    pub(crate) fn pause_link(
        &self,
        gate: &Arc<super::microphone::PauseGate>,
    ) -> (Arc<Mutex<SampleQueue>>, super::microphone::PauseHook) {
        *self
            .gate
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(Arc::downgrade(gate));
        if let Some(mix) = &self.mix {
            let hook = mix.pause_hook(self.program.clone(), Arc::clone(&self.samples));
            return (Arc::clone(&self.samples), hook);
        }
        let (recorder, queue, device) = (
            Arc::downgrade(&self.recorder),
            Arc::downgrade(&self.samples),
            Arc::clone(&self.device),
        );
        let program = self.program.clone();
        let hook: super::microphone::PauseHook = Box::new(move |on| {
            let (Some(recorder), Some(queue)) = (recorder.upgrade(), queue.upgrade()) else {
                return Ok(()); // the recorder is gone
            };
            let mut current = recorder
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if on {
                current.held = true;
                current.stop();
                return Ok(());
            }
            if !current.held {
                return Ok(()); // already recording: never a second process
            }
            let device = device
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .clone();
            let fresh = spawn_recorder(&program, &device, queue, true)
                .map_err(|e| format!("Could not reopen the speaker recording: {e}"))?;
            let mut old = std::mem::replace(&mut *current, fresh);
            old.stop();
            Ok(())
        });
        (Arc::clone(&self.samples), hook)
    }

    /// Remove up to `limit` oldest samples.
    pub fn take(&self, limit: usize) -> Vec<f32> {
        SampleQueue::take_from(&self.samples, limit)
    }

    /// Whether the recorder process is still alive.
    pub fn is_running(&self) -> bool {
        if let Some(mix) = &self.mix {
            return mix.running();
        }
        let Ok(mut recorder) = self.recorder.lock() else {
            return false;
        };
        // Under the recorder lock: a pause cannot stop the child between these two reads.
        if recorder.held {
            return true; // stopped by a pause, not failed
        }
        if let Some(follow) = &self.follow {
            return follow
                .thread
                .as_ref()
                .is_some_and(|thread| !thread.is_finished());
        }
        if self.exited.load(Ordering::Relaxed) {
            return false;
        }
        let alive = recorder.running();
        if !alive {
            self.exited.store(true, Ordering::Relaxed);
        }
        alive
    }

    /// Whether the recorder was replaced since the last call.
    pub fn take_swapped(&self) -> bool {
        self.swapped.swap(false, Ordering::AcqRel)
    }

    /// Take the latest output name reported by the watcher.
    pub fn take_moved(&self) -> Option<String> {
        self.moved.lock().ok().and_then(|mut moved| moved.take())
    }

    /// Whether unread samples are available.
    pub fn has_samples(&self) -> bool {
        self.samples.lock().is_ok_and(|queue| !queue.is_empty())
    }

    /// Number of samples evicted by the bounded buffer.
    pub fn dropped(&self) -> u64 {
        self.samples
            .lock()
            .map(|queue| queue.dropped())
            .unwrap_or(0)
    }

    /// Report an ended recorder to the caller.
    pub fn failure(&self) -> Option<String> {
        if !self.is_running() {
            Some("audio recorder has stopped".to_owned())
        } else {
            None
        }
    }
}

#[cfg(test)]
impl SystemAudio {
    /// A recorder whose process has already exited, for tests of the callers.
    pub(crate) fn stopped_for_test() -> Self {
        let mut child = Command::new("true").spawn().expect("spawn true");
        let _ = child.wait();
        Self {
            source: "fake output".to_owned(),
            samples: Arc::new(Mutex::new(SampleQueue::new(16))),
            recorder: Arc::new(Mutex::new(Recorder {
                child: Some(child),
                reader: None,
                live: Arc::new(AtomicBool::new(true)),
                held: false,
            })),
            exited: AtomicBool::new(true),
            follow: None,
            moved: Arc::new(Mutex::new(None)),
            swapped: Arc::new(AtomicBool::new(false)),
            program: "true".to_owned(),
            device: Arc::new(Mutex::new(String::new())),
            gate: Arc::new(Mutex::new(None)),
            mix: None,
            notice: Arc::new(Mutex::new(None)),
        }
    }

    /// The queue a producer pushes into, for tests that act as the producer.
    pub(crate) fn queue_handle_for_test(&self) -> Arc<Mutex<SampleQueue>> {
        Arc::clone(&self.samples)
    }

    /// A running recorder that reports the per-stream fallback notice (#141).
    pub(crate) fn fell_back_for_test() -> Self {
        let audio = Self::moved_for_test("");
        audio.moved.lock().expect("lock moved").take();
        audio.swapped.store(false, Ordering::Relaxed);
        *audio.notice.lock().expect("lock notice") = Some(FALLBACK_NOTICE.to_owned());
        audio
    }

    pub(crate) fn moved_for_test(name: &str) -> Self {
        let mut audio = Self::stopped_for_test();
        let child = Command::new("sleep")
            .arg("60")
            .spawn()
            .expect("spawn sleep");
        audio.recorder = Arc::new(Mutex::new(Recorder {
            child: Some(child),
            reader: None,
            live: Arc::new(AtomicBool::new(true)),
            held: false,
        }));
        audio.exited.store(false, Ordering::Relaxed);
        *audio.moved.lock().expect("lock moved") = Some(name.to_owned());
        audio.swapped.store(true, Ordering::Relaxed);
        audio
    }
}

impl Drop for SystemAudio {
    fn drop(&mut self) {
        drop(self.mix.take());
        if let Some(follow) = &mut self.follow {
            follow.stop.store(true, Ordering::Relaxed);
            if let Some(thread) = follow.thread.take() {
                let _ = thread.join();
            }
        }
        let mut recorder = self
            .recorder
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        recorder.stop();
    }
}

// ----- per-stream capture: leaving out excluded applications (#141) -----

/// One sink input (an application's playback stream) from `pactl -f json list sink-inputs`.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct SinkInput {
    pub index: u32,
    pub sink: u32,
    pub app: String,
    pub media: String,
}

/// The sink inputs in a `pactl -f json list sink-inputs` dump. Unreadable output is an error,
/// never an empty list, so a bad listing falls back instead of recording nothing.
pub(crate) fn sink_inputs(json: &str) -> Result<Vec<SinkInput>, String> {
    let value: serde_json::Value =
        serde_json::from_str(json).map_err(|e| format!("unreadable sink-input list: {e}"))?;
    let entries = value
        .as_array()
        .ok_or("the sink-input list is not a list")?;
    entries
        .iter()
        .map(|e| {
            let number = |key: &str| {
                e.get(key)
                    .and_then(serde_json::Value::as_u64)
                    .and_then(|n| u32::try_from(n).ok())
                    .ok_or_else(|| format!("a sink input without {key}"))
            };
            let property = |key: &str| {
                e.pointer(&format!("/properties/{}", key.replace('/', "~1")))
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or_default()
                    .to_owned()
            };
            Ok(SinkInput {
                index: number("index")?,
                sink: number("sink")?,
                app: property("application.name"),
                media: property("media.name"),
            })
        })
        .collect()
}

/// The index of the sink named `name` in a `pactl -f json list sinks` dump.
pub(crate) fn sink_index(json: &str, name: &str) -> Option<u32> {
    let value: serde_json::Value = serde_json::from_str(json).ok()?;
    value.as_array()?.iter().find_map(|e| {
        (e.get("name")?.as_str()? == name)
            .then(|| e.get("index")?.as_u64())
            .flatten()
            .and_then(|n| u32::try_from(n).ok())
    })
}

/// The sink a named output records, in either spelling the capture accepts (`x` or `x.monitor`).
pub(crate) fn sink_name(output: &str) -> &str {
    output.strip_suffix(".monitor").unwrap_or(output)
}

/// How far a stream may lag the clock before its oldest samples are dropped: 100 ms.
const MIX_LAG: usize = crate::audio::SAMPLE_RATE as usize / 10;

/// One clock tick of the mix: `due` samples, each stream adding what it has from its front and
/// silence after. A stream more than `MIX_LAG` behind drops its oldest excess first, so a late
/// block is never mixed into a later moment. The sum is clamped to [-1, 1].
pub(crate) fn mix_step(
    pending: &mut [&mut std::collections::VecDeque<f32>],
    due: usize,
) -> Vec<f32> {
    let mut out = vec![0.0_f32; due];
    for stream in pending.iter_mut() {
        if stream.len() > due + MIX_LAG {
            let excess = stream.len() - due;
            stream.drain(..excess);
        }
        for (slot, sample) in out.iter_mut().zip(stream.drain(..due.min(stream.len()))) {
            *slot += sample;
        }
    }
    for sample in &mut out {
        *sample = sample.clamp(-1.0, 1.0);
    }
    out
}

/// What per-stream capture asks the audio server; tests replace it.
pub(crate) struct MixOps {
    /// `pactl -f json list sink-inputs`.
    pub inputs: Box<dyn Fn() -> Result<String, String> + Send>,
    /// The index of the captured sink: the named output's, else the default sink's.
    pub sink: Box<dyn Fn() -> Option<(u32, String)> + Send>,
    /// A command whose output lines name sink-input changes (`pactl subscribe`).
    pub subscribe: Option<(String, Vec<String>)>,
    /// The backstop re-list interval.
    pub poll: Duration,
}

struct Stream {
    recorder: Recorder,
    queue: Arc<Mutex<SampleQueue>>,
    pending: std::collections::VecDeque<f32>,
    restarted: bool,
}

#[derive(Default)]
struct MixShared {
    held: bool,
    streams: std::collections::BTreeMap<u32, Stream>,
    /// Whole-sink capture after per-stream capture failed; the assistant is recorded then.
    fallback: Option<Recorder>,
    fell_back: bool,
    /// The fallback recorder could not start either: no system audio.
    dead: bool,
    /// Re-list at the next tick (a subscribe event, a resume or a dead recorder).
    relist: bool,
    /// Records the whole sink into the echo gate's reference queue; never into the mix.
    reference: Option<Recorder>,
}

/// Per-stream capture: one recorder per non-excluded stream on the captured sink, mixed on the
/// wall clock into the system queue.
struct Mix {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
    shared: Arc<Mutex<MixShared>>,
    subscriber: Option<Child>,
    /// The whole-sink device the fallback records.
    monitor: String,
    /// The echo gate's whole-sink reference, when the gate is on.
    reference: Option<Arc<Mutex<SampleQueue>>>,
}

const FALLBACK_NOTICE: &str = "Could not leave out the assistant; recording all system audio";

impl Mix {
    fn fall_back(
        shared: &mut MixShared,
        program: &str,
        monitor: &str,
        out: &Arc<Mutex<SampleQueue>>,
        notice: &Mutex<Option<String>>,
        why: &str,
    ) {
        tracing::warn!(event = "capture_exclude_failed", reason = why);
        shared.streams.clear();
        shared.fell_back = true;
        // Before the recorder starts: the session hears why the assistant may now be recorded.
        *notice
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(FALLBACK_NOTICE.to_owned());
        match spawn_recorder(program, monitor, Arc::clone(out), true) {
            Ok(recorder) => shared.fallback = Some(recorder),
            Err(_) => shared.dead = true,
        }
    }

    fn start(
        program: &str,
        exclude: Vec<String>,
        ops: MixOps,
        out: Arc<Mutex<SampleQueue>>,
        moved: Arc<Mutex<Option<String>>>,
        notice: Arc<Mutex<Option<String>>>,
        echo_reference: bool,
    ) -> Result<(Self, String), SystemAudioError> {
        let (first_sink, first_name) = (ops.sink)().ok_or(SystemAudioError::NoMonitor)?;
        let monitor = monitor_id(&first_name);
        let reference = echo_reference.then(|| {
            Arc::new(Mutex::new(SampleQueue::new(
                crate::audio::SAMPLE_RATE as usize * 2,
            )))
        });
        // Without a reference the gate still runs, on the mix: less able to spot the assistant.
        let reference_recorder = reference
            .as_ref()
            .and_then(|queue| spawn_recorder(program, &monitor, Arc::clone(queue), true).ok());
        let shared = Arc::new(Mutex::new(MixShared {
            relist: true,
            reference: reference_recorder,
            ..MixShared::default()
        }));
        let woke = Arc::new(AtomicBool::new(false));
        let subscriber = ops.subscribe.as_ref().and_then(|(cmd, args)| {
            let mut child = Command::new(cmd)
                .args(args)
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .spawn()
                .ok()?;
            let stdout = child.stdout.take()?;
            let woke = Arc::clone(&woke);
            thread::spawn(move || {
                use std::io::BufRead;
                for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                    if line.contains("sink-input") {
                        woke.store(true, Ordering::Release);
                    }
                }
            });
            Some(child)
        });
        let stop = Arc::new(AtomicBool::new(false));
        let thread = {
            let (stop, shared, program, monitor) = (
                Arc::clone(&stop),
                Arc::clone(&shared),
                program.to_owned(),
                monitor.clone(),
            );
            thread::spawn(move || {
                let mut sink = (first_sink, first_name);
                let mut monitor = monitor;
                let mut next_list = Instant::now();
                let mut last_tick = Instant::now();
                let mut carry = 0.0_f64;
                while !stop.load(Ordering::Relaxed) {
                    thread::sleep(Duration::from_millis(20));
                    let now = Instant::now();
                    let mut s = shared
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    if s.held || s.fallback.is_some() || s.dead {
                        last_tick = now;
                        carry = 0.0;
                        continue;
                    }
                    let dead: Vec<u32> = s
                        .streams
                        .iter_mut()
                        .filter_map(|(i, st)| (!st.recorder.running()).then_some(*i))
                        .collect();
                    if woke.swap(false, Ordering::AcqRel)
                        || s.relist
                        || !dead.is_empty()
                        || now >= next_list
                    {
                        s.relist = false;
                        next_list = now + ops.poll;
                        let listed = (ops.inputs)().and_then(|text| sink_inputs(&text));
                        let inputs = match listed {
                            Ok(inputs) => inputs,
                            Err(why) => {
                                Self::fall_back(&mut s, &program, &monitor, &out, &notice, &why);
                                continue;
                            }
                        };
                        if let Some(next) = (ops.sink)()
                            && next.0 != sink.0
                        {
                            monitor = monitor_id(&next.1);
                            *moved
                                .lock()
                                .unwrap_or_else(std::sync::PoisonError::into_inner) =
                                Some(describe(&next.1));
                            sink = next;
                        }
                        let wanted: std::collections::BTreeSet<u32> = inputs
                            .iter()
                            .filter(|i| {
                                i.sink == sink.0 && !exclude.contains(&i.app.to_lowercase())
                            })
                            .map(|i| i.index)
                            .collect();
                        s.streams.retain(|i, _| wanted.contains(i));
                        let mut failed = None;
                        for index in &wanted {
                            let restart = match s.streams.get(index) {
                                None => false,
                                Some(st) if dead.contains(index) => {
                                    if st.restarted {
                                        failed = Some(format!("stream {index} stopped twice"));
                                        break;
                                    }
                                    true
                                }
                                Some(_) => continue,
                            };
                            let queue = Arc::new(Mutex::new(SampleQueue::new(
                                crate::audio::SAMPLE_RATE as usize * 2,
                            )));
                            match spawn_stream_recorder(&program, *index, Arc::clone(&queue)) {
                                Ok(recorder) => {
                                    s.streams.insert(
                                        *index,
                                        Stream {
                                            recorder,
                                            queue,
                                            pending: std::collections::VecDeque::new(),
                                            restarted: restart,
                                        },
                                    );
                                }
                                Err(e) => {
                                    failed = Some(format!("stream {index}: {e}"));
                                    break;
                                }
                            }
                        }
                        if let Some(why) = failed {
                            Self::fall_back(&mut s, &program, &monitor, &out, &notice, &why);
                            continue;
                        }
                    }
                    // The clock decides how much to emit; an empty set (only excluded apps
                    // playing) emits nothing, and the session's quiet path keeps the mic going.
                    let elapsed = now.duration_since(last_tick).as_secs_f64();
                    last_tick = now;
                    if s.streams.is_empty() {
                        carry = 0.0;
                        continue;
                    }
                    let exact = elapsed * f64::from(crate::audio::SAMPLE_RATE) + carry;
                    let due = exact.floor() as usize;
                    carry = exact - due as f64;
                    for st in s.streams.values_mut() {
                        let fresh = SampleQueue::take_from(&st.queue, usize::MAX);
                        st.pending.extend(fresh);
                    }
                    let mut pending: Vec<_> =
                        s.streams.values_mut().map(|st| &mut st.pending).collect();
                    let mixed = mix_step(&mut pending, due);
                    drop(s);
                    if let Ok(mut queue) = out.lock() {
                        queue.push_live(&mixed);
                    }
                }
            })
        };
        let shown = describe(&monitor);
        Ok((
            Self {
                stop,
                thread: Some(thread),
                shared,
                subscriber,
                monitor,
                reference,
            },
            shown,
        ))
    }

    fn running(&self) -> bool {
        let s = self
            .shared
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if s.held {
            return true;
        }
        if s.dead {
            return false;
        }
        drop(s);
        self.thread.as_ref().is_some_and(|t| !t.is_finished())
    }

    /// Pause stops every recorder; resume re-lists (or reopens the fallback) at once.
    fn pause_hook(
        &self,
        program: String,
        out: Arc<Mutex<SampleQueue>>,
    ) -> super::microphone::PauseHook {
        let shared = std::sync::Arc::downgrade(&self.shared);
        let monitor = self.monitor.clone();
        let reference = self.reference.clone();
        Box::new(move |on| {
            let Some(shared) = shared.upgrade() else {
                return Ok(());
            };
            let mut s = shared
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if on {
                s.held = true;
                s.streams.clear();
                s.fallback = None;
                s.reference = None;
                return Ok(());
            }
            if !s.held {
                return Ok(());
            }
            s.held = false;
            if let Some(queue) = &reference {
                s.reference = spawn_recorder(&program, &monitor, Arc::clone(queue), true).ok();
            }
            if s.fell_back {
                let recorder = spawn_recorder(&program, &monitor, Arc::clone(&out), true)
                    .map_err(|e| format!("Could not reopen the speaker recording: {e}"))?;
                s.fallback = Some(recorder);
            } else {
                s.relist = true;
            }
            Ok(())
        })
    }
}

impl Drop for Mix {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
        if let Some(child) = self.subscriber.as_mut() {
            let _ = child.kill();
            let _ = child.wait();
        }
        let mut s = self
            .shared
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        s.streams.clear();
        s.fallback = None;
        s.reference = None;
    }
}

/// The monitor source of an output sink; `.monitor` is never appended twice.
fn monitor_id(id: &str) -> String {
    format!("{}.monitor", id.strip_suffix(".monitor").unwrap_or(id))
}

/// `(id, display name)` of every monitor in a `pactl --format=json list sources` dump.
fn monitor_sources(json: &str) -> Vec<(String, String)> {
    let Ok(serde_json::Value::Array(entries)) = serde_json::from_str::<serde_json::Value>(json)
    else {
        return Vec::new();
    };
    entries
        .iter()
        .filter_map(|entry| {
            let id = entry.get("name")?.as_str()?;
            (is_speaker_monitor(entry) || id.ends_with(".monitor"))
                .then(|| (id.to_owned(), label(entry, id).to_owned()))
        })
        .collect()
}

/// Append the whole little-endian f32 samples in `carry + bytes` to `out`, keeping the remainder.
fn decode_samples(carry: &mut Vec<u8>, bytes: &[u8], out: &mut Vec<f32>) {
    carry.extend_from_slice(bytes);
    let (whole, _) = carry.as_chunks::<4>();
    out.extend(whole.iter().map(|raw| f32::from_le_bytes(*raw)));
    let used = whole.len() * 4;
    carry.drain(..used);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn fake_parec(name: &str) -> (PathBuf, PathBuf) {
        fake_parec_with(name, "")
    }

    /// `extra` is shell run before the recorder settles, e.g. to refuse a device.
    fn fake_parec_with(name: &str, extra: &str) -> (PathBuf, PathBuf) {
        let stem = format!(
            "fake-parec-{name}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        );
        let script = std::env::temp_dir().join(&stem);
        let args = std::env::temp_dir().join(format!("{stem}-args"));
        std::fs::write(
            &script,
            format!(
                "#!/bin/sh\nprintf '%s\\n' \"$@\" > '{}'\n{extra}\nexec sleep 30\n",
                args.display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&script, std::os::unix::fs::PermissionsExt::from_mode(0o755))
            .unwrap();
        (script, args)
    }

    fn wait_until(mut condition: impl FnMut() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(5);
        while !condition() {
            assert!(Instant::now() < deadline, "condition did not become true");
            thread::sleep(Duration::from_millis(25));
        }
    }

    fn recorded_device(args: &std::path::Path) -> Option<String> {
        let text = std::fs::read_to_string(args).ok()?;
        let mut args = text.lines();
        args.find(|arg| *arg == "--device")?;
        args.next().map(str::to_owned)
    }

    /// Another test forking while a fake script was open for writing gives ETXTBSY; retry that.
    fn retry_busy(mut start: impl FnMut() -> Result<SystemAudio, SystemAudioError>) -> SystemAudio {
        for _ in 0..20 {
            match start() {
                Err(SystemAudioError::Spawn(text)) if text.contains("Text file busy") => {
                    thread::sleep(Duration::from_millis(50));
                }
                other => return other.unwrap(),
            }
        }
        panic!("fake recorder stayed busy");
    }

    fn following(script: &std::path::Path, sink: &Arc<Mutex<Option<String>>>) -> SystemAudio {
        retry_busy(|| {
            let probe_sink = Arc::clone(sink);
            SystemAudio::start_following(script.to_str().unwrap(), move || {
                probe_sink.lock().unwrap().clone()
            })
        })
    }

    /// A recorder that writes 0.75 on its first run and 0.25 on every later run, through its
    /// own pipe and the reader's buffer.
    fn fake_parec_streaming(name: &str) -> PathBuf {
        fake_parec_counted(name).0
    }

    /// The streaming fake recorder and the file that counts its runs.
    fn fake_parec_counted(name: &str) -> (PathBuf, PathBuf) {
        let stem = format!(
            "fake-parec-{name}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        );
        let script = std::env::temp_dir().join(&stem);
        let count = std::env::temp_dir().join(format!("{stem}-runs"));
        let block = "$v".repeat(64);
        std::fs::write(
            &script,
            format!(
                "#!/bin/sh\nn=$(cat '{c}' 2>/dev/null || echo 0)\necho $((n + 1)) > '{c}'\nif [ \"$n\" = 0 ]; then v='\\000\\000\\100\\077'; else v='\\000\\000\\200\\076'; fi\nwhile :; do printf \"{block}\"; sleep 0.01; done\n",
                c = count.display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&script, std::os::unix::fs::PermissionsExt::from_mode(0o755))
            .unwrap();
        (script, count)
    }

    fn runs(count: &std::path::Path) -> u32 {
        std::fs::read_to_string(count)
            .ok()
            .and_then(|t| t.trim().parse().ok())
            .unwrap_or(0)
    }

    #[test]
    fn while_paused_the_watcher_follows_the_output_but_starts_nothing() {
        let (script, args) = fake_parec("pausewatch");
        let sink = Arc::new(Mutex::new(Some("desk".to_owned())));
        let audio = following(&script, &sink);
        let gate = super::super::microphone::PauseGate::new();
        audio.attach_pause(&gate);
        wait_until(|| recorded_device(&args).is_some());
        assert_eq!(recorded_device(&args).as_deref(), Some("desk.monitor"));
        gate.set(true).unwrap();
        let _ = std::fs::remove_file(&args);
        // The default output changes during the pause; the watcher probes every 2 s.
        *sink.lock().unwrap() = Some("headset".to_owned());
        thread::sleep(Duration::from_millis(2_800));
        assert_eq!(
            recorded_device(&args),
            None,
            "a recorder started during the pause"
        );
        assert!(audio.is_running());
        // Resume opens the output that is current now.
        gate.set(false).unwrap();
        wait_until(|| recorded_device(&args).is_some());
        assert_eq!(recorded_device(&args).as_deref(), Some("headset.monitor"));
        drop(audio);
        let _ = std::fs::remove_file(script);
        let _ = std::fs::remove_file(args);
    }

    #[test]
    fn after_teardown_a_resume_starts_no_recorder() {
        let (script, count) = fake_parec_counted("closed");
        let audio = retry_busy(|| SystemAudio::launch(script.to_str().unwrap(), "dev", "dev"));
        let gate = super::super::microphone::PauseGate::new();
        audio.attach_pause(&gate);
        wait_until(|| runs(&count) == 1);
        gate.set(true).unwrap();
        // Stop wins the race: the recording is torn down before the resume runs.
        gate.close();
        assert!(gate.set(false).is_err());
        assert_eq!(runs(&count), 1, "a recorder was started after teardown");
        drop(audio);
        let _ = std::fs::remove_file(script);
        let _ = std::fs::remove_file(count);
    }

    #[test]
    fn a_pause_is_never_seen_as_a_dead_recorder() {
        let script = fake_parec_streaming("health");
        let audio = Arc::new(retry_busy(|| {
            SystemAudio::launch(script.to_str().unwrap(), "dev", "dev")
        }));
        let gate = super::super::microphone::PauseGate::new();
        audio.attach_pause(&gate);
        wait_until(|| audio.has_samples());
        let done = Arc::new(AtomicBool::new(false));
        let toggler = {
            let (gate, done) = (Arc::clone(&gate), Arc::clone(&done));
            thread::spawn(move || {
                for _ in 0..4 {
                    gate.set(true).unwrap();
                    thread::sleep(Duration::from_millis(20));
                    gate.set(false).unwrap();
                }
                done.store(true, Ordering::SeqCst);
            })
        };
        let mut checks = 0;
        while !done.load(Ordering::SeqCst) {
            assert!(
                audio.is_running(),
                "a pause was reported as a failed recorder"
            );
            checks += 1;
        }
        toggler.join().unwrap();
        assert!(checks > 0);
        drop(audio);
        let _ = std::fs::remove_file(script);
    }

    #[test]
    fn a_pause_stops_the_recorder_and_resume_records_afresh() {
        let script = fake_parec_streaming("pause");
        let audio = retry_busy(|| SystemAudio::launch(script.to_str().unwrap(), "dev", "dev"));
        let gate = super::super::microphone::PauseGate::new();
        audio.attach_pause(&gate);
        wait_until(|| audio.has_samples());
        assert!(audio.take(usize::MAX).contains(&0.75));
        gate.set(true).unwrap();
        assert!(audio.is_running(), "a paused recorder is not a failure");
        thread::sleep(Duration::from_millis(200));
        assert!(
            audio.take(usize::MAX).is_empty(),
            "audio arrived while paused"
        );
        gate.set(false).unwrap();
        wait_until(|| audio.has_samples());
        thread::sleep(Duration::from_millis(100));
        let resumed = audio.take(usize::MAX);
        // Whatever the first recorder had in its pipe or the reader's buffer is gone with it.
        assert!(
            !resumed.contains(&0.75),
            "audio from before the pause survived the resume"
        );
        assert!(resumed.contains(&0.25));
        drop(audio);
        let _ = std::fs::remove_file(script);
    }

    #[test]
    fn follows_new_default_once_and_stays_running() {
        let (script, args) = fake_parec("switch");
        let sink = Arc::new(Mutex::new(Some("A".to_owned())));
        let audio = following(&script, &sink);
        wait_until(|| recorded_device(&args).as_deref() == Some("A.monitor"));
        assert!(audio.is_running());
        *sink.lock().unwrap() = Some("B".to_owned());
        wait_until(|| {
            assert!(audio.is_running());
            recorded_device(&args).as_deref() == Some("B.monitor")
        });
        wait_until(|| audio.take_moved().as_deref() == Some("B"));
        assert!(audio.is_running());
        assert_eq!(audio.take_moved(), None);
        drop(audio);
        let _ = std::fs::remove_file(script);
        let _ = std::fs::remove_file(args);
    }

    #[test]
    fn dead_child_restarts_on_new_default() {
        // Once `gone` exists, sink A has vanished: parec on A.monitor exits at once.
        let gone = std::env::temp_dir().join(format!("fake-parec-gone-{}", std::process::id()));
        let _ = std::fs::remove_file(&gone);
        let (script, args) = fake_parec_with(
            "dead-switch",
            &format!(
                "case \"$*\" in *A.monitor*) [ -e '{}' ] && exit 1;; esac",
                gone.display()
            ),
        );
        let sink = Arc::new(Mutex::new(Some("A".to_owned())));
        let audio = following(&script, &sink);
        *sink.lock().unwrap() = Some("C".to_owned());
        std::fs::write(&gone, "").unwrap();
        audio
            .recorder
            .lock()
            .unwrap()
            .child
            .as_mut()
            .unwrap()
            .kill()
            .unwrap();
        wait_until(|| recorded_device(&args).as_deref() == Some("C.monitor"));
        wait_until(|| audio.take_moved().as_deref() == Some("C"));
        assert!(audio.is_running());
        drop(audio);
        let _ = std::fs::remove_file(script);
        let _ = std::fs::remove_file(args);
        let _ = std::fs::remove_file(gone);
    }

    #[test]
    fn a_switch_never_interleaves_old_and_new_audio() {
        // Each recorder streams one value: 1.0 on A.monitor, 2.0 on B.monitor (float32le).
        let (script, args) = fake_parec_with(
            "pcm",
            r#"case "$*" in *B.monitor*) s='\000\000\000\100';; *) s='\000\000\200\077';; esac
p=$s$s$s$s$s$s$s$s; p=$p$p$p$p$p$p$p$p
while :; do printf "$p" || exit; sleep 0.004; done"#,
        );
        let sink = Arc::new(Mutex::new(Some("A".to_owned())));
        let audio = following(&script, &sink);
        let mut heard = Vec::new();
        wait_until(|| {
            heard.extend(audio.take(usize::MAX));
            heard.contains(&1.0)
        });
        *sink.lock().unwrap() = Some("B".to_owned());
        wait_until(|| {
            heard.extend(audio.take(usize::MAX));
            heard.contains(&2.0)
        });
        // Let the new recorder run on, so a late block from either one would show.
        let settle = Instant::now() + Duration::from_millis(300);
        while Instant::now() < settle {
            heard.extend(audio.take(usize::MAX));
            thread::sleep(Duration::from_millis(10));
        }
        let first_new = heard.iter().position(|&v| v == 2.0).unwrap();
        assert!(
            heard[first_new..].iter().all(|&v| v == 2.0),
            "old audio after new audio began"
        );
        drop(audio);
        let _ = std::fs::remove_file(script);
        let _ = std::fs::remove_file(args);
    }

    #[test]
    fn dead_child_with_failed_relaunch_ends_watcher() {
        let (script, args) = fake_parec("failed-relaunch");
        let sink = Arc::new(Mutex::new(Some("A".to_owned())));
        let audio = following(&script, &sink);
        std::fs::remove_file(&script).unwrap();
        audio
            .recorder
            .lock()
            .unwrap()
            .child
            .as_mut()
            .unwrap()
            .kill()
            .unwrap();
        wait_until(|| !audio.is_running());
        drop(audio);
        let _ = std::fs::remove_file(args);
    }

    #[test]
    fn explicit_launch_has_no_watcher() {
        let (script, args) = fake_parec("explicit");
        let audio = retry_busy(|| {
            SystemAudio::launch(script.to_str().unwrap(), "chosen.monitor", "chosen")
        });
        assert!(audio.follow.is_none());
        assert_eq!(recorded_device(&args).as_deref(), Some("chosen.monitor"));
        drop(audio);
        let _ = std::fs::remove_file(script);
        let _ = std::fs::remove_file(args);
    }

    #[test]
    fn dropping_following_recorder_reaps_last_child() {
        let (script, args) = fake_parec("drop");
        let sink = Arc::new(Mutex::new(Some("A".to_owned())));
        let audio = following(&script, &sink);
        *sink.lock().unwrap() = Some("B".to_owned());
        wait_until(|| recorded_device(&args).as_deref() == Some("B.monitor"));
        wait_until(|| audio.take_moved().as_deref() == Some("B"));
        let pid = audio.recorder.lock().unwrap().child.as_ref().unwrap().id();
        drop(audio);
        assert!(!std::path::Path::new(&format!("/proc/{pid}")).exists());
        let _ = std::fs::remove_file(script);
        let _ = std::fs::remove_file(args);
    }

    #[test]
    fn monitor_rules() {
        let json = r#"[
          {"name":"birch.out","monitor_of_sink":"birch"},
          {"name":"cedar.out","monitor_source":"cedar","description":"Cedar Output"},
          {"name":"elm.monitor"},
          {"name":"plain.in"},
          {"name":"fennel-desk-mic","description":"Fennel Desk Mic","monitor_of_sink":null,"monitor_source":"","state":"SUSPENDED"},
          {"name":"quince-hdmi-out.monitor","description":"Monitor of Quince HDMI","monitor_of_sink":null,"monitor_source":"quince-hdmi-out"}
        ]"#;
        assert_eq!(
            monitor_sources(json),
            [
                ("birch.out".into(), "birch.out".into()),
                ("cedar.out".into(), "Cedar Output".into()),
                ("elm.monitor".into(), "elm.monitor".into()),
                (
                    "quince-hdmi-out.monitor".into(),
                    "Monitor of Quince HDMI".into()
                )
            ]
        );
        assert!(monitor_sources("bad").is_empty());
    }

    #[test]
    fn monitor_suffix_once() {
        assert_eq!(monitor_id("cedar"), "cedar.monitor");
        assert_eq!(monitor_id("cedar.monitor"), "cedar.monitor");
    }

    #[test]
    fn decoding_is_independent_of_how_reads_are_cut() {
        let bytes: Vec<u8> = (0..500_i16)
            .map(|n| f32::from(n) * 0.5 - 100.0)
            .flat_map(f32::to_le_bytes)
            .collect();
        let mut whole = Vec::new();
        decode_samples(&mut Vec::new(), &bytes, &mut whole);
        assert_eq!(whole.len(), 500);
        for size in [1, 3, 7, 1021] {
            let (mut carry, mut split) = (Vec::new(), Vec::new());
            for chunk in bytes.chunks(size) {
                decode_samples(&mut carry, chunk, &mut split);
            }
            assert_eq!(split, whole, "chunk size {size}");
            assert!(carry.is_empty());
        }
    }

    #[test]
    fn recorder_that_exits_or_is_absent_is_an_error_and_a_live_one_is_reaped() {
        let absent = SystemAudio::launch("no-such-recorder-8841", "x", "x");
        assert!(matches!(absent, Err(SystemAudioError::NoServer)));
        // `true` ignores its arguments and exits at once.
        let quitter = SystemAudio::launch("true", "x", "x");
        assert!(matches!(quitter, Err(SystemAudioError::NoServer)));
        // A stand-in recorder that ignores its arguments and stays up.
        let script = std::env::temp_dir().join(format!("fake-parec-{}", std::process::id()));
        std::fs::write(&script, "#!/bin/sh\nexec sleep 30\n").unwrap();
        std::fs::set_permissions(&script, std::os::unix::fs::PermissionsExt::from_mode(0o755))
            .unwrap();
        let mut attempt = 0;
        let launched = loop {
            let result = SystemAudio::launch(script.to_str().unwrap(), "x", "shown");
            attempt += 1;
            match &result {
                // Another test forking while the script was open for writing gives ETXTBSY.
                Err(SystemAudioError::Spawn(text))
                    if text.contains("Text file busy") && attempt < 5 =>
                {
                    thread::sleep(Duration::from_millis(50));
                }
                _ => break result,
            }
        };
        let _ = std::fs::remove_file(&script);
        let live = launched.unwrap();
        let pid = live.recorder.lock().unwrap().child.as_ref().unwrap().id();
        drop(live);
        assert!(
            !std::path::Path::new(&format!("/proc/{pid}")).exists(),
            "child {pid} still exists"
        );
    }

    // ----- per-stream capture (#141) -----

    #[test]
    fn sink_inputs_parse_and_tell_unreadable_from_empty() {
        let json = r#"[{"index":12,"sink":7,"properties":{"application.name":"Nixi","media.name":"webaudio"}},
                      {"index":13,"sink":7,"properties":{}}]"#;
        let inputs = sink_inputs(json).unwrap();
        assert_eq!(
            inputs,
            [
                SinkInput {
                    index: 12,
                    sink: 7,
                    app: "Nixi".into(),
                    media: "webaudio".into()
                },
                SinkInput {
                    index: 13,
                    sink: 7,
                    app: String::new(),
                    media: String::new()
                },
            ]
        );
        assert_eq!(sink_inputs("[]").unwrap(), []);
        assert!(sink_inputs("Sink Input #12").is_err());
        assert!(sink_inputs(r#"{"index":1}"#).is_err());
        assert!(sink_inputs(r#"[{"sink":7}]"#).is_err());
    }

    #[test]
    fn sinks_are_found_by_name_in_either_spelling() {
        let sinks = r#"[{"index":7,"name":"cedar"},{"index":8,"name":"oak"}]"#;
        assert_eq!(sink_index(sinks, sink_name("cedar")), Some(7));
        assert_eq!(sink_index(sinks, sink_name("cedar.monitor")), Some(7));
        assert_eq!(sink_index(sinks, "pine"), None);
    }

    #[test]
    fn the_mix_follows_the_clock_sums_clamps_and_drops_late_blocks() {
        use std::collections::VecDeque;
        // A call with a full block, a stream with one sample: the call is not held back.
        let mut call: VecDeque<f32> = vec![0.5; 800].into();
        let mut quiet: VecDeque<f32> = vec![0.25].into();
        let out = mix_step(&mut [&mut call, &mut quiet], 800);
        assert_eq!(out.len(), 800);
        assert_eq!(out[0], 0.75);
        assert!(out[1..].iter().all(|s| *s == 0.5));
        // Loud streams clamp.
        let (mut a, mut b): (VecDeque<f32>, VecDeque<f32>) =
            (vec![0.75; 4].into(), vec![0.75; 4].into());
        assert!(mix_step(&mut [&mut a, &mut b], 4).iter().all(|s| *s == 1.0));
        // A stream far behind the clock drops its oldest samples, keeping the newest.
        let mut late: VecDeque<f32> = (0..(320 + MIX_LAG + 50)).map(|i| i as f32 / 1e6).collect();
        let newest = *late.back().unwrap();
        let out = mix_step(&mut [&mut late], 320);
        assert_eq!(out.last().copied(), Some(newest));
        assert!(late.is_empty());
        // Nothing to mix, nothing due: nothing out.
        assert!(mix_step(&mut [], 0).is_empty());
    }

    /// A fake `parec` for per-stream capture: records its arguments per target in `dir`, counts
    /// runs, and streams a constant per target (stream 1: 0.25, stream 2: 0.5, 5: 0.25, the
    /// whole sink: 0.125). `die_now` exits at once; `die_late` exits after 0.4 s every run.
    fn fake_streams(name: &str, die_now: &str, die_late: &str) -> (PathBuf, PathBuf) {
        let stem = format!(
            "fake-streams-{name}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        );
        let dir = std::env::temp_dir().join(format!("{stem}-d"));
        std::fs::create_dir(&dir).unwrap();
        let script = std::env::temp_dir().join(&stem);
        std::fs::write(
            &script,
            format!(
                r#"#!/bin/sh
d='{d}'
case "$5" in --monitor-stream=*) n="${{5#--monitor-stream=}}";; *) n=device;; esac
printf '%s\n' "$@" > "$d/args-$n"
echo x >> "$d/runs-$n"
[ "$n" = '{die_now}' ] && exit 1
case "$n" in 1|5) v='\000\000\200\076';; 2) v='\000\000\000\077';; device) v='\000\000\000\076';; *) v='\000\000\000\000';; esac
i=0
while :; do
  printf "$v$v$v$v$v$v$v$v$v$v$v$v$v$v$v$v"
  sleep 0.002
  i=$((i + 1))
  [ "$n" = '{die_late}' ] && [ $i -gt 100 ] && exit 0
done
"#,
                d = dir.display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&script, std::os::unix::fs::PermissionsExt::from_mode(0o755))
            .unwrap();
        (script, dir)
    }

    fn runs_of(dir: &std::path::Path, target: &str) -> usize {
        std::fs::read_to_string(dir.join(format!("runs-{target}")))
            .map(|t| t.lines().count())
            .unwrap_or(0)
    }

    fn input(index: u32, sink: u32, app: &str) -> String {
        format!(r#"{{"index":{index},"sink":{sink},"properties":{{"application.name":"{app}"}}}}"#)
    }

    /// Per-stream capture on sink 7 with "nixi" left out, listing whatever `listing` holds.
    fn excluding(
        script: &std::path::Path,
        listing: &Arc<Mutex<Result<String, String>>>,
        subscribe: Option<(String, Vec<String>)>,
        poll: Duration,
    ) -> SystemAudio {
        let listed = Arc::clone(listing);
        let ops = MixOps {
            inputs: Box::new(move || listed.lock().unwrap().clone()),
            sink: Box::new(|| Some((7, "spk".to_owned()))),
            subscribe,
            poll,
        };
        let mut ops = Some(ops);
        retry_busy(|| {
            SystemAudio::start_excluding(
                script.to_str().unwrap(),
                vec!["nixi".into()],
                ops.take().unwrap(),
                false,
            )
        })
    }

    fn listing(inputs: &[String]) -> Arc<Mutex<Result<String, String>>> {
        Arc::new(Mutex::new(Ok(format!("[{}]", inputs.join(",")))))
    }

    fn drain_for(audio: &SystemAudio, time: Duration) -> Vec<f32> {
        let mut all = Vec::new();
        let end = Instant::now() + time;
        while Instant::now() < end {
            all.extend(audio.take(usize::MAX));
            thread::sleep(Duration::from_millis(20));
        }
        all
    }

    #[test]
    fn each_other_stream_is_recorded_and_the_excluded_one_never() {
        let (script, dir) = fake_streams("mix", "", "");
        let list = listing(&[
            input(1, 7, "Firefox"),
            input(2, 7, "Zoom"),
            input(3, 7, "Nixi"),
            input(4, 8, "Other"),
        ]);
        let audio = excluding(&script, &list, None, Duration::from_millis(200));
        wait_until(|| runs_of(&dir, "1") == 1 && runs_of(&dir, "2") == 1);
        let samples = drain_for(&audio, Duration::from_millis(600));
        assert!(
            samples.iter().any(|s| (s - 0.75).abs() < 1e-6),
            "no mixed 0.25 + 0.5"
        );
        assert!(samples.iter().all(|s| *s <= 0.75 + 1e-6));
        assert_eq!(
            (
                runs_of(&dir, "3"),
                runs_of(&dir, "4"),
                runs_of(&dir, "device")
            ),
            (0, 0, 0)
        );
        assert!(audio.is_running() && audio.take_notice().is_none());
    }

    #[test]
    fn an_excluded_stream_appearing_between_polls_is_never_recorded() {
        let (script, dir) = fake_streams("event", "", "");
        let list = listing(&[input(1, 7, "Firefox")]);
        let event = std::env::temp_dir().join(format!("fake-subscribe-{}", std::process::id()));
        std::fs::write(
            &event,
            "#!/bin/sh\nsleep 0.6\necho \"Event 'new' on sink-input #5\"\nexec sleep 30\n",
        )
        .unwrap();
        std::fs::set_permissions(&event, std::os::unix::fs::PermissionsExt::from_mode(0o755))
            .unwrap();
        // The backstop poll is a minute away: only the event can pick the new streams up.
        let audio = excluding(
            &script,
            &list,
            Some((event.to_str().unwrap().to_owned(), Vec::new())),
            Duration::from_secs(60),
        );
        wait_until(|| runs_of(&dir, "1") == 1);
        *list.lock().unwrap() = Ok(format!(
            "[{},{},{}]",
            input(1, 7, "Firefox"),
            input(5, 7, "Zoom"),
            input(6, 7, "NIXI")
        ));
        wait_until(|| runs_of(&dir, "5") == 1);
        thread::sleep(Duration::from_millis(300));
        assert_eq!((runs_of(&dir, "6"), runs_of(&dir, "device")), (0, 0));
        drop(audio);
    }

    #[test]
    fn a_failed_listing_falls_back_to_the_whole_sink_with_one_notice() {
        for bad in [Err("pactl failed".to_owned()), Ok("not json".to_owned())] {
            let (script, dir) = fake_streams("fallback", "", "");
            let list = Arc::new(Mutex::new(bad));
            let audio = excluding(&script, &list, None, Duration::from_millis(200));
            wait_until(|| runs_of(&dir, "device") == 1);
            assert_eq!(audio.take_notice().as_deref(), Some(FALLBACK_NOTICE));
            assert_eq!(audio.take_notice(), None);
            let samples = drain_for(&audio, Duration::from_millis(400));
            assert!(samples.iter().any(|s| (s - 0.125).abs() < 1e-6));
            assert!(audio.is_running());
        }
    }

    #[test]
    fn only_excluded_streams_playing_is_healthy_and_quiet() {
        let (script, dir) = fake_streams("quiet", "", "");
        let list = listing(&[input(3, 7, "Nixi")]);
        let audio = excluding(&script, &list, None, Duration::from_millis(100));
        let samples = drain_for(&audio, Duration::from_millis(500));
        assert!(samples.is_empty());
        assert!(audio.is_running() && audio.take_notice().is_none());
        assert_eq!(runs_of(&dir, "device"), 0);
        let empty = listing(&[]);
        let (script, dir) = fake_streams("empty", "", "");
        let audio = excluding(&script, &empty, None, Duration::from_millis(100));
        thread::sleep(Duration::from_millis(400));
        assert!(audio.take_notice().is_none() && runs_of(&dir, "device") == 0);
    }

    #[test]
    fn a_recorder_that_cannot_start_falls_back() {
        let (script, dir) = fake_streams("nostart", "2", "");
        let list = listing(&[input(1, 7, "Firefox"), input(2, 7, "Zoom")]);
        let audio = excluding(&script, &list, None, Duration::from_millis(200));
        wait_until(|| runs_of(&dir, "device") == 1);
        assert_eq!(audio.take_notice().as_deref(), Some(FALLBACK_NOTICE));
    }

    #[test]
    fn a_recorder_dying_while_listed_restarts_once_then_falls_back() {
        let (script, dir) = fake_streams("dies", "", "1");
        let list = listing(&[input(1, 7, "Firefox")]);
        let audio = excluding(&script, &list, None, Duration::from_millis(200));
        wait_until(|| runs_of(&dir, "device") == 1);
        assert_eq!(runs_of(&dir, "1"), 2, "one restart before the fallback");
        assert_eq!(audio.take_notice().as_deref(), Some(FALLBACK_NOTICE));
    }

    #[test]
    fn a_stream_that_ends_is_let_go_without_a_fallback() {
        let (script, dir) = fake_streams("ends", "", "1");
        let list = listing(&[input(1, 7, "Firefox"), input(2, 7, "Zoom")]);
        let audio = excluding(&script, &list, None, Duration::from_millis(100));
        wait_until(|| runs_of(&dir, "1") == 1);
        *list.lock().unwrap() = Ok(format!("[{}]", input(2, 7, "Zoom")));
        thread::sleep(Duration::from_millis(900));
        assert_eq!((runs_of(&dir, "1"), runs_of(&dir, "device")), (1, 0));
        assert!(audio.take_notice().is_none());
    }

    #[test]
    fn the_echo_reference_records_the_whole_sink_and_never_enters_the_mix() {
        let (script, dir) = fake_streams("reference", "", "");
        let list = listing(&[input(1, 7, "Firefox"), input(3, 7, "Nixi")]);
        let listed = Arc::clone(&list);
        let mut ops = Some(MixOps {
            inputs: Box::new(move || listed.lock().unwrap().clone()),
            sink: Box::new(|| Some((7, "spk".to_owned()))),
            subscribe: None,
            poll: Duration::from_millis(200),
        });
        let audio = retry_busy(|| {
            SystemAudio::start_excluding(
                script.to_str().unwrap(),
                vec!["nixi".into()],
                ops.take().unwrap(),
                true,
            )
        });
        wait_until(|| runs_of(&dir, "device") == 1 && runs_of(&dir, "1") == 1);
        let mut reference = Vec::new();
        let mut mixed = Vec::new();
        let end = Instant::now() + Duration::from_millis(500);
        while Instant::now() < end {
            reference.extend(audio.take_reference(usize::MAX).unwrap());
            mixed.extend(audio.take(usize::MAX));
            thread::sleep(Duration::from_millis(20));
        }
        assert!(
            reference.iter().any(|s| (s - 0.125).abs() < 1e-6),
            "the whole sink"
        );
        assert!(mixed.iter().any(|s| (s - 0.25).abs() < 1e-6));
        assert!(
            mixed
                .iter()
                .all(|s| (s - 0.125).abs() > 1e-6 && (s - 0.375).abs() > 1e-6)
        );
        assert!(
            audio.take_notice().is_none(),
            "a reference is not a fallback"
        );
        // Without the gate there is no reference recorder and no reference.
        let (script, dir) = fake_streams("noreference", "", "");
        let audio = excluding(&script, &list, None, Duration::from_millis(200));
        wait_until(|| runs_of(&dir, "1") == 1);
        assert!(audio.take_reference(usize::MAX).is_none());
        assert_eq!(runs_of(&dir, "device"), 0);
    }

    #[test]
    fn pause_stops_every_stream_and_resume_records_them_again() {
        let (script, dir) = fake_streams("pause", "", "");
        let list = listing(&[input(1, 7, "Firefox")]);
        let audio = excluding(&script, &list, None, Duration::from_secs(60));
        wait_until(|| runs_of(&dir, "1") == 1);
        let gate = super::super::microphone::PauseGate::new();
        let (_queue, hook) = audio.pause_link(&gate);
        hook(true).unwrap();
        thread::sleep(Duration::from_millis(300));
        assert!(audio.is_running(), "paused is not failed");
        assert_eq!(runs_of(&dir, "1"), 1);
        hook(false).unwrap();
        wait_until(|| runs_of(&dir, "1") == 2);
        assert_eq!(runs_of(&dir, "device"), 0);
    }
}
