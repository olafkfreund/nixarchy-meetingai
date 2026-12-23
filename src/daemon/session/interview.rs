//! Interviewer mode: candidates and questions.

use super::*;

impl Daemon {
    // ----- interviewer mode ---------------------------------------------

    /// Choose the session's candidate and apply their local-only flag to the chain builders.
    pub(super) fn set_candidate(&self, g: &mut Inner, id: Option<String>) {
        self.elig_gen.fetch_add(1, Ordering::AcqRel);
        let local = id
            .as_deref()
            .and_then(|id| candidates::get(g.db.connection(), id).ok().flatten())
            .is_some_and(|c| c.local_only);
        g.candidate = id;
        self.local_only.store(local, Ordering::Relaxed);
        if local {
            // Nothing of a local-only meeting is kept: revoke now and delete what was kept.
            let kept = [
                g.audio_writer.as_ref().map(|w| w.meeting().to_owned()),
                g.meeting_id.clone(),
                g.finishing_meeting.clone(),
            ];
            for meeting in kept.into_iter().flatten() {
                self.drop_audio(g, &meeting);
            }
            self.autoshots_epoch.fetch_add(1, Ordering::AcqRel);
            let was_on = g.autoshots.as_ref().is_some_and(|a| !a.at_limit);
            g.autoshots = None;
            if was_on {
                self.emit_state(g);
                self.emit("notice", json!({"text": "Automatic screenshots stopped: this meeting no longer allows them."}));
            }
        }
    }

    pub(super) fn candidate_get(&self, id: &str) -> Result<Value, String> {
        let g = self.inner.lock();
        let c = g.db.connection();
        let candidate = candidates::get(c, id)
            .map_err(|e| e.to_string())?
            .ok_or("No such candidate.")?;
        let documents: Vec<Value> = candidates::documents(c, id)
            .map_err(|e| e.to_string())?
            .iter()
            .map(|d| json!({"id": d.id, "kind": d.kind, "name": d.name, "chars": d.text.chars().count()}))
            .collect();
        let questions = candidates::questions(c, id).map_err(|e| e.to_string())?;
        Ok(json!({"candidate": candidate, "documents": documents, "questions": questions}))
    }

    pub(super) async fn candidate_attach(
        &self,
        a: protocol::CandidateAttach,
    ) -> Result<Value, String> {
        if !matches!(a.kind.as_str(), "cv" | "job") {
            return Err("Attach a 'cv' or a 'job' description.".into());
        }
        let path = a.path;
        let item = tokio::task::spawn_blocking(move || context::import(Path::new(&path)))
            .await
            .map_err(|e| e.to_string())??;
        if item.image.is_some() {
            return Err("Attach a PDF, text or Markdown file.".into());
        }
        let g = self.inner.lock();
        let c = g.db.connection();
        candidates::get(c, &a.id)
            .map_err(|e| e.to_string())?
            .ok_or("No such candidate.")?;
        let doc = candidates::add_document(
            c,
            &a.id,
            &a.kind,
            &item.name,
            &item.text,
            Some(&item.bytes),
            &item.mime,
        )
        .map_err(|e| e.to_string())?;
        Ok(
            json!({"id": doc.id, "kind": doc.kind, "name": doc.name, "chars": item.text.chars().count()}),
        )
    }

    /// One typed-model call for 8-12 questions; any whose `source` is not a verbatim quote is dropped.
    pub(super) async fn questions_generate(&self, candidate: &str) -> Result<Value, String> {
        let (config, documents) = {
            let g = self.inner.lock();
            let c = g.db.connection();
            let target = candidates::get(c, candidate)
                .map_err(|e| e.to_string())?
                .ok_or("No such candidate.")?;
            let documents = candidates::documents(c, candidate).map_err(|e| e.to_string())?;
            if documents.is_empty() {
                return Err("Attach a CV or a job description first.".into());
            }
            // The CV goes to the model: the target's own flag decides, not only the session's.
            let local = target.local_only || self.local_only.load(Ordering::Relaxed);
            let config = self
                .chat_config(&g.settings, local)
                .ok_or_else(|| no_model(local))?;
            (config, documents)
        };
        let mut prompt = String::from(
            "Write 8 to 12 interview questions for the candidate from the documents below. Reply with only a JSON array of objects {\"text\", \"source\", \"competency\"}, in the order to ask them. `source` must be an exact, verbatim quote from one document that the question is based on.\n",
        );
        for d in &documents {
            prompt.push_str(&format!("\n=== {} ({}) ===\n{}\n", d.name, d.kind, d.text));
        }
        let context = TurnContext {
            system: Some("You help an interviewer prepare. You only write questions; you never assess the candidate.".into()),
            images: Vec::new(),
            research: None,
        };
        let reply = tokio::time::timeout(
            Duration::from_secs(120),
            engine::stream_chat(
                &engine::client_for(&config),
                &config,
                &[Message::user(prompt)],
                &context,
                Arc::new(watch::channel(false).1),
                |_| {},
            ),
        )
        .await
        .map_err(|_| "The model took too long to write questions.".to_owned())?
        .map_err(|e| e.to_string())?;
        #[derive(serde::Deserialize)]
        struct Generated {
            text: String,
            source: String,
            competency: Option<String>,
        }
        let (open, close) = (reply.find('['), reply.rfind(']'));
        let generated: Vec<Generated> = match (open, close) {
            (Some(a), Some(b)) if a < b => serde_json::from_str(&reply[a..=b]),
            _ => Ok(Vec::new()),
        }
        .map_err(|e| format!("The model's questions could not be read: {e}"))?;
        // A quote of 4+ words found in a document, ignoring case, line breaks and soft hyphens.
        let normalized: Vec<String> = documents.iter().map(|d| normalize(&d.text)).collect();
        let grounded = |source: &str| {
            let source = normalize(source);
            source.split(' ').count() >= 4 && normalized.iter().any(|d| d.contains(&source))
        };
        let total = generated.len();
        let usable: Vec<Generated> = generated
            .into_iter()
            .take(12)
            .filter(|q| {
                !q.text.trim().is_empty()
                    && grounded(q.source.trim())
                    && !judges(&q.text, q.competency.as_deref())
            })
            .collect();
        let dropped = total - usable.len();
        let mut kept = Vec::new();
        // The old questions go only when new ones replace them, all in one transaction.
        if !usable.is_empty() {
            let g = self.inner.lock();
            let tx =
                g.db.connection()
                    .unchecked_transaction()
                    .map_err(|e| e.to_string())?;
            candidates::clear_unused_generated(&tx, candidate).map_err(|e| e.to_string())?;
            for q in usable {
                kept.push(
                    candidates::add_question(
                        &tx,
                        candidate,
                        q.text.trim(),
                        q.source.trim(),
                        q.competency.as_deref(),
                    )
                    .map_err(|e| e.to_string())?,
                );
            }
            tx.commit().map_err(|e| e.to_string())?;
        }
        self.emit("questions.updated", json!({"candidate": candidate}));
        Ok(json!({"questions": kept, "dropped": dropped}))
    }

    pub(super) fn questions(&self, cmd: &str, args: Value) -> Result<Value, String> {
        let g = self.inner.lock();
        let c = g.db.connection();
        let err = |e: crate::db::DbError| e.to_string();
        let candidate = match cmd {
            "questions.add" => {
                let a: protocol::QuestionAdd = parse(args)?;
                candidates::get(c, &a.candidate)
                    .map_err(err)?
                    .ok_or("No such candidate.")?;
                let q = candidates::add_question(
                    c,
                    &a.candidate,
                    &a.text,
                    a.source.as_deref().unwrap_or("manual"),
                    a.competency.as_deref(),
                )
                .map_err(err)?;
                self.emit("questions.updated", json!({"candidate": a.candidate}));
                return Ok(json!(q));
            }
            "questions.update" => {
                let a: protocol::QuestionUpdate = parse(args)?;
                if let Some(status) = &a.patch.status
                    && !matches!(status.as_str(), "planned" | "asked" | "covered" | "skipped")
                {
                    return Err("Status must be planned, asked, covered or skipped.".into());
                }
                if !candidates::update_question(c, &a.id, &a.patch).map_err(err)? {
                    return Err("No such question.".into());
                }
                let q = candidates::question(c, &a.id).map_err(err)?;
                self.emit(
                    "questions.updated",
                    json!({"candidate": q.as_ref().map(|q| &q.candidate_id)}),
                );
                return Ok(json!(q));
            }
            "questions.reorder" => {
                let a: protocol::QuestionReorder = parse(args)?;
                candidates::reorder(c, &a.candidate, &a.ids).map_err(err)?;
                a.candidate
            }
            _ => {
                let id = parse::<protocol::IdArg>(args)?.id;
                let q = candidates::question(c, &id)
                    .map_err(err)?
                    .ok_or("No such question.")?;
                candidates::delete_question(c, &id).map_err(err)?;
                q.candidate_id
            }
        };
        self.emit("questions.updated", json!({"candidate": candidate}));
        Ok(json!({}))
    }

    /// Remove the candidate and everything about their interview.
    pub(super) fn candidate_delete(&self, id: &str) -> Result<Value, String> {
        let mut guard = self.inner.lock();
        self.candidate_delete_in(&mut guard, id)
    }

    pub(super) fn candidate_delete_in(&self, g: &mut Inner, id: &str) -> Result<Value, String> {
        let candidate = candidates::get(g.db.connection(), id)
            .map_err(|e| e.to_string())?
            .ok_or("No such candidate.")?;
        if let Some(m) = &candidate.meeting_id {
            Self::check_meeting_delete(g, m)?;
        }
        // Let in-flight notes and exports finish before deleting the interview.
        let Ok(_serial) = self.notes.try_lock() else {
            return Err(
                "Notes are still being written for this interview. Try again shortly.".into(),
            );
        };
        let Ok(_exporting) = self.exporting.try_lock() else {
            return Err("A meeting is being exported. Try again shortly.".into());
        };
        self.delete_candidate_rows(g, &candidate)
    }

    pub(super) fn delete_candidate_rows(
        &self,
        g: &mut Inner,
        candidate: &candidates::Candidate,
    ) -> Result<Value, String> {
        let id = &candidate.id;
        candidates::delete_all(g.db.connection(), id).map_err(|e| e.to_string())?;
        if let Some(meeting) = &candidate.meeting_id {
            self.drop_audio(g, meeting);
        }
        // The session may hold the interview's sources and chat (or its question bank in prompts).
        if g.candidate.as_deref() == Some(id)
            || (candidate.meeting_id.is_some() && g.resume_meeting == candidate.meeting_id)
        {
            self.reset_session(g);
            self.emit("session.reset", json!({}));
        }
        self.emit_state(g);
        Ok(json!({}))
    }

    /// Mark the planned question the interviewer's last two mic lines most resemble as asked: at
    /// least 60% of its words (3 or more) were said. A question read out over two lines still counts.
    pub(super) fn cover_question(&self, g: &Inner) {
        let Some(candidate) = &g.candidate else {
            return;
        };
        let c = g.db.connection();
        let mut said: Vec<&str> = g
            .transcript
            .iter()
            .rev()
            .filter(|e| e.who == "me")
            .take(2)
            .map(|e| e.text.as_str())
            .collect();
        said.reverse();
        let said = tokens(&said.join(" "));
        let best = candidates::questions(c, candidate)
            .unwrap_or_default()
            .into_iter()
            .filter(|q| q.status == "planned")
            .filter_map(|q| {
                let words = tokens(&q.text);
                let mut rest: Vec<&String> = said.iter().collect();
                let shared = words
                    .iter()
                    .filter(|w| {
                        rest.iter()
                            .position(|r| r == w)
                            .map(|i| rest.swap_remove(i))
                            .is_some()
                    })
                    .count();
                (words.len() >= 3).then(|| (shared as f64 / words.len() as f64, q.id))
            })
            .filter(|(score, _)| *score >= 0.6)
            .max_by(|a, b| a.0.total_cmp(&b.0));
        if let Some((_, id)) = best {
            let patch = candidates::QuestionPatch {
                status: Some("asked".into()),
                ..Default::default()
            };
            if candidates::update_question(c, &id, &patch).unwrap_or(false) {
                self.emit("questions.updated", json!({"candidate": candidate}));
            }
        }
    }
}
