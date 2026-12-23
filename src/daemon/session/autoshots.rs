//! Automatic screenshots.

use super::*;

impl Daemon {
    pub(super) fn auto_allowed(&self, g: &Inner, meeting: &str, generation: u64) -> bool {
        self.autoshots_epoch.load(Ordering::Acquire) == generation
            && g.meeting_id.as_deref() == Some(meeting)
            && g.recording
                .as_ref()
                .is_some_and(|r| !r.stop.load(Ordering::Relaxed))
            && !self.local_now(g)
            && (!Self::guarded(g) || g.consent)
            && g.autoshots
                .as_ref()
                .is_some_and(|a| a.meeting == meeting && a.generation == generation && !a.at_limit)
    }

    pub(super) fn auto_eligible(
        g: &Inner,
        target: &Target,
        present: bool,
    ) -> Result<(), &'static str> {
        if Self::paused(g) {
            return Err("paused");
        }
        if !g.call.present || g.call.call != "call" {
            return Err("no_call");
        }
        if g.call.window_state != "bound" {
            return Err(if g.call.window_state == "ambiguous" {
                "ambiguous"
            } else {
                "no_window"
            });
        }
        if Target::Window(g.call.window.clone()) != *target || !present {
            return Err("window_closed");
        }
        if !g.call.showing {
            return Err("not_showing");
        }
        if g.stopping.is_some() {
            return Err("countdown");
        }
        Ok(())
    }

    pub(super) fn sync_auto_pause(g: &mut Inner) {
        let cause = g.autoshots.as_ref().and_then(|a| {
            // A sticky cause is cleared only by what ended it (unlock, re-bind, a stored capture).
            a.paused
                .filter(|c| matches!(*c, "locked" | "hidden_not_updating" | "window_closed"))
                .or_else(|| Self::auto_eligible(g, &a.target, true).err())
        });
        if let Some(a) = g.autoshots.as_mut()
            && a.paused != cause
        {
            a.paused = cause;
            tracing::info!(
                event = "autoshots_pause",
                reason = cause.unwrap_or("resumed"),
                origin = "daemon"
            );
        }
    }

    fn auto_clear_pause(&self, meeting: &str, generation: u64, cause: &str) {
        let paused = self.inner.lock().autoshots.as_ref().and_then(|a| a.paused);
        if paused == Some(cause) {
            self.auto_pause(meeting, generation, None);
        }
    }

    pub(super) fn auto_pause(&self, meeting: &str, generation: u64, cause: Option<&'static str>) {
        let mut g = self.inner.lock();
        if let Some(a) = g.autoshots.as_mut()
            && a.meeting == meeting
            && a.generation == generation
            && a.paused != cause
        {
            a.paused = cause;
            tracing::info!(
                event = "autoshots_pause",
                reason = cause.unwrap_or("resumed"),
                origin = "daemon"
            );
            self.emit_state(&g);
        }
    }

    async fn auto_hyprctl(&self, what: &str) -> Result<serde_json::Value, String> {
        #[cfg(test)]
        return self
            .auto_hyprctl
            .lock()
            .as_ref()
            .map(|f| f(what))
            .ok_or("test hyprctl not injected".into());
        #[cfg(not(test))]
        {
            let out = capture_deadline(
                tokio::process::Command::new("hyprctl")
                    .args([what, "-j"])
                    .kill_on_drop(true)
                    .output(),
            )
            .await?
            .map_err(|e| e.to_string())?;
            if !out.status.success() {
                return Err("hyprctl failed".into());
            }
            serde_json::from_slice(&out.stdout).map_err(|e| e.to_string())
        }
    }

    pub(super) async fn auto_window(
        &self,
        target: &Target,
    ) -> Result<Option<serde_json::Value>, String> {
        let Target::Window(id) = target;
        Ok(self
            .auto_hyprctl("clients")
            .await?
            .as_array()
            .and_then(|clients| {
                clients
                    .iter()
                    .find(|c| c["stableId"].as_str() == Some(id)) // callWindow is the stableId grim -T takes, not the address
                    .cloned()
            }))
    }

    async fn auto_visible(&self, client: &serde_json::Value) -> Result<bool, String> {
        let Some(workspace) = client["workspace"]["id"].as_i64() else {
            return Ok(false);
        };
        Ok(self
            .auto_hyprctl("monitors")
            .await?
            .as_array()
            .is_some_and(|monitors| {
                monitors.iter().any(|m| {
                    m["activeWorkspace"]["id"].as_i64() == Some(workspace)
                        || m["specialWorkspace"]["id"].as_i64() == Some(workspace)
                })
            }))
    }

    pub(in crate::daemon) async fn auto_poll_lock(&self) {
        if self.inner.lock().autoshots.is_none() {
            return;
        }
        let state = self.auto_lock_state().await;
        let mut seen = self.lock_seen.lock();
        let changed = seen.replace(state) != Some(state);
        drop(seen);
        if changed {
            self.elig_gen.fetch_add(1, Ordering::AcqRel);
        }
        let current = {
            let g = self.inner.lock();
            g.autoshots
                .as_ref()
                .map(|a| (a.meeting.clone(), a.generation))
        };
        if let Some((meeting, generation)) = current {
            if state == LockState::Unlocked {
                // Every poll: a capture's own lock check can pause without the poll seeing a change.
                self.auto_clear_pause(&meeting, generation, "locked");
            } else if changed {
                self.auto_pause(&meeting, generation, Some("locked"));
            }
        }
    }

    fn auto_stop_if_disallowed(&self, meeting: &str, generation: u64) -> bool {
        let mut g = self.inner.lock();
        g.autoshots
            .as_ref()
            .is_some_and(|a| a.meeting == meeting && a.generation == generation)
            && g.meeting_id.as_deref() == Some(meeting)
            && self.auto_stop_disallowed(&mut g)
    }

    /// Stop capture, and say so, if the live meeting no longer allows it.
    pub(super) fn auto_stop_disallowed(&self, g: &mut Inner) -> bool {
        let running = g.autoshots.as_ref().is_some_and(|a| !a.at_limit)
            && g.recording
                .as_ref()
                .is_some_and(|r| !r.stop.load(Ordering::Relaxed));
        if !running || !(self.local_now(g) || (Self::guarded(g) && !g.consent)) {
            return false;
        }
        self.autoshots_epoch.fetch_add(1, Ordering::AcqRel);
        g.autoshots = None;
        self.emit_state(g);
        self.emit(
            "notice",
            json!({"text": "Automatic screenshots stopped: this meeting no longer allows them."}),
        );
        true
    }

    pub(super) fn schedule_auto(self: &Arc<Self>, g: &Inner, delay: Duration) {
        let Some(a) = &g.autoshots else { return };
        if !self.auto_allowed(g, &a.meeting, a.generation) {
            return;
        }
        #[cfg(test)]
        self.auto_schedules.lock().push(delay);
        let (me, meeting, generation) = (self.clone(), a.meeting.clone(), a.generation);
        tokio::spawn(async move {
            tokio::time::sleep(delay).await;
            me.auto_capture_once(&meeting, generation).await;
        });
    }

    pub(super) fn auto_timer(self: &Arc<Self>) {
        let (meeting, generation) = {
            let g = self.inner.lock();
            let Some(a) = &g.autoshots else { return };
            (a.meeting.clone(), a.generation)
        };
        let me = self.clone();
        tokio::spawn(async move {
            let mut tick = tokio::time::interval(Duration::from_secs(300));
            tick.tick().await;
            loop {
                tick.tick().await;
                if me.auto_stop_if_disallowed(&meeting, generation)
                    || !me.auto_allowed(&me.inner.lock(), &meeting, generation)
                {
                    break;
                }
                me.auto_capture_once(&meeting, generation).await;
            }
        });
    }

    async fn auto_lock_state(&self) -> LockState {
        #[cfg(test)]
        return match self.auto_unlocked.lock().as_ref().map(|f| f()) {
            Some(true) => LockState::Unlocked,
            Some(false) => LockState::Locked,
            None => LockState::Unknown,
        };
        #[cfg(not(test))]
        {
            let Ok(Ok(output)) = capture_deadline(
                tokio::process::Command::new("hyprctl")
                    .arg("locked")
                    .kill_on_drop(true)
                    .output(),
            )
            .await
            else {
                return LockState::Unknown;
            };
            lock_state(
                output.status.success(),
                &String::from_utf8_lossy(&output.stdout),
            )
        }
    }

    fn auto_capture_failed(&self, meeting: &str, generation: u64, _reason: &str) {
        tracing::warn!(
            event = "autoshots_capture_failed",
            reason = "capture_error",
            origin = "daemon"
        );
        let mut g = self.inner.lock();
        if let Some(a) = g.autoshots.as_mut()
            && a.meeting == meeting
            && a.generation == generation
            && !a.warned
        {
            a.warned = true;
            self.emit(
                "notice",
                json!({"text": "Automatic screenshots could not capture; none are being saved."}),
            );
        }
    }

    async fn auto_image(&self, target: &Target) -> Result<(Vec<u8>, Vec<u8>), String> {
        #[cfg(test)]
        return self
            .auto_capture
            .lock()
            .as_ref()
            .map(|f| f(target))
            .unwrap_or_else(|| Err("test capture not injected".into()));
        #[cfg(not(test))]
        {
            let fingerprint = capture(target, true).await?;
            let image = capture(target, false).await?;
            Ok((image, fingerprint))
        }
    }

    pub(super) async fn auto_capture_once(&self, meeting: &str, generation: u64) {
        if self.auto_stop_if_disallowed(meeting, generation) {
            return;
        }
        let (target, previous) = {
            let mut g = self.inner.lock();
            if !self.auto_allowed(&g, meeting, generation) {
                return;
            }
            let a = g.autoshots.as_mut().unwrap();
            if a.last_capture
                .is_some_and(|t| t.elapsed() < Duration::from_secs(3))
            {
                return;
            }
            a.last_capture = Some(Instant::now());
            (a.target.clone(), a.last_fingerprint.clone())
        };
        match self.auto_lock_state().await {
            LockState::Unlocked => {}
            LockState::Locked => {
                self.auto_pause(meeting, generation, Some("locked"));
                return;
            }
            LockState::Unknown => {
                self.auto_pause(meeting, generation, Some("locked"));
                self.auto_capture_failed(meeting, generation, "lock state unknown");
                return;
            }
        }
        let client = match self.auto_window(&target).await {
            Ok(client) => client,
            Err(error) => {
                self.auto_capture_failed(meeting, generation, &error);
                return;
            }
        };
        let elig_gen = self.elig_gen.load(Ordering::Acquire);
        let eligible = {
            let g = self.inner.lock();
            if !self.auto_allowed(&g, meeting, generation) {
                return;
            }
            Self::auto_eligible(&g, &target, client.is_some())
        };
        if let Err(cause) = eligible {
            self.auto_pause(meeting, generation, Some(cause));
            return;
        }
        let visible = match self.auto_visible(client.as_ref().unwrap()).await {
            Ok(visible) => visible,
            Err(error) => {
                self.auto_capture_failed(meeting, generation, &error);
                return;
            }
        };
        let (image, fingerprint) = match self.auto_image(&target).await {
            Ok(image) => image,
            Err(error) => {
                self.auto_capture_failed(meeting, generation, &error);
                return;
            }
        };
        if !visible {
            tokio::time::sleep(Duration::from_secs(1)).await;
            let second = match self.auto_image(&target).await {
                Ok((_, fingerprint)) => fingerprint,
                Err(error) => {
                    self.auto_capture_failed(meeting, generation, &error);
                    return;
                }
            };
            if fingerprint == second {
                self.auto_pause(meeting, generation, Some("hidden_not_updating"));
                return;
            }
        }
        // A pause clears only once a capture passes, so a hidden, frozen window logs one cause, not two per tick.
        if same_frame(&previous, &fingerprint) {
            // An unchanged visible frame proves only that the window is repainting.
            if visible {
                self.auto_clear_pause(meeting, generation, "hidden_not_updating");
            }
            return;
        }
        match self.auto_lock_state().await {
            LockState::Unlocked => {}
            LockState::Locked => {
                self.auto_pause(meeting, generation, Some("locked"));
                return;
            }
            LockState::Unknown => {
                self.auto_pause(meeting, generation, Some("locked"));
                self.auto_capture_failed(meeting, generation, "lock state unknown");
                return;
            }
        }
        let mut g = self.inner.lock();
        if self.elig_gen.load(Ordering::Acquire) != elig_gen
            || !self.auto_allowed(&g, meeting, generation)
            || Self::auto_eligible(&g, &target, client.is_some()).is_err()
        {
            return;
        }
        let at = g.meeting_offset + g.recording.as_ref().unwrap().active().as_secs_f64();
        if let Err(error) = screenshots::add(
            g.db.connection(),
            meeting,
            at,
            "[auto]",
            "image/png",
            &image,
        ) {
            drop(g);
            self.auto_capture_failed(meeting, generation, &error.to_string());
            return;
        }
        let a = g.autoshots.as_mut().unwrap();
        if a.paused.take().is_some() {
            tracing::info!(
                event = "autoshots_pause",
                reason = "resumed",
                origin = "daemon"
            );
        }
        a.last_fingerprint = fingerprint;
        a.count += 1;
        if a.count >= 60 {
            a.at_limit = true;
            self.emit(
                "notice",
                json!({"text": "Automatic screenshots stopped at 60 captures."}),
            );
        }
        self.emit_state(&g);
    }

    pub(super) async fn auto_start(self: &Arc<Self>) -> Result<Value, String> {
        self.auto_start_at(self.auto_start_received(), None).await
    }

    pub async fn auto_start_at(
        self: &Arc<Self>,
        epoch: u64,
        origin: Option<&str>,
    ) -> Result<Value, String> {
        if matches!(origin, Some("mcp" | "agent")) {
            return Err("not allowed for agents".into());
        }
        if epoch != self.autoshots_epoch.load(Ordering::Acquire) {
            return Err("Recording changed while choosing the area.".into());
        }
        let (meeting, target) = {
            let g = self.inner.lock();
            if let Some(a) = &g.autoshots
                && a.paused != Some("window_closed")
            {
                return Err(if a.at_limit {
                    "This meeting has reached its limit of 60 automatic screenshots."
                } else {
                    "Automatic screenshots are already on."
                }
                .into());
            }
            let Some(r) = &g.recording else {
                return Err("Start recording first.".into());
            };
            if r.stop.load(Ordering::Relaxed) {
                return Err("Start recording first.".into());
            }
            if self.local_now(&g) {
                return Err("local_only: automatic screenshots are unavailable.".into());
            }
            if Self::guarded(&g) && !g.consent {
                return Err(
                    "consent_required: Tell the candidate screenshots may be captured.".into(),
                );
            }
            let meeting = g.meeting_id.clone().ok_or("Start recording first.")?;
            let count =
                screenshots::count_auto(g.db.connection(), &meeting).map_err(|e| e.to_string())?;
            if count >= 60 {
                return Err(
                    "This meeting has reached its limit of 60 automatic screenshots.".into(),
                );
            }
            if !g.call.present || g.call.call != "call" {
                return Err("not in a call".into());
            }
            if g.call.schema < 2 {
                return Err("meeting-mode is too old".into());
            }
            if g.call.window_state == "ambiguous" {
                return Err("several possible windows".into());
            }
            if g.call.window_state != "bound" || g.call.window.is_empty() {
                return Err("no meeting window".into());
            }
            (meeting, Target::Window(g.call.window.clone()))
        };
        if self
            .auto_window(&target)
            .await
            .map_err(|_| "no meeting window")?
            .is_none()
        {
            return Err("no meeting window".into());
        }
        let mut g = self.inner.lock();
        if self.autoshots_epoch.load(Ordering::Acquire) != epoch
            || g.autoshots
                .as_ref()
                .is_some_and(|a| a.paused != Some("window_closed"))
            || g.meeting_id.as_deref() != Some(meeting.as_str())
            || g.recording
                .as_ref()
                .is_none_or(|r| r.stop.load(Ordering::Relaxed))
            || self.local_now(&g)
            || (Self::guarded(&g) && !g.consent)
            || g.call.schema < 2
            || !g.call.present
            || g.call.call != "call"
            || g.call.window_state != "bound"
            || Target::Window(g.call.window.clone()) != target
        {
            return Err("Recording changed while binding the window.".into());
        }
        let count =
            screenshots::count_auto(g.db.connection(), &meeting).map_err(|e| e.to_string())?;
        if count >= 60 {
            return Err("This meeting has reached its limit of 60 automatic screenshots.".into());
        }
        let generation = self.autoshots_epoch.fetch_add(1, Ordering::AcqRel) + 1;
        g.autoshots = Some(AutoShots {
            meeting,
            target,
            paused: None,
            generation,
            count,
            last_fingerprint: Vec::new(),
            last_capture: None,
            at_limit: false,
            warned: false,
        });
        self.emit_state(&g);
        drop(g);
        self.auto_timer();
        Ok(json!({}))
    }

    pub(super) fn auto_stop(&self) -> Value {
        let mut g = self.inner.lock();
        self.autoshots_epoch.fetch_add(1, Ordering::AcqRel);
        g.autoshots = None;
        self.emit_state(&g);
        json!({})
    }
}
