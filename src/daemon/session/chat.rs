//! Chat turns, follow-ups and automatic answers.

use super::*;

impl Daemon {
    pub(super) async fn catch_up(self: &Arc<Self>, minutes: Option<u32>) -> Result<Value, String> {
        const EMPTY: &str = "Nothing to catch up on yet";
        let (minutes, quoted, bound) = {
            let g = self.inner.lock();
            Self::last_line(&g, EMPTY)?;
            let minutes = minutes.unwrap_or(g.settings.catch_up_minutes).clamp(1, 60);
            let meeting = g.meeting_id.clone().unwrap();
            let epoch = self.send_epoch.load(Ordering::Relaxed);
            let now = g.meeting_offset + g.recording.as_ref().unwrap().active().as_secs_f64();
            let c = g.db.connection();
            let mut q = c
                .prepare(
                    "SELECT who, text FROM meeting_lines WHERE meeting_id=?1 AND start_time>=?2 ORDER BY start_time, rowid",
                )
                .map_err(|e| e.to_string())?;
            let lines = q
                .query_map(
                    rusqlite::params![meeting, now - f64::from(minutes) * 60.0],
                    |r| {
                        Ok(format!(
                            "> {}: {}",
                            r.get::<_, String>(0)?,
                            r.get::<_, String>(1)?
                        ))
                    },
                )
                .map_err(|e| e.to_string())?
                .collect::<Result<Vec<_>, _>>()
                .map_err(|e| e.to_string())?;
            if lines.is_empty() {
                return Err(EMPTY.into());
            }
            (minutes, lines.join("\n"), (meeting, epoch))
        };
        let text = format!(
            "Catch me up on the last {minutes} minutes: what was discussed, decided and asked of me?\n\n{quoted}"
        );
        self.chat_send(
            protocol::ChatSend {
                text,
                bound: Some(bound),
                ..Default::default()
            },
            false,
        )
        .await
    }

    pub(super) async fn ask_recent(self: &Arc<Self>) -> Result<Value, String> {
        let line = Self::last_line(&self.inner.lock(), "Nothing has been said yet")?;
        self.chat_send(
            protocol::ChatSend {
                text: "What does this mean, and what should I say?".into(),
                line: Some(line),
                ..Default::default()
            },
            false,
        )
        .await
    }

    // ----- chat ---------------------------------------------------------

    /// Cancel the request and follow-ups, keeping the visible partial answer.
    pub(super) fn interrupt(&self, g: &mut Inner) {
        g.draft_answer = None;
        g.cite.clear();
        g.answer_sources.clear();
        g.automatic_inflight = false;
        if let Some(task) = g.follow_up_task.take() {
            task.abort();
        }

        if let Some(cancel) = g.cancel.take() {
            let _ = cancel.send(true);
        }
        if let Some(request) = g.request.take() {
            request.abort();
        }
        if g.chat.is_streaming() {
            g.chat.checkpoint(Some(&g.db));
            let text = g.chat.answer().to_owned();
            g.chat.finish();
            if !text.is_empty() {
                g.conversation.push(Message::assistant(text));
            }
            self.emit(
                "answer.done",
                json!({"turn": g.turn, "provider": g.effective.0, "model": g.effective.1}),
            );
        }
        g.pending_question = None;
        g.pending_created = None;
    }

    pub(super) async fn chat_send(
        self: &Arc<Self>,
        args: protocol::ChatSend,
        agent: bool,
    ) -> Result<Value, String> {
        let epoch = args
            .bound
            .as_ref()
            .map_or_else(|| self.send_epoch.load(Ordering::Relaxed), |(_, e)| *e);
        let cancelled = || Ok(json!({"turn": null, "cancelled": true}));
        let dropped = || self.send_epoch.load(Ordering::Relaxed) != epoch;
        // Held until the question has started. An open picker is for the first one in line.
        let _turn = if agent {
            None
        } else {
            let turn = self.question_gate.lock().await;
            self.picker_wait(|g| dropped() || !g.picking.as_ref().is_some_and(|p| p.wanted))
                .await;
            if dropped() {
                return cancelled();
            }
            Some(turn)
        };
        let recipe_meeting = args
            .recipe
            .clone()
            .zip(args.bound.as_ref().map(|(m, _)| m.clone()));
        let mut question = args.text.trim().to_owned();
        let mut app_request = args.app_request;
        if question.chars().nth(256_000).is_some() {
            return Err(SendError::TooLarge.message());
        }
        let mut imported = Vec::new();
        for path in args.attachments {
            let import = tokio::task::spawn_blocking(move || context::import(Path::new(&path)));
            // A cancelled question must not hold the next one behind a slow file.
            let item = tokio::select! {
                item = import => item.map_err(|e| e.to_string())??,
                () = self.picker_wait(|_| dropped()) => return cancelled(),
            };
            imported.push(item);
        }
        // A screenshot (waiting, or asked for now) is something to send on its own.
        let image_only = question.is_empty()
            && imported.is_empty()
            && !agent
            && (args.screenshot || self.inner.lock().pending_capture.is_some());
        if question.is_empty() && imported.is_empty() && !image_only {
            return Err(SendError::Empty.message());
        }
        if question.is_empty() {
            app_request = true;
            question = if image_only {
                "Describe what this screenshot shows and how it relates to the meeting.".into()
            } else {
                "Use the attached references.".into()
            };
        }
        for item in &mut imported {
            item.bytes = Vec::new(); // only candidate_attach needs them
        }
        // The screenshot is taken before the lock: grim/slurp can wait on the user.
        let (want_capture, delay, pause_gen) = {
            let g = self.inner.lock();
            if dropped() {
                return cancelled();
            }
            if args.screenshot && Self::paused(&g) {
                return Err("Recording is paused".into());
            }
            let s = &g.settings;
            let fresh = !agent && (args.screenshot || s.use_image_on_send) && !Self::paused(&g);
            (
                fresh && g.pending_capture.is_none(),
                s.capture_delay_seconds.min(60),
                g.pause_gen,
            )
        };
        // This question's own screenshot; a waiting one may belong to a newer session.
        let mut own = None;
        if want_capture {
            let delay = Duration::from_secs(u64::from(delay));
            let _ = tokio::time::timeout(delay, self.picker_wait(|_| dropped())).await;
            if dropped() {
                return cancelled();
            }
            #[cfg(test)]
            let grabbed = self.chat_capture.lock().as_ref().map_or_else(
                || Err("Test chat capture is not configured.".into()),
                |capture| capture(),
            );
            #[cfg(not(test))]
            let grabbed = grab_screen(false).await;
            if dropped() {
                return cancelled();
            }
            match grabbed {
                // A pause or resume during the capture drops it.
                Ok(image) => {
                    own = (self.inner.lock().pause_gen == pause_gen).then_some(image);
                    if own.is_none() && image_only {
                        return Err(
                            "Recording was paused or resumed, so the screenshot was dropped."
                                .into(),
                        );
                    }
                }
                Err(error) if image_only => return Err(error),
                // A failed capture must not hold up the question.
                Err(error) => self.error(error),
            }
        }
        // Ask refreshes a folder whose last scan is over a minute old; this answer uses
        // what is indexed now and never waits for the scan.
        self.refresh_selected_project(false);
        let project = self.project_block(
            &question,
            args.no_context,
            recipe_meeting.is_some(),
            &imported,
        );
        let extra = match (project, args.context) {
            (Some(p), Some(e)) => Some(format!("{}\n\n{e}", p.trim_start())),
            (p, e) => p.map(|p| p.trim_start().to_owned()).or(e),
        };
        match self.begin_send(
            question,
            own,
            false,
            args.no_context,
            args.line,
            Some(epoch),
            app_request,
            agent,
            args.bound.as_ref().map(|(m, _)| m.as_str()),
            args.bound_resumed,
            extra,
            recipe_meeting,
            imported,
            image_only,
        )? {
            Some(turn) => Ok(json!({"turn": turn})),
            None => cancelled(),
        }
    }

    pub(super) fn research_tools_enabled(
        &self,
        g: &Inner,
        automatic: bool,
        no_context: bool,
    ) -> Option<Vec<(String, String)>> {
        (!automatic
            && !no_context
            && g.settings.research_tools
            && self.project_folder_name(g).is_some())
        .then(|| g.settings.research_allowed())
    }

    pub(super) fn append_research_tools(system: &mut String) {
        system.push_str("\n\nYou have read-only research tools. Look things up in the user's project folder with project_search and project_read first; use other tools only when the folder does not answer. Name the tool or file behind each fact you got from a tool.");
    }

    /// Start one chat turn. Returns its turn number.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn begin_send(
        self: &Arc<Self>,
        question: String,
        image: Option<CapturedImage>,
        automatic: bool,
        no_context: bool,
        line: Option<String>,
        epoch: Option<u64>,
        app_request: bool,
        agent: bool,
        meeting: Option<&str>,
        resumed: bool,
        extra: Option<String>,
        recipe: Option<(String, String)>,
        files: Vec<Attachment>,
        image_only: bool,
    ) -> Result<Option<u64>, String> {
        let mut guard = self.inner.lock();
        let g = &mut *guard;
        if epoch.is_some_and(|e| e != self.send_epoch.load(Ordering::Relaxed)) {
            return Ok(None);
        }
        // Text quoted from one meeting never goes out under another meeting's privacy.
        // Recipes may run on a restored meeting; catch-up stays live-only, since finishing a
        // meeting moves its id to `resume_meeting` without a new epoch.
        let current = if resumed {
            g.meeting_id.as_deref().or(g.resume_meeting.as_deref())
        } else {
            g.meeting_id.as_deref()
        };
        if meeting.is_some_and(|m| current != Some(m)) {
            return Err("The meeting changed; ask again.".into());
        }
        if automatic && g.recording.is_none() {
            return Err("Not recording.".into());
        }
        if g.dictation.is_some() {
            return Err("Finish dictation before sending your message.".into());
        }
        let quoted = line
            .as_deref()
            .map(|id| {
                let c = g.db.connection();
                let meeting: String = c
                    .query_row(
                        "SELECT meeting_id FROM meeting_lines WHERE id=?1",
                        [id],
                        |r| r.get(0),
                    )
                    .optional()
                    .map_err(|e| e.to_string())?
                    .ok_or_else(|| "That line no longer exists.".to_owned())?;
                let open = [
                    g.meeting_id.as_deref(),
                    g.finishing_meeting.as_deref(),
                    g.resume_meeting.as_deref(),
                ]
                .contains(&Some(meeting.as_str()));
                if !open
                    && candidates::for_meeting(c, &meeting)
                        .map_err(|e| e.to_string())?
                        .is_some()
                {
                    return Err("Open that interview to ask about its lines.".into());
                }
                meetings::line(c, id)
                    .map_err(|e| e.to_string())?
                    .ok_or_else(|| "That line no longer exists.".to_owned())
            })
            .transpose()?;
        let local = self.local_now(g);
        let mut chain = self.chain(&g.settings, automatic, local);
        if chain.is_empty() {
            return Err(no_model(local));
        }
        // Only the owner's own question takes the waiting screenshot or carries a new picture.
        let owner = !agent && !automatic;
        let shot = owner && (image.is_some() || g.pending_capture.is_some());
        if image_only && !shot {
            return Err("The screenshot is gone, so the question was not sent.".into());
        }
        let new_picture = shot || (owner && files.iter().any(|f| f.image.is_some()));
        let mut sources = g.sources.clone();
        for item in files {
            context::add(&mut sources, item)?;
        }
        // Pictures from earlier questions never refuse: they are left out instead.
        let mut leave_pictures = false;
        if !agent && (new_picture || sources.iter().any(|s| s.image.is_some())) {
            let chosen = if automatic {
                &g.settings.live_provider
            } else {
                &g.settings.chat_provider
            };
            match picture_chain(chain.clone(), chosen) {
                Some(readers) => chain = readers,
                None if new_picture => {
                    let name = chain[0].custom.as_ref().map_or_else(
                        || {
                            chain[0]
                                .chat_definition()
                                .map_or(chain[0].id.as_str(), |p| p.name)
                        },
                        |c| c.name.as_str(),
                    );
                    return Err(format!(
                        "{name} cannot read images. Choose another provider, or ask without a picture: remove the waiting screenshot or turn off \"use image on send\"."
                    ));
                }
                None => leave_pictures = true,
            }
        }
        let config = chain[0].clone();
        if !automatic {
            self.sync_profile(g);
        }
        self.interrupt(g);
        g.turn_from_agent = agent;
        g.turn_no_context = no_context;
        if g.conversation_response.is_none() {
            g.conversation_response = Some((
                g.settings.response_length,
                g.settings.response_language.clone(),
            ));
        }
        let mut history = g
            .chat
            .begin(Some(&g.db), &question)
            .map_err(|e| e.message())?;
        g.sources = sources;
        let image = if owner {
            image.or_else(|| g.pending_capture.take())
        } else {
            None
        };
        if let Some(image) = &image {
            self.emit_state(g);
            if let Some(meeting) = g
                .meeting_id
                .as_deref()
                .or(g.finishing_meeting.as_deref())
                .or(g.resume_meeting.as_deref())
            {
                use base64::Engine;
                match base64::engine::general_purpose::STANDARD.decode(&image.base64) {
                    Ok(bytes) => {
                        let taken_at = g.recording.as_ref().map_or(0.0, |recording| {
                            g.meeting_offset + recording.active().as_secs_f64()
                        });
                        if let Err(error) = screenshots::add(
                            g.db.connection(),
                            meeting,
                            taken_at,
                            &question,
                            image.mime,
                            &bytes,
                        ) {
                            tracing::warn!(%error, "could not store meeting screenshot");
                        }
                    }
                    Err(error) => tracing::warn!(%error, "could not decode meeting screenshot"),
                }
            }
        }
        if quoted.is_some()
            && let Some(last) = history.last_mut()
        {
            last.content = format!("The user is asking about line [1].\n\n{}", last.content);
        }
        if let Some(id) = g.chat.conversation_id() {
            let context = sessions::SavedContext {
                profile_id: g.active_profile_id.clone(),
                prompt_id: None,
                sources: g
                    .sources
                    .iter()
                    .filter(|s| s.image.is_none())
                    .cloned()
                    .collect(),
                response_length: g
                    .conversation_response
                    .as_ref()
                    .map_or("Auto", |(l, _)| l.label())
                    .into(),
                response_language: g
                    .conversation_response
                    .as_ref()
                    .map(|(_, language)| language.clone())
                    .unwrap_or_default(),
            };
            let meeting = g.meeting_id.as_deref().or(g.resume_meeting.as_deref());
            if let Err(error) = sessions::save(g.db.connection(), id, meeting, &context) {
                tracing::warn!(%error, "could not save restoration context");
            }
            // Prep chat: no meeting yet, so hang it off the candidate for deletion and hiding.
            if meeting.is_none()
                && let Some(candidate) = &g.candidate
            {
                let _ = candidates::link_conversation(g.db.connection(), candidate, id);
            }
        }
        let question_text = question.clone();
        g.last_question.clone_from(&question);
        g.suggestions.clear();
        g.conversation.push(Message::user(question));
        let mut images: Vec<String> = image.map(|i| vec![i.base64]).unwrap_or_default();
        if !agent && !leave_pictures {
            images.extend(g.sources.iter().filter_map(|s| s.image.clone()));
        }
        let (cite, notes, transcript) = if no_context && quoted.is_none() {
            (Vec::new(), String::new(), Self::plain_transcript(g))
        } else {
            let (mut cite, mut notes, transcript) = self.cite_window(g, quoted);
            if no_context {
                // A quoted line is sent; the generated notes are context.
                cite.retain(|(label, _)| !label.starts_with('N'));
                notes.clear();
            }
            (cite, notes, transcript)
        };
        let cite_max = cite
            .iter()
            .filter(|(label, _)| !label.starts_with('N'))
            .count();
        let cite_notes = cite
            .iter()
            .filter(|(label, _)| label.starts_with('N'))
            .count();
        g.cite = cite;
        g.answer_sources.clear();
        let text_sources: Vec<Attachment>;
        let prompt_sources = if leave_pictures {
            text_sources = g
                .sources
                .iter()
                .filter(|s| s.image.is_none())
                .cloned()
                .collect();
            &text_sources
        } else {
            &g.sources
        };
        let mut system = self.system_prompt_with_sources(
            g,
            no_context,
            automatic,
            &notes,
            &transcript,
            cite_max + cite_notes > 0,
            app_request,
            prompt_sources,
        );
        if let Some(extra) = extra {
            system = format!("{system}\n\n{extra}");
        }
        // Research tools (#180): only on a turn the user asked for, with a project folder.
        // Only the Claude Code CLI acts on them; every other provider ignores the field.
        let research = self.research_tools_enabled(g, automatic, no_context);
        if research.is_some() {
            Self::append_research_tools(&mut system);
        }
        let context = TurnContext {
            system: Some(system),
            images,
            research,
        };
        g.turn += 1;
        let turn = g.turn;
        g.draft_answer = None;
        g.recipe_turn = recipe.map(|(builtin, meeting)| (turn, builtin, meeting));
        g.effective = (config.id.clone(), config.model.clone());
        g.loading = loopback_ollama(&config);
        self.emit(
            "answer.started",
            json!({"turn": turn, "question": question_text, "automatic": automatic,
                   "provider": config.id, "model": config.model, "cite_max": cite_max, "cite_notes": cite_notes}),
        );
        let (cancel_tx, cancel_rx) = watch::channel(false);
        g.cancel = Some(cancel_tx);
        g.automatic_inflight = automatic;
        let guarded = Self::guarded(g);
        let said = Self::said_now(g);
        let origin = Self::chat_origin(g).expect("chat.begin stores a conversation");
        let me = self.clone();
        let cancel = Arc::new(cancel_rx);
        // The turn keeps its own chain: a later settings change must not clear Cloud while it runs.
        // Owned by the task: dropped only when it ends or its aborted future is dropped, so
        // Cloud never clears while this turn can still send.
        let remote = chat_leaves(&chain).then(|| RemoteTurn::new(&self.remote_turns));
        g.request = Some(tokio::spawn(async move {
            let remote = remote;
            let result = if guarded {
                // Interviewer answers are held back until the verdict guard has seen them.
                let text = guard::with_retry(&said, |extra| {
                    let mut context = context.clone();
                    context.system = context.system.map(|s| format!("{s}\n\n{extra}"));
                    let (me, chain, history, cancel) =
                        (me.clone(), chain.clone(), history.clone(), cancel.clone());
                    let origin = &origin;
                    async move {
                        me.run_chain(&chain, &history, &context, cancel, (turn, origin), true)
                            .await
                            .map_err(|e| e.to_string())
                    }
                })
                .await;
                text.map(|text| {
                    if me.inner.lock().turn == turn {
                        me.on_delta(turn, &text, true);
                    }
                })
            } else {
                me.run_chain(&chain, &history, &context, cancel, (turn, &origin), false)
                    .await
                    .map(|_| ())
                    .map_err(|e| e.to_string())
            };
            me.finish_turn(turn, result, automatic);
            if remote.is_some() {
                drop(remote);
                me.emit_state(&me.inner.lock());
            }
        }));
        Ok(Some(turn))
    }

    /// Stream one answer, moving down the chain past every provider that cannot even start. `quiet` holds the text back.
    pub(super) async fn run_chain(
        self: &Arc<Self>,
        chain: &[ProviderConfig],
        history: &[Message],
        context: &TurnContext,
        cancel: Arc<watch::Receiver<bool>>,
        (turn, origin): (u64, &ChatOrigin),
        quiet: bool,
    ) -> Result<String, engine::ChatError> {
        let last = Mutex::new(Instant::now());
        let streamed = AtomicBool::new(false);
        try_chain(chain, &streamed, |attempt, config| {
            let (last, streamed, cancel) = (&last, &streamed, cancel.clone());
            async move {
                let _remote = self
                    .authorize_chat(origin, config, None)
                    .map_err(engine::ChatError::Protocol)?;
                if attempt > 0 {
                    let mut g = self.inner.lock();
                    if g.turn == turn {
                        g.effective = (config.id.clone(), config.model.clone());
                        g.loading = loopback_ollama(config);
                    }
                }
                let client = engine::client_for(config);
                engine::stream_chat_bounded(&client, config, history, context, cancel, |delta| {
                    let checkpoint = last.lock().elapsed() >= Duration::from_millis(150);
                    if checkpoint {
                        *last.lock() = Instant::now();
                    }
                    streamed.store(true, Ordering::Relaxed);
                    let me = self.clone();
                    async move {
                        if !quiet {
                            me.on_delta(turn, &delta, checkpoint);
                        }
                    }
                })
                .await
            }
        })
        .await
    }

    pub(super) fn on_delta(&self, turn: u64, delta: &str, checkpoint: bool) {
        let mut guard = self.inner.lock();
        let g = &mut *guard;
        // An aborted task can already be waiting for the lock (#203).
        if g.turn != turn || !g.chat.is_streaming() {
            return;
        }
        g.chat.append_delta(delta);
        if checkpoint {
            g.chat.checkpoint(Some(&g.db));
        }
        self.emit(
            "answer.delta",
            json!({"turn": turn, "text": delta, "provider": g.effective.0, "model": g.effective.1}),
        );
    }

    pub(super) fn finish_turn(
        self: &Arc<Self>,
        turn: u64,
        result: Result<(), String>,
        automatic: bool,
    ) {
        let mut guard = self.inner.lock();
        let g = &mut *guard;
        if g.turn != turn || !g.chat.is_streaming() {
            return;
        }
        g.cancel = None;
        g.request = None;
        g.automatic_inflight = false;
        match result {
            Ok(()) => {
                g.chat.checkpoint(Some(&g.db));
                let reply_row = g.chat.reply_row().map(str::to_owned);
                g.chat.finish();
                let text = g.chat.answer().to_owned();
                g.answer_sources = cited_sources(&text, &g.cite);
                if !g.answer_sources.is_empty()
                    && let Some(row) = reply_row
                {
                    let saved = json!({"sources": g.answer_sources,
                        "cite_max": g.cite.iter().filter(|(label, _)| !label.starts_with('N')).count(),
                        "cite_notes": g.cite.iter().filter(|(label, _)| label.starts_with('N')).count()});
                    if let Err(err) = conversations::set_message_sources(
                        g.db.connection(),
                        &row,
                        &saved.to_string(),
                    ) {
                        tracing::warn!(%err, "failed to save assistant sources");
                    }
                }
                g.draft_answer = g
                    .recipe_turn
                    .as_ref()
                    .filter(|(t, builtin, _)| {
                        *t == turn && builtin == "follow_up_email" && !text.trim().is_empty()
                    })
                    .map(|(_, _, meeting)| DraftAnswer {
                        turn,
                        meeting: meeting.clone(),
                        body: strip_cites(
                            &text,
                            g.cite.iter().filter(|(l, _)| !l.starts_with('N')).count(),
                            g.cite.iter().filter(|(l, _)| l.starts_with('N')).count(),
                        ),
                    });
                let draftable = g.draft_answer.is_some();
                if !text.is_empty() {
                    g.conversation.push(Message::assistant(text));
                }
                self.emit(
                    "answer.sources",
                    json!({"turn": turn, "sources": g.answer_sources}),
                );
                self.emit(
                    "answer.done",
                    json!({"turn": turn, "provider": g.effective.0, "model": g.effective.1,
                           "recipe": draftable.then_some("follow_up_email"), "draftable": draftable}),
                );
                if !automatic {
                    drop(guard);
                    self.spawn_follow_ups();
                    self.spawn_conversation_title();
                }
            }
            Err(message) => {
                g.cite.clear();
                g.answer_sources.clear();
                g.draft_answer = None;
                let partial = !g.chat.answer().trim().is_empty();
                let text = g.chat.fail(Some(&g.db), &message);
                if !text.is_empty() {
                    g.conversation.push(Message::assistant(text));
                }
                self.emit(
                    "answer.error",
                    json!({"turn": turn, "message": if message == guard::WITHHELD { message } else if partial { format!("The answer is incomplete: {message}") } else { format!("Couldn't get an answer: {message}") }}),
                );
            }
        }
    }

    /// Generate suggestions after a completed answer, without delaying its display.
    pub(super) fn spawn_follow_ups(self: &Arc<Self>) {
        let mut guard = self.inner.lock();
        let g = &mut *guard;
        if !g.settings.smart_follow_ups
            || g.chat.is_streaming()
            || g.conversation.messages().is_empty()
        {
            return;
        }
        let Some(origin) = Self::chat_origin(g) else {
            return;
        };
        let chain = self.chain(&g.settings, false, self.local_now(g));
        let mut history: Vec<Message> = g
            .conversation
            .messages()
            .iter()
            .rev()
            .take(8)
            .cloned()
            .collect();
        history.reverse();
        for message in &mut history {
            message.content = message.content.chars().take(4000).collect();
            message.images.clear();
        }
        history.push(Message::user(format!(
            "{}\nReturn exactly three distinct, context-specific questions I could ask next, one per line. Keep each under 100 characters. No numbering, Markdown, commentary or em dashes. Do not repeat a question already answered.",
            g.settings.smart_follow_ups_prompt
        )));
        let context = TurnContext {
            system: Some({
                // What the question left out stays out here too.
                let no_context = g.turn_no_context;
                let notes = if no_context {
                    String::new()
                } else {
                    self.cite_window(g, None).1
                };
                self.system_prompt(
                    g,
                    no_context,
                    false,
                    &notes,
                    &Self::plain_transcript(g),
                    false,
                    true,
                )
            }),
            images: Vec::new(),
            research: None,
        };
        let me = self.clone();
        let turn = g.turn;
        let guarded = Self::guarded(g);
        let said = Self::said_now(g);
        g.follow_up_task = Some(tokio::spawn(async move {
            let Some(providers) = chain.split_first() else {
                return;
            };
            let authorize = |config: &ProviderConfig| me.authorize_chat(&origin, config, None);
            let result = tokio::time::timeout(
                Duration::from_secs(25),
                recap::attempt_chain(providers, &authorize, &history, &context),
            )
            .await;
            let generated = match result {
                Ok(Ok(result)) => {
                    me.emit_fallback("follow_ups", &result);
                    parse_follow_ups(&result.text)
                }
                _ => Vec::new(),
            };
            // An assessment is dropped rather than retried: suggestions are optional.
            let generated: Vec<String> = generated
                .into_iter()
                .filter(|t| !guarded || guard::assessment(t, &said).is_none())
                .collect();
            me.publish_follow_ups(turn, &generated);
            if chat_leaves(&chain) {
                me.emit_state(&me.inner.lock());
            }
        }));
    }

    pub(super) fn publish_follow_ups(&self, turn: u64, generated: &[String]) {
        for text in visible_follow_ups(generated) {
            let mut g = self.inner.lock();
            if g.turn != turn {
                return;
            }
            g.suggestions.push(text.clone());
            // Still under the lock, so a reset cannot come in between (#203).
            self.emit("suggestion", json!({"text": text, "turn": turn}));
        }
    }

    /// Name the current conversation once it has a real exchange in it.
    pub(super) fn spawn_conversation_title(self: &Arc<Self>) {
        let (chain, origin, body, guarded, said, remote) = {
            let mut g = self.inner.lock();
            let Some(origin) = Self::chat_origin(&g) else {
                return;
            };
            // One title per conversation: only the first finished answer names it.
            if g.named_conversations.contains(&origin.conversation) {
                return;
            }
            let mut body = String::new();
            for message in g.conversation.messages().iter().take(6) {
                body.push_str(if message.role == Role::User {
                    "You"
                } else {
                    "Assistant"
                });
                body.push_str(": ");
                body.extend(message.content.chars().take(800));
                body.push('\n');
            }
            let chain = self.chain(&g.settings, false, self.local_now(&g));
            let Some(config) = chain.first() else {
                return;
            };
            if body.trim().is_empty() {
                return;
            }
            g.named_conversations.push(origin.conversation.clone());
            // The body can quote the meeting (a catch-up question): Cloud stays on while it sends.
            let remote =
                (!local_notes_provider(config)).then(|| RemoteTurn::new(&self.remote_turns));
            (
                chain,
                origin,
                body,
                Self::guarded(&g),
                Self::said_now(&g),
                remote,
            )
        };
        let me = self.clone();
        tokio::spawn(async move {
            let remote = Mutex::new(remote);
            let authorize =
                |config: &ProviderConfig| me.authorize_chat(&origin, config, remote.lock().take());
            let title = titling::request_title(&chain, &authorize, &body).await;
            drop(remote);
            if chat_leaves(&chain) {
                me.emit_state(&me.inner.lock());
            }
            if let Some(mut result) = title {
                let title = neutral_title(std::mem::take(&mut result.text), guarded, &said);
                let g = me.inner.lock();
                let _ = conversations::rename(g.db.connection(), &origin.conversation, &title);
                me.emit_fallback("title", &result);
            }
        });
    }

    // ----- automatic answers --------------------------------------------

    pub(super) fn completed_turn(g: &mut Inner, channel: u8, text: Option<String>) {
        g.live_interim[usize::from(channel)].clear();
        if let Some(text) = text
            && channel == 1
        {
            let eligible = match g.settings.auto_response {
                // Team meetings give no automatic answers.
                _ if g.settings.meeting_mode == MeetingMode::TeamMeeting => false,
                // The interviewer gets probes after every meaningful candidate turn.
                _ if g.settings.meeting_mode == MeetingMode::Interviewer => {
                    meaningful_remark(&text)
                }
                AutoResponse::Off => false,
                AutoResponse::Questions => is_question(&text),
                AutoResponse::Pauses => meaningful_remark(&text),
            };
            if eligible {
                g.pending_question = Some(text);
                g.pending_created = Some(Instant::now());
            }
            if g.pending_question.is_some() {
                g.pending_since = Some(Instant::now());
            }
        }
        g.live_active[usize::from(channel)] = false;
    }

    fn automatic_speech_active(g: &Inner, now: Instant) -> bool {
        // A microphone VAD event can be background noise or loudspeaker echo.
        // Without fresh words it must not hold remote questions indefinitely.
        g.live_active[1]
            || !g.live_interim[1].is_empty()
            || ((g.live_active[0] || !g.live_interim[0].is_empty())
                && g.microphone_activity
                    .is_none_or(|at| now.saturating_duration_since(at) < Duration::from_secs(2)))
    }

    pub(super) fn answer_pending_question(self: &Arc<Self>) {
        let question = {
            let mut g = self.inner.lock();
            if g.pending_question.is_none() {
                return;
            }
            if g.recording.is_none()
                || (g.settings.auto_response == AutoResponse::Off
                    && g.settings.meeting_mode != MeetingMode::Interviewer)
            {
                g.pending_question = None;
                g.pending_created = None;
                g.pending_since = None;
                return;
            }
            if g.pending_created
                .is_some_and(|at| at.elapsed().as_secs() > 20)
            {
                g.pending_question = None;
                g.pending_created = None;
                g.pending_since = None;
                return;
            }
            if Self::automatic_speech_active(&g, Instant::now())
                || g.dictation.is_some()
                || g.pending_since
                    .is_none_or(|at| at.elapsed() < g.settings.response_pace.delay())
                || g.chat.is_streaming()
                || self.chain(&g.settings, true, self.local_now(&g)).is_empty()
            {
                return;
            }
            g.pending_question.take()
        };
        if let Some(question) = question
            && let Err(error) = {
                let project = self.project_block(&question, false, false, &[]);
                self.begin_send(
                    question,
                    None,
                    true,
                    false,
                    None,
                    None,
                    false,
                    false,
                    None,
                    false,
                    project.map(|p| p.trim_start().to_owned()),
                    None,
                    Vec::new(),
                    false,
                )
            }
        {
            self.error(error);
        }
    }
}

/// The chain for a question with a picture: only providers that read images. `None` when the
/// chosen provider is first and cannot, or none can: the user's choice is never replaced.
pub(super) fn picture_chain(
    mut chain: Vec<ProviderConfig>,
    chosen: &str,
) -> Option<Vec<ProviderConfig>> {
    let reads = |c: &ProviderConfig| c.chat_definition().is_some_and(|p| p.supports_images);
    if chain.first().is_some_and(|c| c.id == chosen && !reads(c)) {
        return None;
    }
    chain.retain(reads);
    (!chain.is_empty()).then_some(chain)
}
