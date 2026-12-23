//! The owner's voice, voice commands and dictation.

use super::*;

impl Daemon {
    // ----- owner voice ----------------------------------------------------

    /// The embedder, loaded on first use by a blocking thread. A load failure skips checks and
    /// says so once. Only loaders wait on `load`; the audio path never touches it.
    fn embedder(&self) -> Option<Arc<dyn Embedder + Send + Sync>> {
        if let Some(e) = self.voice.embedder.get() {
            return Some(e.clone());
        }
        let _loading = self.voice.load.lock();
        if let Some(e) = self.voice.embedder.get() {
            return Some(e.clone());
        }
        if self.voice.failed.load(Ordering::Acquire) {
            return None;
        }
        let loaded = match self.voice.model.get() {
            Some(path) => SherpaEmbedder::load(path),
            None => Err("no speaker model is configured".to_owned()),
        };
        match loaded {
            Ok(e) => {
                let e: Arc<dyn Embedder + Send + Sync> = Arc::new(e);
                let _ = self.voice.embedder.set(e.clone());
                Some(e)
            }
            Err(error) => {
                self.voice.failed.store(true, Ordering::Release);
                tracing::warn!(%error, "owner voice check unavailable");
                self.error(
                    "The owner voice check is unavailable: the speaker model could not be loaded.",
                );
                None
            }
        }
    }

    /// File name of the speaker model; a sample is only valid for the model that made it.
    pub(super) fn model_name(&self) -> Option<&str> {
        self.voice.name.get().map(String::as_str)
    }

    /// Wait (bounded) until no voice check is running, so notes read the final labels.
    pub(super) async fn settle_checks(&self, meeting: &str) {
        let wait = async {
            loop {
                let woken = self.voice.done.notified();
                tokio::pin!(woken);
                woken.as_mut().enable();
                if !self.voice.pending.lock().contains_key(meeting) {
                    return;
                }
                woken.await;
            }
        };
        let _ = tokio::time::timeout(CHECK_WAIT, wait).await;
    }

    /// Check a final mic line off the audio thread; `Room` relabels the stored line `row`.
    pub(super) fn voice_check(
        self: &Arc<Self>,
        g: &Inner,
        (row, meeting): (String, String),
        span: (f64, f64),
        stored: (f64, f64),
        sample: voice::VoiceSample,
        command: Option<(VoiceCommand, String, String)>,
    ) {
        let Ok(runtime) = tokio::runtime::Handle::try_current() else {
            return;
        };
        if Some(sample.model.as_str()) != self.model_name() {
            return;
        }
        let Some(heard) = g.ring.cut(span.0, span.1) else {
            return;
        };
        *self
            .voice
            .pending
            .lock()
            .entry(meeting.clone())
            .or_default() += 1;
        let guard = CheckGuard(self.clone(), meeting.clone());
        let me = self.clone();
        let epoch = self.send_epoch.load(Ordering::Relaxed);
        drop(runtime.spawn_blocking(move || {
            let _guard = guard;
            let Some(e) = me.embedder() else { return };
            let score = voice_check::score(&*e, &sample.embedding, &heard, audio::SAMPLE_RATE);
            let (verdict, command_ok) = voice_check::verdicts(score);
            if verdict == Verdict::Room {
                me.relabel_room(&meeting, &row, stored);
            }
            if command_ok && let Some((command, row, meeting)) = command {
                me.run_voice_command(command, row, meeting, epoch);
            }
        }));
    }

    fn run_voice_command(
        self: &Arc<Self>,
        command: VoiceCommand,
        row: String,
        meeting: String,
        epoch: u64,
    ) {
        let kind = match command {
            VoiceCommand::Bookmark => {
                if self
                    .bookmark_set(protocol::BookmarkSet {
                        line: row.clone(),
                        on: true,
                    })
                    .is_err()
                {
                    return;
                }
                "bookmark"
            }
            VoiceCommand::Actions => "actions",
            VoiceCommand::Decisions => "decisions",
            VoiceCommand::Questions => "questions",
            VoiceCommand::Ask(text) => {
                if self.inner.lock().meeting_id.as_deref() != Some(&meeting) {
                    return;
                }
                let me = self.clone();
                tokio::spawn(async move {
                    let sent = me
                        .chat_send(
                            protocol::ChatSend {
                                text,
                                bound: Some((meeting.clone(), epoch)),
                                ..Default::default()
                            },
                            false,
                        )
                        .await;
                    let current = {
                        let g = me.inner.lock();
                        g.meeting_id.as_deref() == Some(&meeting)
                            && me.send_epoch.load(Ordering::Relaxed) == epoch
                    };
                    if current {
                        me.emit(
                            "voice.command",
                            json!({"kind": "ask", "line": row, "meeting": meeting}),
                        );
                        if let Err(error) = sent {
                            me.error(error);
                        }
                    }
                });
                return;
            }
        };
        let current =
            kind == "bookmark" || self.inner.lock().meeting_id.as_deref() == Some(&meeting);
        if current {
            self.emit(
                "voice.command",
                json!({"kind": kind, "line": row, "meeting": meeting}),
            );
        }
    }

    pub(super) fn relabel_room(&self, meeting: &str, row: &str, (t0, t1): (f64, f64)) {
        let mut guard = self.inner.lock();
        let g = &mut *guard;
        let changed = g.db.connection().execute(
            "UPDATE meeting_lines SET who='room' WHERE id=?1 AND meeting_id=?2 AND who='me'",
            [row, meeting],
        );
        if !matches!(changed, Ok(n) if n > 0) {
            return;
        }
        // Another meeting may be on screen by now: the row is fixed, the screen is not.
        if g.meeting_id.as_deref().or(g.resume_meeting.as_deref()) != Some(meeting) {
            return;
        }
        for e in g
            .transcript
            .iter_mut()
            .filter(|e| e.id.as_deref() == Some(row))
        {
            e.who = "room";
        }
        self.emit(
            "transcript.relabel",
            json!({"meeting": meeting, "t0": t0, "t1": t1, "who": "room"}),
        );
    }

    pub(super) fn voice_status(&self) -> Result<Value, String> {
        let g = self.inner.lock();
        let sample = voice::load(g.db.connection()).map_err(|e| e.to_string())?;
        let enrolled = sample
            .as_ref()
            .is_some_and(|s| Some(s.model.as_str()) == self.model_name());
        Ok(json!({
            "enrolled": enrolled,
            "model": sample.as_ref().map(|s| &s.model),
            "created": sample.as_ref().map(|s| s.created),
            "paused": g.settings.voice_check_paused,
        }))
    }

    /// Record 12 s from the current microphone, outside any meeting, and store the voice sample.
    pub(super) async fn voice_enroll(self: &Arc<Self>) -> Result<Value, String> {
        if self.voice.model.get().is_none() {
            return Err("The speaker model is not installed.".into());
        }
        // The flag is set under the lock that record and dictation starts check it under.
        let device = {
            let g = self.inner.lock();
            if g.recording.is_some() || g.dictation.is_some() {
                return Err("Stop recording and dictation before recording your voice.".into());
            }
            if !self.capture {
                return Err("Audio capture is off.".into());
            }
            if self.enrolling.swap(true, Ordering::AcqRel) {
                return Err("Already recording your voice.".into());
            }
            Some(g.settings.input_device.clone()).filter(|d| !d.is_empty())
        };
        // Cleared on every exit, including a cancelled request.
        struct Enrolling<'a>(&'a AtomicBool);
        impl Drop for Enrolling<'_> {
            fn drop(&mut self) {
                self.0.store(false, Ordering::Release);
            }
        }
        let heard = {
            let _enrolling = Enrolling(&self.enrolling);
            self.capture_voice(device).await
        };
        let heard = heard?;
        let me = self.clone();
        tokio::task::spawn_blocking(move || me.enroll_samples(&heard))
            .await
            .map_err(|e| e.to_string())?
    }

    async fn capture_voice(&self, device: Option<String>) -> Result<Vec<f32>, String> {
        let mic = tokio::task::spawn_blocking(move || Microphone::start(device.as_deref()))
            .await
            .map_err(|e| e.to_string())?
            .map_err(|e| format!("Could not start the microphone: {e}"))?;
        let mut heard = Vec::new();
        for _ in 0..ENROLL_SECONDS * 10 {
            tokio::time::sleep(Duration::from_millis(100)).await;
            if !mic.is_running() || mic.dropped() > 0 {
                mic.stop();
                return Err("The microphone was interrupted. Try again.".into());
            }
            heard.extend(mic.take(32_000));
        }
        mic.stop();
        Ok(heard)
    }

    pub(super) fn enroll_samples(&self, heard: &[f32]) -> Result<Value, String> {
        let model = self
            .model_name()
            .ok_or("The speaker model is not installed.")?;
        let e = self
            .embedder()
            .ok_or("The speaker model could not be loaded.")?;
        let embedding = voice_check::enroll(&*e, heard, audio::SAMPLE_RATE)?;
        let g = self.inner.lock();
        voice::save(
            g.db.connection(),
            &voice::VoiceSample {
                embedding,
                model: model.to_owned(),
                created: now_ms(),
            },
        )
        .map_err(|e| e.to_string())?;
        Ok(json!({}))
    }

    // ----- dictation ----------------------------------------------------

    pub(super) fn dictate_start(self: &Arc<Self>) -> Result<Value, String> {
        // Opening the microphone runs pactl, so do it without the daemon lock.
        let (meeting, device, speech) = {
            let g = self.inner.lock();
            if g.dictation.is_some() {
                return Err("Dictation is already running.".into());
            }
            if self.enrolling.load(Ordering::Acquire) {
                return Err("Wait for your voice sample to finish recording.".into());
            }
            let meeting = g
                .recording
                .as_ref()
                .is_some_and(|r| !r.stop.load(Ordering::Relaxed));
            if g.recording.is_some() && !meeting {
                return Err("Wait for the previous meeting transcript to finish.".into());
            }
            let resolved = resolve_speech(&g.settings);
            if !meeting && resolved.id == "parakeet-local" {
                speech_guard(&resolved)?;
            }
            let Some(speech) = g
                .recording
                .as_ref()
                .and_then(|recording| recording.speech.clone())
                .or_else(|| self.speech_config(&g.settings, self.local_now(&g)))
            else {
                return Err(speech_not_ready(
                    &resolved.id,
                    "Speech-to-text is not ready; dictation needs it.",
                ));
            };
            let guard_speech = ResolvedSpeech {
                id: speech.id.clone(),
                config: speech.clone(),
                language: speech.language.clone(),
            };
            if let Some(notice) = speech_guard(&guard_speech)? {
                self.emit("notice", json!({"text": notice}));
            }
            if speech.id == "parakeet-local" {
                // Warm the model while the user speaks; a failure shows when the text is transcribed.
                // Never reloads: a recording may be decoding with the loaded model.
                let on = g.settings.parakeet_hotwords;
                tokio::task::spawn_blocking(move || crate::speech::stt::parakeet::warm(on));
            }
            (
                meeting,
                Some(g.settings.input_device.clone()).filter(|d| !d.is_empty()),
                speech,
            )
        };
        let microphone = if meeting {
            None
        } else {
            Some(
                Microphone::start(device.as_deref())
                    .map_err(|e| format!("Could not start dictation: {e}"))?,
            )
        };
        let mut guard = self.inner.lock();
        let g = &mut *guard;
        if g.dictation.is_some() {
            return Err("Dictation is already running.".into());
        }
        if self.enrolling.load(Ordering::Acquire) {
            return Err("Wait for your voice sample to finish recording.".into());
        }
        g.pending_question = None;
        g.pending_created = None;
        g.pending_since = None;
        g.dictation_seq += 1;
        let id = g.dictation_seq;
        g.dictation = Some(Dictation {
            id,
            microphone,
            samples: Vec::new(),
            started: Instant::now(),
            meeting,
            speech,
        });
        let me = self.clone();
        // The microphone buffer holds about two seconds, so drain it steadily.
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(Duration::from_millis(100)).await;
                let mut g = me.inner.lock();
                let Some(d) = g.dictation.as_mut().filter(|d| d.id == id) else {
                    break;
                };
                if d.started.elapsed().as_secs() >= 60 {
                    g.dictation = None;
                    me.error("Dictation stopped at 60 seconds. Try a shorter message.");
                    break;
                }
                if let Some(mic) = &d.microphone {
                    if !mic.is_running() || mic.dropped() > 0 {
                        g.dictation = None;
                        me.error("Dictation was interrupted. Check your microphone and try again.");
                        break;
                    }
                    let chunk = mic.take(32_000);
                    d.samples.extend(chunk);
                }
            }
        });
        Ok(json!({}))
    }

    pub(super) async fn dictate_stop(self: &Arc<Self>) -> Result<Value, String> {
        let (samples, config) = {
            let mut g = self.inner.lock();
            let mut dictation = g.dictation.take().ok_or("Dictation is not running.")?;
            if let Some(mic) = dictation.microphone.take() {
                dictation.samples.extend(mic.take(32_000));
                mic.stop();
            }
            // Local-only may have been switched on since dictation started.
            if self.local_now(&g) && speech_leaves(&dictation.speech) {
                return Err(DICTATION_LEAVES.into());
            }
            (dictation.samples, dictation.speech)
        };
        if samples.len() < 1600 || audio::rms(&samples) < 0.003 {
            return Err("No speech captured. Hold the microphone while speaking.".into());
        }
        let wav = audio::encode_wav(&samples).map_err(|e| e.to_string())?;
        let result = tokio::time::timeout(
            Duration::from_secs(30),
            transcription::transcribe(&config, wav, None),
        )
        .await;
        match result {
            Ok(Ok(text)) if !text.trim().is_empty() => Ok(json!({"text": text.trim()})),
            Ok(Ok(_)) => Err("No speech recognized. Try holding the microphone longer.".into()),
            Ok(Err(_)) => {
                Err("Transcription failed. Check your speech provider and connection.".into())
            }
            Err(_) => Err("Transcription timed out. Please try again.".into()),
        }
    }
}
