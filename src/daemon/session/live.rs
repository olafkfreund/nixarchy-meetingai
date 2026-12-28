//! The live transcript and its translation into turns.

use super::*;

impl Daemon {
    // ----- live transcript ----------------------------------------------

    /// Feed one provider event as if it came from the speech stream.
    #[doc(hidden)]
    pub fn inject_live(self: &Arc<Self>, event: LiveEvent) {
        self.handle_live_event(event);
        self.answer_pending_question();
    }

    /// Returns true when the stream failed and recording must end.
    pub(super) fn handle_live_event(self: &Arc<Self>, event: LiveEvent) -> bool {
        let mut guard = self.inner.lock();
        let g = &mut *guard;
        match event {
            LiveEvent::Transcript(line) => {
                let pause_point = g.recording.as_ref().and_then(|r| r.paused_at).map(|p| p.2);
                // Paused: keep only speech that began before the pause.
                if pause_point.is_some_and(|p| line.start + g.meeting_offset >= p) {
                    return false;
                }
                let mut rolling_meeting = None;
                let channel = usize::from(line.channel);
                if channel == 0 {
                    g.microphone_activity = Some(Instant::now());
                }
                let completed = g.live_turns.push(&line);
                if line.is_final {
                    g.live_interim[channel].clear();
                    if !line.text.is_empty() {
                        let (offset, speaker) = (g.meeting_offset, g.speaker_offset);
                        let (start, end) = (line.start + offset, line.end + offset);
                        let row = self.push_transcript(
                            g,
                            &line.text,
                            start,
                            end,
                            line.channel,
                            line.speaker.map(|s| s + speaker),
                        );
                        self.watch_line(g, &line.text, row.as_deref());
                        if line.channel == 0
                            && let Some(row) = row
                            && !g.settings.voice_check_paused
                            && let Ok(Some(sample)) = voice::load(g.db.connection())
                            && let Some(meeting) = g.meeting_id.clone()
                        {
                            let command = if g.settings.voice_commands {
                                voice_command::parse(&g.settings.voice_command_phrase, &line.text)
                                    .map(|command| (command, row.clone(), meeting.clone()))
                            } else {
                                None
                            };
                            self.voice_check(
                                g,
                                (row, meeting),
                                (line.start, line.end),
                                (start, end),
                                sample,
                                command,
                            );
                        }
                        if line.channel == 0 && g.settings.meeting_mode == MeetingMode::Interviewer
                        {
                            self.cover_question(g);
                        }
                        if pause_point.is_none()
                            && AUTO_PHRASES.iter().any(|phrase| {
                                line.text.to_lowercase().replace('’', "'").contains(phrase)
                            })
                        {
                            self.schedule_auto(g, Duration::from_secs(4));
                            self.schedule_auto(g, Duration::from_secs(10));
                        }
                        if pause_point.is_none() {
                            rolling_meeting.clone_from(&g.meeting_id);
                        }
                    } else {
                        self.watch_line(g, &line.text, None);
                    }
                    for turn in completed {
                        Self::completed_turn(g, line.channel, Some(turn));
                    }
                } else {
                    let (who, speaker, key) = Self::who(
                        &g.speaker_names,
                        if line.channel == 0 { "me" } else { "them" },
                        line.speaker.map(|s| s + g.speaker_offset),
                    );
                    self.emit(
                        "transcript.partial",
                        json!({"who": who, "speaker": speaker, "speaker_key": key, "text": line.text, "t0": line.start + g.meeting_offset, "t1": line.end + g.meeting_offset}),
                    );
                    g.live_interim[channel] = line.text;
                }
                drop(guard);
                if let Some(meeting) = rolling_meeting {
                    self.spawn_chunk(meeting);
                }
                false
            }
            LiveEvent::SpeechStarted { channel } => {
                g.live_active[usize::from(channel)] = true;
                if channel == 0 {
                    g.microphone_activity = Some(Instant::now());
                } else if g.pending_question.is_some() {
                    g.pending_since = Some(Instant::now());
                }
                false
            }
            LiveEvent::UtteranceEnd {
                channel,
                last_word_end,
            } => {
                let completed = g.live_turns.finish(channel, last_word_end);
                Self::completed_turn(g, channel, completed);
                false
            }
            LiveEvent::Notice(message) => {
                self.error(message);
                false
            }
            LiveEvent::Covered { .. } => false,
            LiveEvent::Dropped(message) | LiveEvent::Failed(message) => {
                self.error(message);
                if let Some(r) = &g.recording {
                    r.stop.store(true, Ordering::Relaxed);
                }
                true
            }
        }
    }

    fn watch_line(&self, g: &mut Inner, text: &str, row: Option<&str>) {
        let c = g.db.connection();
        let key = c
            .query_row(
                "SELECT id, watch_rules FROM context_profiles
                 WHERE id = (SELECT value FROM app_settings WHERE key = ?1)",
                [profiles::SELECTED_KEY],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap_or_default();
        if g.watch.key != key {
            g.watch = Watch::new(key);
        }
        for alert in g.watch.check(text, Instant::now()) {
            self.emit(
                "watch.alert",
                json!({
                    "line": row,
                    "severity": alert.severity,
                    "message": alert.message,
                    "suggestion": alert.suggestion,
                }),
            );
        }
    }

    pub(super) fn who(
        names: &BTreeMap<String, String>,
        who: &str,
        speaker: Option<i64>,
    ) -> (&'static str, String, String) {
        match who {
            "me" => ("mic", String::new(), String::new()),
            "room" => ("room", String::new(), String::new()),
            _ => match speaker {
                Some(s) => {
                    let key = s.to_string();
                    let label = names
                        .get(&key)
                        .cloned()
                        .unwrap_or_else(|| format!("Speaker {}", s + 1));
                    ("system", label, key)
                }
                None => (
                    "system",
                    names.get("them").cloned().unwrap_or_default(),
                    "them".to_owned(),
                ),
            },
        }
    }

    /// A line of `meeting` that was spoken a while ago (#251). It takes its place by time; the
    /// moment for an answer or a voice command has passed.
    pub(super) fn push_late(
        self: &Arc<Self>,
        meeting: &str,
        channel: u8,
        (start, end): (f64, f64),
        text: &str,
    ) {
        let mut g = self.inner.lock();
        let g = &mut *g;
        if g.meeting_id.as_deref() != Some(meeting) {
            let line = unsaved::NewLine {
                id: uuid::Uuid::new_v4().to_string(),
                meeting: meeting.to_owned(),
                who: if channel == 0 { "me" } else { "them" },
                speaker: None,
                text: text.to_owned(),
                start,
                end,
            };
            self.save_line(g, line);
            return;
        }
        let row = self.add_transcript(g, text, start, end, channel, None, true);
        self.watch_line(g, text, row.as_deref());
    }

    pub(super) fn push_transcript(
        self: &Arc<Self>,
        g: &mut Inner,
        text: &str,
        start: f64,
        end: f64,
        channel: u8,
        speaker: Option<i64>,
    ) -> Option<String> {
        self.add_transcript(g, text, start, end, channel, speaker, false)
    }

    #[allow(clippy::too_many_arguments)]
    fn add_transcript(
        self: &Arc<Self>,
        g: &mut Inner,
        text: &str,
        start: f64,
        end: f64,
        channel: u8,
        speaker: Option<i64>,
        late: bool,
    ) -> Option<String> {
        let who = if channel == 0 { "me" } else { "them" };
        let id = g
            .meeting_id
            .as_ref()
            .map(|_| uuid::Uuid::new_v4().to_string());
        let mut kept = unsaved::Kept::Saved;
        if let (Some(meeting), Some(id)) = (g.meeting_id.clone(), id.clone()) {
            let line = unsaved::NewLine {
                id,
                meeting,
                who,
                speaker,
                text: text.to_owned(),
                start,
                end,
            };
            kept = self.save_line(g, line);
        }
        let (row, pending) = match kept {
            unsaved::Kept::Saved => (id, None),
            unsaved::Kept::Waits => (None, id),
            unsaved::Kept::Lost => (None, None),
        };
        if g.transcript.len() >= 500 {
            g.transcript.drain(..100);
        }
        let (shown, shortened) = unsaved::shown(text, kept);
        let (label, name, key) = Self::who(&g.speaker_names, who, speaker);
        self.emit(
            "transcript.final",
            json!({"who": label, "speaker": name, "speaker_key": key, "text": shown, "t0": start, "t1": end, "id": row, "unsaved": pending, "edited": false, "bookmarked": false, "shortened": shortened, "late": late}),
        );
        let place = if late {
            let earlier = g.transcript.iter().rposition(|e| e.t0 <= start);
            earlier.map_or(0, |i| i + 1)
        } else {
            g.transcript.len()
        };
        let entry = Entry {
            text: shown,
            who,
            speaker,
            id: row.clone(),
            pending,
            t0: start,
        };
        g.transcript.insert(place, entry);
        row
    }

    /// Write a rolling-notes chunk when 8k characters or 5 minutes have built up.
    pub(super) fn spawn_chunk(self: &Arc<Self>, meeting: String) {
        let job = {
            let mut g = self.inner.lock();
            if g.chunk_wait
                .as_ref()
                .is_some_and(|(held, until)| *held == meeting && Instant::now() < *until)
            {
                return;
            }
            self.register_notes(&mut g, &meeting, NotesJobKind::Rolling)
        };
        let Some(job) = job else {
            return;
        };
        let me = self.clone();
        tokio::spawn(async move {
            #[cfg(test)]
            if me.chunk_panic.load(Ordering::Relaxed) {
                panic!("test: chunk task panicked");
            }
            let _serial = me.notes.lock().await;
            let (chain, language) = {
                let mut g = me.inner.lock();
                if g.meeting_id.as_deref() != Some(&meeting) {
                    return;
                }
                let Ok(local) = job.local(&mut g) else {
                    return;
                };
                (
                    me.chain(&g.settings, false, local),
                    meeting_answer_language(
                        g.db.connection(),
                        &meeting,
                        &g.settings.response_language,
                    ),
                )
            };
            if let Some((config, fallbacks)) = chain.split_first() {
                me.settle_checks(&meeting).await;
                let provider = recap::NotesProvider {
                    config,
                    fallbacks,
                    authorize: &|config: &ProviderConfig| job.authorize(config),
                    on_fallback: &|result: &recap::Attempted| me.emit_fallback("notes", result),
                };
                let outcome =
                    recap::maybe_chunk_items_checked(&me.db_path, &meeting, &provider, &language)
                        .await;
                if chat_leaves(&chain) {
                    me.emit_state(&me.inner.lock());
                }
                match outcome {
                    Err(error) => {
                        // Set while `job` still holds the meeting, so no waiting call gets in first.
                        if error == engine::ChatError::CutOff.to_string() {
                            let until =
                                Instant::now() + Duration::from_secs_f64(recap::CHUNK_SECONDS);
                            me.inner.lock().chunk_wait = Some((meeting.clone(), until));
                        }
                        tracing::warn!(%error, "could not write a notes chunk");
                    }
                    Ok((made, continued)) => {
                        if made {
                            me.emit("notes.updated", json!({"meeting": meeting}));
                            if continued_mode_is_team(&me, &meeting) {
                                me.emit("items.updated", json!({"meeting": meeting}));
                            }
                        }
                        let mut g = me.inner.lock();
                        if g.meeting_id.as_deref() != Some(&meeting) {
                            return;
                        }
                        let next = continued
                            .iter()
                            .find(|c| !g.shown_earlier.contains(&c.item.id));
                        if let Some(c) = next
                            && earlier_due(&mut g.last_earlier, Instant::now())
                        {
                            let i = &c.item;
                            g.shown_earlier.insert(i.id.clone());
                            me.emit(
                                "earlier_item",
                                json!({"item": {"id": i.id, "kind": i.kind, "text": i.text,
                                "created_at": i.created_at, "status": i.status},
                                "quote": c.quote, "line": c.line, "meeting": meeting,
                                "new_item": c.new_item}),
                            );
                        }
                    }
                }
            }
        });
    }
}
