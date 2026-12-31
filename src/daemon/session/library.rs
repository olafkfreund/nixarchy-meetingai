//! Sessions, series, briefs, search and deletion.

use super::*;

/// The snapshot of a reopened meeting among the chat's sources.
pub(super) fn is_snapshot(source: &Attachment) -> bool {
    source.id.starts_with("restored-meeting:")
}

impl Daemon {
    // ----- sessions -----------------------------------------------------

    /// Leave the chat. The new turn number keeps late follow-ups of the old one out (#203).
    /// Call `interrupt` first: its `answer.done` carries the old number.
    pub(super) fn reset_chat(g: &mut Inner) {
        g.chat.reset();
        g.conversation.clear();
        g.turn += 1;
    }

    pub(super) fn reset_session(&self, g: &mut Inner) {
        self.send_epoch.fetch_add(1, Ordering::Relaxed);
        g.draft_answer = None;
        g.recipe_turn = None;
        self.interrupt(g);
        g.cite.clear();
        g.answer_sources.clear();
        Self::reset_chat(g);
        g.transcript.clear();
        g.speaker_names.clear();
        g.sources.clear();
        self.drop_capture(g);
        self.autoshots_epoch.fetch_add(1, Ordering::AcqRel);
        g.autoshots = None;
        g.resume_meeting = None;
        g.meeting_offset = 0.0;
        g.speaker_offset = 0;
        g.last_elapsed = 0.0;
        g.speech_away = false;
        g.conversation_response = None;
        g.meeting_language = None;
        g.live_turns = LiveTurns::default();
        g.live_interim = Default::default();
        g.last_question.clear();
        g.suggestions.clear();
        g.shown_earlier.clear();
        g.last_earlier = None;
        g.candidate = None;
        g.series = None;
        g.consent = false;
        self.local_only.store(false, Ordering::Relaxed);
    }

    /// Drop the waiting screenshot, and the one still being picked.
    pub(super) fn drop_capture(&self, g: &mut Inner) {
        g.pending_capture = None;
        if let Some(picking) = &mut g.picking {
            picking.wanted = false;
        }
        self.picker_changed.notify_waiters();
    }

    /// Wait until `done`, checked again whenever the picker or `send_epoch` changes.
    pub(super) async fn picker_wait(&self, done: impl Fn(&Inner) -> bool) {
        loop {
            let mut changed = std::pin::pin!(self.picker_changed.notified());
            changed.as_mut().enable();
            if done(&self.inner.lock()) {
                return;
            }
            changed.await;
        }
    }

    /// An agent's reset keeps the owner's waiting screenshot, or the one still being picked: it
    /// exists nowhere else.
    pub(super) fn reset_session_keeping_capture(&self, g: &mut Inner, agent: bool) {
        g.draft_answer = None;
        g.recipe_turn = None;
        let kept = agent.then(|| (g.pending_capture.take(), g.picking.take()));
        self.reset_session(g);
        if let Some((capture, picking)) = kept {
            (g.pending_capture, g.picking) = (capture, picking);
        }
    }

    pub(super) fn known_series(g: &Inner, id: &str) -> Result<(), String> {
        match items::series_get(g.db.connection(), id) {
            Ok(Some(_)) => Ok(()),
            Ok(None) => Err("Unknown series.".into()),
            Err(e) => Err(e.to_string()),
        }
    }

    pub(super) async fn load_series_starts(
        &self,
        meeting: &str,
        earlier: bool,
        writing: bool,
    ) -> db::Result<()> {
        {
            let g = self.inner.lock();
            if writing && g.recording.is_some() {
                return Err(db::DbError::Storage("Recording in progress."));
            }
            let c = g.db.connection();
            if !g.settings.calendar_enabled
                || g.series_starts.is_some()
                || !meetings::eligible_for_series(c, meeting)?
                || items::meeting_series(c, meeting)?.is_some()
            {
                return Ok(());
            }
            if meetings::recurrence(c, meeting)?.is_some_and(|r| !r.is_empty()) {
                if !earlier {
                    return Ok(());
                }
                let row =
                    meetings::get(c, meeting)?.ok_or(db::DbError::Storage("No such meeting."))?;
                if !earlier_candidates(c, &row.started_at)?
                    .iter()
                    .any(|(_, _, r)| r.as_deref().unwrap_or_default().is_empty())
                {
                    return Ok(());
                }
            }
        }
        let _gate = self.calendar_gate.lock().await;
        {
            let g = self.inner.lock();
            if g.series_starts.is_some() || !g.settings.calendar_enabled {
                return Ok(());
            }
        }
        let now = now_ms();
        // A failed lookup is not cached, so the next request tries again.
        if let Some(out) =
            calendar::fetch_range(&self.gog_program, now - 90 * 86_400_000, now).await
        {
            // Output that does not parse is not cached either.
            if let Some(starts) = calendar::starts(&out) {
                self.inner.lock().series_starts = Some(Arc::new(starts));
            }
        }
        Ok(())
    }

    pub(super) fn series_suggest(&self, meeting: &str) -> db::Result<Value> {
        let g = self.inner.lock();
        let c = g.db.connection();
        let row = meetings::get(c, meeting)?.ok_or(db::DbError::Storage("No such meeting."))?;
        let series = items::meeting_series(c, meeting)?
            .map(|id| items::series_get(c, &id))
            .transpose()?
            .flatten();
        let mut response = json!({"series":series.map(series_summary),"suggestion":null});
        if response["series"].is_null()
            && meetings::eligible_for_series(c, meeting)?
            && let Some(r) = recurrence_for(&g, meetings::recurrence(c, meeting)?, &row.started_at)
        {
            let earlier = earlier_candidates(c, &row.started_at)?
                .into_iter()
                .filter(|(_, t, stored)| recurrence_for(&g, stored.clone(), t).as_ref() == Some(&r))
                .count();
            response["suggestion"] = json!({"existing":items::series_by_recurrence(c,&r)?.map(series_summary),
                "name":series_name(c,&row.title)?, "earlier":earlier});
        }
        Ok(response)
    }

    pub(super) fn move_series(
        &self,
        meeting: &str,
        series: Option<&str>,
        accept: Option<&protocol::SeriesAccept>,
    ) -> db::Result<Value> {
        let mut g = self.inner.lock();
        if g.recording.is_some() {
            return Err(db::DbError::Storage("Recording in progress."));
        }
        let tx = g.db.connection().unchecked_transaction()?;
        if !meetings::eligible_for_series(&tx, meeting)? {
            return Err(db::DbError::Storage("Meeting is ineligible."));
        }
        let busy = |m: &str| -> db::Result<bool> {
            Ok(g.finishing_meeting.as_deref() == Some(m)
                || g.rolling.contains_key(m)
                || meetings::recap(&tx, m)?.is_some_and(|r| r.status == "pending"))
        };
        if busy(meeting)? {
            return Err(db::DbError::Storage("Meeting is busy."));
        }
        let stopped =
            |m: &str| [g.meeting_id.as_deref(), g.resume_meeting.as_deref()].contains(&Some(m));
        let mut reload = stopped(meeting).then_some(meeting.to_owned());
        let mut added = 1;
        let destination = if let Some(a) = accept {
            if items::meeting_series(&tx, meeting)?.is_some() {
                return Err(db::DbError::Storage("Meeting already has a series."));
            }
            let row =
                meetings::get(&tx, meeting)?.ok_or(db::DbError::Storage("No such meeting."))?;
            let stored = meetings::recurrence(&tx, meeting)?;
            let recurrence = recurrence_for(&g, stored.clone(), &row.started_at)
                .ok_or(db::DbError::Storage("No recurrence for this meeting."))?;
            let id = if let Some(id) = series {
                if items::series_recurrence(&tx, id)?.as_ref() != Some(&recurrence) {
                    return Err(db::DbError::Storage("Series recurrence does not match."));
                }
                id.to_owned()
            } else if let Some(existing) = items::series_by_recurrence(&tx, &recurrence)? {
                existing.id
            } else {
                let name = match &a.name {
                    Some(n) => n.trim().to_owned(),
                    None => series_name(&tx, &row.title)?,
                };
                if name.is_empty() {
                    return Err(db::DbError::Storage("Give the series a name."));
                }
                items::series_create_for(&tx, &name, Some(&recurrence)).map_err(|e| match &e {
                    db::DbError::Sqlite(rusqlite::Error::SqliteFailure(code, _))
                        if code.extended_code.get() == rusqlite::ffi::SQLITE_CONSTRAINT_UNIQUE =>
                    {
                        db::DbError::Storage("That name is taken.")
                    }
                    _ => e,
                })?
            };
            if stored.as_ref() != Some(&recurrence) {
                meetings::set_recurrence(&tx, meeting, &recurrence)?;
            }
            if a.backfill {
                for (m, t, r) in earlier_candidates(&tx, &row.started_at)? {
                    if recurrence_for(&g, r.clone(), &t).as_ref() != Some(&recurrence) || busy(&m)?
                    {
                        continue;
                    }
                    if r.as_ref() != Some(&recurrence) {
                        meetings::set_recurrence(&tx, &m, &recurrence)?;
                    }
                    items::assign_series(&tx, &m, Some(&id))?;
                    if stopped(&m) {
                        reload = Some(m);
                    }
                    added += 1;
                }
            }
            Some(id)
        } else {
            if let Some(id) = series
                && items::series_get(&tx, id)?.is_none()
            {
                return Err(db::DbError::Storage("Unknown series."));
            }
            series.map(str::to_owned)
        };
        items::assign_series(&tx, meeting, destination.as_deref())?;
        let reloaded = reload.map(|m| items::meeting_series(&tx, &m)).transpose()?;
        tx.commit()?;
        if let Some(series) = reloaded {
            g.series = series;
            self.emit_state(&g);
        }
        Ok(json!({"series":destination,"added":added}))
    }

    /// The series' previous meeting (recap capped at 3k characters) and its open items.
    /// Make `next` the pending brief and (re)arm its timer. A successful calendar poll calls it; so
    /// does turning the calendar off, with None.
    pub(super) fn set_brief(self: &Arc<Self>, next: Option<super::calendar::Event>) {
        let mut g = self.inner.lock();
        let now = now_ms();
        g.briefed.retain(|_, start| *start > now);
        if let Some(timer) = g.brief_timer.take() {
            timer.abort();
        }
        // With the calendar off nothing is pending, even if a poll that began before finishes now.
        g.brief = next.filter(|_| g.settings.calendar_enabled);
        let Some(e) = g.brief.as_ref() else { return };
        let key = brief_key(e);
        let Some(delay) = brief_delay(
            e.start,
            now,
            g.settings.brief_minutes,
            g.briefed.contains_key(&key),
        ) else {
            return;
        };
        let me = self.clone();
        g.brief_timer = Some(tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(delay.unsigned_abs())).await;
            me.fire_brief(&key);
        }));
    }

    /// The timer woke: offer the brief only if everything still holds, under the lock, so a newer
    /// poll, the calendar turned off or a recording started meanwhile wins.
    pub(super) fn fire_brief(&self, key: &str) {
        let mut g = self.inner.lock();
        let now = now_ms();
        let Some(start) = g
            .brief
            .as_ref()
            .filter(|e| brief_key(e) == key)
            .map(|e| e.start)
        else {
            return;
        };
        if !g.settings.calendar_enabled
            || g.settings.brief_minutes == 0
            || g.recording.is_some()
            || now >= start
            || g.briefed.contains_key(key)
        {
            return;
        }
        g.briefed.insert(key.to_owned(), start);
        tracing::info!(event = "brief_ready", "pre-meeting brief offered");
        // The start time and an opaque key only: a notification can show on a shared screen.
        self.emit("brief.ready", json!({"start": start, "key": key}));
    }

    /// The pending brief for `key`: the event, its series and the series' last meeting. Read only;
    /// owner-only (in neither allowlist). Nothing here goes to a provider.
    pub(super) fn brief_get(&self, key: &str) -> Result<Value, String> {
        let g = self.inner.lock();
        let none = json!({"event": null, "series": null, "last": null});
        let Some(e) = g
            .brief
            .as_ref()
            .filter(|e| g.settings.calendar_enabled && brief_key(e) == key && now_ms() < e.start)
        else {
            return Ok(none);
        };
        let c = g.db.connection();
        let series = if e.ambiguous || e.recurring_id.is_empty() {
            None
        } else {
            items::series_by_recurrence(c, &e.recurring_id).map_err(|e| e.to_string())?
        };
        // No session cutoff: the meeting that just ended is the brief's "last time".
        let last = match &series {
            Some(s) => Some(self.last_time_in(&g, &s.id, None, true)?),
            None => None,
        };
        Ok(json!({
            "event": {"key": key, "title": e.title, "start": e.start, "attendees": e.attendees},
            "series": series.map(|s| json!({"id": s.id, "name": s.name})),
            "last": last,
        }))
    }

    pub(super) fn last_time(&self, series: &str) -> Result<Value, String> {
        let g = self.inner.lock();
        Self::known_series(&g, series)?;
        let current = g.meeting_id.as_deref().or(g.resume_meeting.as_deref());
        self.last_time_in(&g, series, current, false)
    }

    /// The series' last meeting before `current` (all of them when None) and its open items.
    /// `gate`: a recap whose meeting is local-only, or whose privacy is undecided, is left out.
    fn last_time_in(
        &self,
        g: &Inner,
        series: &str,
        current: Option<&str>,
        gate: bool,
    ) -> Result<Value, String> {
        let c = g.db.connection();
        let open = items::open_for_series(c, series, current).map_err(|e| e.to_string())?;
        let Some((id, title, started_at)) =
            items::latest_meeting(c, series, current).map_err(|e| e.to_string())?
        else {
            return Ok(
                json!({"meeting": null, "title": null, "started_at": null, "recap": "", "items": open}),
            );
        };
        let recap = if gate && self.meeting_privacy(g, &id) != Some(false) {
            String::new()
        } else {
            meetings::recap(c, &id)
                .map_err(|e| e.to_string())?
                .filter(meetings::Recap::has_content)
                .map_or_else(String::new, |r| r.content.chars().take(3000).collect())
        };
        Ok(
            json!({"meeting": id, "title": title, "started_at": started_at, "recap": recap, "items": open}),
        )
    }

    pub(super) fn require_idle(g: &Inner) -> Result<(), String> {
        if g.recording.is_some() {
            return Err("Stop the current recording and wait for its final words before switching sessions.".into());
        }
        if g.finishing_meeting.is_some() {
            return Err("Finishing the previous transcript. Try again shortly.".into());
        }
        Ok(())
    }

    pub(super) fn session_restore(&self, id: &str, agent: bool) -> Result<Value, String> {
        let mut guard = self.inner.lock();
        let g = &mut *guard;
        Self::require_idle(g)?;
        if g.artifacts.contains_key(id) {
            return Err("The meeting's notes are still processing. Try again shortly.".into());
        }
        if agent
            && (candidates::local_only_ids(g.db.connection())
                .map_err(|e| e.to_string())?
                .contains(id)
                || self.local_now(g))
        {
            return Err("This interview is local-only".into());
        }
        let record = if conversations::require_conversation(g.db.connection(), id).is_ok() {
            None
        } else {
            let record = meetings::get(g.db.connection(), id).map_err(|e| e.to_string())?;
            Some(record.ok_or("This session no longer exists.")?)
        };
        self.reset_session_keeping_capture(g, agent);
        self.emit("session.reset", json!({}));
        let kind = if record.is_some() { "meeting" } else { "chat" };
        let loaded = match record {
            Some(record) => self.load_meeting(g, id, record),
            None => self.restore_chat(g, id),
        };
        if loaded.is_err() {
            // Half a meeting stays unmarked: a local-only interview's text could reach the cloud.
            self.reset_session_keeping_capture(g, agent);
            self.emit("session.reset", json!({}));
        }
        // Also when loading failed: the reset already left the previous session.
        self.emit_state(g);
        loaded.map(|()| json!({"kind": kind}))
    }

    /// The part of `session_restore` after the reset, for a meeting.
    fn load_meeting(
        &self,
        g: &mut Inner,
        id: &str,
        record: meetings::MeetingRecord,
    ) -> Result<(), String> {
        g.meeting_language = record.language;
        if let Some(chat) =
            sessions::meeting_chat(g.db.connection(), id).map_err(|e| e.to_string())?
        {
            self.restore_chat(g, &chat)?;
        }
        self.load_lines(g, id, record.duration_seconds)?;
        let source = Self::restored_source(g.db.connection(), id, &g.speaker_names)?;
        if let Some(source) = Self::replace_restored_source(g, source) {
            // Without the size check: the app's own summary never blocks a reopen (#214).
            g.sources.insert(0, source);
        }
        // Errors fail the restore rather than switch local-only off, and a chat that already
        // brought back a local-only candidate keeps it.
        let candidate =
            candidates::for_meeting(g.db.connection(), id).map_err(|e| e.to_string())?;
        g.resume_meeting = Some(id.to_owned());
        g.series = items::meeting_series(g.db.connection(), id).ok().flatten();
        if !self.local_only.load(Ordering::Relaxed)
            || candidate.as_ref().is_some_and(|c| c.local_only)
        {
            self.set_candidate(g, candidate.map(|c| c.id));
        }
        Ok(())
    }

    /// Show the meeting's last 500 lines as the session's transcript, here and in the shell.
    /// A failed read changes nothing.
    pub(super) fn load_lines(&self, g: &mut Inner, id: &str, duration: i64) -> Result<(), String> {
        // The newest 500 of both: the waiting lines are newer than the stored ones.
        let count = g.unsaved.of(id).count();
        let skip = count.saturating_sub(500);
        let lines = meetings::recent_lines(g.db.connection(), id, 500 - (count - skip))
            .map_err(|e| e.to_string())?;
        let end_time: f64 =
            g.db.connection()
                .query_row(
                    "SELECT COALESCE(MAX(end_time), 0) FROM meeting_lines WHERE meeting_id=?1",
                    [id],
                    |r| r.get(0),
                )
                .map_err(|e| e.to_string())?;
        let next_speaker =
            meetings::next_speaker(g.db.connection(), id).map_err(|e| e.to_string())?;
        let names = meetings::speaker_names(g.db.connection(), id).map_err(|e| e.to_string())?;
        let bookmarked =
            meetings::bookmarked_ids(g.db.connection(), id).map_err(|e| e.to_string())?;
        g.speaker_names = names;
        g.transcript.clear();
        let (unsaved_end, unsaved_speaker) = g.unsaved.after(id);
        g.meeting_offset = end_time.max(duration as f64).max(unsaved_end);
        g.last_elapsed = g.meeting_offset;
        g.speaker_offset = next_speaker.max(unsaved_speaker);
        for line in &lines {
            let (who, speaker, key) = Self::who(&g.speaker_names, &line.who, line.speaker);
            // recent_lines cuts each line at 8 000 characters: the shell must not offer Correct on it.
            let mut row = json!({"who": who, "speaker": speaker, "speaker_key": key, "text": line.text, "t0": line.start_time, "t1": line.end_time, "id": line.id, "edited": line.edited, "bookmarked": bookmarked.contains(&line.id), "shortened": line.text.chars().count() >= 8_000});
            if let Some(heard) = &line.heard {
                row["heard"] = json!(heard);
            }
            self.emit("transcript.final", row);
            g.transcript.push(Entry {
                text: line.text.clone(),
                who: match line.who.as_str() {
                    "me" => "me",
                    "room" => "room",
                    _ => "them",
                },
                speaker: line.speaker,
                id: Some(line.id.clone()),
                pending: None,
                t0: line.start_time,
            });
        }
        let waiting: Vec<_> = g
            .unsaved
            .of(id)
            .skip(skip)
            .map(|line| {
                let entry = Entry {
                    text: unsaved::shown(&line.text, unsaved::Kept::Waits).0,
                    who: line.who,
                    speaker: line.speaker,
                    id: None,
                    pending: Some(line.id.clone()),
                    t0: line.start,
                };
                (Self::unsaved_row(&g.speaker_names, line), entry)
            })
            .collect();
        for (row, entry) in waiting {
            self.emit("transcript.final", row);
            g.transcript.push(entry);
        }
        Ok(())
    }

    pub(super) fn restored_source(
        c: &rusqlite::Connection,
        id: &str,
        names: &BTreeMap<String, String>,
    ) -> Result<Attachment, String> {
        let record = meetings::get(c, id)
            .map_err(|e| e.to_string())?
            .ok_or("This session no longer exists.")?;
        // Keep the recap plus beginning and recent speech as bounded background.
        let recap = meetings::recap(c, id)
            .map_err(|e| e.to_string())?
            .filter(meetings::Recap::has_content)
            .map(|r| r.content)
            .unwrap_or_default();
        let mut text = format!(
            "Restored meeting: {}\n{}\nSaved recap:\n{}\nEarlier speech:\n",
            record.title,
            record.context.chars().take(1_000).collect::<String>(),
            recap.chars().take(3_000).collect::<String>()
        );
        text.push_str(
            &meetings::transcript_excerpt(c, id, 10_000, names).map_err(|e| e.to_string())?,
        );
        Ok(Attachment::text(
            format!("restored-meeting:{id}"),
            format!("Restored meeting: {}", record.title),
            text,
        ))
    }

    /// The owner's edit or restore of a meeting's final notes (#151). Refused while the meeting
    /// records or finishes, or has a notes job, checked under the same lock as the write, so a
    /// regenerate accepted earlier never replaces an edit it was not asked to.
    pub(super) fn notes_change(
        &self,
        meeting: &str,
        change: impl FnOnce(&rusqlite::Connection) -> crate::db::Result<bool>,
        nothing: &str,
    ) -> Result<Value, String> {
        let mut g = self.inner.lock();
        let live = g.finishing_meeting.as_deref() == Some(meeting)
            || (g.recording.is_some()
                && (g.meeting_id.as_deref() == Some(meeting)
                    || g.resume_meeting.as_deref() == Some(meeting)));
        if live {
            return Err("Notes can be edited once the meeting's notes are ready.".into());
        }
        if g.artifacts.contains_key(meeting) {
            return Err("The notes are being written; try again when they are ready.".into());
        }
        if g.retranscribing.contains(meeting) {
            return Err(RETRANSCRIBING.into());
        }
        if g.deleting_meeting.as_deref() == Some(meeting) {
            return Err("This meeting is being deleted.".into());
        }
        if !change(g.db.connection()).map_err(|e| e.to_string())? {
            return Err(nothing.into());
        }
        Self::refresh_restored_source(&mut g, meeting);
        drop(g);
        self.emit(
            "notes.updated",
            json!({"meeting": meeting, "status": "ready"}),
        );
        Ok(json!({}))
    }

    /// Put `source` in place of the meeting snapshot among the open sources, whatever meeting that
    /// was of, without the size check: a grown snapshot must not block a reopen (#203).
    /// Gives `source` back when there was none.
    pub(super) fn replace_restored_source(g: &mut Inner, source: Attachment) -> Option<Attachment> {
        let Some(at) = g.sources.iter().position(is_snapshot) else {
            return Some(source);
        };
        g.sources[at] = source;
        let mut n = 0;
        g.sources.retain(|s| {
            n += 1;
            n - 1 == at || !is_snapshot(s)
        });
        None
    }

    pub(super) fn refresh_restored_source(g: &mut Inner, id: &str) {
        if g.resume_meeting.as_deref() != Some(id) {
            return;
        }
        let source_id = format!("restored-meeting:{id}");
        if let Some(index) = g.sources.iter().position(|s| s.id == source_id) {
            match Self::restored_source(g.db.connection(), id, &g.speaker_names) {
                Ok(source) => g.sources[index] = source,
                Err(error) => {
                    tracing::warn!(%error, "could not refresh the restored meeting source")
                }
            }
        }
    }

    pub(super) fn restore_chat(&self, g: &mut Inner, id: &str) -> Result<(), String> {
        // A chat about an interview brings the candidate back with it: their local-only flag,
        // consent state and the assessment guard all hang off the candidate. Look it up before
        // loading anything, so a failed lookup never leaves the chat's sources behind with
        // local-only off.
        let candidate =
            candidates::for_conversation(g.db.connection(), id).map_err(|e| e.to_string())?;
        self.set_candidate(g, candidate);
        let saved = sessions::load(g.db.connection(), id)?;
        if let Some(saved) = saved {
            let known = profiles::list(g.db.connection()).unwrap_or_default();
            let profile = saved
                .profile_id
                .filter(|p| known.iter().any(|k| &k.id == p));
            profiles::select(g.db.connection(), profile.as_deref())?;
            g.active_profile_id = profile;
            let (snapshots, own): (Vec<_>, Vec<_>) =
                saved.sources.into_iter().partition(is_snapshot);
            for source in own {
                context::add(&mut g.sources, source)?;
            }
            // After the size check: a snapshot can have grown past it since the last save (#203).
            for source in snapshots {
                if !g.sources.iter().any(|s| s.id == source.id) {
                    g.sources.insert(0, source);
                }
            }
            let length = ResponseLength::ALL
                .into_iter()
                .find(|l| l.label() == saved.response_length)
                .unwrap_or_default();
            g.conversation_response = Some((length, saved.response_language));
        }
        let messages = g.chat.restore(&g.db, id)?;
        let rows: Vec<Value> = messages
            .iter()
            .filter_map(|(m, saved)| {
                let who = match m.role {
                    Role::User => "question",
                    Role::Assistant => "answer",
                    Role::System => return None,
                };
                let mut row = json!({"who": who, "text": m.content});
                if let Some(saved) = saved
                    .as_deref()
                    .and_then(|s| serde_json::from_str::<Value>(s).ok())
                {
                    for key in ["sources", "cite_max", "cite_notes"] {
                        if let Some(value) = saved.get(key) {
                            row[key] = value.clone();
                        }
                    }
                }
                Some(row)
            })
            .collect();
        for (message, _) in messages
            .into_iter()
            .rev()
            .take(200)
            .rev()
            .collect::<Vec<_>>()
        {
            g.conversation.push(message);
        }
        self.emit("history", json!({"rows": rows}));
        Ok(())
    }

    /// `for_agent` holds an agent's arguments; its list leaves out local-only interviews and the
    /// chats about them.
    pub(super) fn session_list(
        &self,
        for_agent: Option<protocol::SessionList>,
    ) -> Result<Value, String> {
        let g = self.inner.lock();
        let c = g.db.connection();
        let mut list: Vec<Value> = conversations::list(c, 40)
            .map_err(|e| e.to_string())?
            .into_iter()
            .map(|r| json!({"id": r.id, "kind": "chat", "title": r.title, "updated_at": r.updated_at}))
            .collect();
        let found = match &for_agent {
            Some(a) => meetings::list_for_agents(
                c,
                a.query.as_deref().unwrap_or_default().trim(),
                a.limit.unwrap_or(40).clamp(1, 100),
            ),
            None => meetings::list(c, 40),
        };
        list.extend(
            found
                .map_err(|e| e.to_string())?
                .into_iter()
                .map(|r| {
                    json!({"id": r.id, "kind": "meeting", "title": r.title, "started_at": r.started_at, "duration_seconds": r.duration_seconds, "line_count": r.line_count, "capture_interrupted": r.capture_interrupted})
                }),
        );
        if for_agent.is_some() {
            let hidden = candidates::local_only_ids(c).map_err(|e| e.to_string())?;
            list.retain(|v| !v["id"].as_str().is_some_and(|id| hidden.contains(id)));
        }
        Ok(Value::Array(list))
    }

    /// Read-only archive search for agents; local-only interviews never appear.
    pub(super) fn meetings_search(&self, a: protocol::MeetingsSearch) -> Result<Value, String> {
        let query = a.query.trim();
        if query.is_empty() {
            return Err("query is empty".into());
        }
        let limit = a.limit.unwrap_or(10).clamp(1, 50);
        let g = self.inner.lock();
        let c = g.db.connection();
        let hidden = candidates::local_only_ids(c).map_err(|e| e.to_string())?;
        let found = meetings::search(c, query, limit + hidden.len()).map_err(|e| e.to_string())?;
        Ok(found
            .into_iter()
            .filter(|r| !hidden.contains(&r.id))
            .take(limit)
            .map(|r| json!({"id": r.id, "title": r.title, "started_at": r.started_at}))
            .collect())
    }

    pub(super) fn meetings_speaker_stats(&self, meeting: &str) -> Result<Value, String> {
        let g = self.inner.lock();
        let c = g.db.connection();
        let names = meetings::speaker_names(c, meeting).map_err(|e| e.to_string())?;
        let lines: Vec<_> = meetings::lines(c, meeting)
            .map_err(|e| e.to_string())?
            .into_iter()
            .map(|l| (l.who, l.speaker, l.start_time, l.end_time))
            .collect();
        Ok(Value::Array(speaker_stats(&lines, &names)))
    }

    /// A meeting whose excerpts may go to a provider: not a local-only interview, and its privacy
    /// decided as shareable (#132). Applied before any ranking or limit.
    pub(super) fn askable(&self, g: &Inner, hidden: &HashSet<String>, id: &str) -> bool {
        !hidden.contains(id) && self.meeting_privacy(g, id) == Some(false)
    }

    /// Ask across meetings (#132): the question's key words find meetings, their notes and
    /// matching lines go to the chat provider, and the answer comes back with its citations.
    /// Owner only; it leaves the live session (Now card, conversation, citations) untouched.
    pub(super) async fn meetings_ask(
        self: &Arc<Self>,
        a: protocol::MeetingsAsk,
    ) -> Result<Value, String> {
        let question = a.question.trim().to_owned();
        if question.is_empty() {
            return Err(SendError::Empty.message());
        }
        let words = ask::key_words(&question);
        let empty = |answer: &str| Ok(json!({"answer": answer, "sources": [], "searched": 0}));
        if words.is_empty() {
            return empty(ask::NO_WORDS);
        }
        let (config, system, labels, searched, remote, interview, said) = {
            let g = self.inner.lock();
            let c = g.db.connection();
            let hidden = candidates::local_only_ids(c).map_err(|e| e.to_string())?;
            // Per meeting: its record and the key words it matched.
            let mut found: BTreeMap<String, (meetings::MeetingRecord, HashSet<usize>)> =
                BTreeMap::new();
            for (i, word) in words.iter().enumerate() {
                // shortcut: only the newest 500 matching meetings per word are seen; filter in SQL if a library outgrows that.
                for r in meetings::search(c, word, 500).map_err(|e| e.to_string())? {
                    if let Some((_, hit)) = found.get_mut(&r.id) {
                        hit.insert(i);
                        continue;
                    }
                    if !self.askable(&g, &hidden, &r.id) {
                        continue;
                    }
                    if let Some(series) = &a.series
                        && items::meeting_series(c, &r.id)
                            .map_err(|e| e.to_string())?
                            .as_ref()
                            != Some(series)
                    {
                        continue;
                    }
                    found.insert(r.id.clone(), (r, HashSet::from([i])));
                }
            }
            let mut shortlist: Vec<_> = found.into_values().collect();
            shortlist.sort_by(|(a, x), (b, y)| {
                y.len().cmp(&x.len()).then(b.started_at.cmp(&a.started_at))
            });
            shortlist.truncate(ask::CANDIDATES);
            let mut candidates = Vec::with_capacity(shortlist.len());
            for (r, hit) in shortlist {
                let names = meetings::speaker_names(c, &r.id).map_err(|e| e.to_string())?;
                let mut seen = HashSet::new();
                let mut lines = Vec::new();
                for word in &words {
                    let hits =
                        meetings::search_lines(c, word, Some(&r.id), ask::LINES_PER_MEETING, false)
                            .map_err(|e| e.to_string())?;
                    for h in hits {
                        if seen.insert(h.id.clone()) {
                            let (who, label, _) = Self::who(&names, &h.who, h.speaker);
                            let speaker = match who {
                                "mic" => "You".to_owned(),
                                "room" => "Room".to_owned(),
                                _ if label.is_empty() => "Them".to_owned(),
                                _ => label,
                            };
                            lines.push(ask::Line {
                                id: h.id,
                                t0: h.start_time,
                                speaker,
                                text: h.text,
                            });
                        }
                    }
                }
                lines.sort_by(|a, b| a.t0.total_cmp(&b.t0));
                lines.truncate(ask::LINES_PER_MEETING);
                let notes = meetings::recap(c, &r.id)
                    .map_err(|e| e.to_string())?
                    .map(|n| n.content)
                    .unwrap_or_default();
                candidates.push(ask::Candidate {
                    id: r.id,
                    title: r.title,
                    started_at: r.started_at,
                    words: hit.len(),
                    lines,
                    notes,
                });
            }
            let ranked = ask::top(candidates, ask::MAX_MEETINGS);
            if ranked.is_empty() {
                return empty(ask::NO_MATCH);
            }
            let (block, labels, searched) = ask::excerpts(&ranked);
            if searched == 0 {
                // Nothing fitted the budget: the question alone never goes to the provider.
                return empty(ask::NO_MATCH);
            }
            // Interviews keep their rule here too: no assessment of a candidate (README, Limits).
            let mut said = Vec::new();
            let mut interview = false;
            for (_, source) in labels.iter().filter(|(_, s)| s["kind"] == "notes") {
                let meeting = source["meeting"].as_str().unwrap_or_default();
                if candidates::is_interview(c, meeting).map_err(|e| e.to_string())? {
                    interview = true;
                    said.extend(candidates::said(c, meeting));
                }
            }
            let local = self.local_now(&g);
            let config = self
                .chat_config(&g.settings, local)
                .ok_or_else(|| no_model(local))?;
            let system = format!(
                "{}{}\n\n{block}\n\n{}",
                ask::SYSTEM,
                if interview { ask::INTERVIEW_RULE } else { "" },
                response_instruction(g.settings.response_length, &g.settings.response_language)
            );
            // The excerpts leave the machine: Cloud stays on while it sends (during a recording).
            let remote =
                (!local_notes_provider(&config)).then(|| RemoteTurn::new(&self.remote_turns));
            if remote.is_some() {
                self.emit_state(&g);
            }
            (config, system, labels, searched, remote, interview, said)
        };
        let cloud = remote.is_some();
        let context = TurnContext {
            system: Some(system),
            images: Vec::new(),
            research: None,
        };
        let history = [Message::user(question)];
        let once = |extra: &'static str| {
            let mut context = context.clone();
            if !extra.is_empty() {
                context.system = context.system.map(|s| format!("{s}\n\n{extra}"));
            }
            let (config, history) = (config.clone(), history.clone());
            async move { Self::ask_once(&config, &history, &context).await }
        };
        let outcome = if interview {
            // Held back until the verdict guard has seen it, as an interviewer's answer is.
            guard::with_retry(&said, once).await
        } else {
            once("").await
        };
        if remote.is_some() {
            drop(remote);
            self.emit_state(&self.inner.lock());
        }
        let answer = outcome?;
        let sources = ask::cited(&answer, &labels);
        tracing::info!(
            event = "meetings_ask",
            words = words.len(),
            meetings = searched,
            chars = context.system.as_deref().map_or(0, str::len),
            cited = sources.len()
        );
        Ok(
            json!({"answer": answer, "sources": sources, "searched": searched,
                  "provider": config.id, "cloud": cloud}),
        )
    }

    /// One provider call for `meetings_ask`. At the time limit the call is cancelled and given a
    /// moment to finish instead of being dropped mid-request. OpenCode's clean-up does not need
    /// that: it runs by itself, also when the call is dropped.
    pub(super) async fn ask_once(
        config: &ProviderConfig,
        history: &[Message],
        context: &TurnContext,
    ) -> Result<String, String> {
        let (cancel, rx) = tokio::sync::watch::channel(false);
        let client = engine::client_for(config);
        let call = engine::stream_chat(&client, config, history, context, Arc::new(rx), |_| {});
        tokio::pin!(call);
        tokio::select! {
            result = &mut call => result.map_err(|e| e.to_string()),
            () = tokio::time::sleep(ASK_TIMEOUT) => {
                let _ = cancel.send(true);
                let _ = tokio::time::timeout(ASK_CLEANUP, &mut call).await;
                Err(ask::TIMED_OUT.into())
            }
        }
    }

    pub(super) fn session_delete(&self, id: &str) -> Result<Value, String> {
        let mut guard = self.inner.lock();
        let g = &mut *guard;
        Self::check_meeting_delete(g, id)?;
        // Deleting an interview is deleting its candidate's data, with the same guarantees.
        if let Some(c) =
            candidates::for_meeting(g.db.connection(), id).map_err(|e| e.to_string())?
        {
            return self.candidate_delete_in(g, &c.id);
        }
        let Ok(_exporting) = self.exporting.try_lock() else {
            return Err("A meeting is being exported. Try again shortly.".into());
        };
        self.delete_session_rows(g, id)
    }

    /// The stored discard rule (a pending lookup keeps the row NULL, so it is covered too).
    /// It counts stored lines, so not while some of them are not stored.
    fn discard_rule(g: &Inner, id: &str) -> bool {
        g.unsaved.count(id) == 0 && meetings::discardable(g.db.connection(), id).unwrap_or(false)
    }

    /// Deletion is possible now and the discard rule holds.
    pub(super) fn discard_allowed(g: &Inner, id: &str) -> bool {
        Self::check_meeting_delete(g, id).is_ok() && Self::discard_rule(g, id)
    }

    /// One-click discard: every condition is checked again under the delete locks, so a meeting
    /// that gained an export, a candidate or a signal after the offer is kept. With `keep_exports`
    /// (the user confirmed with the export shown), the rows go and the export files stay.
    pub(super) fn session_discard(&self, id: &str, keep_exports: bool) -> Result<Value, String> {
        let mut guard = self.inner.lock();
        let g = &mut *guard;
        let Ok(_exporting) = self.exporting.try_lock() else {
            return Err("A meeting is being exported. Try again shortly.".into());
        };
        if !Self::discard_allowed(g, id) {
            return Err(NOT_DISCARDABLE.into());
        }
        if !keep_exports
            && exports::tracked(g.db.connection(), id)
                .map_err(|e| e.to_string())?
                .is_some()
        {
            return Err("needs_confirmation: This meeting has an exported file.".into());
        }
        self.delete_session_rows(g, id)
    }

    pub(super) fn selected_candidate_meeting(g: &Inner) -> Result<Option<String>, String> {
        let Some(id) = &g.candidate else {
            return Ok(None);
        };
        candidates::get(g.db.connection(), id)
            .map(|row| row.and_then(|candidate| candidate.meeting_id))
            .map_err(|e| e.to_string())
    }

    pub(super) fn check_meeting_delete(g: &Inner, id: &str) -> Result<(), String> {
        if g.deleting_meeting.as_deref() == Some(id) {
            return Err("This meeting is already being deleted.".into());
        }
        if g.retranscribing.contains(id) {
            return Err(RETRANSCRIBING.into());
        }
        if g.meeting_id.as_deref() == Some(id)
            || (g.recording.is_some()
                && (g.resume_meeting.as_deref() == Some(id)
                    || Self::selected_candidate_meeting(g)?.as_deref() == Some(id)))
        {
            return Err("Stop recording before deleting this meeting.".into());
        }
        // Deleting the current chat resets the session, recording state included.
        if g.chat.conversation_id() == Some(id) {
            Self::require_idle(g)?;
        }
        if g.finishing_meeting.as_deref() == Some(id)
            || g.artifacts.contains_key(id)
            || g.rolling.contains_key(id)
        {
            return Err("The meeting's notes are still processing. Try again shortly.".into());
        }
        Ok(())
    }

    fn delete_session_rows(&self, g: &mut Inner, id: &str) -> Result<Value, String> {
        if g.chat.conversation_id() == Some(id) || g.resume_meeting.as_deref() == Some(id) {
            // Again here: an export-confirmed delete lets go of the lock after its check.
            Self::require_idle(g)?;
            self.reset_session(g);
            self.emit("session.reset", json!({}));
            self.emit_state(g);
        }
        conversations::delete(g.db.connection(), id).map_err(|e| e.to_string())?;
        meetings::delete(g.db.connection(), id).map_err(|e| e.to_string())?;
        g.unsaved.forget(id);
        self.drop_audio(g, id);
        Ok(json!({}))
    }

    pub(super) async fn delete_preview(
        &self,
        id: String,
        is_candidate: bool,
    ) -> Result<Value, String> {
        let candidate = is_candidate.then(|| id.clone());
        let (meeting, tracked) = {
            let g = self.inner.lock();
            let c = g.db.connection();
            let meeting = if is_candidate {
                candidates::get(c, &id)
                    .map_err(|e| e.to_string())?
                    .ok_or("No such candidate.")?
                    .meeting_id
            } else {
                Some(id)
            };
            let Some(meeting) = meeting else {
                return Ok(json!({"path": null, "token": null}));
            };
            let Some(tracked) = exports::tracked(c, &meeting).map_err(|e| e.to_string())? else {
                return Ok(json!({"path": null, "token": null}));
            };
            (meeting, tracked)
        };
        let path = tracked.dir.clone();
        let preview = tokio::task::spawn_blocking(move || {
            let cleanup = export::prepare_cleanup(&tracked)?;
            Ok::<_, std::io::Error>(DeletePreview {
                token: uuid::Uuid::new_v4().to_string(),
                meeting,
                candidate,
                tracked,
                cleanup,
            })
        })
        .await
        .map_err(|e| e.to_string())?;
        match preview {
            Ok(preview) => {
                let reply = json!({"path": path, "token": preview.token});
                let superseded = self.inner.lock().delete_preview.replace(preview);
                drop(superseded);
                Ok(reply)
            }
            Err(error) => {
                Ok(json!({"path": path, "token": null, "cleanup_error": error.to_string()}))
            }
        }
    }

    pub(super) async fn delete_with_export(
        self: &Arc<Self>,
        id: String,
        token: String,
        is_candidate: bool,
        discard: bool,
    ) -> Result<Value, String> {
        let exporting = self
            .exporting
            .clone()
            .try_lock_owned()
            .map_err(|_| "A meeting is being exported. Try again shortly.".to_owned())?;
        let stale = "The export confirmation is stale. Review it again before deleting.";
        let (preview, candidate) = {
            let mut g = self.inner.lock();
            let c = g.db.connection();
            let candidate = if is_candidate {
                Some(
                    candidates::get(c, &id)
                        .map_err(|e| e.to_string())?
                        .ok_or(stale)?,
                )
            } else {
                candidates::for_meeting(c, &id).map_err(|e| e.to_string())?
            };
            let meeting = if is_candidate {
                candidate
                    .as_ref()
                    .and_then(|c| c.meeting_id.as_deref())
                    .ok_or(stale)?
            } else {
                &id
            };
            Self::check_meeting_delete(&g, meeting)?;
            if discard && !Self::discard_rule(&g, meeting) {
                return Err(NOT_DISCARDABLE.into());
            }
            let preview = g
                .delete_preview
                .take_if(|preview| {
                    preview.token == token
                        && preview.meeting == meeting
                        && preview.candidate.as_deref() == is_candidate.then_some(id.as_str())
                })
                .ok_or(stale)?;
            g.deleting_meeting = Some(preview.meeting.clone());
            (preview, candidate)
        };
        let reservation = DeleteReservation {
            daemon: self.clone(),
            _exporting: exporting,
        };
        tokio::task::spawn_blocking(move || {
            {
                let g = reservation.daemon.inner.lock();
                let tracked = exports::tracked(g.db.connection(), &preview.meeting)
                    .map_err(|e| e.to_string())?;
                if tracked.as_ref() != Some(&preview.tracked) {
                    return Err(stale.into());
                }
                // Checked again before any file is removed.
                if discard && !Self::discard_rule(&g, &preview.meeting) {
                    return Err(NOT_DISCARDABLE.into());
                }
            }
            let (report, error) = match preview.cleanup.run() {
                Ok(report) => (report, None),
                Err(error) => {
                    let message = error.to_string();
                    (error.report, Some(message))
                }
            };
            let error = error.or_else(|| {
                let daemon = &reservation.daemon;
                let mut g = daemon.inner.lock();
                if discard && !Self::discard_rule(&g, &preview.meeting) {
                    return Some(NOT_DISCARDABLE.to_owned());
                }
                let result = match candidate {
                    Some(candidate) => daemon.delete_candidate_rows(&mut g, &candidate),
                    None => daemon.delete_session_rows(&mut g, &preview.meeting),
                };
                result.err()
            });
            let paths = |paths: Vec<PathBuf>| {
                paths
                    .into_iter()
                    .map(|p| p.to_string_lossy().into_owned())
                    .collect::<Vec<_>>()
            };
            let mut reply = json!({
                "deleted": error.is_none(),
                "path": preview.tracked.dir,
                "cleanup": {
                    "removed": paths(report.removed),
                    "absent": paths(report.absent),
                    "retained": paths(report.retained),
                },
            });
            if let Some(error) = error {
                reply["cleanup_error"] = json!(error);
            }
            Ok(reply)
        })
        .await
        .map_err(|e| e.to_string())?
    }
}
