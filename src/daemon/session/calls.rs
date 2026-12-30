//! Calendar, call detection, countdowns and meeting boundaries.

use super::*;

impl Daemon {
    /// Counts a calendar refresh as running from now until the guard is dropped, so a meeting
    /// started meanwhile waits for its answer.
    pub fn calendar_running(self: &Arc<Self>) -> CalendarRunning {
        self.inner.lock().refreshes += 1;
        CalendarRunning(self.clone())
    }

    /// Whether the calendar tool answers with an event list; for `doctor`. Changes nothing.
    pub(super) async fn calendar_works(&self) -> bool {
        super::calendar::fetch(&self.gog_program, now_ms())
            .await
            .is_some_and(|out| super::calendar::starts(&out).is_some())
    }

    pub async fn calendar_refresh(self: &Arc<Self>, idle_only: bool) {
        let _running = self.calendar_running();
        if let Some(spans) = self.calendar_lookup(idle_only).await {
            self.apply_late(&mut self.inner.lock(), &spans);
        }
    }

    /// A refresh answered: the meeting that started during it, if still being recorded, takes the
    /// event's details unless the user named it.
    fn apply_late(&self, g: &mut Inner, spans: &[(i64, i64)]) {
        let mut waiting = std::mem::take(&mut g.late);
        for late in &mut waiting {
            late.spans.extend_from_slice(spans);
            // The start time tells this recording from a later one that resumed the meeting.
            let same = g
                .recording
                .as_ref()
                .is_some_and(|r| r.since_ms == late.since);
            if same
                && !late.user_title
                && Self::recording_live(g)
                && g.meeting_id.as_deref() == Some(late.meeting.as_str())
                && Self::apply_event(g, &late.meeting, late.since, late.mode, late.user_series)
            {
                g.named_meeting = Some(late.meeting.clone());
                self.emit_state(g);
            }
        }
        g.late = waiting;
    }

    /// Give a new meeting that began at `start` the calendar event's title, attendees, recurrence
    /// and accepted series; false when no event fits.
    pub(super) fn apply_event(
        g: &mut Inner,
        meeting: &str,
        start: i64,
        mode: MeetingMode,
        user_series: bool,
    ) -> bool {
        let Some(event) = g
            .calendar
            .as_ref()
            .filter(|e| g.settings.calendar_enabled && e.current(start))
        else {
            return false;
        };
        // Only a team meeting on one unambiguous recurring event gets a recurrence.
        // "" records that the event was ambiguous, so the meeting is never inferred later.
        let recurrence = (mode == MeetingMode::TeamMeeting && g.candidate.is_none())
            .then_some(if event.ambiguous {
                Some("")
            } else {
                Some(event.recurring_id.as_str()).filter(|id| !id.is_empty())
            })
            .flatten();
        let c = g.db.connection();
        // Auto-join the series the user accepted for this event, unless one was chosen.
        let series = recurrence
            .filter(|r| !user_series && !r.is_empty())
            .and_then(|r| items::series_by_recurrence(c, r).ok().flatten())
            .map(|s| s.id);
        let stored = c
            .unchecked_transaction()
            .map_err(db::DbError::from)
            .and_then(|tx| {
                meetings::rename(&tx, meeting, &event.title)?;
                meetings::set_attendees(&tx, meeting, &event.attendees)?;
                meetings::set_attendee_emails(&tx, meeting, &event.attendee_emails)?;
                tx.execute(
                    "UPDATE meetings SET recurrence=?2 WHERE id=?1",
                    rusqlite::params![meeting, recurrence],
                )?;
                if !user_series {
                    items::assign_series(&tx, meeting, series.as_deref())?;
                }
                Ok(tx.commit()?)
            });
        if stored.is_err() {
            tracing::warn!("could not store the meeting's calendar details");
            return false;
        }
        if !user_series {
            g.series = series;
        }
        true
    }

    /// The spans of the linked events; `None` without an answer.
    async fn calendar_lookup(self: &Arc<Self>, idle_only: bool) -> Option<Vec<(i64, i64)>> {
        let due = {
            let g = self.inner.lock();
            // 240 s is just under the 300 s between two calendar checks (`daemon/mod.rs`), so the
            // next check always repeats a failed one.
            let wait = if g.gmail_ready { 3600 } else { 240 };
            g.settings.gmail_drafts
                && g.gmail_probed
                    .is_none_or(|at| at.elapsed() >= Duration::from_secs(wait))
        };
        if due {
            self.gmail_probe().await;
        }
        let _serial = self.calendar_gate.lock().await;
        let now = now_ms();
        let (enabled, lookup) = {
            let mut g = self.inner.lock();
            g.reload_settings();
            if idle_only && g.recording.is_some() {
                return None;
            }
            let enabled = g.settings.calendar_enabled;
            (
                enabled,
                enabled.then(|| Self::begin_lookup(&mut g)).flatten(),
            )
        };
        // Tests never write into the user's runtime directory.
        let dir = crate::cli::socket_path()
            .and_then(|p| p.parent().map(std::path::Path::to_path_buf))
            .filter(|_| !cfg!(test));
        // `Some(_)` only after a successful fetch: a failed one leaves the pending brief alone.
        let mut candidate: Option<Option<super::calendar::Event>> = None;
        let mut found = None;
        let mut event = if enabled {
            let out = super::calendar::fetch(&self.gog_program, now).await;
            let spans = out.as_deref().map(super::calendar::spans);
            candidate = out
                .as_deref()
                .and_then(|o| super::calendar::next_linked(o, now));
            let mut g = self.inner.lock();
            if let Some(spans) = &spans {
                g.calendar_spans.clone_from(spans);
            }
            if let Some(lookup) = lookup {
                self.settle_lookup(&mut g, lookup, spans.as_deref().unwrap_or_default());
            }
            drop(g);
            found = spans;
            match out {
                Some(out) => super::calendar::pick(&out, now),
                None => {
                    // no gog, or not logged in: keep quiet and keep the event, but never past its end
                    if self
                        .inner
                        .lock()
                        .calendar
                        .as_ref()
                        .is_none_or(|e| e.end > now)
                    {
                        return None;
                    }
                    None
                }
            }
        } else {
            None
        };
        if let Some(next) = event.as_mut() {
            let held = self.inner.lock().calendar.clone();
            if super::calendar::carry(held.as_ref(), next)
                && let Some(raw) =
                    super::calendar::fetch_raw(&self.gog_program, &next.calendar_id, &next.event_id)
                        .await
            {
                next.attendees = super::calendar::attendees(&raw);
                next.attendee_emails = super::calendar::attendee_emails(&raw);
            }
        }
        if !enabled {
            self.set_brief(None);
        } else if let Some(mut next) = candidate {
            {
                // A different event replaces the pending brief now, before the attendee lookup
                // below can wait: the old one's timer must not fire meanwhile.
                let mut g = self.inner.lock();
                if g.brief.as_ref().map(brief_key) != next.as_ref().map(brief_key) {
                    if let Some(timer) = g.brief_timer.take() {
                        timer.abort();
                    }
                    g.brief = None;
                }
            }
            if let Some(n) = next.as_mut() {
                let same = |e: &super::calendar::Event| {
                    e.calendar_id == n.calendar_id && e.event_id == n.event_id && e.has_attendees()
                };
                // Reuse the attendees of the held or pending copy; without any, ask again.
                let known = {
                    let g = self.inner.lock();
                    event
                        .as_ref()
                        .filter(|e| same(e))
                        .or(g.brief.as_ref().filter(|e| same(e)))
                        .map(|e| (e.attendees.clone(), e.attendee_emails.clone()))
                };
                match known {
                    Some((names, emails)) => {
                        n.attendees = names;
                        n.attendee_emails = emails;
                    }
                    None if !n.calendar_id.is_empty() && !n.event_id.is_empty() => {
                        if let Some(raw) = super::calendar::fetch_raw(
                            &self.gog_program,
                            &n.calendar_id,
                            &n.event_id,
                        )
                        .await
                        {
                            n.attendees = super::calendar::attendees(&raw);
                            n.attendee_emails = super::calendar::attendee_emails(&raw);
                        }
                    }
                    None => {}
                }
            }
            self.set_brief(next);
        }
        if let Some(dir) = &dir {
            if enabled {
                super::calendar::write(dir, event.as_ref(), now);
            } else {
                let _ = std::fs::remove_file(dir.join("calendar.json"));
            }
        }
        let mut g = self.inner.lock();
        if !enabled {
            g.calendar_spans.clear();
        }
        if g.calendar != event {
            tracing::info!(event = event.is_some(), "calendar event changed");
            g.calendar = event;
            self.emit_state(&g);
        }
        found
    }

    pub(super) fn emit_state(&self, g: &Inner) {
        self.elig_gen.fetch_add(1, Ordering::AcqRel);
        let mut state = self.state_value(g);
        if self.local_now(g) {
            state["call_window"]["class"] = "".into();
        }
        self.emit("state", state);
    }

    pub(super) fn cancel_countdown(&self, g: &mut Inner, cause: &str) {
        if let Some(stopping) = g.stopping.take() {
            self.elig_gen.fetch_add(1, Ordering::AcqRel);
            Self::sync_auto_pause(g);
            tracing::info!(
                event = "countdown_cancel",
                reason = stopping.reason,
                origin = "system",
                cause
            );
        }
    }

    fn call_end_due(g: &Inner) -> bool {
        g.meeting_id.is_some()
            && g.recording
                .as_ref()
                .is_some_and(|r| r.for_call && !r.stop.load(Ordering::Relaxed))
            && g.call.present
            && g.call.call != "call"
    }

    pub(super) fn update_call_end(self: &Arc<Self>, g: &mut Inner) {
        if Self::call_end_due(g) {
            if g.stopping.as_ref().is_some_and(|s| s.reason == "call_end") {
                return;
            }
            self.start_countdown(g, "call_end");
        } else if g.stopping.as_ref().is_some_and(|s| s.reason == "call_end") {
            self.cancel_countdown(g, "call_state_changed");
        }
    }

    pub(super) fn start_countdown(self: &Arc<Self>, g: &mut Inner, reason: &'static str) {
        if reason != "call_end" && g.stopping.as_ref().is_some_and(|s| s.reason == "call_end") {
            return;
        }
        self.cancel_countdown(g, "replaced");
        let generation = self.elig_gen.fetch_add(1, Ordering::AcqRel) + 1;
        g.stopping = Some(Stopping {
            generation,
            reason,
            at: Instant::now() + Duration::from_secs(30),
            meeting: g.meeting_id.clone().expect("countdown needs a meeting"),
        });
        Self::sync_auto_pause(g);
        tracing::info!(event = "countdown_start", reason, origin = "system");
        let me = Arc::clone(self);
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_secs(30)).await;
            me.expire(generation);
        });
    }

    /// The inactivity countdown reason due now, if any. `present == false` is unknown, never "no call".
    fn inactivity_want(g: &Inner, now: Instant) -> Option<&'static str> {
        let limit = Duration::from_secs(u64::from(g.settings.inactivity_stop_minutes) * 60);
        if limit.is_zero()
            || !Self::recording_live(g)
            || Self::paused(g)
            || !g.sound.frames_live(now)
        {
            return None;
        }
        let (mic, system) = (g.sound.idle(0, now), g.sound.idle(1, now));
        match (g.call.present, g.call.call.as_str()) {
            (true, "none") => (mic >= limit).then_some("inactivity"),
            (true, "call") => (mic.min(system) >= limit * 3).then_some("inactivity_call"),
            _ => None,
        }
    }

    /// While recording: true when any chat provider that may be used, fallbacks included, or the
    /// recording's speech engine leaves this machine. An empty chain is not cloud.
    pub(super) fn cloud(&self, g: &Inner) -> bool {
        let Some(r) = g.recording.as_ref().filter(|_| Self::recording_live(g)) else {
            return false;
        };
        let local = self.local_now(g);
        let chat = [false, true]
            .into_iter()
            .any(|live| chat_leaves(&self.chain(&g.settings, live, local)));
        chat || self.remote_turns.load(Ordering::Relaxed) > 0
            || r.speech.as_ref().is_some_and(speech_leaves)
    }

    /// The current recording's latest line by start time, for the key commands.
    pub(super) fn last_line(g: &Inner, empty: &str) -> Result<String, String> {
        let meeting = g
            .meeting_id
            .as_deref()
            .filter(|_| Self::recording_live(g))
            .ok_or_else(|| empty.to_owned())?;
        g.db.connection()
            .query_row(
                "SELECT id FROM meeting_lines WHERE meeting_id=?1 ORDER BY start_time DESC, rowid DESC LIMIT 1",
                [meeting],
                |r| r.get(0),
            )
            .optional()
            .map_err(|e| e.to_string())?
            .ok_or_else(|| empty.to_owned())
    }

    pub(super) fn paused(g: &Inner) -> bool {
        g.recording.as_ref().is_some_and(|r| r.paused_at.is_some())
    }

    pub(super) fn recording_live(g: &Inner) -> bool {
        g.meeting_id.is_some()
            && g.recording
                .as_ref()
                .is_some_and(|r| !r.stop.load(Ordering::Relaxed))
    }

    /// Minutes of silence to show as a chip: any call state but a known "no call".
    fn chip_due(g: &Inner, now: Instant) -> Option<u32> {
        let minutes = g.settings.inactivity_stop_minutes;
        let limit = Duration::from_secs(u64::from(minutes) * 60);
        (minutes > 0
            && Self::recording_live(g)
            && !Self::paused(g)
            && g.sound.frames_live(now)
            && !(g.call.present && g.call.call == "none")
            && g.sound.idle(0, now).min(g.sound.idle(1, now)) >= limit)
            .then_some(minutes)
    }

    pub(super) fn feed_sound_in(&self, g: &mut Inner, samples: &[f32], now: Instant) {
        // A gap reset clears the chip; say so, or the shell keeps showing it.
        let had_chip = g.sound.chip.is_some();
        if g.sound.feed(samples, now) && had_chip {
            self.emit_state(g);
        }
    }

    #[cfg(test)]
    pub(super) fn feed_sound(&self, samples: &[f32], now: Instant) {
        self.feed_sound_in(&mut self.inner.lock(), samples, now);
    }

    /// Once a second: start or cancel the inactivity countdown and show or clear the chip.
    /// The sound clock restarted or inactivity was turned off: its countdown and chip no longer apply.
    pub(super) fn clear_inactivity(&self, g: &mut Inner, cause: &'static str) {
        if matches!(
            g.stopping.as_ref().map(|s| s.reason),
            Some("inactivity" | "inactivity_call")
        ) {
            self.cancel_countdown(g, cause);
        }
        g.sound.chip = None;
    }

    pub(super) fn inactivity_tick(self: &Arc<Self>, now: Instant) {
        let mut g = self.inner.lock();
        let current = g.stopping.as_ref().map(|s| s.reason);
        match Self::inactivity_want(&g, now) {
            Some(reason) if current != Some(reason) && current != Some("call_end") => {
                g.sound.chip = None;
                self.start_countdown(&mut g, reason);
                self.emit_state(&g);
            }
            None if matches!(current, Some("inactivity" | "inactivity_call")) => {
                self.cancel_countdown(&mut g, "sound");
                self.emit_state(&g);
            }
            _ => {}
        }
        let chip = Self::chip_due(&g, now).filter(|_| g.stopping.is_none());
        if chip != g.sound.chip {
            g.sound.chip = chip;
            if chip.is_some() {
                tracing::info!(
                    event = "inactivity_chip",
                    reason = "inactivity",
                    origin = "system"
                );
            }
            self.emit_state(&g);
        }
    }

    pub(super) fn expire(&self, generation: u64) {
        let mut g = self.inner.lock();
        let Some(stopping) = g.stopping.as_ref() else {
            return;
        };
        if stopping.generation != generation || g.meeting_id.as_deref() != Some(&stopping.meeting) {
            return;
        }
        let (reason, at) = (stopping.reason, stopping.at);
        let now = Instant::now();
        let due = match reason {
            "call_end" => Self::call_end_due(&g),
            "inactivity" | "inactivity_call" => Self::inactivity_want(&g, now) == Some(reason),
            _ => false,
        };
        if now < at {
            return;
        }
        if !due {
            self.cancel_countdown(&mut g, "condition_gone");
            self.emit_state(&g);
            return;
        }
        tracing::info!(event = "countdown_expire", reason, origin = "system");
        let _ = self.stop_locked(&mut g, reason, "system");
    }

    pub(super) fn adopt_call(g: &mut Inner, ended: bool) {
        if g.meeting_id.is_none() {
            return;
        }
        let call = g.call.clone();
        if let Some(r) = g
            .recording
            .as_mut()
            .filter(|r| !r.stop.load(Ordering::Relaxed))
        {
            if !r.for_call && call.present && call.call == "call" && call.since > 0.0 {
                if call.schema >= 2 && r.handled_since != Some(call.since) {
                    if r.kept {
                        r.handled_since = Some(call.since);
                        tracing::info!(event = "kept", reason = "call", origin = "system");
                    } else if call.by != "fallback" {
                        r.handled_since = Some(call.since);
                        r.for_call = true;
                        r.call_class = call.window_class.clone();
                        r.call_identity = call.call_identity.clone();
                        tracing::info!(event = "adopt", reason = "call", origin = "system");
                    }
                } else if call.schema < 2 && !r.kept && owns_call(&call, r.since_ms) {
                    r.for_call = true;
                    r.call_class = call.window_class.clone();
                    tracing::info!(event = "adopt", reason = "schema1_slack", origin = "system");
                }
            }
            if ended && !r.for_call {
                tracing::info!(
                    event = "call_ended_not_owned",
                    reason = "call_end",
                    origin = "system"
                );
            }
        }
    }

    pub(in crate::daemon) fn on_call_reading(self: &Arc<Self>, reading: CallReading) {
        let mut g = self.inner.lock();
        if g.call == reading {
            return;
        }
        tracing::info!(event = "call_reading", reason = %reading.call, origin = "meeting-mode",
            present = reading.present, schema = reading.schema, by = %reading.by,
            window_state = %reading.window_state);
        let ended = g.call.call == "call" && reading.call != "call" && reading.present;
        if g.call.call != reading.call || g.call.present != reading.present {
            g.sound.reset(Instant::now());
            self.clear_inactivity(&mut g, "call_changed");
        }
        g.call = reading;
        self.elig_gen.fetch_add(1, Ordering::AcqRel);
        Self::sync_auto_pause(&mut g);
        if g.call.call == "call" {
            let call = g.call.clone();
            if let Some(r) = g
                .recording
                .as_mut()
                .filter(|r| r.for_call && !r.stop.load(Ordering::Relaxed))
            {
                let different = another_call(r.call_identity.as_deref(), &r.call_class, &call);
                if !r.kept && different {
                    g.handoff_seq += 1;
                    g.handoff = Some(Handoff {
                        token: g.handoff_seq,
                        at: Instant::now(),
                    });
                    let _ = self.stop_locked(&mut g, "new_call", "system");
                } else {
                    if r.call_identity.is_none() {
                        r.call_identity = call.call_identity;
                    }
                    if !call.window_class.is_empty() {
                        r.call_class = call.window_class;
                    }
                }
            }
        }
        Self::adopt_call(&mut g, ended);
        self.ensure_boundary_task(&mut g);
        if g.call.call == "call" {
            self.mark_signal(&mut g);
        }
        self.update_call_end(&mut g);
        self.emit_state(&g);
    }

    /// Start watching the calendar for a back-to-back boundary (#112) once the recording is
    /// call-owned, once per meeting.
    pub(super) fn ensure_boundary_task(self: &Arc<Self>, g: &mut Inner) {
        let Some(meeting) = g.meeting_id.clone() else {
            return;
        };
        let owned = g
            .recording
            .as_ref()
            .is_some_and(|r| r.for_call && !r.stop.load(Ordering::Relaxed));
        if !owned || !g.settings.calendar_enabled || g.boundary_for.as_deref() == Some(&meeting) {
            return;
        }
        g.boundary_gen += 1;
        g.boundary_for = Some(meeting.clone());
        let (me, generation) = (self.clone(), g.boundary_gen);
        tokio::spawn(async move { me.boundary_task(meeting, generation).await });
    }

    /// Whether the boundary task for `meeting` should keep going.
    fn boundary_alive(&self, meeting: &str, generation: u64) -> Option<(String, i64)> {
        let g = self.inner.lock();
        let r = g.recording.as_ref()?;
        (g.boundary_gen == generation
            && g.meeting_id.as_deref() == Some(meeting)
            && !r.stop.load(Ordering::Relaxed)
            && g.settings.calendar_enabled)
            .then(|| (self.gog_program.clone(), r.since_ms))
    }

    /// Sleep until `at_ms` in steps of at most 30 s; false once the task should end.
    async fn boundary_wait(&self, meeting: &str, generation: u64, at_ms: i64) -> bool {
        loop {
            if self.boundary_alive(meeting, generation).is_none() {
                return false;
            }
            let left = at_ms - now_ms();
            if left <= 0 {
                return true;
            }
            tokio::time::sleep(Duration::from_millis(left.min(30_000) as u64)).await;
        }
    }

    /// Follows one call-owned recording through the calendar (#112): finds the event it is for,
    /// then each next event that starts by that one's end plus 15 minutes, and marks a boundary
    /// at its start. All the rules live in [`Self::mark_boundary`]; this only fetches and waits.
    pub(super) async fn boundary_task(self: Arc<Self>, meeting: String, generation: u64) {
        use super::calendar;
        let Some((program, since)) = self.boundary_alive(&meeting, generation) else {
            return;
        };
        let Some(mut current) = calendar::fetch(&program, since)
            .await
            .and_then(|json| calendar::pick(&json, since))
        else {
            return;
        };
        loop {
            if !self
                .boundary_wait(&meeting, generation, current.end - 5 * 60_000)
                .await
            {
                return;
            }
            let window = (
                current.end - 5 * 60_000,
                current.end + calendar::BOUNDARY_SLACK_MS,
            );
            let Some(next) = calendar::fetch_range(&program, window.0, window.1)
                .await
                .and_then(|json| calendar::next_boundary(&json, &current))
            else {
                return;
            };
            if !self
                .boundary_wait(&meeting, generation, next.start - 60_000)
                .await
            {
                return;
            }
            // Still there at the same time? A moved or cancelled event is looked for again.
            let confirmed = calendar::fetch_range(&program, window.0, window.1)
                .await
                .and_then(|json| calendar::next_boundary(&json, &current))
                .filter(|e| e.event_id == next.event_id && e.start == next.start);
            let Some(next) = confirmed else {
                // Moved or cancelled: look again, but not in a tight loop when the times are past.
                tokio::time::sleep(Duration::from_secs(30)).await;
                continue;
            };
            if !self.boundary_wait(&meeting, generation, next.start).await {
                return;
            }
            {
                let mut g = self.inner.lock();
                self.mark_boundary(&mut g, &meeting, &next, now_ms());
            }
            current = next;
        }
    }

    /// Mark a calendar boundary in the running recording when the rule holds (#112): the same,
    /// still running, call-owned and not kept recording, not an interview or local-only, with no
    /// handoff, and the event not already marked. Stores it at once and offers Keep as one.
    pub(super) fn mark_boundary(
        &self,
        g: &mut Inner,
        meeting: &str,
        event: &super::calendar::Event,
        at_ms: i64,
    ) -> bool {
        let Some(r) = g.recording.as_ref() else {
            return false;
        };
        if g.meeting_id.as_deref() != Some(meeting)
            || r.stop.load(Ordering::Relaxed)
            || !r.for_call
            || r.kept
            || r.local
            || Self::guarded(g)
            || g.handoff.is_some()
            || event.declined
        {
            return false;
        }
        let boundary = meetings::Boundary {
            t: g.meeting_offset + r.active().as_secs_f64(),
            at_ms,
            calendar_id: event.calendar_id.clone(),
            event_id: event.event_id.clone(),
            recurring_id: event.recurring_id.clone(),
            ambiguous: event.ambiguous,
        };
        match meetings::add_boundary(g.db.connection(), meeting, &boundary) {
            Ok(true) => {}
            Ok(false) => return false,
            Err(error) => {
                tracing::warn!(event = "split_mark_failed", %error);
                return false;
            }
        }
        g.split_seq += 1;
        g.split_pending = Some(SplitPending {
            generation: g.split_seq,
            meeting: meeting.to_owned(),
            event_id: event.event_id.clone(),
            title: event.title.clone(),
            at: Instant::now(),
        });
        tracing::info!(event = "split_marked");
        self.emit_state(g);
        true
    }

    /// Keep as one (#112): drop the boundary just marked, while the recording still runs.
    pub(super) fn record_keep_together(&self, generation: u64) -> Result<Value, String> {
        let mut g = self.inner.lock();
        let live = g.recording.is_some() && g.finishing_meeting.is_none();
        let Some(p) = g.split_pending.as_ref().filter(|p| {
            live && p.generation == generation && g.meeting_id.as_deref() == Some(&p.meeting)
        }) else {
            return Err("There is no meeting split to undo now.".into());
        };
        let (meeting, event) = (p.meeting.clone(), p.event_id.clone());
        meetings::remove_boundary(g.db.connection(), &meeting, &event)
            .map_err(|e| e.to_string())?;
        g.split_pending = None;
        tracing::info!(event = "split_kept");
        self.emit_state(&g);
        Ok(json!({}))
    }

    /// Apply the finished meeting's boundaries (#112): name each part from its event, then split
    /// under the notes lock so no rolling pass writes across the parts. Returns each new part
    /// with whether it was named from its event. Leaves the meeting whole on any failure.
    pub(super) async fn apply_splits(self: &Arc<Self>, meeting: &str) -> Vec<(NotesJob, bool)> {
        use super::calendar;
        let (list, team) = {
            let g = self.inner.lock();
            let c = g.db.connection();
            (
                meetings::boundaries(c, meeting).unwrap_or_default(),
                meetings::mode(c, meeting) == MeetingMode::TeamMeeting,
            )
        };
        if list.is_empty() {
            return Vec::new();
        }
        let mut named = Vec::new();
        for b in &list {
            let raw = calendar::fetch_raw(&self.gog_program, &b.calendar_id, &b.event_id).await;
            // Declined since the boundary was marked: it names nothing (#203).
            let declined = raw
                .as_deref()
                .and_then(|r| serde_json::from_str::<Value>(r).ok())
                .is_some_and(|v| calendar::declined(&v));
            let raw = raw.filter(|_| !declined);
            let title = raw
                .as_deref()
                .and_then(|r| serde_json::from_str::<Value>(r).ok())
                .and_then(|v| {
                    v["summary"]
                        .as_str()
                        .map(|t| t.trim().chars().take(120).collect::<String>())
                })
                .filter(|t| !t.is_empty());
            let recurrence = team.then(|| {
                if b.ambiguous || declined {
                    String::new()
                } else {
                    b.recurring_id.clone()
                }
            });
            named.push((
                b.event_id.clone(),
                title.is_some(),
                meetings::NewMeeting {
                    title: title.unwrap_or_else(|| format!("Session · {}", local_clock(b.at_ms))),
                    attendees: raw.as_deref().map(calendar::attendees).unwrap_or_default(),
                    attendee_emails: raw
                        .as_deref()
                        .map(calendar::attendee_emails)
                        .unwrap_or_default(),
                    recurrence: recurrence.filter(|r| !r.is_empty() || b.ambiguous || declined),
                    series_id: None,
                },
            ));
        }
        let _serial = self.notes.lock().await;
        let mut guard = self.inner.lock();
        let g = &mut *guard;
        // A split moves stored lines only. The marks stay, for when it is next recorded and stopped.
        if g.unsaved.waiting(meeting) {
            tracing::warn!(event = "split_skipped", reason = "unsaved lines");
            return Vec::new();
        }
        let c = g.db.connection();
        // Keep as one may have removed one while the events were fetched.
        let now = meetings::boundaries(c, meeting).unwrap_or_default();
        let mut parts = Vec::new();
        let mut flags = Vec::new();
        for b in now {
            if let Some((_, from_event, mut new)) =
                named.iter().find(|(id, _, _)| *id == b.event_id).cloned()
            {
                new.series_id = new
                    .recurrence
                    .as_deref()
                    .filter(|r| !r.is_empty())
                    .and_then(|r| items::series_by_recurrence(c, r).ok().flatten())
                    .map(|s| s.id);
                parts.push((b, new));
                flags.push(from_event);
            }
        }
        if parts.is_empty() {
            return Vec::new();
        }
        // Not when another meeting started while the events were fetched.
        let open = g.recording.is_none() && g.resume_meeting.as_deref() == Some(meeting);
        let asked = if open {
            Self::last_message(g, meeting)
        } else {
            Ok(None)
        };
        match meetings::split_at(g.db.connection(), meeting, &parts) {
            Ok(ids) => {
                tracing::info!(event = "split", parts = ids.len() + 1);
                if open
                    && let Some(last) = ids.last()
                    && let Err(error) = asked.and_then(|asked| self.follow_split(g, last, asked))
                {
                    tracing::warn!(%error, "could not open the last part of a split meeting");
                    self.reset_session(g);
                    self.emit("session.reset", json!({}));
                }
                // Registered under the same lock, so no record.start reopens a part first.
                let jobs = ids
                    .iter()
                    .zip(flags)
                    .filter_map(|(id, from_event)| {
                        self.register_notes(g, id, NotesJobKind::Finalize)
                            .map(|job| (job, from_event))
                    })
                    .collect();
                self.emit_state(g);
                jobs
            }
            Err(error) => {
                tracing::warn!(event = "split_failed", %error);
                Vec::new()
            }
        }
    }

    /// `None` when the open chat does not belong to `meeting`, else its newest message, if any:
    /// an earlier split can have moved them all.
    fn last_message(g: &Inner, meeting: &str) -> Result<Option<Option<String>>, String> {
        let Some(chat) = g.chat.conversation_id() else {
            return Ok(None);
        };
        g.db.connection()
            .query_row(
                "SELECT (SELECT id FROM messages WHERE conversation_id=?1
                         ORDER BY timestamp DESC, rowid DESC LIMIT 1)
                 FROM meeting_conversations WHERE conversation_id=?1 AND meeting_id=?2",
                [chat, meeting],
                |r| r.get(0),
            )
            .optional()
            .map_err(|e| e.to_string())
    }

    /// Move the open session to the last part of its split meeting (#203): lines, clock, series,
    /// meeting snapshot, and the chat, which `split_at` moved when its newest message, in
    /// `asked`, belongs to that part. A running answer, attached sources and a waiting screenshot stay.
    fn follow_split(
        &self,
        g: &mut Inner,
        last: &str,
        asked: Option<Option<String>>,
    ) -> Result<(), String> {
        let c = g.db.connection();
        let duration = meetings::get(c, last)
            .map_err(|e| e.to_string())?
            .ok_or("This session no longer exists.")?
            .duration_seconds;
        g.series = items::meeting_series(c, last).map_err(|e| e.to_string())?;
        g.resume_meeting = Some(last.to_owned());
        // Both hold the first part's id, and with it that part's people.
        g.draft_answer = None;
        g.recipe_turn = None;
        if let Some(asked) = asked {
            let moved: Option<String> =
                g.db.connection()
                    .query_row(
                        "SELECT m.conversation_id FROM messages m
                     JOIN meeting_conversations mc ON mc.conversation_id=m.conversation_id
                     WHERE m.id=?1 AND mc.meeting_id=?2",
                        rusqlite::params![asked, last],
                        |r| r.get(0),
                    )
                    .optional()
                    .map_err(|e| e.to_string())?;
            if let Some(chat) = moved {
                let said = conversations::recent_messages(g.db.connection(), &chat, 200)
                    .map_err(|e| e.to_string())?;
                g.chat.move_to(&chat);
                g.conversation.clear();
                for m in said {
                    // The running answer is added when it ends.
                    if m.content.trim().is_empty() || g.chat.reply_row() == Some(m.id.as_str()) {
                        continue;
                    }
                    g.conversation.push(match m.role.as_str() {
                        "user" => Message::user(m.content),
                        _ => Message::assistant(m.content),
                    });
                }
            } else {
                if g.chat.is_streaming() {
                    self.interrupt(g);
                }
                Self::reset_chat(g);
            }
        }
        // The shell takes the new lines only for the meeting it shows.
        self.emit_state(g);
        self.emit("transcript.replaced", json!({"meeting": last}));
        self.load_lines(g, last, duration)?;
        if g.sources.iter().any(super::library::is_snapshot) {
            let source = Self::restored_source(g.db.connection(), last, &g.speaker_names)?;
            Self::replace_restored_source(g, source);
        }
        Ok(())
    }

    /// A call or calendar event was seen while recording: set the sticky flag and store it.
    fn mark_signal(&self, g: &mut Inner) {
        let Some(r) = g.recording.as_mut().filter(|r| !r.signal) else {
            return;
        };
        r.signal = true;
        // Before the meeting row exists, the start block stores the flag.
        if let Some(id) = &g.meeting_id
            && meetings::raise_signal(g.db.connection(), id).is_err()
        {
            tracing::warn!("could not store the meeting signal");
        }
    }

    /// The idle-only refresh skips recordings, so this notices an event that starts mid-meeting.
    /// It never replaces the held event: the title and attendees stay as at start.
    pub async fn calendar_signal_tick(self: &Arc<Self>) {
        let lookup = {
            let mut g = self.inner.lock();
            if !g.settings.calendar_enabled {
                return;
            }
            let Some(lookup) = Self::begin_lookup(&mut g) else {
                return;
            };
            lookup
        };
        let spans = super::calendar::fetch(&self.gog_program, now_ms())
            .await
            .map(|out| super::calendar::spans(&out));
        let mut g = self.inner.lock();
        if let Some(spans) = &spans {
            g.calendar_spans.clone_from(spans);
        }
        self.settle_lookup(&mut g, lookup, &spans.unwrap_or_default());
    }

    /// A lookup on behalf of the meeting recording now (and still without a signal).
    pub(super) fn begin_lookup(g: &mut Inner) -> Option<(String, i64)> {
        let since = g.recording.as_ref().filter(|r| !r.signal)?.since_ms;
        let meeting = g.meeting_id.clone()?;
        g.lookups.entry(meeting.clone()).or_default().pending += 1;
        Some((meeting, since))
    }

    /// Apply a lookup to its own meeting only: 1 when any returned event overlapped that recording
    /// (through its finish, or now); the last one to settle writes the 0 the finish deferred.
    pub(super) fn settle_lookup(
        &self,
        g: &mut Inner,
        (meeting, since): (String, i64),
        spans: &[(i64, i64)],
    ) {
        // Stopped, but its transcript is not finished.
        let stopped = g
            .recording
            .as_ref()
            .filter(|_| g.meeting_id.as_deref() == Some(meeting.as_str()))
            .and_then(|r| r.ended.as_ref())
            .map(|e| e.ms);
        let Some(l) = g.lookups.get_mut(&meeting) else {
            return;
        };
        l.pending -= 1;
        let end = l.ended.or(stopped).unwrap_or_else(now_ms);
        let overlap = spans
            .iter()
            .any(|&(start, stop)| start < end && stop > since);
        l.found |= overlap;
        let settled = (l.pending == 0).then_some(l.ended.is_some() && l.zero_allowed && !l.found);
        if overlap {
            if g.meeting_id.as_deref() == Some(meeting.as_str()) {
                self.mark_signal(g);
            } else if meetings::raise_signal(g.db.connection(), &meeting).is_err() {
                // The row stays NULL, which is never discardable.
                tracing::warn!("could not store the meeting signal");
            }
        }
        if let Some(zero) = settled {
            g.lookups.remove(&meeting);
            if zero
                && meetings::settle_signal_zero(g.db.connection(), &meeting).is_ok()
                && Self::discard_allowed(g, &meeting)
            {
                self.emit("meeting.discardable", json!({"meeting": meeting}));
            }
        }
    }

    /// Stop recording (finishing the meeting), then ask the server to exit.
    pub fn quit(self: &Arc<Self>) {
        // Only the first call: a second one would exit before the first has told what was lost.
        if self.quitting.swap(true, Ordering::AcqRel) {
            return;
        }
        let me = self.clone();
        tokio::spawn(async move {
            {
                let g = &mut *me.inner.lock();
                if let Some(r) = &mut g.recording {
                    me.autoshots_epoch.fetch_add(1, Ordering::AcqRel);
                    r.stop.store(true, Ordering::Relaxed);
                    r.end(&g.call);
                }
            }
            for _ in 0..1200 {
                let done = {
                    let g = me.inner.lock();
                    g.recording.is_none() && g.finishing_meeting.is_none() && g.artifacts.is_empty()
                };
                if done {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
            me.quit_unsaved().await;
            me.shutdown.notify_one();
        });
    }
}
