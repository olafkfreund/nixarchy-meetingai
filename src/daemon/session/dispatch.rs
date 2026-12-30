//! Commands from clients.

use super::*;

impl Daemon {
    // ----- dispatch -----------------------------------------------------

    /// Run one command. `origin` is `Some("mcp")` for requests from the MCP server.
    pub async fn handle(
        self: &Arc<Self>,
        cmd: &str,
        args: Value,
        origin: Option<&str>,
    ) -> Result<Value, String> {
        // The only recipe path that writes outside the machine: the owner's CLI and shell only (#154).
        if cmd == "gmail.draft" && !matches!(origin, None | Some("shell")) {
            return Err("not allowed for agents".into());
        }
        if !matches!(origin, Some("mcp" | "agent")) {
            return self
                // Only known origins reach the logs; anything else is a client we don't name.
                .dispatch(
                    cmd,
                    args,
                    false,
                    match origin {
                        None => "cli",
                        Some("shell") => "shell",
                        Some(_) => "other",
                    },
                )
                .await;
        }
        if cmd.starts_with("voice.") || cmd == "meetings.export" {
            return Err("not allowed for agents".into());
        }
        // `ctl --agent`: the skill's read-only commands and nothing else.
        if matches!(
            cmd,
            "providers.add" | "providers.update" | "providers.remove" | "providers.test"
        ) {
            return Err("not allowed for agents".into());
        }
        if origin == Some("agent")
            && !matches!(
                cmd,
                "session.list"
                    | "meetings.search"
                    | "project.search"
                    | "project.read"
                    | "notes.get"
                    | "bookmarks.list"
                    | "items.list"
                    | "series.list"
                    | "last_time.get"
                    | "transcript.get"
                    | "transcript.search"
                    | "now.get"
                    | "state.get"
                    | "presets.list"
                    | "items.update"
                    | "items.create"
                    | "speakers.rename"
            )
        {
            return Err("not allowed for agents".into());
        }
        // This narrows MCP permissions; other local processes can omit `origin`.
        if origin == Some("mcp")
            && (!matches!(
                cmd,
                "chat.send"
                    | "items.list"
                    | "notes.get"
                    | "bookmarks.list"
                    | "notes.regenerate"
                    | "now.get"
                    | "record.start"
                    | "record.stop"
                    | "series.list"
                    | "session.list"
                    | "session.new"
                    | "session.restore"
                    | "settings.get"
                    | "settings.set"
                    | "state.get"
                    | "transcript.get"
                    | "transcript.search"
                    | "project.search"
                    | "project.read"
                    | "items.update"
                    | "items.create"
                    | "speakers.rename"
            ) || (cmd == "settings.set"
                && !crate::mcp::MCP_SETTINGS.contains(&args["key"].as_str().unwrap_or_default()))
                || (cmd == "chat.send"
                    && (args.get("attachments").is_some()
                        || args.get("screenshot").is_some()
                        || args["line"].as_str().is_some())))
        {
            return Err("not allowed for agents".into());
        }
        // The mode alone may be what holds back scores and asks for consent (#218).
        if origin == Some("mcp")
            && cmd == "settings.set"
            && args["key"] == "meeting_mode"
            && args["value"] != "interviewer"
            && self.inner.lock().settings.meeting_mode == MeetingMode::Interviewer
        {
            return Err("Only the user can switch Interviewer mode off.".into());
        }
        tracing::info!(origin, cmd);
        // Agents cannot give the candidate's consent, and cannot read a local-only interview.
        let mut args = args;
        if cmd == "record.start"
            && let Some(map) = args.as_object_mut()
        {
            map.remove("consent");
        }
        if cmd == "session.list" {
            return self.session_list(Some(parse(args)?));
        }
        if cmd == "transcript.search" {
            return self.transcript_search(parse(args)?, true);
        }
        if matches!(
            cmd,
            "transcript.get"
                | "notes.get"
                | "now.get"
                | "chat.send"
                | "items.list"
                | "bookmarks.list"
        ) {
            let g = self.inner.lock();
            let around_meeting = if cmd == "transcript.get" {
                args["around"]
                    .as_str()
                    .map(|id| {
                        g.db.connection()
                            .query_row(
                                "SELECT meeting_id FROM meeting_lines WHERE id=?1",
                                [id],
                                |r| r.get::<_, String>(0),
                            )
                            .optional()
                            .map_err(|e| e.to_string())?
                            .ok_or_else(|| "That line no longer exists.".to_owned())
                    })
                    .transpose()?
            } else {
                None
            };
            let requested_meeting =
                around_meeting.or_else(|| args["meeting"].as_str().map(str::to_owned));
            // `items.list` never means the open session; `hide_interviews` filters a series.
            let use_current = requested_meeting.is_none() && cmd != "items.list";
            let meeting = if use_current {
                g.meeting_id
                    .clone()
                    .or_else(|| g.finishing_meeting.clone())
                    .or_else(|| g.resume_meeting.clone())
            } else {
                requested_meeting
            };
            let local = meeting.as_ref().is_some_and(|m| {
                candidates::for_meeting(g.db.connection(), m)
                    .ok()
                    .flatten()
                    .is_some_and(|c| c.local_only)
            }) || ((cmd == "now.get" || use_current) && self.local_now(&g));
            if local {
                return Err("This interview is local-only".into());
            }
        }
        if cmd == "record.start" && !self.inner.lock().settings.mcp_allow_record {
            return Err("Recording by agents is disabled (setting mcp_allow_record)".into());
        }
        // Nobody is watching to confirm a retained area; a live meeting's choice stays.
        if cmd == "record.start" && origin.is_some() && self.inner.lock().recording.is_none() {
            self.auto_stop();
        }
        let notice = match cmd {
            "record.start" => Some("An agent started recording".to_owned()),
            "record.stop" => Some("An agent stopped recording".to_owned()),
            "chat.send" => {
                let text = args["text"].as_str().unwrap_or_default();
                Some(format!(
                    "An agent asked: {}",
                    text.chars().take(80).collect::<String>()
                ))
            }
            _ => None,
        };
        let mut result = self
            .dispatch(cmd, args, origin == Some("mcp"), origin.unwrap_or("cli"))
            .await;
        if let Ok(value) = &mut result
            && let Err(error) = self.hide_interviews(cmd, value)
        {
            result = Err(error);
        }
        if let (Ok(_), Some(text)) = (&result, notice) {
            self.emit("notice", json!({"text": text}));
        }
        result
    }

    /// Strip what a local-only interview leaves in replies to agents. An error when the
    /// local-only meetings cannot be read and the reply may hold one.
    fn hide_interviews(&self, cmd: &str, value: &mut Value) -> Result<(), String> {
        let g = self.inner.lock();
        let local = self.local_now(&g);
        if cmd == "state.get" {
            value["call_window"]["class"] = "".into();
            if local {
                value["calendar_title"] = Value::Null;
                value["meeting"] = Value::Null;
                value["candidate"] = Value::Null;
                value["consent"] = Value::Null;
                value["meeting_language"] = Value::Null;
                value["meeting_language_label"] = Value::Null;
            }
        }
        if !matches!(cmd, "items.list" | "last_time.get") {
            return Ok(());
        }
        let hidden = candidates::local_only_ids(g.db.connection()).map_err(|e| e.to_string())?;
        let is_hidden =
            |v: &Value, key: &str| v[key].as_str().is_some_and(|id| hidden.contains(id));
        match cmd {
            "items.list" => {
                // The open interview may have lost its link to the candidate.
                let open = Self::context_meeting(&g).filter(|_| local);
                if let Some(list) = value.as_array_mut() {
                    list.retain(|i| {
                        !is_hidden(i, "meeting_id") && open.is_none_or(|m| i["meeting_id"] != m)
                    });
                }
            }
            "last_time.get" => {
                if is_hidden(value, "meeting") {
                    for key in ["meeting", "title", "started_at"] {
                        value[key] = Value::Null;
                    }
                    value["recap"] = "".into();
                }
                if let Some(list) = value["items"].as_array_mut() {
                    list.retain(|i| !is_hidden(i, "meeting_id"));
                }
            }
            _ => {}
        }
        Ok(())
    }

    async fn dispatch(
        self: &Arc<Self>,
        cmd: &str,
        args: Value,
        agent: bool,
        origin: &str,
    ) -> Result<Value, String> {
        match cmd {
            "state.get" => Ok(self.state_value(&self.inner.lock())),
            "meeting.language.set" => {
                self.meeting_language_set(parse::<protocol::MeetingLanguageSet>(args)?.language)
            }
            "calendar.check" => Ok(json!({"works": self.calendar_works().await})),
            "calendar.refresh" => {
                self.calendar_refresh(false).await;
                Ok(json!({}))
            }
            "quit" => {
                self.quit();
                Ok(json!({}))
            }
            "session.new" => {
                let a = parse::<protocol::SessionNew>(args)?;
                let series = a.series;
                let mut g = self.inner.lock();
                Self::require_idle(&g)?;
                let keep_language = if g.meeting_id.is_none() && g.resume_meeting.is_none() {
                    g.meeting_language.clone()
                } else {
                    None
                };
                if agent && self.local_now(&g) {
                    return Err("This interview is local-only".into());
                }
                if let Some(id) = &series {
                    Self::known_series(&g, id)?;
                }
                if let Some(id) = &a.candidate {
                    let c = candidates::get(g.db.connection(), id).map_err(|e| e.to_string())?;
                    let c = c.ok_or("No such candidate.")?;
                    // Agents cannot open a session for a local-only candidate either.
                    if agent && c.local_only {
                        return Err("This interview is local-only".into());
                    }
                    if c.meeting_id.is_some() {
                        return Err("This candidate already has an interview.".into());
                    }
                }
                self.reset_session_keeping_capture(&mut g, agent);
                g.meeting_language = keep_language;
                g.series = series;
                self.set_candidate(&mut g, a.candidate);
                self.emit("session.reset", json!({}));
                self.emit_state(&g);
                Ok(json!({}))
            }
            "series.suggest" => {
                let meeting = parse::<protocol::MeetingArg>(args)?.meeting;
                self.load_series_starts(&meeting, true, false)
                    .await
                    .map_err(|e| e.to_string())?;
                self.series_suggest(&meeting).map_err(|e| e.to_string())
            }
            "series.accept" => {
                let a = parse::<protocol::SeriesAccept>(args)?;
                self.load_series_starts(&a.meeting, a.backfill, true)
                    .await
                    .map_err(|e| e.to_string())?;
                self.move_series(&a.meeting, a.series.as_deref(), Some(&a))
                    .map_err(|e| e.to_string())
            }
            "meetings.set_series" => {
                let a = parse::<protocol::SetSeries>(args)?;
                self.move_series(&a.meeting, a.series.as_deref(), None)
                    .map_err(|e| e.to_string())
            }
            "series.list" => {
                let g = self.inner.lock();
                json_of(items::series_list(g.db.connection()))
            }
            "series.create" => {
                let name = parse::<protocol::NameArg>(args)?.name;
                if name.trim().is_empty() {
                    return Err("Give the series a name.".into());
                }
                let g = self.inner.lock();
                let c = g.db.connection();
                let id = items::series_create(c, &name).map_err(|e| e.to_string())?;
                json_of(items::series_get(c, &id))
            }
            "items.list" => {
                let a = parse::<protocol::ItemsList>(args)?;
                let scope = match (&a.meeting, &a.series) {
                    (Some(m), _) => items::Scope::Meeting(m),
                    (None, Some(s)) => items::Scope::Series(s),
                    _ => return Err("Give a meeting or a series.".into()),
                };
                let g = self.inner.lock();
                json_of(items::list(g.db.connection(), scope, a.status.as_deref()))
            }
            "items.update" | "items.create" => self.item_write(cmd, args, origin),
            "items.delete" => {
                let id = parse::<protocol::IdArg>(args)?.id;
                let item = {
                    let g = self.inner.lock();
                    let c = g.db.connection();
                    let item = items::get(c, &id).map_err(|e| e.to_string())?;
                    items::delete(c, &id).map_err(|e| e.to_string())?;
                    item.ok_or("No such item.")?
                };
                self.emit("items.updated", json!({"meeting": item.meeting_id}));
                Ok(json!({}))
            }
            "last_time.get" => self.last_time(&parse::<protocol::SeriesArg>(args)?.series),
            "brief.get" => self.brief_get(&parse::<protocol::BriefGet>(args)?.key),
            "session.restore" => {
                let r = self.session_restore(&parse::<protocol::IdArg>(args)?.id, agent);
                if agent {
                    self.emit_state(&self.inner.lock());
                }
                r
            }
            "session.list" => self.session_list(None),
            "meetings.search" => self.meetings_search(parse(args)?),
            "meetings.speaker_stats" => {
                self.meetings_speaker_stats(&parse::<protocol::MeetingArg>(args)?.meeting)
            }
            "project.search" | "project.read" => self.project_tool(cmd, args).await,
            "meetings.ask" => self.meetings_ask(parse(args)?).await,
            "session.delete.preview" | "candidates.delete.preview" => {
                self.delete_preview(
                    parse::<protocol::IdArg>(args)?.id,
                    cmd == "candidates.delete.preview",
                )
                .await
            }
            "session.discard" => {
                let a: protocol::DiscardArg = parse(args)?;
                match (a.exports.as_deref(), a.token) {
                    (None, _) => self.session_discard(&a.id, false),
                    (Some("keep"), _) => self.session_discard(&a.id, true),
                    (Some("delete"), Some(token)) => {
                        self.delete_with_export(a.id, token, false, true).await
                    }
                    _ => Err(
                        "session.discard exports must be \"keep\", or \"delete\" with a token"
                            .into(),
                    ),
                }
            }
            "session.delete" | "candidates.delete" => {
                let a: protocol::DeleteArg = parse(args)?;
                let candidate = cmd == "candidates.delete";
                match a.token {
                    Some(token) => self.delete_with_export(a.id, token, candidate, false).await,
                    None if candidate => self.candidate_delete(&a.id),
                    None => self.session_delete(&a.id),
                }
            }
            "record.start" => {
                let a = parse::<protocol::RecordStart>(args)?;
                let reason = if a.reason.as_deref() == Some("call") {
                    "call"
                } else {
                    "user"
                };
                let started = self
                    .record_start(a.consent, a.title, a.new, agent, origin, reason)
                    .await;
                if started.is_ok() {
                    self.refresh_selected_project(true);
                }
                started
            }
            "candidate.create" => {
                let name = parse::<protocol::NameArg>(args)?.name;
                json_of(candidates::create(self.inner.lock().db.connection(), &name))
            }
            "candidates.list" => json_of(candidates::list(self.inner.lock().db.connection())),
            "candidate.get" => self.candidate_get(&parse::<protocol::IdArg>(args)?.id),
            "candidate.attach" => self.candidate_attach(parse(args)?).await,
            "candidate.local_only" => {
                let a: protocol::LocalOnly = parse(args)?;
                let mut g = self.inner.lock();
                if a.on && g.recording.is_some() && g.candidate.as_deref() == Some(a.id.as_str()) {
                    return Err("Stop recording first: earlier audio may already have gone to the configured speech provider.".into());
                }
                let c = g.db.connection();
                if !candidates::set_local_only(c, &a.id, a.on).map_err(|e| e.to_string())? {
                    return Err("No such candidate.".into());
                }
                self.elig_gen.fetch_add(1, Ordering::AcqRel);
                let row = candidates::get(c, &a.id).map_err(|e| e.to_string())?;
                if a.on
                    && let Some(meeting) = row.as_ref().and_then(|r| r.meeting_id.clone())
                {
                    self.drop_audio(&mut g, &meeting);
                    let meeting = meeting.as_str();
                    if let Some(NotesArtifact {
                        local: known @ Some(_),
                        ..
                    }) = g.artifacts.get_mut(meeting)
                    {
                        *known = Some(true);
                    }
                    if let Some(known @ Some(_)) = g.rolling.get_mut(meeting) {
                        *known = Some(true);
                    }
                }
                let current = g.candidate.clone();
                self.set_candidate(&mut g, current);
                if a.on && self.local_now(&g) {
                    self.emit_state(&g);
                }
                json_of(Ok(row))
            }
            "questions.generate" => {
                self.questions_generate(&parse::<protocol::CandidateArg>(args)?.candidate)
                    .await
            }
            "questions.add" | "questions.update" | "questions.reorder" | "questions.delete" => {
                self.questions(cmd, args)
            }
            "record.keep" => {
                self.record_keep(args["gen"].as_u64().ok_or("record.keep needs gen")?, origin)
            }
            "record.keep_together" => self.record_keep_together(
                args["gen"]
                    .as_u64()
                    .ok_or("record.keep_together needs gen")?,
            ),
            "record.stop" => {
                let reason = args
                    .get("reason")
                    .map(|v| v.as_str().ok_or("record.stop reason must be a string"))
                    .transpose()?
                    .unwrap_or("user");
                // The reason is logged: only known values, never text a client chose.
                let reason = match reason {
                    "user" | "notification" | "inactivity_chip" => reason,
                    _ => "other",
                };
                if origin == "cli" && reason == "user" {
                    self.record_stop()
                } else {
                    self.record_stop_with(reason, origin)
                }
            }
            "autoshots.start" => self.auto_start().await,
            "autoshots.stop" => Ok(self.auto_stop()),
            "screenshots.list" => {
                let a: protocol::ScreenshotsList = parse(args)?;
                let g = self.inner.lock();
                let shots = screenshots::metadata(g.db.connection(), &a.meeting)
                    .map_err(|e| e.to_string())?;
                Ok(Value::Array(
                    shots
                        .into_iter()
                        .map(|s| {
                            json!({
                                "id": s.id, "time": s.taken_at, "mime": s.mime,
                                "automatic": s.automatic,
                            })
                        })
                        .collect(),
                ))
            }
            "screenshots.get" => {
                use base64::Engine;
                let a: protocol::ScreenshotDelete = parse(args)?;
                let shot = {
                    let g = self.inner.lock();
                    screenshots::get(g.db.connection(), a.id)
                        .map_err(|e| e.to_string())?
                        .ok_or("Screenshot not found.")?
                };
                Ok(json!({"id": shot.id, "mime": shot.mime,
                    "data": base64::engine::general_purpose::STANDARD.encode(shot.data)}))
            }
            "screenshots.delete" => {
                let a: protocol::ScreenshotDelete = parse(args)?;
                self.delete_screenshot(a.id).await
            }
            "record.tap" => self.record_tap(&args),
            "record.pause" => {
                self.record_pause(parse::<protocol::RecordPause>(args)?.on)
                    .await
            }
            "record.toggle_mic" | "record.toggle_system" => {
                let mut g = self.inner.lock();
                let flag = if cmd == "record.toggle_mic" {
                    &mut g.mic
                } else {
                    &mut g.system
                };
                *flag = !*flag;
                self.emit_state(&g);
                Ok(self.state_value(&g))
            }
            "chat.send" => self.chat_send(parse(args)?, agent).await,
            "chat.catch_up" => {
                self.catch_up(parse::<protocol::CatchUp>(args)?.minutes)
                    .await
            }
            "chat.ask_recent" => self.ask_recent().await,
            "bookmark.now" => self.bookmark_now(),
            "chat.cancel" => {
                let tasks = {
                    let mut g = self.inner.lock();
                    self.send_epoch.fetch_add(1, Ordering::Relaxed);
                    self.picker_changed.notify_waiters();
                    let tasks = [g.request.take(), g.follow_up_task.take()];
                    self.interrupt(&mut g);
                    tasks
                };
                // Cloud may clear only once the aborted tasks (and their remote guards) are gone.
                for task in tasks.into_iter().flatten() {
                    task.abort();
                    let _ = task.await;
                }
                self.emit_state(&self.inner.lock());
                Ok(json!({}))
            }
            "voice.enroll" => self.voice_enroll().await,
            "voice.status" => self.voice_status(),
            "voice.delete" => {
                let g = self.inner.lock();
                voice::delete(g.db.connection()).map_err(|e| e.to_string())?;
                Ok(json!({}))
            }
            "dictate.start" => self.dictate_start(),
            "dictate.stop" => self.dictate_stop().await,
            "screenshot.capture" => {
                let region = parse::<protocol::RegionArg>(args)?.region;
                let (tx, done) = tokio::sync::watch::channel(None);
                let open = {
                    let mut g = self.inner.lock();
                    if Self::paused(&g) {
                        return Err("Recording is paused".into());
                    }
                    let pause_gen = g.pause_gen;
                    match &mut g.picking {
                        // One picker at a time: this request shares what is picked in the open one.
                        // Not a whole screen for a region, though: that one is replaced.
                        Some(p) if p.region || !region => {
                            (p.wanted, p.pause_gen) = (true, pause_gen);
                            Some(p.done.clone())
                        }
                        picking => {
                            *picking = Some(Picking {
                                wanted: true,
                                region,
                                pause_gen,
                                done: done.clone(),
                            });
                            None
                        }
                    }
                };
                if let Some(mut open) = open {
                    let kept = match open.wait_for(Option::is_some).await {
                        Ok(kept) => kept.clone().unwrap_or(Ok(false)),
                        Err(_) => Ok(false),
                    };
                    return Ok(json!({"capture": kept?}));
                }
                let guard = PickerGuard(self.clone(), done.clone());
                #[cfg(test)]
                let hook = self.picker.lock().clone();
                #[cfg(test)]
                let image = match hook {
                    Some(hook) => hook().await,
                    None => grab_screen(region).await,
                };
                #[cfg(not(test))]
                let image = grab_screen(region).await;
                let kept = {
                    let mut g = self.inner.lock();
                    let pause_gen = g.pause_gen;
                    let picking = g.picking.as_ref();
                    match (image, picking.filter(|p| p.done.same_channel(&done))) {
                        (Err(error), _) => Err(error),
                        (Ok(_), Some(p)) if p.wanted && p.pause_gen != pause_gen => {
                            Err("Recording is paused".into())
                        }
                        (Ok(image), Some(p)) if p.wanted => {
                            g.pending_capture = Some(image);
                            self.emit_state(&g);
                            Ok(true)
                        }
                        _ => Ok(false),
                    }
                };
                drop(guard);
                let _ = tx.send(Some(kept.clone()));
                Ok(json!({"capture": kept?}))
            }
            "capture.clear" => {
                let mut g = self.inner.lock();
                self.drop_capture(&mut g);
                self.emit_state(&g);
                Ok(json!({}))
            }
            "attachment.preview" => {
                let path = parse::<protocol::PathArg>(args)?.path;
                let item = tokio::task::spawn_blocking(move || context::import(Path::new(&path)))
                    .await
                    .map_err(|e| e.to_string())??;
                let text = if item.image.is_some() {
                    "[image]".into()
                } else {
                    item.text
                };
                Ok(json!({"text": text}))
            }
            "gmail.draft" => {
                self.gmail_draft(parse::<protocol::GmailDraft>(args)?.turn)
                    .await
            }
            "settings.get" => Ok(Value::Object(self.settings_reply(&self.inner.lock())?)),
            "settings.set" => {
                let args: protocol::SettingSet = parse(args)?;
                let rearm = matches!(args.key.as_str(), "calendar_enabled" | "brief_minutes");
                let gmail_on = args.key == "gmail_drafts" && args.value == json!(true);
                let set = self.settings_set(args);
                if set.is_ok() && gmail_on {
                    let me = self.clone();
                    tokio::spawn(async move { me.gmail_probe().await });
                }
                if set.is_ok() && rearm {
                    // A new lead time re-arms the pending brief; the calendar turned off drops it.
                    let pending = self.inner.lock().brief.clone();
                    self.set_brief(pending);
                }
                set
            }
            "settings.search" => self.settings_search(&parse::<protocol::QueryArg>(args)?.query),
            "profiles.list" | "profiles.save" | "profiles.delete" | "profiles.select"
            | "profiles.rename" | "profiles.detach" | "profiles.folder" => {
                let name = args.get("name").and_then(Value::as_str).map(str::to_owned);
                let mut out = self.profiles(cmd, args)?;
                match cmd {
                    "profiles.folder" | "profiles.select" => {
                        let id = name.and_then(|n| {
                            profiles::list(self.inner.lock().db.connection())
                                .ok()?
                                .into_iter()
                                .find(|p| p.name == n.trim())
                                .map(|p| p.id)
                        });
                        if let Some(id) = id {
                            self.refresh_project(&id, true);
                        }
                    }
                    "profiles.delete" => {
                        self.clean_projects();
                    }
                    "profiles.list" => self.project_states(&mut out),
                    _ => {}
                }
                Ok(out)
            }
            "profiles.attach" => self.profiles_attach(args).await,
            "profiles.watch_rules" | "profiles.set_watch_rules" => self.profiles(cmd, args),
            "prompts.reset" => self.prompts_reset(parse(args)?),
            "prompts.preview" => self.prompts_preview(parse(args)?).await,
            "prompts.get" | "prompts.set" => {
                let mut args: protocol::PromptArg = parse(args)?;
                if cmd == "prompts.get" {
                    args.text = None;
                } else if args.text.is_none() {
                    return Err("text is required".into());
                }
                self.prompts(args)
            }
            "presets.list" => Ok(self.presets_list()),
            "providers.add" => self.providers_add(parse(args)?),
            "providers.update" => self.providers_update(parse(args)?),
            "providers.remove" => self.providers_remove(&parse::<protocol::IdArg>(args)?.id),
            "providers.test" => self.providers_test(parse(args)?).await,
            "providers.list" => Ok(self.providers_list()),
            "providers.status" => Ok(self.providers_status().await),
            // The shell service asks once, so the notice reaches it and not the first socket.
            "notice.take" => Ok(json!({"text": self.startup_notice.lock().take()})),
            "models.list" => {
                self.models_list(&parse::<protocol::ProviderArg>(args)?.provider)
                    .await
            }
            "transcript.get" => self.transcript_get(parse(args)?),
            "transcript.edit" => self.transcript_edit(parse(args)?),
            "bookmark.set" => self.bookmark_set(parse(args)?),
            "bookmarks.list" => self.bookmarks_list(&parse::<protocol::MeetingArg>(args)?.meeting),
            "transcript.search" => self.transcript_search(parse(args)?, false),
            "speakers.rename" => self.speakers_rename(args, origin),
            "now.get" => Ok(self.now_get()),
            "notes.get" if origin == "agent" || origin == "mcp" => {
                self.notes_get_gated(&parse::<protocol::MeetingArg>(args)?.meeting)
            }
            "notes.get" => self.notes_get(&parse::<protocol::MeetingArg>(args)?.meeting),
            "notes.typed.add" => self.typed_note_add(parse(args)?),
            "recipes.list" => self.recipes_list(),
            "recipes.save" => {
                let a = parse::<protocol::RecipeSave>(args)?;
                self.recipes_change(|c| {
                    Ok(json!({"id": recipes::save(c, a.id, &a.name, &a.prompt)?}))
                })
            }
            "recipes.delete" => {
                let id = parse::<protocol::RecipeId>(args)?.id;
                self.recipes_change(|c| recipes::delete(c, id).map(|()| json!({})))
            }
            "recipes.reset" => self.recipes_change(|c| recipes::reset(c).map(|()| json!({}))),
            "recipes.run" => self.recipes_run(parse(args)?).await,
            "notes.typed.edit" => self.typed_note_edit(parse(args)?),
            "notes.typed.delete" => self.typed_note_delete(parse(args)?),
            "notes.summary" => self.notes_summary(&parse::<protocol::MeetingArg>(args)?.meeting),
            "notes.edit" => {
                let a = parse::<protocol::NotesEdit>(args)?;
                let text = a.text.trim();
                if text.is_empty() || text.chars().count() > 60_000 {
                    return Err("Notes must be 1 to 60,000 characters.".into());
                }
                self.notes_change(
                    &a.meeting,
                    |c| meetings::edit_recap(c, &a.meeting, text),
                    "Notes can be edited once the meeting's notes are ready.",
                )
            }
            "audio.delete" => {
                let a = parse::<protocol::AudioDelete>(args)?;
                let mut g = self.inner.lock();
                if g.retranscribing.contains(&a.meeting) {
                    return Err(RETRANSCRIBING.into());
                }
                let live = g
                    .audio_writer
                    .as_ref()
                    .is_some_and(|w| w.meeting() == a.meeting);
                self.drop_audio(&mut g, &a.meeting);
                if live {
                    self.emit_state(&g);
                }
                Ok(json!({}))
            }
            "meetings.retranscribe" => self.retranscribe(parse(args)?),
            "notes.restore" => {
                let a = parse::<protocol::NotesRestore>(args)?;
                let to = match a.to.as_str() {
                    "generated" => meetings::RestoreTo::Generated,
                    "edit" => meetings::RestoreTo::Edit,
                    _ => return Err("Restore to \"generated\" or \"edit\".".into()),
                };
                self.notes_change(
                    &a.meeting,
                    |c| meetings::restore_recap(c, &a.meeting, to),
                    "There is nothing to restore.",
                )
            }
            "notes.regenerate" => {
                let a = parse::<protocol::NotesRegenerate>(args)?;
                let meeting = a.meeting;
                let (job, language) = {
                    let mut g = self.inner.lock();
                    if agent
                        && candidates::for_meeting(g.db.connection(), &meeting)
                            .map_err(|e| e.to_string())?
                            .is_some_and(|c| c.local_only)
                    {
                        return Err("This interview is local-only".into());
                    }
                    // Edited notes are replaced only when the owner confirmed it; agents never can
                    // (#151). After the local-only refusal, so it reveals nothing about a private meeting.
                    let edited = meetings::recap(g.db.connection(), &meeting)
                        .map_err(|e| e.to_string())?
                        .is_some_and(|r| r.edited_at.is_some());
                    if edited && (agent || !a.replace_edits) {
                        return Err("edited_notes: The notes were edited".into());
                    }
                    if g.deleting_meeting.as_deref() == Some(meeting.as_str()) {
                        return Err("This meeting is being deleted.".into());
                    }
                    if g.retranscribing.contains(&meeting) {
                        return Err(RETRANSCRIBING.into());
                    }
                    if g.recording.is_some()
                        && (g.meeting_id.as_deref() == Some(&meeting)
                            || g.resume_meeting.as_deref() == Some(&meeting))
                    {
                        return Err("That meeting is still recording.".into());
                    }
                    let job = self
                        .register_notes(&mut g, &meeting, NotesJobKind::Regenerate)
                        .ok_or("The meeting's notes are still processing. Try again shortly.")?;
                    let language = g.settings.response_language.clone();
                    if g.resume_meeting.as_deref() == Some(&meeting) {
                        self.emit_state(&g);
                    }
                    (job, language)
                };
                let me = self.clone();
                tokio::spawn(async move {
                    me.write_meeting_artifacts(job, false, false, &language)
                        .await;
                });
                Ok(json!({}))
            }
            "meetings.export" => {
                let meeting = parse::<protocol::MeetingArg>(args)?.meeting;
                let busy = {
                    let g = self.inner.lock();
                    match g.artifacts.get(&meeting) {
                        // Retry retains the last committed recap throughout provider work.
                        Some(job) => job.kind != NotesJobKind::Regenerate,
                        None => {
                            g.rolling.contains_key(&meeting)
                                || g.finishing_meeting.as_deref() == Some(meeting.as_str())
                        }
                    }
                };
                if busy {
                    return Err("The notes are being written; try again in a moment.".into());
                }
                let path = self.export_meeting(&meeting).await?;
                Ok(json!({"path": path}))
            }
            other => Err(format!("unknown command '{other}'")),
        }
    }
}
