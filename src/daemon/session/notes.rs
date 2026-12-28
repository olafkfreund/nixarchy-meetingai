//! Notes, bookmarks, recipes, transcripts and agent writes.

use super::*;

impl Daemon {
    pub(super) fn bookmark_now(&self) -> Result<Value, String> {
        let line = Self::last_line(&self.inner.lock(), "Nothing has been said yet")?;
        self.bookmark_set(protocol::BookmarkSet {
            line: line.clone(),
            on: true,
        })?;
        Ok(json!({"line": line}))
    }

    /// The notes text for the shell's Copy summary, rechecking privacy at click time.
    pub(super) fn notes_summary(&self, meeting: &str) -> Result<Value, String> {
        // One guard for the decision and the read: `candidate.local_only` takes the same lock to switch,
        // so it lands either before (refused) or after the text is read, never in between.
        let g = self.inner.lock();
        if self.meeting_privacy(&g, meeting) != Some(false) {
            return Err("local_only: this meeting's notes stay on this machine.".into());
        }
        let notes = self.notes_get_in(&g, meeting)?;
        Ok(json!({"text": notes["text"]}))
    }

    pub(super) fn notes_get(&self, meeting: &str) -> Result<Value, String> {
        self.notes_get_in(&self.inner.lock(), meeting)
    }

    /// `notes.get` for agents and MCP: the privacy check and the read under one guard, refusing
    /// when privacy cannot be decided (as `notes_summary`).
    pub(super) fn notes_get_gated(&self, meeting: &str) -> Result<Value, String> {
        let g = self.inner.lock();
        if self.meeting_privacy(&g, meeting) != Some(false) {
            return Err("This interview is local-only".into());
        }
        self.notes_get_in(&g, meeting)
    }

    pub(super) fn notes_get_in(&self, g: &Inner, meeting: &str) -> Result<Value, String> {
        let c = g.db.connection();
        let capture_interrupted = meetings::get(c, meeting)
            .map_err(|e| e.to_string())?
            .is_some_and(|record| record.capture_interrupted);
        let chunks = meetings::chunks(c, meeting).map_err(|e| e.to_string())?;
        let mut timeline = Vec::new();
        for chunk in &chunks {
            let line: Option<String> = c.query_row(
                "SELECT id FROM meeting_lines WHERE meeting_id=?1 AND start_time>=?2 ORDER BY start_time,rowid LIMIT 1",
                rusqlite::params![meeting, chunk.t0], |r| r.get(0),
            ).optional().map_err(|e| e.to_string())?;
            timeline
                .push(json!({"t0": chunk.t0, "t1": chunk.t1, "body": chunk.body, "line": line}));
        }
        if timeline.is_empty() {
            let first: Option<String> = c.query_row(
                "SELECT id FROM meeting_lines WHERE meeting_id=?1 ORDER BY start_time,rowid LIMIT 1",
                [meeting], |r| r.get(0),
            ).optional().map_err(|e| e.to_string())?;
            if let Some(line) = first {
                let t1: f64 = c
                    .query_row(
                        "SELECT max(end_time) FROM meeting_lines WHERE meeting_id=?1",
                        [meeting],
                        |r| r.get(0),
                    )
                    .map_err(|e| e.to_string())?;
                timeline.push(json!({"t0": 0.0, "t1": t1, "body": "", "line": line}));
            }
        }
        let recap = meetings::recap(c, meeting).map_err(|e| e.to_string())?;
        let saved = recap.as_ref().filter(|r| r.has_content());
        let unknown_coverage = saved.is_some_and(|r| r.read_at.is_none());
        let (text, written_at) = match saved {
            Some(r) => (r.content.clone(), r.read_at.clone()),
            // No recap yet: show the rolling notes written so far.
            None => {
                let written_at = chunks.last().map(|chunk| {
                    chunk
                        .read_at
                        .clone()
                        .unwrap_or_else(|| chunk.created_at.clone())
                });
                let text = chunks
                    .iter()
                    .map(|chunk| chunk.body.as_str())
                    .collect::<Vec<_>>()
                    .join("\n\n");
                (text, written_at)
            }
        };
        let changed_at = meetings::changed_at(c, meeting).map_err(|e| e.to_string())?;
        let typed = typed_notes::list(c, meeting).map_err(|e| e.to_string())?;
        // A recap can still include an older chunk that predates a line edit.
        let stale = unknown_coverage
            || matches!((changed_at, &written_at), (Some(r), Some(w)) if &r >= w)
            // Rolling chunks never read typed notes: only a final recap covers them. A meeting with
            // no lines cannot be recapped, so it is never offered Generate for its notes alone.
            || (saved.is_none()
                && !typed.is_empty()
                && c.query_row(
                    "SELECT EXISTS(SELECT 1 FROM meeting_lines WHERE meeting_id=?1)",
                    [meeting],
                    |r| r.get::<_, bool>(0),
                )
                .map_err(|e| e.to_string())?)
            || meetings::edited_after_chunk(c, meeting).map_err(|e| e.to_string())?;
        Ok(
            json!({"text": text, "stale": stale, "chunks": timeline, "typed": typed,
            "capture_interrupted": capture_interrupted,
            "processing": g.artifacts.contains_key(meeting),
            "discardable": Self::discard_allowed(g, meeting),
            "status": recap.as_ref().map(|r| r.status.as_str()),
            "edited": recap.as_ref().is_some_and(|r| r.edited_at.is_some()),
            "can_restore_generated": recap.as_ref().is_some_and(|r| r.edited_at.is_some() && r.generated.is_some()),
            "can_undo": recap.as_ref().is_some_and(|r| r.replaced_edit.is_some()),
            "audio": self.audio_info(g, meeting),
            "split": meetings::is_split(c, meeting),
            "error": recap.as_ref().filter(|r| r.status == "failed").map(|r| r.error.as_str())}),
        )
    }

    /// The Library's view of a meeting's kept audio (#131): whether it is kept, covers the whole
    /// meeting, when it expires (Unix seconds; null while the meeting has no end), and whether
    /// it is being transcribed again.
    pub(super) fn audio_info(&self, g: &Inner, meeting: &str) -> Value {
        let Some(store) = self.audio.as_ref().filter(|s| s.has(meeting)) else {
            return json!({"kept": false});
        };
        let hours = i64::from(g.settings.audio_keep_hours.clamp(1, 168));
        let expires_at = meetings::ended_unix(g.db.connection(), meeting)
            .ok()
            .flatten()
            .flatten()
            .map(|end| end + hours * 3600);
        // The engine "Transcribe again" would use, and whether the audio stays on this computer.
        let id = resolve_speech(&g.settings).id;
        let engine = SttProvider::by_id(&id).map_or(id.clone(), |p| p.name.to_owned());
        let local = self
            .speech_config(&g.settings, false)
            .is_some_and(|c| stays_local(&c));
        json!({"kept": true, "complete": self.audio_covers(g, store, meeting), "expires_at": expires_at,
            "retranscribing": g.retranscribing.contains(meeting),
            "engine": engine, "engine_local": local})
    }

    pub(super) fn bookmark_set(&self, args: protocol::BookmarkSet) -> Result<Value, String> {
        let g = self.inner.lock();
        if !meetings::set_bookmark(g.db.connection(), &args.line, args.on)
            .map_err(|e| e.to_string())?
        {
            return Err("That line no longer exists.".into());
        }
        self.emit(
            "transcript.bookmarked",
            json!({"id": args.line, "on": args.on}),
        );
        Ok(json!({}))
    }

    pub(super) fn bookmarks_list(&self, meeting: &str) -> Result<Value, String> {
        let g = self.inner.lock();
        let c = g.db.connection();
        let names = meetings::speaker_names(c, meeting).map_err(|e| e.to_string())?;
        let rows = meetings::bookmarks(c, meeting)
            .map_err(|e| e.to_string())?
            .into_iter()
            .map(|line| {
                let (who, speaker, speaker_key) = Self::who(&names, &line.who, line.speaker);
                json!({"line": line.id, "who": who, "speaker": speaker, "speaker_key": speaker_key,
                    "text": line.text, "t0": line.start_time})
            })
            .collect::<Vec<_>>();
        Ok(json!(rows))
    }

    pub(super) fn typed_note_add(&self, args: protocol::TypedNoteAdd) -> Result<Value, String> {
        let g = self.inner.lock();
        let c = g.db.connection();
        let (meeting, t) = match args.meeting {
            Some(m) => {
                meetings::get(c, &m)
                    .map_err(|e| e.to_string())?
                    .ok_or("That meeting no longer exists.")?;
                (m, None)
            }
            None => {
                let m = g.meeting_id.clone().ok_or(
                    "No meeting yet: start recording, or add the note to a meeting in the Library",
                )?;
                // While recording: the newest line's time (as `last_line`), 0 before anything is said.
                let t = if Self::recording_live(&g) {
                    let newest: Option<f64> = c
                        .query_row(
                            "SELECT start_time FROM meeting_lines WHERE meeting_id=?1 ORDER BY start_time DESC, rowid DESC LIMIT 1",
                            [&m],
                            |r| r.get(0),
                        )
                        .optional()
                        .map_err(|e| e.to_string())?;
                    Some(newest.unwrap_or(0.0))
                } else {
                    None
                };
                (m, t)
            }
        };
        let id = typed_notes::add(c, &meeting, t, &args.text).map_err(|e| e.to_string())?;
        self.emit("notes.typed.changed", json!({"meeting": meeting}));
        Ok(json!({"id": id, "t": t}))
    }

    pub(super) fn typed_note_edit(&self, args: protocol::TypedNoteEdit) -> Result<Value, String> {
        let g = self.inner.lock();
        let meeting =
            typed_notes::edit(g.db.connection(), args.id, &args.text).map_err(|e| e.to_string())?;
        self.emit("notes.typed.changed", json!({"meeting": meeting}));
        Ok(json!({}))
    }

    pub(super) fn typed_note_delete(&self, args: protocol::TypedNoteId) -> Result<Value, String> {
        let g = self.inner.lock();
        let meeting = typed_notes::delete(g.db.connection(), args.id).map_err(|e| e.to_string())?;
        self.emit("notes.typed.changed", json!({"meeting": meeting}));
        Ok(json!({}))
    }

    pub(super) fn recipes_list(&self) -> Result<Value, String> {
        let g = self.inner.lock();
        Ok(json!(
            recipes::list(g.db.connection()).map_err(|e| e.to_string())?
        ))
    }

    /// Save, delete or reset, then tell the shell.
    pub(super) fn recipes_change(
        &self,
        change: impl FnOnce(&rusqlite::Connection) -> crate::db::Result<Value>,
    ) -> Result<Value, String> {
        let g = self.inner.lock();
        let value = change(g.db.connection()).map_err(|e| e.to_string())?;
        self.emit("recipes.changed", json!({}));
        Ok(value)
    }

    /// Ask a recipe's prompt about the session's meeting (recording, else restored), with its
    /// record in that turn's context only.
    pub(super) async fn recipes_run(
        self: &Arc<Self>,
        args: protocol::RecipeRun,
    ) -> Result<Value, String> {
        let (prompt, context, bound, builtin) = {
            let g = self.inner.lock();
            let meeting = g
                .meeting_id
                .clone()
                .or_else(|| g.resume_meeting.clone())
                .ok_or("No meeting: start recording or open a meeting from the Library")?;
            // The Library restored a meeting first; another client may have switched it since.
            if args.meeting.as_ref().is_some_and(|m| *m != meeting) {
                return Err("The meeting changed; ask again.".into());
            }
            let epoch = self.send_epoch.load(Ordering::Relaxed);
            let c = g.db.connection();
            let recipe = recipes::get(c, args.id)
                .map_err(|e| e.to_string())?
                .ok_or("That recipe no longer exists.")?;
            let notes = self.notes_get_in(&g, &meeting)?;
            let open = items::list(c, items::Scope::Meeting(&meeting), Some("open"))
                .map_err(|e| e.to_string())?;
            let typed = typed_notes::list(c, &meeting).map_err(|e| e.to_string())?;
            (
                recipe.prompt,
                recipe_context(
                    notes["text"].as_str().unwrap_or_default(),
                    &open,
                    &typed,
                    false,
                ),
                (meeting, epoch),
                recipe.builtin,
            )
        };
        self.chat_send(
            protocol::ChatSend {
                text: prompt,
                bound: Some(bound),
                bound_resumed: true,
                context,
                recipe: builtin,
                ..Default::default()
            },
            false,
        )
        .await
    }

    pub(super) fn transcript_edit(&self, args: protocol::TranscriptEdit) -> Result<Value, String> {
        let text = args.text.trim();
        if text.is_empty() {
            return Err("A line cannot be empty.".into());
        }
        if text.chars().count() > 32_000 {
            return Err("A line cannot exceed 32,000 characters.".into());
        }
        let mut g = self.inner.lock();
        let meeting: String =
            g.db.connection()
                .query_row(
                    "SELECT meeting_id FROM meeting_lines WHERE id=?1",
                    [&args.id],
                    |r| r.get(0),
                )
                .optional()
                .map_err(|e| e.to_string())?
                .ok_or("That line no longer exists.")?;
        // With a notes job the new lines are stored, so a correction is kept again (#212).
        if g.retranscribing.contains(&meeting) && !g.artifacts.contains_key(&meeting) {
            return Err(RETRANSCRIBING.into());
        }
        let edited = meetings::edit_line(g.db.connection(), &args.id, text)
            .map_err(|e| e.to_string())?
            .ok_or("That line no longer exists.")?;
        if let Some(entry) = g
            .transcript
            .iter_mut()
            .find(|entry| entry.id.as_deref() == Some(&args.id))
        {
            entry.text.clone_from(&edited.text);
        }
        Self::refresh_restored_source(&mut g, &edited.meeting_id);
        self.emit(
            "transcript.edited",
            json!({"id": args.id, "text": edited.text, "edited": true, "heard": edited.heard}),
        );
        Ok(json!({}))
    }

    pub(super) fn speakers_rename(&self, raw: Value, origin: &str) -> Result<Value, String> {
        let agent = matches!(origin, "agent" | "mcp");
        let mut guard = self.inner.lock();
        let g = &mut *guard;
        // An agent's gates come before any validation, so a refusal never hides behind it.
        if agent {
            if !g.settings.mcp_allow_write {
                return Err(AGENT_WRITES_OFF.into());
            }
            // An agent names its meeting, never whatever happens to be open.
            let meeting = raw["meeting"]
                .as_str()
                .filter(|m| !m.is_empty())
                .ok_or("Give the meeting.")?;
            self.agent_write_gate(
                g,
                meeting,
                &raw,
                &["meeting", "key", "name"],
                &[raw["name"].as_str()],
            )?;
        }
        let args: protocol::SpeakersRename = parse(raw)?;
        let key = args.key.trim();
        if key != "them" && key.parse::<u32>().map(|n| n.to_string()) != Ok(key.to_owned()) {
            return Err("Invalid speaker key.".into());
        }
        let name: String = args.name.trim().chars().take(60).collect();
        let current = g
            .meeting_id
            .clone()
            .or_else(|| g.finishing_meeting.clone())
            .or_else(|| g.resume_meeting.clone());
        let meeting = args
            .meeting
            .filter(|m| !m.is_empty())
            .or_else(|| current.clone())
            .ok_or("No active meeting.")?;
        meetings::name_speaker(g.db.connection(), &meeting, key, &name)
            .map_err(|e| e.to_string())?;
        if current.as_deref() == Some(meeting.as_str()) {
            if name.is_empty() {
                g.speaker_names.remove(key);
            } else {
                g.speaker_names.insert(key.to_owned(), name.clone());
            }
            Self::refresh_restored_source(g, &meeting);
        }
        drop(guard);
        if agent {
            tracing::info!(
                event = "agent_write",
                cmd = "speakers.rename",
                origin,
                meeting
            );
        }
        self.emit(
            "speakers.renamed",
            json!({"meeting": meeting, "key": key, "name": name}),
        );
        Ok(json!({"meeting": meeting, "key": key, "name": name}))
    }

    /// What an agent's write must pass, under the caller's lock with the write itself (#133):
    /// the meeting exists and is shareable, the request has only `allowed` keys, and in an
    /// interview no text it writes assesses the candidate, unless the candidate said it there.
    fn agent_write_gate(
        &self,
        g: &Inner,
        meeting: &str,
        raw: &Value,
        allowed: &[&str],
        texts: &[Option<&str>],
    ) -> Result<(), String> {
        let c = g.db.connection();
        if meetings::get(c, meeting)
            .map_err(|e| e.to_string())?
            .is_none()
        {
            return Err("No such meeting.".into());
        }
        let hidden = candidates::local_only_ids(c).map_err(|e| e.to_string())?;
        if !self.askable(g, &hidden, meeting) {
            return Err("This meeting is local-only".into());
        }
        if let Some(key) = raw
            .as_object()
            .and_then(|m| m.keys().find(|k| !allowed.contains(&k.as_str())))
        {
            return Err(format!("Agents cannot set {key}."));
        }
        // For every meeting: an ended recording may still be stored in the mode it began in (#226).
        let interview =
            Self::guarded(g) || candidates::is_interview(c, meeting).map_err(|e| e.to_string())?;
        if interview {
            let said = candidates::said(c, meeting);
            if texts
                .iter()
                .flatten()
                .any(|t| guard::assessment(t, &said).is_some())
            {
                return Err(guard::WITHHELD.into());
            }
        }
        Ok(())
    }

    /// `items.update` and `items.create`, for the owner and for agents (#133). An agent's
    /// checks and the write happen under one lock, so the switch or the meeting's privacy
    /// cannot change in between.
    pub(super) fn item_write(&self, cmd: &str, raw: Value, origin: &str) -> Result<Value, String> {
        let agent = matches!(origin, "agent" | "mcp");
        let limits = |text: Option<&str>, owner: Option<&str>, due: Option<&str>| {
            if text.is_some_and(|t| t.trim().is_empty() || t.chars().count() > 500) {
                return Err("The text must be 1 to 500 characters.".to_owned());
            }
            if [owner, due]
                .into_iter()
                .flatten()
                .any(|v| v.chars().count() > 120)
            {
                return Err("The owner and due date must be at most 120 characters.".to_owned());
            }
            Ok(())
        };
        let item = {
            let g = self.inner.lock();
            if agent && !g.settings.mcp_allow_write {
                return Err(AGENT_WRITES_OFF.into());
            }
            let c = g.db.connection();
            // An agent's gates read the raw request first, so a refusal never hides behind a
            // value error.
            let given = |k: &str| raw[k].as_str();
            let gate = |meeting: &str, keys: &[&str]| {
                self.agent_write_gate(
                    &g,
                    meeting,
                    &raw,
                    keys,
                    &[given("text"), given("owner"), given("due"), given("filed")],
                )
            };
            if cmd == "items.update" {
                if agent {
                    let id = given("id").ok_or("No such item.")?;
                    let meeting = items::get(c, id)
                        .map_err(|e| e.to_string())?
                        .ok_or("No such item.")?
                        .meeting_id;
                    gate(&meeting, &["id", "status", "owner", "due", "text", "filed"])?;
                }
                let a: protocol::ItemsUpdate = parse(raw.clone())?;
                let p = &a.patch;
                if !p.filed.as_deref().is_none_or(items::filed_link_ok) {
                    return Err(FILED_LINK.into());
                }
                if agent {
                    if p.status
                        .as_deref()
                        .is_some_and(|s| s != "open" && s != "done")
                    {
                        return Err("The status must be open or done.".into());
                    }
                    limits(p.text.as_deref(), p.owner.as_deref(), p.due.as_deref())?;
                }
                if !items::update(c, &a.id, p).map_err(|e| e.to_string())? {
                    return Err("No such item.".into());
                }
                items::get(c, &a.id)
                    .map_err(|e| e.to_string())?
                    .ok_or("No such item.")?
            } else {
                if agent {
                    let meeting = given("meeting").ok_or("Give the meeting.")?;
                    gate(meeting, &["meeting", "kind", "text", "owner", "due"])?;
                }
                let a: protocol::ItemsCreate = parse(raw.clone())?;
                if !agent
                    && meetings::get(c, &a.meeting)
                        .map_err(|e| e.to_string())?
                        .is_none()
                {
                    return Err("No such meeting.".into());
                }
                if !matches!(a.kind.as_str(), "action" | "decision" | "question") {
                    return Err("The kind must be action, decision or question.".into());
                }
                limits(Some(&a.text), a.owner.as_deref(), a.due.as_deref())?;
                let series = items::meeting_series(c, &a.meeting).map_err(|e| e.to_string())?;
                let id = items::insert(
                    c,
                    &items::NewItem {
                        meeting_id: &a.meeting,
                        series_id: series.as_deref(),
                        kind: &a.kind,
                        text: a.text.trim(),
                        owner: a.owner.as_deref().filter(|s| !s.is_empty()),
                        due: a.due.as_deref().filter(|s| !s.is_empty()),
                        is_final: true,
                        ..Default::default()
                    },
                )
                .map_err(|e| e.to_string())?;
                items::get(c, &id)
                    .map_err(|e| e.to_string())?
                    .ok_or("No such item.")?
            }
        };
        if agent {
            tracing::info!(
                event = "agent_write",
                cmd,
                origin,
                meeting = item.meeting_id,
                item = item.id
            );
        }
        self.emit("items.updated", json!({"meeting": item.meeting_id}));
        Ok(json!(item))
    }

    /// Stored lines of a meeting (default: the current session), paged by rowid, or the window
    /// around one line (`around`, a line id).
    pub(super) fn transcript_get(&self, args: protocol::TranscriptGet) -> Result<Value, String> {
        let g = self.inner.lock();
        let c = g.db.connection();
        let mut meeting = args.meeting;
        let mut target = None;
        if let Some(id) = &args.around {
            let (m, rowid): (String, i64) = c
                .query_row(
                    "SELECT meeting_id, rowid FROM meeting_lines WHERE id = ?1",
                    [id],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()
                .map_err(|e| e.to_string())?
                .ok_or("That line no longer exists.")?;
            if meeting.as_ref().is_some_and(|given| *given != m) {
                return Err("That line belongs to another meeting.".into());
            }
            meeting = Some(m);
            target = Some(rowid);
        }
        let meeting = meeting
            .or_else(|| g.meeting_id.clone())
            .or_else(|| g.finishing_meeting.clone())
            .or_else(|| g.resume_meeting.clone());
        let Some(meeting) = meeting else {
            return Ok(json!({"meeting": null, "lines": []}));
        };
        let limit = args.limit.unwrap_or(200).clamp(1, 500);
        let names = meetings::speaker_names(c, &meeting).map_err(|e| e.to_string())?;
        let bookmarked = meetings::bookmarked_ids(c, &meeting).map_err(|e| e.to_string())?;
        let select = "SELECT rowid, who, speaker, text, start_time, end_time, id, heard, edited_at IS NOT NULL FROM meeting_lines
                 WHERE meeting_id = ?1";
        let read = |r: &rusqlite::Row| {
            let who: String = r.get(1)?;
            let speaker: Option<i64> = r.get(2)?;
            let (who, name, key) = Self::who(&names, &who, speaker);
            let id: String = r.get(6)?;
            let mut row = json!({"line": r.get::<_, i64>(0)?, "id": id, "who": who,
                      "speaker": name, "speaker_key": key, "text": r.get::<_, String>(3)?,
                      "t0": r.get::<_, f64>(4)?, "t1": r.get::<_, f64>(5)?,
                      "edited": r.get::<_, bool>(8)?, "bookmarked": bookmarked.contains(&id)});
            if let Some(heard) = r.get::<_, Option<String>>(7)? {
                row["heard"] = json!(heard);
            }
            Ok(row)
        };
        let query = |sql: String, cursor: i64, n: usize| -> Result<Vec<Value>, String> {
            c.prepare(&sql)
                .and_then(|mut s| {
                    s.query_map(rusqlite::params![meeting, cursor, n as i64], read)
                        .and_then(Iterator::collect::<Result<Vec<_>, _>>)
                })
                .map_err(|e| e.to_string())
        };
        let lines = match target {
            Some(rowid) => {
                let half = (limit / 2).max(1);
                let mut lines = query(
                    format!("{select} AND rowid <= ?2 ORDER BY rowid DESC LIMIT ?3"),
                    rowid,
                    half,
                )?;
                lines.reverse();
                lines.extend(query(
                    format!("{select} AND rowid > ?2 ORDER BY rowid ASC LIMIT ?3"),
                    rowid,
                    half,
                )?);
                lines
            }
            None => query(
                format!("{select} AND rowid > ?2 ORDER BY rowid ASC LIMIT ?3"),
                args.after_line.unwrap_or(0),
                limit,
            )?,
        };
        let mut reply = json!({"meeting": meeting, "lines": lines});
        // They come after the last page.
        if target.is_none() && (reply["lines"].as_array().map_or(0, Vec::len) as i64) < limit as i64
        {
            reply["unsaved"] = g
                .unsaved
                .of(&meeting)
                .map(|line| Self::unsaved_row(&names, line))
                .collect();
        }
        Ok(reply)
    }

    /// Lines matching `query` across meetings, newest meeting first.
    pub(super) fn transcript_search(
        &self,
        args: protocol::TranscriptSearch,
        for_agent: bool,
    ) -> Result<Value, String> {
        let query = args.query.trim();
        if query.chars().count() < 2 {
            return Err("query needs at least 2 characters".into());
        }
        let limit = args.limit.unwrap_or(20).clamp(1, 50);
        let g = self.inner.lock();
        let c = g.db.connection();
        let hidden = if for_agent {
            candidates::local_only_ids(c).map_err(|e| e.to_string())?
        } else {
            Default::default()
        };
        if args.meeting.as_ref().is_some_and(|m| hidden.contains(m)) {
            return Err("This interview is local-only".into());
        }
        let hits = meetings::search_lines(c, query, args.meeting.as_deref(), limit, for_agent)
            .map_err(|e| e.to_string())?;
        let mut names: BTreeMap<String, BTreeMap<String, String>> = BTreeMap::new();
        let mut rows = Vec::with_capacity(hits.len());
        for h in hits.into_iter().filter(|h| !hidden.contains(&h.meeting)) {
            if !names.contains_key(&h.meeting) {
                let n = meetings::speaker_names(c, &h.meeting).map_err(|e| e.to_string())?;
                names.insert(h.meeting.clone(), n);
            }
            let (who, speaker, key) = Self::who(&names[&h.meeting], &h.who, h.speaker);
            rows.push(
                json!({"meeting": h.meeting, "title": h.title, "started_at": h.started_at,
                "id": h.id, "who": who, "speaker": speaker, "speaker_key": key,
                "text": h.text, "t0": h.start_time}),
            );
        }
        Ok(Value::Array(rows))
    }

    /// What the overlay shows now. `loading` while a loopback ollama has sent nothing yet, `writing` while an answer streams, `ready` when
    /// one is waiting, else `listening` while recording, else `idle`.
    pub(super) fn now_get(&self) -> Value {
        let g = self.inner.lock();
        let status = if g.chat.is_streaming() && g.loading && g.chat.answer().is_empty() {
            "loading"
        } else if g.chat.is_streaming() {
            "writing"
        } else if !g.chat.answer().is_empty() {
            "ready"
        } else if g.recording.is_some() {
            "listening"
        } else {
            "idle"
        };
        json!({"status": status, "question": g.last_question, "answer": g.chat.answer(),
               "provider": g.effective.0, "model": g.effective.1, "suggestions": g.suggestions,
               "turn": g.turn,
               "recipe": g.draft_answer.as_ref().filter(|d| d.turn == g.turn).map(|_| "follow_up_email"),
               "draftable": g.draft_answer.as_ref().is_some_and(|d| d.turn == g.turn),
               "cite_max": g.cite.iter().filter(|(label, _)| !label.starts_with('N')).count(),
               "cite_notes": g.cite.iter().filter(|(label, _)| label.starts_with('N')).count(),
               "sources": g.answer_sources})
    }
}
