//! Settings, providers, prompts and profiles.

use super::*;

impl Daemon {
    // ----- settings, providers, prompts ---------------------------------

    /// Every setting as a flat object, defaults included. Secrets are never in it.
    fn settings_map(&self, g: &Inner) -> Result<Map<String, Value>, String> {
        // Round-trip through a scratch database to get the normalised key/value pairs.
        let scratch = Database::in_memory().map_err(|e| e.to_string())?;
        Settings::load(&g.db)
            .map_err(|e| e.to_string())?
            .save(&scratch)
            .map_err(|e| e.to_string())?;
        let all = store::all(scratch.connection()).map_err(|e| e.to_string())?;
        Ok(all
            .into_iter()
            .map(|(key, value)| {
                let typed = match (key.as_str(), value.as_str()) {
                    ("voice_command_phrase", _) => value.into(),
                    (_, "true") => Value::Bool(true),
                    (_, "false") => Value::Bool(false),
                    (key, v) if NUMERIC_SETTINGS.contains(&key) => v
                        .parse::<i64>()
                        .map_or_else(|_| value.clone().into(), Value::from),
                    _ => value.clone().into(),
                };
                (key, typed)
            })
            .collect())
    }

    /// Apply the Nix-declared settings file at start.
    pub fn apply_nix_settings(&self, path: &Path) {
        let Some(nix) = super::nix_settings::read(path) else {
            return;
        };
        let mut g = self.inner.lock();
        match super::nix_settings::apply(&g.db, &nix) {
            Ok(locked) => {
                *self.locked.lock() = locked;
                g.settings = Settings::load(&g.db).unwrap_or_default();
            }
            Err(error) => tracing::warn!(%error, "could not apply Nix settings"),
        }
    }

    /// [`Self::settings_map`] plus `locked`: the keys the app must show disabled.
    pub(super) fn settings_reply(&self, g: &Inner) -> Result<Map<String, Value>, String> {
        let mut all = self.settings_map(g)?;
        all.insert("locked".into(), json!(*self.locked.lock()));
        Ok(all)
    }

    pub(super) fn settings_set(&self, args: protocol::SettingSet) -> Result<Value, String> {
        if args.key == "api_key" {
            return self.set_api_key(args);
        }
        if self.locked.lock().contains(&args.key) {
            return Err(locked_error(&args.key));
        }
        let mut guard = self.inner.lock();
        let g = &mut *guard;
        if !self.settings_map(g)?.contains_key(&args.key) {
            return Err(format!("unknown setting '{}'", args.key));
        }
        let text = match &args.value {
            Value::String(s) => s.clone(),
            Value::Null => String::new(),
            other => other.to_string(),
        };
        // Numbers are clamped into range instead, except the one that decides when audio is deleted.
        let clamped =
            NUMERIC_SETTINGS.contains(&args.key.as_str()) && args.key != "audio_keep_hours";
        if !clamped && !super::nix_settings::valid(&args.key, &text) {
            return Err(format!("invalid value for '{}'", args.key));
        }
        if text.starts_with("custom-") {
            let kind = match args.key.as_str() {
                "chat_provider" | "live_provider" => Some(Kind::Chat),
                "speech_provider" => Some(Kind::Speech),
                _ => None,
            };
            if let Some(kind) = kind
                && credentials::load(&self.vault, kind, &text)?.is_none()
            {
                return Err("This provider no longer exists.".into());
            }
        }
        if args.key == "export_folder" && !text.is_empty() && !Path::new(&text).is_absolute() {
            return Err("Choose an absolute folder.".into());
        }
        if args.key == "voice_commands" && text == "true" {
            if g.settings.voice_check_paused {
                return Err("Resume the voice check before turning on voice commands.".into());
            }
            let enrolled = voice::load(g.db.connection())
                .map_err(|e| e.to_string())?
                .is_some_and(|sample| Some(sample.model.as_str()) == self.model_name());
            if !enrolled {
                return Err("Enroll your voice before turning on voice commands.".into());
            }
        }
        let before = resolve_speech(&g.settings);
        Settings::set(&g.db, &args.key, &text).map_err(|e| e.to_string())?;
        g.settings = Settings::load(&g.db).map_err(|e| e.to_string())?;
        let after = resolve_speech(&g.settings);
        if (g.recording.is_some() || g.dictation.is_some())
            && (before.id != after.id || before.language != after.language)
        {
            self.emit("notice", json!({"text": "Speech engine and language changes apply at the next recording start."}));
        }
        self.auto_stop_disallowed(g); // a mode change can take consent away
        if args.key == "keep_audio" && Self::keeping_is_off(g) {
            self.drop_all_audio(g);
        }
        if g.settings.inactivity_stop_minutes == 0 {
            self.clear_inactivity(g, "off");
        }
        let all = self.settings_reply(g)?;
        self.emit("settings", json!({"settings": all}));
        self.emit_state(g); // a provider or Local-only change flips state.ready
        Ok(json!({}))
    }

    pub(super) fn meeting_language_set(&self, language: String) -> Result<Value, String> {
        // "nb", "NN" and "nb-NO" all mean Norwegian, as in resolve_speech.
        let choice = meetings::chosen_language(&language).map(|code| {
            let base = code
                .split(['-', '_'])
                .next()
                .unwrap_or(code)
                .to_ascii_lowercase();
            if matches!(base.as_str(), "nb" | "nn") {
                "no".to_owned()
            } else {
                base
            }
        });
        let mut g = self.inner.lock();
        // During a New start the open meeting is about to be replaced: a choice now would
        // rewrite that old meeting and then be discarded.
        if g.recording.is_some() && g.meeting_id.is_none() {
            return Err("Wait for recording to start before changing the language.".into());
        }
        let resolved = resolve_speech(&g.settings);
        let model = self
            .speech_config(&g.settings, self.local_now(&g))
            .map_or(resolved.config.model.clone(), |config| config.model);
        let support = choice
            .as_deref()
            .and_then(|code| language_support(&resolved.id, &model, code));
        if let Some(code) = &choice {
            if !LANGUAGES.iter().any(|(known, _)| *known == code.as_str()) {
                return Err(format!("Unknown language: {language}"));
            }
            if support == Some(false) {
                return Err(format!(
                    "language_unsupported: {} cannot transcribe {code}.",
                    resolved.id
                ));
            }
        }
        if let Some(meeting) = g.meeting_id.as_deref().or(g.resume_meeting.as_deref()) {
            meetings::set_language(g.db.connection(), meeting, choice.as_deref().unwrap_or(""))
                .map_err(|e| e.to_string())?;
        }
        let changed = g.meeting_language != choice;
        g.meeting_language = choice;
        if changed && g.recording.is_some() && resolved.id != "parakeet-local" {
            self.emit("notice", json!({"text": "Speech engine and language changes apply at the next recording start."}));
        }
        self.emit_state(&g);
        Ok(json!({}))
    }

    /// Store a key in the vault. It is never read back over the socket.
    fn set_api_key(&self, args: protocol::SettingSet) -> Result<Value, String> {
        let provider = args.provider.ok_or("provider is required")?;
        let remove = args.value.is_null();
        let key = args.value.as_str().unwrap_or_default().trim().to_owned();
        let kind = if ChatProvider::by_id(&provider).is_some() {
            Kind::Chat
        } else if SttProvider::by_id(&provider).is_some() {
            Kind::Speech
        } else {
            return Err(format!("unknown provider '{provider}'"));
        };
        if remove {
            credentials::remove(&self.vault, kind, &provider)?;
            self.emit_state(&self.inner.lock());
            return Ok(json!({}));
        }
        if key.is_empty() {
            return Err("The key is empty. Send null to remove it.".into());
        }
        let mut credential =
            credentials::load(&self.vault, kind, &provider)?.unwrap_or_else(|| match kind {
                Kind::Chat => Credential::chat(&provider, ""),
                Kind::Speech => Credential::speech(&provider, ""),
            });
        credential.api_key = key;
        credentials::save(&self.vault, &credential)?;
        self.emit_state(&self.inner.lock()); // a saved key can make a provider ready
        Ok(json!({}))
    }

    pub(super) fn settings_search(&self, query: &str) -> Result<Value, String> {
        let g = self.inner.lock();
        let query = query.trim().to_lowercase();
        Ok(self
            .settings_map(&g)?
            .into_iter()
            .filter(|(key, _)| !MANAGED_SETTINGS.contains(&key.as_str()))
            .map(|(key, value)| {
                let label = key.replace('_', " ");
                let label = label[..1].to_uppercase() + &label[1..];
                (key, label, value)
            })
            .filter(|(key, label, _)| {
                query.is_empty() || key.contains(&query) || label.to_lowercase().contains(&query)
            })
            .map(|(key, label, value)| json!({"key": key, "label": label, "value": value}))
            .collect())
    }

    pub(super) fn presets_list(&self) -> Value {
        crate::ai::presets::PRESETS.iter().map(|p| {
            let local = p.endpoint.starts_with("http://");
            json!({"preset": p.slug(), "name": p.name, "kind": if p.speech { "speech" } else { "chat" },
                "endpoint": p.endpoint, "model": p.model, "needs_key": !local, "local": local})
        }).collect()
    }

    fn preset(&self, slug: &str) -> Result<Credential, String> {
        crate::ai::presets::PRESETS
            .iter()
            .find(|p| p.slug() == slug)
            .map(|p| p.draft())
            .ok_or_else(|| "Unknown preset.".into())
    }

    fn custom(&self, id: &str) -> Result<Credential, String> {
        if !id.starts_with("custom-") {
            return Err("Unknown provider.".into());
        }
        for kind in [Kind::Chat, Kind::Speech] {
            if let Some(c) = credentials::load(&self.vault, kind, id)?
                && c.custom.is_some()
            {
                return Ok(c);
            }
        }
        Err("Unknown provider.".into())
    }

    pub(super) fn providers_add(&self, a: protocol::ProviderAdd) -> Result<Value, String> {
        let mut c = self.preset(&a.preset)?;
        if let Some(name) = a.name {
            c.custom.as_mut().unwrap().name = name;
        }
        if let Some(key) = a.api_key {
            c.api_key = key.trim().to_owned();
        }
        if let Some(model) = a.model {
            c.model = model;
        }
        if let Some(endpoint) = a.endpoint {
            c.base_url = endpoint;
        }
        fit_auth(&mut c);
        credentials::save(&self.vault, &c)?;
        self.emit("providers.changed", json!({}));
        self.emit_state(&self.inner.lock());
        Ok(json!({"id": c.provider}))
    }

    pub(super) fn providers_update(&self, a: protocol::ProviderUpdate) -> Result<Value, String> {
        let mut c = self.custom(&a.id)?;
        if let Some(name) = a.name {
            c.custom.as_mut().unwrap().name = name;
        }
        if let Some(key) = a.api_key {
            c.api_key = match key {
                Value::Null if c.custom.as_ref().is_some_and(|x| x.auth != "none") => {
                    return Err(
                        "This provider needs an API key; remove the provider instead.".into(),
                    );
                }
                Value::Null => String::new(),
                Value::String(s) => s.trim().to_owned(),
                _ => return Err("API key must be a string or null.".into()),
            };
        }
        if let Some(model) = a.model {
            c.model = model;
        }
        if let Some(endpoint) = a.endpoint {
            c.base_url = endpoint;
            fit_auth(&mut c);
        }
        credentials::save(&self.vault, &c)?;
        self.emit("providers.changed", json!({}));
        self.emit_state(&self.inner.lock());
        Ok(json!({}))
    }

    pub(super) fn providers_remove(&self, id: &str) -> Result<Value, String> {
        let c = self.custom(id)?;
        let mut g = self.inner.lock();
        let used = [
            ("chat_provider", &g.settings.chat_provider),
            ("live_provider", &g.settings.live_provider),
            ("speech_provider", &g.settings.speech_provider),
        ]
        .into_iter()
        .filter(|(_, value)| *value == id)
        .map(|(key, _)| key)
        .collect::<Vec<_>>();
        if let Some(key) = used
            .iter()
            .find(|key| self.locked.lock().contains(&key.to_string()))
        {
            return Err(locked_error(key));
        }
        credentials::remove(&self.vault, c.kind, id)?;
        for key in &used {
            let default = Settings::default();
            let fallback = match *key {
                "chat_provider" => default.chat_provider,
                "live_provider" => default.live_provider,
                _ => default.speech_provider,
            };
            Settings::set(&g.db, key, &fallback).map_err(|e| e.to_string())?;
        }
        if !used.is_empty() {
            g.settings = Settings::load(&g.db).map_err(|e| e.to_string())?;
            self.emit("settings", json!({"settings": self.settings_reply(&g)?}));
            self.emit("notice", json!({"kind": "providers", "text": "The removed provider was in use. Its settings were reset to defaults."}));
        }
        self.emit("providers.changed", json!({}));
        self.emit_state(&g);
        Ok(json!({}))
    }

    pub(super) fn providers_list(&self) -> Value {
        let mut rows: Vec<Value> = CHAT_PROVIDERS
            .iter()
            .map(|p| {
                let has_key = credentials::load(&self.vault, Kind::Chat, p.id)
                    .ok()
                    .flatten()
                    .is_some_and(|c| !c.api_key.trim().is_empty())
                    || (p.id == "ollama-cloud" && external_ollama_key().is_some());
                json!({"id": p.id, "name": p.name, "requires_key": p.requires_key, "has_key": has_key})
            })
            .collect();
        for kind in [Kind::Chat, Kind::Speech] {
            if let Ok(records) = credentials::list(&self.vault, kind) {
                for c in records.into_iter().filter(|c| c.custom.is_some()) {
                    let has_key = !c.api_key.trim().is_empty();
                    let custom = c.custom.as_ref().unwrap();
                    rows.push(json!({"id": c.provider, "name": custom.name, "kind": kind,
                        "custom": true, "model": c.model, "endpoint": c.base_url,
                        "has_key": has_key, "requires_key": custom.auth != "none"}));
                }
            }
        }
        json!(rows)
    }

    pub(super) async fn providers_test(&self, a: protocol::ProviderTest) -> Result<Value, String> {
        if a.preset.is_some() == a.id.is_some() {
            return Err("Choose exactly one preset or provider id.".into());
        }
        if self.local_now(&self.inner.lock()) {
            return Err("Connection tests are unavailable in local-only sessions.".into());
        }
        let mut c = if let Some(preset) = a.preset {
            self.preset(&preset)?
        } else {
            self.custom(a.id.as_deref().unwrap())?
        };
        if let Some(name) = a.name {
            c.custom.as_mut().unwrap().name = name;
        }
        if let Some(key) = a.api_key {
            c.api_key = key.trim().to_owned();
        }
        if let Some(model) = a.model {
            c.model = model;
        }
        if let Some(endpoint) = a.endpoint {
            c.base_url = endpoint;
        }
        fit_auth(&mut c);
        // A missing key or a bad endpoint is a failed test, not a failed request.
        if let Err(e) = c.validate() {
            return Ok(json!({"ok": false, "message": scrub_key(e, &c.api_key)}));
        }
        let config = c.to_config();
        let result = tokio::time::timeout(Duration::from_secs(15), async {
            match c.kind {
                Kind::Chat => {
                    let mut config = config;
                    config.custom.as_mut().unwrap().streaming = false;
                    engine::stream_chat(
                        &engine::client_for(&config),
                        &config,
                        &[Message::user("Reply briefly.")],
                        &TurnContext::default(),
                        Arc::new(watch::channel(false).1),
                        |_| {},
                    )
                    .await
                    .map(|_| ())
                    .or_else(|e| match e {
                        // A reply cut at the length limit still shows that the connection works.
                        engine::ChatError::CutOff => Ok(()),
                        e => Err(e.to_string()),
                    })
                }
                Kind::Speech => {
                    let wav = audio::dsp::encode_wav(&[0.0; 8000])
                        .map_err(|_| "Could not encode test audio.".to_owned())?;
                    // Silence gives no words: a blank transcript is a working connection.
                    match transcription::transcribe(&config, wav, None).await {
                        Ok(_) => Ok(()),
                        Err(transcription::SttError::Protocol(m)) if m == "empty text" => Ok(()),
                        Err(e) => Err(e.to_string()),
                    }
                }
            }
        })
        .await;
        let ok = matches!(result, Ok(Ok(())));
        let message = match result {
            Ok(Ok(())) => "Connection successful.".to_owned(),
            Ok(Err(error)) => scrub_key(error, &c.api_key),
            Err(_) => "Connection timed out.".to_owned(),
        };
        Ok(json!({"ok": ok, "message": message}))
    }

    /// Readiness of every chat provider with the fix for the ones that are not ready.
    pub(super) async fn providers_status(&self) -> Value {
        #[cfg(test)]
        {
            let hold = self.status_hold.lock().take();
            if let Some(hold) = hold {
                let _ = hold.await;
            }
        }
        let rows = CHAT_PROVIDERS.iter().map(|p| async move {
            #[cfg(test)]
            if self.skip_chat_clis.load(Ordering::Relaxed)
                && let Some(cli) = cli_binary(p.id)
            {
                return json!({"id": p.id, "name": p.name, "state": "not_installed",
                    "login": crate::ai::chat::status::login_hint(p.id), "cli": cli});
            }
            let has_key = credentials::load(&self.vault, Kind::Chat, p.id)
                .ok()
                .flatten()
                .is_some_and(|c| !c.api_key.trim().is_empty())
                || (p.id == "ollama-cloud" && external_ollama_key().is_some());
            crate::ai::chat::status::status(p.id, p.name, has_key).await
        });
        json!(futures_util::future::join_all(rows).await)
    }

    pub(super) async fn models_list(&self, provider: &str) -> Result<Value, String> {
        // OpenCode has no default model, yet its list is how one gets picked.
        let config = self
            .provider_config(provider, "")
            .or_else(|| (provider == "opencode").then(|| ProviderConfig::new(provider, "", "")));
        let config =
            config.ok_or("No usable configuration for this provider; set its API key first.")?;
        // Opening the database can wait for another process: not on the connection's reader.
        tokio::task::yield_now().await;
        let models = models::discover(Some(self.db_path.clone()), config, false).await?;
        Ok(json!(models))
    }

    pub(super) fn prompts(&self, args: protocol::PromptArg) -> Result<Value, String> {
        let mut guard = self.inner.lock();
        let g = &mut *guard;
        let mode = MeetingMode::parse(&args.mode)
            .ok_or_else(|| format!("unknown mode '{}'", args.mode))?;
        let name = mode.listen_name();
        let key = match args.kind.as_str() {
            "answer" => None,
            "live_answer" => Some(db::seed::live_answer_key(mode)),
            "follow_up" => Some("smart_follow_ups_prompt".to_owned()),
            "recap" => Some(format!("recap_prompt_{}", recap_suffix(mode))),
            other => return Err(format!("unknown prompt kind '{other}'")),
        };
        let Some(text) = args.text else {
            let current = match key {
                Some(_) => {
                    let s = &g.settings;
                    match args.kind.as_str() {
                        "live_answer" => db::seed::live_answer(g.db.connection(), mode),
                        "follow_up" => s.smart_follow_ups_prompt.clone(),
                        _ => match mode {
                            MeetingMode::General => s.recap_prompt_general.clone(),
                            MeetingMode::Interview => s.recap_prompt_interview.clone(),
                            MeetingMode::TeamMeeting => s.recap_prompt_team.clone(),
                            MeetingMode::Interviewer => s.recap_prompt_interviewer.clone(),
                        },
                    }
                }
                None => store::listen_modes(g.db.connection())
                    .map_err(|e| e.to_string())?
                    .into_iter()
                    .find(|m| m.name == name)
                    .map(|m| m.prompt)
                    .unwrap_or_default(),
            };
            return Ok(json!({"text": current}));
        };
        match key {
            Some(key) => {
                if self.locked.lock().contains(&key) {
                    return Err(locked_error(&key));
                }
                Settings::set(&g.db, &key, &text).map_err(|e| e.to_string())?;
                g.settings = Settings::load(&g.db).unwrap_or_default();
            }
            None => {
                let mode = store::listen_modes(g.db.connection())
                    .map_err(|e| e.to_string())?
                    .into_iter()
                    .find(|m| m.name == name)
                    .ok_or("prompt not found")?;
                store::update_prompt(g.db.connection(), mode.id, &mode.name, &text)
                    .map_err(|e| e.to_string())?;
            }
        }
        Ok(json!({}))
    }

    fn masked_sources(sources: &[Attachment]) -> Vec<Attachment> {
        sources
            .iter()
            .map(|s| {
                if s.id.starts_with("restored-meeting:") {
                    Attachment {
                        name: "[restored meeting]".into(),
                        text: "[restored meeting]".into(),
                        truncated: false,
                        ..s.clone()
                    }
                } else {
                    Attachment {
                        text: "[attachment]".into(),
                        ..s.clone()
                    }
                }
            })
            .collect()
    }

    pub(super) async fn prompts_preview(
        &self,
        args: protocol::PromptsPreview,
    ) -> Result<Value, String> {
        match args.kind.as_str() {
            "recap" => {
                let (meeting, language) = {
                    let g = self.inner.lock();
                    let meeting = g.meeting_id.clone().or_else(|| g.resume_meeting.clone());
                    let language = meeting.as_deref().map_or_else(
                        || g.settings.response_language.clone(),
                        |m| {
                            meeting_answer_language(
                                g.db.connection(),
                                m,
                                &g.settings.response_language,
                            )
                        },
                    );
                    (meeting, language)
                };
                let (system, user) =
                    recap::preview_prompts(&self.db_path, meeting.as_deref(), &language).await?;
                Ok(json!({"system": system, "user": user}))
            }
            "live" => {
                let g = self.inner.lock();
                let (notes, transcript) = if let Some(m) = g.meeting_id.as_deref() {
                    let has_notes = !meetings::chunks(g.db.connection(), m)
                        .unwrap_or_default()
                        .is_empty();
                    let has_transcript = !g.transcript.is_empty();
                    (
                        if has_notes { "[notes]" } else { "" },
                        if has_transcript { "[transcript]" } else { "" },
                    )
                } else {
                    ("[notes]", "[transcript]")
                };
                let citations = !notes.is_empty() || !transcript.is_empty();
                let sources = Self::masked_sources(&g.sources);
                let mut system = self.system_prompt_with_sources(
                    &g, false, true, notes, transcript, citations, false, &sources,
                );
                if let Some(name) = self.project_folder_name(&g) {
                    system.push_str(&format!("\n\nProject folder: {name}"));
                }
                if Self::guarded(&g) {
                    system.push_str("\n\n");
                }
                Ok(json!({"system": system, "user": "[transcript]"}))
            }
            "recipe" => {
                let id = args.recipe.ok_or("recipe is required")?;
                let g = self.inner.lock();
                let c = g.db.connection();
                let recipe = recipes::get(c, id)
                    .map_err(|e| e.to_string())?
                    .ok_or("That recipe no longer exists.")?;
                let user = recipe.prompt.trim().to_owned();
                let meeting = g.meeting_id.as_deref().or(g.resume_meeting.as_deref());
                let (cite, notes, transcript) = self.cite_window(&g, None);
                let notes_arg = if notes.is_empty() { "" } else { "[notes]" };
                let transcript_arg = if transcript.is_empty() {
                    ""
                } else {
                    "[transcript]"
                };
                let sources = Self::masked_sources(&g.sources);
                let mut system = self.system_prompt_with_sources(
                    &g,
                    false,
                    false,
                    notes_arg,
                    transcript_arg,
                    !cite.is_empty(),
                    false,
                    &sources,
                );
                let project = self
                    .project_folder_name(&g)
                    .map(|name| format!("Project folder: {name}"));
                let context = if let Some(m) = meeting {
                    let notes = self.notes_get_in(&g, m)?;
                    let open = items::list(c, items::Scope::Meeting(m), Some("open"))
                        .map_err(|e| e.to_string())?;
                    let typed = typed_notes::list(c, m).map_err(|e| e.to_string())?;
                    recipe_context(
                        notes["text"].as_str().unwrap_or_default(),
                        &open,
                        &typed,
                        true,
                    )
                } else {
                    recipe_context("[notes]", &[], &[], true)
                };
                let extra = match (project, context) {
                    (Some(p), Some(e)) => Some(format!("{p}\n\n{e}")),
                    (p, e) => p.or(e),
                };
                if let Some(extra) = extra {
                    system = format!("{system}\n\n{extra}");
                }
                // As the first provider in the order gets it.
                if let Some(config) = self.chat_config(&g.settings, self.local_now(&g)) {
                    system.push_str(cli::research_text(
                        &config.id,
                        self.research_tools_enabled(&g, false, false).is_some(),
                    ));
                }
                if Self::guarded(&g) {
                    system.push_str("\n\n");
                }
                Ok(json!({"system": system, "user": user}))
            }
            other => Err(format!("unknown preview kind '{other}'")),
        }
    }

    /// Restore a prompt to its built-in text.
    pub(super) fn prompts_reset(&self, args: protocol::PromptArg) -> Result<Value, String> {
        let mode = MeetingMode::parse(&args.mode)
            .ok_or_else(|| format!("unknown mode '{}'", args.mode))?;
        let text = match args.kind.as_str() {
            "answer" => db::seed::DEFAULT_LISTEN_MODES
                .iter()
                .find(|m| m.name == mode.listen_name())
                .map_or(db::seed::DEFAULT_SYSTEM_PROMPT, |m| m.prompt),
            "live_answer" => db::seed::default_live_answer(mode),
            "follow_up" => FOLLOW_UP_PROMPT,
            "recap" => match mode {
                MeetingMode::General => RECAP_PROMPT_GENERAL,
                MeetingMode::Interview => RECAP_PROMPT_INTERVIEW,
                MeetingMode::TeamMeeting => RECAP_PROMPT_TEAM,
                MeetingMode::Interviewer => RECAP_PROMPT_INTERVIEWER,
            },
            other => return Err(format!("unknown prompt kind '{other}'")),
        };
        self.prompts(protocol::PromptArg {
            text: Some(text.to_owned()),
            ..args
        })?;
        Ok(json!({"text": text}))
    }

    pub(super) fn profiles(&self, cmd: &str, args: Value) -> Result<Value, String> {
        let g = self.inner.lock();
        let c = g.db.connection();
        let all = profiles::list(c).map_err(|e| e.to_string())?;
        let find = |name: &str| {
            all.iter()
                .find(|p| p.name == name.trim())
                .ok_or_else(|| "No such profile.".to_owned())
        };
        match cmd {
            "profiles.list" => {
                let selected = profiles::selected(c).ok().flatten().map(|p| p.id);
                all.iter()
                    .map(|p| {
                        let documents: Vec<_> = profiles::documents(c, &p.id)
                            .map_err(|e| e.to_string())?
                            .into_iter()
                            .map(|d| json!({"id": d.id, "name": d.name, "chars": d.text.chars().count()}))
                            .collect();
                        Ok(json!({"id": p.id, "name": p.name, "selected": Some(&p.id) == selected.as_ref(),
                                  "personal_context": p.personal_context, "meeting_context": p.meeting_context,
                                  "documents": documents,
                                  "project_folder": profiles::folder(c, &p.id).map_err(|e| e.to_string())?}))
                    })
                    .collect::<Result<Vec<_>, String>>()
                    .map(Value::from)
            }
            "profiles.save" => {
                let a: protocol::ProfileSave = parse(args)?;
                let old = find(&a.name).ok();
                let id = old.map_or_else(|| uuid::Uuid::new_v4().to_string(), |p| p.id.clone());
                profiles::save(
                    c,
                    &profiles::Profile {
                        id: id.clone(),
                        name: a.name,
                        personal_context: a
                            .personal_context
                            .or(old.map(|p| p.personal_context.clone()))
                            .unwrap_or_default(),
                        meeting_context: a
                            .meeting_context
                            .or(old.map(|p| p.meeting_context.clone()))
                            .unwrap_or_default(),
                    },
                )?;
                Ok(json!({"id": id}))
            }
            "profiles.select" => {
                // An empty name selects No context.
                let name = parse::<protocol::NameArg>(args)?.name;
                let id = if name.trim().is_empty() {
                    None
                } else {
                    Some(find(&name)?.id.clone())
                };
                profiles::select(c, id.as_deref())?;
                Ok(json!({}))
            }
            "profiles.rename" => {
                let a: protocol::ProfileRename = parse(args)?;
                let mut p = find(&a.name)?.clone();
                if all
                    .iter()
                    .any(|o| o.id != p.id && o.name == a.new_name.trim())
                {
                    return Err("A profile with that name already exists.".into());
                }
                p.name = a.new_name;
                profiles::save(c, &p)?;
                Ok(json!({}))
            }
            "profiles.folder" => {
                let a: protocol::ProfileFolder = parse(args)?;
                let path = profiles::set_folder(c, &find(&a.name)?.id, &a.path)?;
                Ok(json!({"project_folder": path}))
            }
            "profiles.watch_rules" => {
                let a: protocol::NameArg = parse(args).map_err(|_| "Provide a profile name.")?;
                Ok(json!(profiles::watch_rules(c, &find(&a.name)?.id)))
            }
            "profiles.set_watch_rules" => {
                #[derive(serde::Deserialize)]
                struct SetWatchRules {
                    name: String,
                    rules: Vec<profiles::WatchRule>,
                }
                let a: SetWatchRules =
                    parse(args).map_err(|_| "Provide a profile name and valid watch rules.")?;
                profiles::set_watch_rules(c, &find(&a.name)?.id, &a.rules)?;
                Ok(json!({}))
            }
            "profiles.detach" => {
                let a: protocol::ProfileDetach = parse(args)?;
                let removed = profiles::remove_document(c, &find(&a.name)?.id, a.id)
                    .map_err(|e| e.to_string())?;
                if removed {
                    Ok(json!({}))
                } else {
                    Err("No such document.".into())
                }
            }
            _ => {
                let name = parse::<protocol::NameArg>(args)?.name;
                profiles::delete(c, &find(&name)?.id).map_err(|e| e.to_string())?;
                Ok(json!({}))
            }
        }
    }

    /// Import a file and store its text, not its path, with the profile.
    pub(super) async fn profiles_attach(&self, args: Value) -> Result<Value, String> {
        let a: protocol::ProfileAttach = parse(args)?;
        let id = {
            let g = self.inner.lock();
            profiles::list(g.db.connection())
                .map_err(|e| e.to_string())?
                .into_iter()
                .find(|p| p.name == a.name.trim())
                .ok_or("No such profile.")?
                .id
        };
        let item = tokio::task::spawn_blocking(move || context::import(Path::new(&a.path)))
            .await
            .map_err(|e| e.to_string())??;
        if item.image.is_some() {
            return Err("Attach a PDF, text or Markdown file.".into());
        }
        let doc = profiles::add_document(
            self.inner.lock().db.connection(),
            &id,
            &item.name,
            &item.text,
        )
        .map_err(|e| e.to_string())?;
        Ok(
            json!({"id": doc, "name": item.name, "chars": item.text.chars().count(), "truncated": item.truncated}),
        )
    }
}
