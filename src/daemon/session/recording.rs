//! Recording, kept audio and transcribing again.

use super::*;

impl Daemon {
    pub(super) async fn record_pause(&self, on: bool) -> Result<Value, String> {
        let gate = {
            let g = self.inner.lock();
            if !Self::recording_live(&g) {
                return Err("Not recording".into());
            }
            g.recording.as_ref().unwrap().pause.clone()
        };
        // One pause command per recording at a time, from the state check to publishing it: a
        // slower earlier command can never publish over a later one.
        let _command = gate.command.lock().await;
        {
            let g = self.inner.lock();
            if !g
                .recording
                .as_ref()
                .is_some_and(|r| Arc::ptr_eq(&r.pause, &gate))
                || !Self::recording_live(&g)
            {
                return Err("Not recording".into());
            }
            if on == Self::paused(&g) {
                return Ok(self.state_value(&g));
            }
        }
        // Pause stops capture (the parec process, the microphone stream) and resume starts it
        // afresh; both block, so off the daemon lock and the async runtime. The gate's
        // transition lock serializes them with teardown and source changes.
        let applied = {
            let gate = gate.clone();
            tokio::task::spawn_blocking(move || gate.set(on))
                .await
                .map_err(|e| e.to_string())?
        };
        #[cfg(test)]
        {
            let hold = self.pause_hold.lock().take();
            if let Some(hold) = hold {
                let _ = hold.await;
            }
        }
        let mut g = self.inner.lock();
        // Commit only to the recording whose capture this changed.
        if !g
            .recording
            .as_ref()
            .is_some_and(|r| Arc::ptr_eq(&r.pause, &gate))
        {
            return Err("The recording changed; nothing was paused or resumed.".into());
        }
        if let Err(error) = applied {
            let message = format!("{error}. The recording stays paused; try Resume again or Stop.");
            self.error(message.clone());
            return Err(message);
        }
        if !Self::recording_live(&g) || on == Self::paused(&g) {
            return Ok(self.state_value(&g));
        }
        let now = Instant::now();
        let at = g.meeting_offset + g.recording.as_ref().unwrap().active().as_secs_f64();
        let r = g.recording.as_mut().unwrap();
        if on {
            r.paused_at = Some((now, now_ms(), at));
        } else if let Some((began, ..)) = r.paused_at.take() {
            r.paused += now.saturating_duration_since(began);
        }
        g.pause_gen += 1;
        self.elig_gen.fetch_add(1, Ordering::AcqRel);
        if on {
            self.clear_inactivity(&mut g, "paused");
        } else {
            g.sound.reset(now);
        }
        Self::sync_auto_pause(&mut g);
        tracing::info!(event = if on { "pause" } else { "resume" }, origin = "user");
        self.emit_state(&g);
        Ok(self.state_value(&g))
    }

    // ----- recording ----------------------------------------------------

    pub(super) async fn record_start(
        self: &Arc<Self>,
        consent: bool,
        title: String,
        new: bool,
        agent: bool,
        origin: &str,
        reason: &'static str,
    ) -> Result<Value, String> {
        let retained_window = {
            let g = self.inner.lock();
            g.autoshots.as_ref().map(|a| a.target.clone())
        };
        let retained_present = if let Some(target) = &retained_window {
            self.auto_window(target).await.ok().flatten().is_some()
        } else {
            false
        };
        let (stop, speech, device, output_device, system, echo_gate, capture_exclude) = {
            let mut guard = self.inner.lock();
            let g = &mut *guard;
            // Under the lock that reserves the slot, so `quit` sees every recording that started.
            if self.quitting.load(Ordering::Acquire) {
                return Err("The app is closing.".into());
            }
            if g.finishing_meeting.is_some() && g.recording.is_none() {
                return Err("Finishing the previous transcript. Try again shortly.".into());
            }
            if let Some(r) = &mut g.recording {
                return Err(if r.stop.load(Ordering::Relaxed) {
                    r.start_waiting = true;
                    "Finishing the previous transcript. Try again shortly.".into()
                } else {
                    "Already recording.".into()
                });
            }
            if g.dictation.is_some() {
                return Err("Finish or cancel dictation before starting a meeting.".into());
            }
            // Checked under the lock `voice_enroll` sets the flag under.
            if self.enrolling.load(Ordering::Acquire) {
                return Err("Wait for your voice sample to finish recording.".into());
            }
            if !(new && g.resume_meeting.is_some())
                && g.resume_meeting
                    .as_ref()
                    .is_some_and(|m| g.retranscribing.contains(m))
            {
                return Err(RETRANSCRIBING.into());
            }
            if let Some(deleting) = &g.deleting_meeting
                && !(new && g.resume_meeting.is_some())
                && (g.resume_meeting.as_ref() == Some(deleting)
                    || Self::selected_candidate_meeting(g)?.as_ref() == Some(deleting))
            {
                return Err("This meeting is being deleted.".into());
            }
            g.settings = Settings::load(&g.db).map_err(|e| {
                format!("Could not read the settings, so recording did not start: {e}")
            })?;
            let chosen = if new && g.resume_meeting.is_some() {
                None
            } else {
                g.meeting_language.clone()
            };
            let effective_settings = meeting_speech_settings(&g.settings, chosen.as_deref());
            let resolved = resolve_speech(&effective_settings);
            // Refuse before the consent prompt; the notice for unknown support comes below.
            speech_guard(&resolved)?;
            if !new
                && g.resume_meeting
                    .as_ref()
                    .is_some_and(|id| g.artifacts.contains_key(id))
            {
                return Err("The meeting's notes are still processing. Start a new meeting or try again shortly.".into());
            }
            let fresh = new && g.resume_meeting.is_some();
            if !fresh
                && let Some(candidate) = &g.candidate
                && let Some(previous) = candidates::get(g.db.connection(), candidate)
                    .map_err(|e| e.to_string())?
                    .and_then(|c| c.meeting_id)
                && g.artifacts.contains_key(&previous)
            {
                return Err(
                    "The candidate's prior meeting notes are still processing. Try again shortly."
                        .into(),
                );
            }
            let local = !fresh && self.local_now(g);
            if local && self.speech_config(&effective_settings, true).is_none() {
                return Err(
                    "local_only: this interview needs a ready loopback speech-to-text provider."
                        .into(),
                );
            }
            // Any session with a candidate is an interview, whatever the mode button says.
            if (!fresh && g.candidate.is_some())
                || g.settings.meeting_mode == MeetingMode::Interviewer
            {
                if !consent && (fresh || !g.consent) {
                    return Err("consent_required: Tell the candidate this interview is being recorded and transcribed, and screenshots may be captured.".into());
                }
                g.consent = true;
            }
            let speech = if self.capture {
                Some(self.speech_config(&effective_settings, local).ok_or_else(|| {
                    speech_not_ready(
                        &resolved.id,
                        if local {
                            "local_only: speech-to-text must run on this machine (Parakeet, or an OpenAI-compatible server on a loopback address)."
                        } else {
                            "Speech-to-text is not ready. Check the Parakeet model, add a Deepgram key, or set an openai-compatible-stt base URL and check that it is reachable."
                        },
                    )
                })?)
            } else {
                None
            };
            let mut guard_speech = resolved;
            if let Some(config) = &speech {
                guard_speech.config = config.clone();
            }
            if let Some(notice) = speech_guard(&guard_speech)? {
                self.emit("notice", json!({"text": notice}));
            }
            // The lines in memory are only the last 500 (#203).
            let next_speaker = match &g.resume_meeting {
                Some(m) => {
                    meetings::next_speaker(g.db.connection(), m).map_err(|e| e.to_string())?
                }
                None => 0,
            };
            self.interrupt(g);
            // Play reconnects capture in the current conversation. Only New clears it.
            let (unsaved_end, unsaved_speaker) = g
                .resume_meeting
                .as_deref()
                .map_or((0.0, 0), |m| g.unsaved.after(m));
            g.meeting_offset = g.last_elapsed.max(g.meeting_offset).max(unsaved_end);
            g.speaker_offset = g
                .transcript
                .iter()
                .filter_map(|e| e.speaker)
                .max()
                .map_or(0, |s| s + 1)
                .max(next_speaker)
                .max(unsaved_speaker)
                .max(g.speaker_offset);
            g.last_elapsed = g.meeting_offset;
            g.live_turns = LiveTurns::default();
            g.live_interim = Default::default();
            g.live_active = [false; 2];
            g.microphone_activity = None;
            g.pending_question = None;
            let stop = Arc::new(AtomicBool::new(false));
            // Line times count from the first frame sent to the transcriber, so the ring restarts too.
            g.ring = MicRing::new(VOICE_RING_SECONDS, audio::SAMPLE_RATE);
            // Reserve the slot so a second start cannot race the blocking open below.
            let since_ms = now_ms();
            let for_call = owns_call(&g.call, since_ms);
            g.handoff = None;
            g.recording = Some(Recording {
                started: Instant::now(),
                since_ms,
                stop: stop.clone(),
                speech: speech.clone(),
                local,
                for_call,
                call_class: if for_call {
                    g.call.window_class.clone()
                } else {
                    String::new()
                },
                call_identity: for_call.then(|| g.call.call_identity.clone()).flatten(),
                kept: false,
                handled_since: (for_call && g.call.schema >= 2).then_some(g.call.since),
                paused_at: None,
                paused: Duration::ZERO,
                pause: crate::audio::microphone::PauseGate::new(),
                // Any call reading counts here, even without a usable `since`; ownership (for_call)
                // stays strict because it drives the automatic stop.
                signal: for_call
                    || g.call.call == "call"
                    || (g.settings.calendar_enabled
                        && (g.calendar.as_ref().is_some_and(|e| on_at(e, since_ms))
                            || g.calendar_spans
                                .iter()
                                .any(|&(start, end)| start <= since_ms && end > since_ms))),
                pre: None,
                ended: None,
                start_waiting: false,
            });
            g.sound = SoundClock::default();
            g.sound.reset(Instant::now());
            self.cancel_countdown(g, "record_start");
            self.elig_gen.fetch_add(1, Ordering::AcqRel);
            (
                stop,
                speech,
                Some(g.settings.input_device.clone()).filter(|d| !d.is_empty()),
                Some(g.settings.output_device.clone()).filter(|d| !d.is_empty()),
                g.system,
                g.settings.echo_gate,
                g.settings.capture_exclude(),
            )
        };
        struct RecordingSlot<'a> {
            daemon: &'a Daemon,
            armed: bool,
        }
        impl Drop for RecordingSlot<'_> {
            fn drop(&mut self) {
                if self.armed {
                    let mut g = self.daemon.inner.lock();
                    g.recording = None;
                    // Also restores a screenshot the shell cleared on session.reset.
                    self.daemon.emit_state(&g);
                }
            }
        }
        let mut slot = RecordingSlot {
            daemon: self,
            armed: true,
        };
        // Load the selected local engine before capture makes chunks.
        if let Some(id) = speech
            .as_ref()
            .map(|c| c.id.as_str())
            .filter(|id| *id == "parakeet-local")
        {
            let id = id.to_owned();
            let on = self.inner.lock().settings.parakeet_hotwords;
            let loaded = tokio::task::spawn_blocking(move || preload_speech(&id, on))
                .await
                .map_err(|e| e.to_string())
                .and_then(|r| r);
            loaded?;
        }
        let opened = if self.capture {
            let pause = self
                .inner
                .lock()
                .recording
                .as_ref()
                .map(|r| r.pause.clone());
            let config = SessionConfig {
                device,
                system_audio: system,
                output_device,
                capture_exclude,
                speech: speech.clone(),
                echo_gate,
                pause,
            };
            tokio::task::spawn_blocking(move || {
                let (session, events) = ListenSession::start(&config);
                (session.is_capturing().then_some(session), events)
            })
            .await
            .map_err(|e| e.to_string())?
        } else {
            #[cfg(test)]
            {
                let hold = self.open_hold.lock().take();
                if let Some(hold) = hold {
                    let _ = hold.await;
                }
            }
            #[cfg(test)]
            if self.fail_open.load(Ordering::Relaxed) {
                return Err("task panicked".into());
            }
            (None, Vec::new())
        };
        let (session, events) = opened;
        // Line times count from here too.
        let opened_at = Instant::now();
        let mut failure = None;
        for event in events {
            match event {
                SessionEvent::Failed(m) => failure = Some(m),
                SessionEvent::Notice(m) => self.error(m),
                _ => {}
            }
        }
        let meeting = {
            let mut guard = self.inner.lock();
            let g = &mut *guard;
            if new {
                // A call starts a fresh meeting; only manual Play resumes the previous one.
                // An interview set up but not yet recorded keeps its candidate; a finished one doesn't.
                // The composer's series for this pending session survives too.
                let keep = g.resume_meeting.is_none().then(|| {
                    (
                        g.candidate.take(),
                        std::mem::take(&mut g.consent),
                        self.local_only.load(Ordering::Relaxed),
                        g.meeting_language.clone(),
                        g.series.take(),
                    )
                });
                self.reset_session_keeping_capture(g, agent);
                self.emit("session.reset", json!({}));
                if let Some((candidate, consent, local_only, language, series)) = keep {
                    g.candidate = candidate;
                    g.series = series;
                    g.consent = consent;
                    self.local_only.store(local_only, Ordering::Relaxed);
                    g.meeting_language = language;
                } else {
                    g.consent = consent && g.settings.meeting_mode == MeetingMode::Interviewer;
                }
            }
            // Read before `reopen` clears it; an unreadable value counts as unknown.
            let resume_pre = g
                .resume_meeting
                .as_ref()
                .and_then(|id| meetings::signal(g.db.connection(), id).ok().flatten());
            let mut created = None;
            let outcome = if self.capture && session.is_none() {
                Err(failure.unwrap_or_else(|| "Could not start audio capture.".into()))
            } else if let Some(id) = g.resume_meeting.clone() {
                meetings::reopen(g.db.connection(), &id)
                    .map(|()| id)
                    .map_err(|e| format!("Could not resume the meeting: {e}"))
            } else {
                // Name it at creation so the list never shows a blank title.
                let given: String = title.trim().chars().take(120).collect();
                let call_window_name =
                    reason == "call" || (origin == "shell" && g.call.call == "call");
                // Preserve explicit titles and calendar names. A call window is a starting name.
                let user_title = !call_window_name && !given.is_empty();
                let name = if given.is_empty() {
                    format!("Session · {}", clock())
                } else {
                    given
                };
                let user_series = g.series.is_some();
                let mode = g.settings.meeting_mode;
                let started = meetings::start(
                    g.db.connection(),
                    &name,
                    "meeting",
                    g.meeting_language.as_deref().unwrap_or(""),
                    g.series.as_deref().filter(|_| g.candidate.is_none()),
                    g.settings.meeting_mode,
                )
                .map_err(|e| e.to_string());
                if let Ok(id) = &started {
                    if Self::apply_event(g, id, now_ms(), mode, user_series) || user_title {
                        g.named_meeting = Some(id.clone());
                    }
                    created = Some((user_title, user_series, mode));
                }
                started
            };
            match outcome {
                Ok(id) => {
                    if let Some(candidate) = &g.candidate {
                        let c = g.db.connection();
                        let _ = candidates::link_meeting(c, candidate, &id);
                        // A chat started before recording belongs to the interview too (for deletion).
                        if let Some(chat) = g.chat.conversation_id() {
                            let _ = c.execute(
                                "INSERT OR IGNORE INTO meeting_conversations VALUES (?1, ?2)",
                                rusqlite::params![id, chat],
                            );
                        }
                    }
                    g.meeting_id = Some(id.clone());
                    self.open_audio_writer(g, &id);
                    Self::adopt_call(g, false);
                    self.update_call_end(g);
                    let resumed = g.resume_meeting.as_deref() == Some(id.as_str());
                    // The row is NULL (or 1) while recording: only a settled finish writes 0.
                    if let Some(r) = g.recording.as_mut() {
                        r.started = opened_at;
                        r.signal |= r.for_call;
                        r.pre = if resumed { resume_pre } else { Some(0) };
                        if r.signal && meetings::raise_signal(g.db.connection(), &id).is_err() {
                            tracing::warn!("could not store the meeting signal");
                        }
                    }
                    if let Some(l) = g.lookups.get_mut(&id) {
                        l.ended = None;
                        l.zero_allowed = false;
                    }
                    if let Some((user_title, user_series, mode)) = created
                        && g.refreshes > 0
                    {
                        let late = LateMeeting {
                            meeting: id.clone(),
                            since: g.recording.as_ref().map_or_else(now_ms, |r| r.since_ms),
                            lookup: Self::begin_lookup(g),
                            spans: Vec::new(),
                            user_title,
                            user_series,
                            mode,
                        };
                        g.late.push(late);
                    }
                    if let Some(a) = g.autoshots.as_mut() {
                        if a.meeting == id
                            && retained_present
                            && g.call.present
                            && g.call.call == "call"
                            && g.call.window_state == "bound"
                            && Target::Window(g.call.window.clone()) == a.target
                        {
                            a.generation = self.autoshots_epoch.fetch_add(1, Ordering::AcqRel) + 1;
                            a.paused = None;
                        } else {
                            g.autoshots = None;
                        }
                    }
                    g.speaker_names =
                        meetings::speaker_names(g.db.connection(), &id).unwrap_or_default();
                    self.emit_state(g);
                    tracing::info!(event = "record_start", reason, origin);
                    id
                }
                Err(error) => {
                    // The slot's drop locks again.
                    drop(guard);
                    return Err(error);
                }
            }
        };
        let me = self.clone();
        tokio::spawn(async move { me.recording_task(session, speech, stop, meeting).await });
        self.ensure_boundary_task(&mut self.inner.lock());
        self.auto_timer();
        slot.armed = false;
        Ok(json!({}))
    }

    pub(super) fn record_stop(&self) -> Result<Value, String> {
        self.record_stop_with("user", "cli")
    }

    pub(super) fn record_stop_with(&self, reason: &str, origin: &str) -> Result<Value, String> {
        let mut guard = self.inner.lock();
        self.stop_locked(&mut guard, reason, origin)
    }

    pub(super) fn stop_locked(
        &self,
        g: &mut Inner,
        reason: &str,
        origin: &str,
    ) -> Result<Value, String> {
        match &mut g.recording {
            Some(r) if !r.stop.swap(true, Ordering::Relaxed) => r.end(&g.call),
            _ => return Err("Not recording.".into()),
        }
        g.pending_question = None;
        g.pending_created = None;
        self.cancel_countdown(g, "record_stop");
        self.elig_gen.fetch_add(1, Ordering::AcqRel);
        self.autoshots_epoch.fetch_add(1, Ordering::AcqRel);
        if g.dictation.as_ref().is_some_and(|d| d.meeting) {
            g.dictation = None;
        }
        tracing::info!(event = "record_stop", reason, origin);
        self.emit_state(g);
        Ok(json!({}))
    }

    pub(super) fn record_keep(&self, generation: u64, origin: &str) -> Result<Value, String> {
        let mut g = self.inner.lock();
        if g.stopping
            .as_ref()
            .is_none_or(|s| s.generation != generation)
        {
            return Err("no such countdown".into());
        }
        let call_end = g.stopping.as_ref().is_some_and(|s| s.reason == "call_end");
        self.cancel_countdown(&mut g, "keep");
        // Keep on an inactivity countdown only restarts the clock; the notes stay the call's.
        if call_end && let Some(r) = &mut g.recording {
            r.for_call = false;
            r.kept = true;
        }
        g.sound.reset(Instant::now());
        self.elig_gen.fetch_add(1, Ordering::AcqRel);
        tracing::info!(event = "record_keep", reason = "user", origin);
        self.emit_state(&g);
        Ok(json!({}))
    }

    /// Whether to stop waiting for the transcript of a stopped recording; says so when it is.
    pub(super) fn drain_is_over(&self, since_stop: Duration, since_progress: Duration) -> bool {
        let limits = *self.drain.lock();
        let g = self.inner.lock();
        let waiting = g.handoff.is_some()
            || g.recording.as_ref().is_some_and(|r| {
                let next_call = r.ended.as_ref().is_some_and(|e| {
                    g.call.call == "call"
                        && (e.call.call != "call"
                            || another_call(
                                e.call.call_identity.as_deref(),
                                &e.call.window_class,
                                &g.call,
                            ))
                });
                r.start_waiting || next_call
            });
        let quitting = self.quitting.load(Ordering::Acquire);
        if !limits.over(since_stop, since_progress, quitting, waiting) {
            return false;
        }
        let mut text =
            "Transcription did not finish in time, so the end of the transcript may be missing."
                .to_owned();
        if self.recoverable(&g) {
            text.push_str(" Transcribe again on the meeting's page may recover it.");
        }
        tracing::warn!(event = "drain_cut", quitting, waiting);
        self.emit("notice", json!({"text": text}));
        true
    }

    /// Whether "transcribe again" will be able to make the whole transcript from kept audio.
    pub(super) fn recoverable(&self, g: &Inner) -> bool {
        g.audio_writer.as_ref().is_some_and(|w| {
            self.audio.as_ref().is_some_and(|a| a.complete(w.meeting()))
                && g.candidate.is_none()
                && meetings::mode(g.db.connection(), w.meeting()) != MeetingMode::Interviewer
        })
    }

    /// Everything on this computer that uses captured audio, with the controls as they are now.
    fn take_audio(
        self: &Arc<Self>,
        samples: &mut [f32],
        levels: &mut Levels,
        last_tick: &mut Instant,
    ) {
        self.route_audio(samples);
        self.tap_audio(samples);
        self.keep_audio(samples);
        let now = Instant::now();
        {
            let mut g = self.inner.lock();
            g.ring.push_interleaved(samples);
            self.feed_sound_in(&mut g, samples, now);
        }
        if now.duration_since(*last_tick) >= Duration::from_secs(1) {
            *last_tick = now;
            self.inactivity_tick(now);
        }
        if let Some(v) = levels.feed(samples, now) {
            self.emit("levels", v);
        }
    }

    /// Pump capture into the speech stream until stopped, then finish the meeting.
    pub(super) async fn recording_task(
        self: Arc<Self>,
        mut session: Option<ListenSession>,
        speech: Option<ProviderConfig>,
        stop: Arc<AtomicBool>,
        meeting: String,
    ) {
        let mut live = None;
        // Capture runs while this connects; what the service is owed waits in `owed` (#195).
        let mut connecting = None;
        let mut owed: std::collections::VecDeque<Vec<f32>> = std::collections::VecDeque::new();
        // A streaming service instead: it connects again by itself (#251).
        let mut stream = None;
        if let (Some(_), Some(config)) = (&session, &speech)
            && config.speech_streaming()
        {
            let offset = self.inner.lock().meeting_offset;
            stream = Some(stream::Stream::new(config.clone(), &meeting, offset));
        } else if let (Some(_), Some(config)) = (&session, &speech) {
            let hints = {
                let g = self.inner.lock();
                let terms = crate::ai::glossary::for_meeting(g.db.connection(), &meeting);
                SttHints {
                    glossary: glossary(&terms),
                    hotwords: g.settings.parakeet_hotwords.then(|| hotwords(&terms)),
                }
            };
            connecting = Some(Box::pin(LiveTranscriber::connect_config_with(
                config, hints,
            )));
        }
        let (mut closing, mut done) = (false, false);
        // After Stop: when that was, the finished chunks, and when the last one finished.
        let mut drain = None;
        let mut system_on = true;
        // A new gate starts at generation 0, so a pause made while connecting is seen below.
        let mut pause_seen = 0;
        let pause_gate = self
            .inner
            .lock()
            .recording
            .as_ref()
            .map(|r| r.pause.clone());
        let mut levels = Levels::default();
        let mut last_tick = Instant::now();
        while !done {
            if let Some(connection) = &mut connecting
                && let Some(result) = stream::ready(connection).await
            {
                connecting = None;
                match result {
                    Ok(l) => live = Some(l),
                    Err(error) => {
                        self.error(error.to_string());
                        stop.store(true, Ordering::Relaxed);
                        owed.clear();
                    }
                }
            }
            let mut events = Vec::new();
            let stopping = stop.load(Ordering::Relaxed);
            if stopping && !closing {
                closing = true;
                let now = Instant::now();
                drain = Some((now, 0, now));
                {
                    let mut g = self.inner.lock();
                    let g = &mut *g;
                    if let Some(r) = &mut g.recording {
                        r.end(&g.call);
                    }
                }
                if let Some(mut s) = session.take() {
                    // Teardown under the transition lock: waits for a resume in progress, and no
                    // later transition can reopen a source.
                    Self::close_capture(pause_gate.as_ref()).await;
                    // A pause this tick has not applied yet must still hold back its audio.
                    self.sync_pause(&mut s, &mut pause_seen);
                    events = s.stop();
                }
            } else if session.is_some() {
                let want = self.inner.lock().system;
                if want != system_on {
                    system_on = want;
                    let s = session.take().unwrap();
                    match off_thread(s, move |s| s.set_system_audio(want)).await {
                        Ok((s, changed)) => {
                            session = Some(s);
                            events = changed;
                        }
                        Err(error) => {
                            self.error(format!("Could not change system audio: {error}"));
                            Self::close_capture(pause_gate.as_ref()).await;
                            // The session is gone; the closing path still drains the transcriber.
                            stop.store(true, Ordering::Relaxed);
                            continue;
                        }
                    }
                }
                self.sync_pause(session.as_mut().unwrap(), &mut pause_seen);
                if session.as_ref().unwrap().system_pending() {
                    // Turned on during the pause: it opens now that the recording has resumed.
                    let s = session.take().unwrap();
                    match off_thread(s, |s| s.set_system_audio(true)).await {
                        Ok((s, changed)) => {
                            session = Some(s);
                            events.extend(changed);
                        }
                        Err(error) => {
                            self.error(format!("Could not change system audio: {error}"));
                            Self::close_capture(pause_gate.as_ref()).await;
                            stop.store(true, Ordering::Relaxed);
                            continue;
                        }
                    }
                    // A pause that came and went meanwhile must not count as audio that waited.
                    self.sync_pause(session.as_mut().unwrap(), &mut pause_seen);
                }
                events.extend(session.as_mut().unwrap().pump());
            }
            for event in events {
                match event {
                    SessionEvent::Audio(mut samples) => {
                        self.take_audio(&mut samples, &mut levels, &mut last_tick);
                        if let Some(s) = &mut stream {
                            s.push(&samples);
                        } else if connecting.is_some() || live.is_some() {
                            owed.push_back(samples);
                        }
                    }
                    SessionEvent::Transcript(line) => {
                        self.handle_live_event(LiveEvent::Transcript(line));
                    }
                    SessionEvent::Failed(m) => {
                        self.error(m);
                        stop.store(true, Ordering::Relaxed);
                    }
                    SessionEvent::Notice(m) => self.error(m),
                    _ => {}
                }
            }
            if let Some(s) = &mut stream {
                self.run_stream(s, closing).await;
            }
            if let Some(l) = &live {
                // A few at a time, so a backlog never keeps the microphone waiting.
                for _ in 0..32 {
                    let Some(samples) = owed.pop_front() else {
                        break;
                    };
                    if let Err(error) = l.push(&samples).await {
                        owed.clear();
                        // A closed stream says why through its own events, drained below.
                        if !matches!(&error, SttError::Socket(message) if message == transcription::STREAM_ENDED)
                        {
                            self.error(error.to_string());
                            done = true;
                        }
                    }
                }
                if closing && owed.is_empty() {
                    l.finish();
                }
            }
            if let Some(l) = live.as_mut() {
                loop {
                    match l.try_event() {
                        Ok(event) => {
                            if self.handle_live_event(event) {
                                done = true;
                            }
                        }
                        Err(mpsc::error::TryRecvError::Empty) => break,
                        Err(mpsc::error::TryRecvError::Disconnected) => {
                            if !closing {
                                self.error("The speech stream ended unexpectedly. Recording stopped; start again to reconnect.");
                            }
                            done = true;
                            break;
                        }
                    }
                }
            }
            self.answer_pending_question();
            if closing
                && live.is_none()
                && connecting.is_none()
                && stream.as_ref().is_none_or(stream::Stream::done)
            {
                done = true;
            }
            if !done && let Some((stopped, finished, progress)) = &mut drain {
                let count = live.as_ref().map_or(0, LiveTranscriber::finished)
                    + stream.as_ref().map_or(0, stream::Stream::finished);
                if count != *finished {
                    (*finished, *progress) = (count, Instant::now());
                }
                if self.drain_is_over(stopped.elapsed(), progress.elapsed()) {
                    done = true;
                }
            }
            if !done {
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
        }
        // A stream failure ends the loop with capture still open: tear it down the same way, and
        // keep its last audio.
        if let Some(mut s) = session.take() {
            Self::close_capture(pause_gate.as_ref()).await;
            self.sync_pause(&mut s, &mut pause_seen);
            for event in s.stop() {
                if let SessionEvent::Audio(mut samples) = event {
                    self.take_audio(&mut samples, &mut levels, &mut last_tick);
                }
            }
        }
        drop(live);
        if let Some(s) = stream {
            self.close_stream(s).await;
        }
        self.finish_recording(&meeting).await;
    }

    /// Close the recording's pause gate (waiting for a transition in progress), so no pause or
    /// resume can reopen a source once its owner starts tearing it down.
    async fn close_capture(gate: Option<&Arc<crate::audio::microphone::PauseGate>>) {
        if let Some(gate) = gate.cloned() {
            let _ = tokio::task::spawn_blocking(move || gate.close()).await;
        }
    }

    /// Bring the capture session up to the daemon's pause state. The generation, not the flag,
    /// decides: a pause that began and ended between two polls still discards what it held.
    pub(super) fn sync_pause(&self, session: &mut ListenSession, seen: &mut u64) {
        let Some(gate) = self
            .inner
            .lock()
            .recording
            .as_ref()
            .map(|r| r.pause.clone())
        else {
            return;
        };
        let (generation, paused) = (gate.generation(), gate.paused());
        if generation != *seen {
            *seen = generation;
            if paused || session.is_paused() {
                session.set_paused(paused);
            } else {
                // A whole pause came and went between polls: capture was stopped for it, so
                // everything queued now is resumed audio. Keep it; only re-anchor the clock.
                session.reanchor();
            }
        }
    }

    /// `meetings.retranscribe`: check, reserve the meeting, and run recognition in a task that
    /// reports `retranscribe.progress` and then `retranscribe.done` (#131).
    pub(super) fn retranscribe(
        self: &Arc<Self>,
        a: protocol::Retranscribe,
    ) -> Result<Value, String> {
        let m = a.meeting;
        let (config, total, phrases) = {
            let mut g = self.inner.lock();
            if g.recording.is_some() || g.finishing_meeting.is_some() {
                return Err("Stop recording first.".into());
            }
            if g.retranscribing.contains(&m) {
                return Err(RETRANSCRIBING.into());
            }
            let c = g.db.connection();
            if meetings::is_split(c, &m)
                || !meetings::boundaries(c, &m).unwrap_or_default().is_empty()
            {
                return Err("This meeting was split from a longer recording, so it cannot be transcribed again.".into());
            }
            if g.deleting_meeting.as_deref() == Some(m.as_str()) {
                return Err("This meeting is being deleted.".into());
            }
            if g.artifacts.contains_key(&m) {
                return Err("The meeting's notes are still processing. Try again shortly.".into());
            }
            let c = g.db.connection();
            let record = meetings::get(c, &m)
                .map_err(|e| e.to_string())?
                .ok_or("This session no longer exists.")?;
            if meetings::mode(c, &m) == MeetingMode::Interviewer
                || candidates::for_meeting(c, &m)
                    .map_err(|e| e.to_string())?
                    .is_some()
            {
                return Err("Interviews cannot be transcribed again.".into());
            }
            let store = self
                .audio
                .as_ref()
                .ok_or("No audio is kept for this meeting.")?;
            if !store.has(&m) {
                return Err("No audio is kept for this meeting.".into());
            }
            if !self.audio_covers(&g, store, &m) {
                return Err("Audio was not kept for the whole meeting.".into());
            }
            // The meeting's own language, as when it was recorded.
            let mut chosen = meeting_speech_settings(&g.settings, record.language.as_deref());
            if let Some(engine) = a.engine.filter(|e| !e.trim().is_empty()) {
                chosen.speech_provider = engine;
            }
            if let Some(language) = a.language {
                chosen.speech_language = language;
            }
            let config = self.speech_config(&chosen, false);
            // Tests have no installed model; their fake engine stands in.
            #[cfg(test)]
            let config = config.or_else(|| {
                self.recognise_hook
                    .lock()
                    .is_some()
                    .then(|| ProviderConfig::new("parakeet-local", "", ""))
            });
            let config = config.ok_or("That speech engine is not set up.")?;
            speech_guard(&ResolvedSpeech {
                config: config.clone(),
                ..resolve_speech(&chosen)
            })
            .map_err(|e| e.replace("language_unsupported: ", ""))?;
            let total = store.chunk_count(&m);
            let phrases = g
                .settings
                .parakeet_hotwords
                .then(|| hotwords(&crate::ai::glossary::for_meeting(c, &m)));
            g.retranscribing.insert(m.clone());
            (config, total, phrases)
        };
        let me = self.clone();
        tokio::spawn(async move {
            // Its own task, so a panic still frees the meeting.
            let run = {
                let (me, m) = (me.clone(), m.clone());
                tokio::spawn(async move { me.retranscribe_run(&m, &config, total, phrases).await })
            };
            let outcome = run
                .await
                .unwrap_or_else(|_| Err("Transcribing again stopped unexpectedly.".into()));
            me.inner.lock().retranscribing.remove(&m);
            let reply = match outcome {
                Ok(None) => json!({"meeting": m}),
                Ok(Some(notice)) => json!({"meeting": m, "notice": notice}),
                Err(error) => json!({"meeting": m, "error": error}),
            };
            me.emit("retranscribe.done", reply);
        });
        Ok(json!({"total": total}))
    }

    /// Recognise the kept audio, replace the lines, then regenerate the notes. Ok(Some) is a
    /// notice that the lines were replaced but the notes were not.
    async fn retranscribe_run(
        self: &Arc<Self>,
        m: &str,
        config: &ProviderConfig,
        total: usize,
        phrases: Option<Vec<String>>,
    ) -> Result<Option<String>, String> {
        use crate::speech::stt::transcription::BatchChunks;
        if config.id == "parakeet-local" {
            // No recording is active (checked at start): switch the model's mode now, not mid-call.
            let on = phrases.is_some();
            #[cfg(test)]
            let skip = self.recognise_hook.lock().is_some();
            #[cfg(not(test))]
            let skip = false;
            if !skip {
                tokio::task::spawn_blocking(move || preload_speech("parakeet-local", on))
                    .await
                    .map_err(|e| e.to_string())??;
            }
        }
        let store = self
            .audio
            .clone()
            .ok_or("No audio is kept for this meeting.")?;
        let rate = f64::from(crate::audio::SAMPLE_RATE);
        let mut lines = Vec::new();
        let mut splitter = BatchChunks::default();
        // Where the splitter's time 0 is in the meeting, and how far it has been fed.
        let (mut base, mut fed) = (0.0_f64, 0.0_f64);
        let mut chunks = store.chunks(m).map_err(|e| e.to_string())?;
        let mut done = 0;
        loop {
            let next = chunks.next().transpose().map_err(|e| e.to_string())?;
            let pieces = match &next {
                Some(chunk) => {
                    let mut pieces = Vec::new();
                    // A resume left a gap: close what is open and restart the clock there.
                    if (chunk.offset - (base + fed)).abs() > 0.5 {
                        pieces.extend(splitter.finish().into_iter().map(|p| (base, p)));
                        splitter = BatchChunks::default();
                        (base, fed) = (chunk.offset, 0.0);
                    }
                    let pcm: Vec<i16> = chunk
                        .samples
                        .iter()
                        .map(|s| (s * 32768.0).round().clamp(-32768.0, 32767.0) as i16)
                        .collect();
                    fed += pcm.len() as f64 / 2.0 / rate;
                    pieces.extend(splitter.push(&pcm).into_iter().map(|p| (base, p)));
                    pieces
                }
                None => splitter.finish().into_iter().map(|p| (base, p)).collect(),
            };
            for (at, (channel, t0, t1, samples)) in pieces {
                let text = self.recognise(config, samples, phrases.clone()).await?;
                let text = text.trim();
                if !text.is_empty() {
                    lines.push(meetings::NewLine {
                        who: if channel == 0 { "me" } else { "them" },
                        text: text.to_owned(),
                        start: at + t0,
                        end: at + t1,
                    });
                }
            }
            if next.is_none() {
                break;
            }
            done += 1;
            self.emit(
                "retranscribe.progress",
                json!({"meeting": m, "done": done, "total": total}),
            );
        }
        if lines.is_empty() {
            return Err("No speech found".into());
        }
        lines.sort_by(|a, b| a.start.total_cmp(&b.start));
        let (job, language) = {
            let mut guard = self.inner.lock();
            let g = &mut *guard;
            meetings::replace_lines(g.db.connection(), m, &lines)
                .map_err(|e| format!("Could not replace the transcript: {e}"))?;
            // The new lines cover them: `audio_covers` checked.
            g.unsaved.forget(m);
            self.emit("transcript.replaced", json!({"meeting": m}));
            if g.resume_meeting.as_deref() == Some(m) {
                // Only what comes from the lines: the chat and its attachments stay (#199).
                let duration = meetings::get(g.db.connection(), m)
                    .ok()
                    .flatten()
                    .map_or(0, |r| r.duration_seconds);
                if let Err(error) = self.load_lines(g, m, duration) {
                    tracing::warn!(%error, "could not show the new transcript");
                }
                Self::refresh_restored_source(g, m);
            }
            let job = self.register_notes(g, m, NotesJobKind::Regenerate);
            (job, g.settings.response_language.clone())
        };
        let notes_failed = "Transcribed again; the notes could not be regenerated";
        let Some(job) = job else {
            return Ok(Some(notes_failed.into()));
        };
        let written = self
            .write_meeting_artifacts(job, false, false, &language)
            .await;
        Ok((!written).then(|| notes_failed.to_owned()))
    }

    pub(super) async fn recognise(
        &self,
        config: &ProviderConfig,
        samples: Vec<f32>,
        phrases: Option<Vec<String>>,
    ) -> Result<String, String> {
        #[cfg(test)]
        {
            let hook = self.recognise_hook.lock().clone();
            if let Some(hook) = hook {
                return hook(samples, phrases).await;
            }
        }
        crate::speech::stt::transcription::transcribe_chunk(
            config,
            &samples,
            "",
            phrases.as_deref(),
        )
        .await
        .map_err(|e| e.to_string())
    }

    /// Start keeping this recording's audio (#131) when the setting is on and the meeting is
    /// not local-only. Audio that will not cover the whole meeting is marked incomplete: a
    /// meeting that already has lines but no audio, or a stretch recorded without keeping.
    pub(super) fn open_audio_writer(&self, g: &mut Inner, meeting: &str) {
        if let Some(old) = g.audio_writer.take() {
            self.finish_writer(old);
        }
        let Some(store) = &self.audio else {
            return;
        };
        let kept = store.has(meeting);
        if self.local_now(g) {
            // Never kept for a local-only meeting, not even from before.
            if kept {
                self.delete_audio(meeting);
            }
            return;
        }
        if !g.settings.keep_audio {
            if kept {
                self.mark_incomplete(meeting);
            }
            return;
        }
        let earlier = meetings::has_lines(g.db.connection(), meeting).unwrap_or(true);
        let opened = if earlier && !kept {
            store.mark_incomplete(meeting)
        } else {
            Ok(())
        }
        .and_then(|()| store.writer(meeting, g.meeting_offset));
        match opened {
            Ok(writer) => g.audio_writer = Some(writer),
            Err(e) => tracing::warn!(event = "audio_keep_failed", error = %e),
        }
    }

    pub(super) fn keep_audio(&self, samples: &[f32]) {
        let mut g = self.inner.lock();
        if g.audio_writer.is_none() {
            return;
        }
        // The transitions revoke at once; this is the second line.
        if self.local_now(&g) {
            if let Some(writer) = g.audio_writer.take() {
                let meeting = writer.meeting().to_owned();
                drop(writer);
                self.delete_audio(&meeting);
            }
            return;
        }
        if let Some(writer) = g.audio_writer.as_mut()
            && let Err(e) = writer.push(samples)
        {
            tracing::warn!(event = "audio_keep_failed", error = %e);
            let meeting = writer.meeting().to_owned();
            g.audio_writer = None;
            self.mark_incomplete(&meeting);
        }
    }

    /// Write the short last chunk after the recording drained.
    fn finish_audio(&self, g: &mut Inner) {
        if let Some(writer) = g.audio_writer.take() {
            self.finish_writer(writer);
        }
    }

    /// A last chunk that was not written leaves the audio short: mark it incomplete, so it
    /// is never transcribed again in place of the whole meeting.
    fn finish_writer(&self, writer: crate::daemon::audio_store::Writer) {
        let meeting = writer.meeting().to_owned();
        if let Err(e) = writer.finish() {
            tracing::warn!(event = "audio_keep_failed", error = %e);
            self.mark_incomplete(&meeting);
        }
    }

    /// When the mark cannot be written the audio stays: `audio_covers` finds the missing stretch.
    pub(super) fn mark_incomplete(&self, meeting: &str) {
        if let Some(store) = &self.audio
            && store.mark_incomplete(meeting).is_err()
        {
            tracing::warn!(event = "audio_keep_failed", reason = "mark incomplete");
        }
    }

    /// Whether every line of the meeting starts where audio was kept, give or take a second.
    /// After a crash the last minute is missing without any mark (#195).
    pub(super) fn audio_covers(
        &self,
        g: &Inner,
        store: &crate::daemon::audio_store::AudioStore,
        meeting: &str,
    ) -> bool {
        if !store.complete(meeting) {
            return false;
        }
        // The minute being recorded is not written yet.
        if g.audio_writer
            .as_ref()
            .is_some_and(|w| w.meeting() == meeting)
        {
            return true;
        }
        let (Ok(spans), Ok(lines)) = (
            store.spans(meeting),
            meetings::lines(g.db.connection(), meeting),
        ) else {
            return false;
        };
        let unsaved = g.unsaved.of(meeting).map(|l| l.start);
        lines.iter().map(|l| l.start_time).chain(unsaved).all(|at| {
            spans
                .iter()
                .any(|(start, end)| (start - 1.0..=end + 1.0).contains(&at))
        })
    }

    /// Stop keeping `meeting`'s audio and delete what was kept. A failed delete is logged;
    /// the sweep removes audio of meetings that no longer exist.
    pub(super) fn drop_audio(&self, g: &mut Inner, meeting: &str) {
        if g.audio_writer
            .as_ref()
            .is_some_and(|w| w.meeting() == meeting)
        {
            g.audio_writer = None;
        }
        self.delete_audio(meeting);
    }

    fn delete_audio(&self, meeting: &str) {
        if let Some(store) = &self.audio
            && let Err(e) = store.delete(meeting)
        {
            tracing::warn!(event = "audio_delete_failed", error = %e);
        }
    }

    /// `keep_audio` is off: stop keeping and delete every meeting's audio.
    pub(super) fn drop_all_audio(&self, g: &mut Inner) {
        g.audio_writer = None;
        if let Some(store) = &self.audio
            && let Err(e) = store.delete_all()
        {
            tracing::warn!(event = "audio_delete_failed", error = %e);
        }
    }

    /// Whether the stored `keep_audio` is certainly off: `false`, or never set. An unreadable or
    /// unknown value keeps no new audio but deletes none either (#195).
    pub(super) fn keeping_is_off(g: &Inner) -> bool {
        store::get(g.db.connection(), "keep_audio").is_ok_and(|v| v.is_none_or(|v| v == "false"))
    }

    /// Delete audio past its keep time, and audio of meetings that no longer exist (#131).
    pub(super) fn sweep_audio(&self) {
        let Some(store) = &self.audio else {
            return;
        };
        let mut g = self.inner.lock();
        // The cached settings can be the defaults after a read error: never delete by them.
        let Ok(settings) = Settings::load(&g.db) else {
            return;
        };
        if !settings.keep_audio {
            if Self::keeping_is_off(&g) {
                self.drop_all_audio(&mut g);
            }
            return;
        }
        let live: std::collections::HashSet<String> = [
            g.meeting_id.as_deref(),
            g.finishing_meeting.as_deref(),
            g.audio_writer.as_ref().map(|w| w.meeting()),
        ]
        .into_iter()
        .flatten()
        // Being transcribed again: the sweep after that run takes it (#212).
        .chain(g.retranscribing.iter().map(String::as_str))
        .map(str::to_owned)
        .collect();
        let keep = Duration::from_secs(u64::from(settings.audio_keep_hours) * 3600);
        let c = g.db.connection();
        let swept = store.sweep(std::time::SystemTime::now(), keep, &live, |m| {
            match meetings::ended_unix(c, m) {
                Ok(None) => None,
                Ok(Some(end)) => Some(
                    end.and_then(|s| u64::try_from(s).ok())
                        .map(|s| std::time::UNIX_EPOCH + Duration::from_secs(s)),
                ),
                // Unreadable: keep it until the next sweep.
                Err(_) => Some(Some(std::time::SystemTime::now())),
            }
        });
        match swept {
            Ok(gone) if !gone.is_empty() => {
                tracing::info!(event = "audio_swept", meetings = gone.len());
            }
            Ok(_) => {}
            Err(e) => tracing::warn!(event = "audio_delete_failed", error = %e),
        }
    }

    /// At start-up and then every `every`: the kept-audio sweep. With `keep_audio` off (a Nix
    /// setting forced it off, say), the first run deletes everything kept.
    pub fn spawn_audio_sweep(self: &Arc<Self>, every: Duration) {
        let me = Arc::downgrade(self);
        tokio::spawn(async move {
            loop {
                let Some(daemon) = me.upgrade() else {
                    return;
                };
                daemon.sweep_audio();
                drop(daemon);
                tokio::time::sleep(every).await;
            }
        });
    }

    pub(super) fn tap_audio(&self, samples: &[f32]) {
        let mut g = self.inner.lock();
        // Local-only can begin mid-tap (interview start, candidate switch): close it at once.
        let local = g.tap.is_some() && self.local_now(&g);
        if let Some(tap) = g.tap.as_mut()
            && (local || !tap.write(samples))
            && let Some(tap) = g.tap.take()
        {
            tap.finish();
        }
    }

    /// `record.tap {"path","seconds"}` or `{"stop":true}`: only during a recording, never local-only.
    pub(super) fn record_tap(&self, args: &Value) -> Result<Value, String> {
        let mut g = self.inner.lock();
        if args["stop"].as_bool() == Some(true) {
            if let Some(tap) = g.tap.take() {
                tap.finish();
            }
            return Ok(json!({}));
        }
        if !g
            .recording
            .as_ref()
            .is_some_and(|r| !r.stop.load(Ordering::Relaxed))
        {
            return Err("record.tap needs a running recording".into());
        }
        if self.local_now(&g) {
            return Err("local_only: record.tap is refused during a local-only interview".into());
        }
        if g.meeting_id.is_none() {
            return Err("The recording is still starting; try again in a moment".into());
        }
        if g.tap.is_some() {
            return Err("record.tap is already running; stop it first".into());
        }
        let path = args["path"]
            .as_str()
            .filter(|p| !p.is_empty())
            .ok_or("record.tap needs a path")?;
        let seconds = args["seconds"]
            .as_u64()
            .filter(|s| *s > 0)
            .ok_or("record.tap needs seconds")?;
        g.tap = Some(super::tap::Tap::create(
            std::path::Path::new(path),
            seconds,
        )?);
        Ok(json!({}))
    }

    /// Meeting dictation borrows the microphone channel; a muted mic is silenced.
    pub(super) fn route_audio(&self, samples: &mut [f32]) {
        let mut g = self.inner.lock();
        if let Some(d) = g.dictation.as_mut().filter(|d| d.meeting) {
            let room = 960_000usize.saturating_sub(d.samples.len());
            d.samples
                .extend(samples.as_chunks::<2>().0.iter().map(|f| f[0]).take(room));
        }
        if !g.mic {
            for frame in samples.chunks_mut(2) {
                frame[0] = 0.0;
            }
        }
    }

    pub(super) async fn finish_recording(self: &Arc<Self>, meeting: &str) {
        {
            let mut g = self.inner.lock();
            if g.meeting_id.as_deref() != Some(meeting) || g.finishing_meeting.is_some() {
                return;
            }
            let announced = g
                .recording
                .as_ref()
                .is_some_and(|r| r.stop.swap(true, Ordering::Relaxed));
            g.finishing_meeting = Some(meeting.to_owned());
            {
                let g = &mut *g;
                if let Some(r) = &mut g.recording {
                    r.end(&g.call);
                }
            }
            if !announced {
                self.emit_state(&g);
            }
        }
        self.settle_checks(meeting).await;
        self.save_all_unsaved().await;
        let work = {
            let mut g = self.inner.lock();
            if let Some(tap) = g.tap.take() {
                tap.finish();
            }
            self.finish_audio(&mut g);
            if let Some(r) = &g.recording {
                g.last_elapsed = g.meeting_offset + r.active().as_secs_f64();
            }
            self.cancel_countdown(&mut g, "finish_recording");
            g.sound = SoundClock::default();
            // Stored with the end in one statement, so a failure leaves NULL (never discardable).
            // 1 when anything was seen or it was 1 before; 0 only when it was 0 before (or is new)
            // and no calendar lookup for it is pending; otherwise NULL. See `settle_lookup`.
            let now = g
                .recording
                .as_ref()
                .and_then(|r| r.ended.as_ref())
                .map_or_else(now_ms, |e| e.ms);
            let pending = g.lookups.contains_key(meeting);
            let (signal, deferred) = g.recording.as_ref().map_or((None, false), |r| {
                let overlaps = |(start, end): (i64, i64)| start < now && end > r.since_ms;
                // Both are empty unless the calendar is enabled.
                let held = g
                    .calendar
                    .as_ref()
                    .is_some_and(|e| overlaps((e.start, e.end)))
                    || g.calendar_spans.iter().copied().any(overlaps);
                if r.signal || held || r.pre == Some(1) {
                    (Some(1), false)
                } else if r.pre == Some(0) {
                    if pending {
                        (None, true)
                    } else {
                        (Some(0), false)
                    }
                } else {
                    (None, false)
                }
            });
            if let Some(l) = g.lookups.get_mut(meeting) {
                l.ended = Some(now);
                l.zero_allowed = deferred;
            }
            let c = g.db.connection();
            let ended = meetings::finish_with_signal(c, meeting, g.last_elapsed as i64, signal)
                .map_err(|error| error.to_string())
                .and_then(|()| {
                    (c.changes() == 1)
                        .then_some(())
                        .ok_or("Meeting was not updated.".into())
                });
            let work = match ended {
                Ok(()) => self
                    .register_notes(&mut g, meeting, NotesJobKind::Finalize)
                    .map(|job| {
                        // A resumed meeting already has a title, including titles from older sessions.
                        let named = g.named_meeting.as_deref() == Some(meeting)
                            || g.resume_meeting.as_deref() == Some(meeting);
                        let fallback_language = g.settings.response_language.clone();
                        (job, named, fallback_language)
                    }),
                Err(error) => {
                    self.meeting_error(
                        meeting,
                        format!("Could not save the end of the meeting: {error}"),
                    );
                    None
                }
            };
            self.tell_unsaved(&g, meeting);
            g.recording = None;
            g.finishing_meeting = None;
            g.meeting_id = None;
            g.boundary_for = None;
            g.split_pending = None;
            g.ring = MicRing::new(VOICE_RING_SECONDS, audio::SAMPLE_RATE);
            // Retain the session so Play resumes the same meeting.
            g.resume_meeting = Some(meeting.to_owned());
            g.live_active = [false; 2];
            g.pending_question = None;
            g.pending_created = None;
            g.pending_since = None;
            if g.automatic_inflight {
                self.interrupt(&mut g);
            }
            self.emit_state(&g);
            work
        };
        if let Some((job, named, language)) = work {
            let jobs = self.apply_splits(meeting).await;
            let me = self.clone();
            tokio::spawn(async move {
                me.write_meeting_artifacts(job, true, named, &language)
                    .await;
                for (job, from_event) in jobs {
                    me.write_meeting_artifacts(job, true, from_event, &language)
                        .await;
                }
            });
        }
    }

    pub(super) fn meeting_error(&self, meeting: &str, message: impl Into<String>) {
        self.emit(
            "error",
            json!({"meeting": meeting, "message": message.into()}),
        );
    }
}
