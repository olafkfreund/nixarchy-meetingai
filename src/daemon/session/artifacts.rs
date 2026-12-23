//! Screenshots, exports and the files of a finished meeting.

use super::*;

impl Daemon {
    pub(super) async fn delete_screenshot(&self, id: i64) -> Result<Value, String> {
        let _serial = self.notes.lock().await;
        let exporting = self.exporting.lock().await;
        let db_path = self.db_path.clone();
        let (meeting, exported, mut export_error) = tokio::task::spawn_blocking(move || {
            let db = Database::open(&db_path).map_err(|e| e.to_string())?;
            let c = db.connection();
            let shot = screenshots::get(c, id)
                .map_err(|e| e.to_string())?
                .ok_or("Screenshot not found.")?;
            let tracked = exports::tracked(c, &shot.meeting_id).map_err(|e| e.to_string())?;
            let folder = tracked
                .as_ref()
                .map(|export| PathBuf::from(&export.dir))
                .filter(|path| std::fs::symlink_metadata(path).is_ok_and(|meta| meta.is_dir()));
            // Another row with the same bytes may own this file; its next export renumbers them.
            let shared = screenshots::list(c, &shot.meeting_id)
                .map_err(|e| e.to_string())?
                .iter()
                .any(|row| row.id != id && row.data == shot.data);
            let export_error = tracked
                .as_ref()
                .filter(|_| folder.is_some() && !shared)
                .and_then(|tracked| {
                    export::remove_tracked_shot(
                        tracked,
                        &shot.meeting_id,
                        &export::sha256(&shot.data),
                    )
                    .err()
                })
                .map(|error| error.to_string());
            screenshots::delete(c, id).map_err(|e| e.to_string())?;
            Ok::<_, String>((shot.meeting_id, folder, export_error))
        })
        .await
        .map_err(|e| e.to_string())??;
        drop(exporting);
        if let Some(folder) = exported {
            let (auto_export, root) = {
                let g = self.inner.lock();
                (
                    g.settings.export_meetings,
                    PathBuf::from(g.settings.export_folder.trim()),
                )
            };
            let mut same_root = folder.parent() == Some(root.as_path());
            if !same_root && let Some(parent) = folder.parent() {
                same_root = match (
                    tokio::fs::canonicalize(parent).await,
                    tokio::fs::canonicalize(root).await,
                ) {
                    (Ok(parent), Ok(root)) => parent == root,
                    _ => false,
                };
            }
            if !same_root {
                // Exporting now would copy the whole meeting into the new folder.
                export_error.get_or_insert(format!(
                    "The notes in {} still mention this screenshot.",
                    folder.display()
                ));
            } else if !auto_export {
                export_error.get_or_insert("The exported notes still mention this screenshot until you export the meeting again.".into());
            } else if let Err(error) = self.export_meeting(&meeting).await {
                export_error.get_or_insert(error);
            }
        }
        {
            let mut g = self.inner.lock();
            if g.autoshots.as_ref().is_some_and(|a| a.meeting == meeting) {
                let count = screenshots::count_auto(g.db.connection(), &meeting)
                    .map_err(|e| e.to_string())?;
                let a = g.autoshots.as_mut().unwrap();
                if a.at_limit && count < 60 {
                    self.autoshots_epoch.fetch_add(1, Ordering::AcqRel);
                    g.autoshots = None;
                } else {
                    a.count = count;
                }
                self.emit_state(&g);
            }
        }
        Ok(match export_error {
            Some(error) => json!({"export_error": error}),
            None => json!({}),
        })
    }

    pub(super) async fn export_meeting(&self, meeting: &str) -> Result<PathBuf, String> {
        let _exporting = self.exporting.lock().await;
        let (root, db_path) = {
            let g = self.inner.lock();
            let root = g.settings.export_folder.trim();
            if root.is_empty() {
                return Err("Choose an export folder first.".into());
            }
            if !Path::new(root).is_absolute() {
                return Err("Choose an absolute folder.".into());
            }
            (PathBuf::from(root), self.db_path.clone())
        };
        let id = meeting.to_owned();
        tokio::task::spawn_blocking(move || {
            let db = Database::open_existing(&db_path).map_err(|e| e.to_string())?;
            let snapshot = db
                .connection()
                .unchecked_transaction()
                .map_err(|e| e.to_string())?;
            let c = &snapshot;
            type Row = (String, String, Option<String>, i64, String, String, String);
            let row: Option<Row> = c
                .query_row(
                    "SELECT title, started_at, ended_at, duration_seconds, mode, datetime('now'),
                                date(started_at, 'localtime')
                         FROM meetings WHERE id = ?1",
                    [&id],
                    |r| {
                        Ok((
                            r.get(0)?,
                            r.get(1)?,
                            r.get(2)?,
                            r.get(3)?,
                            r.get(4)?,
                            r.get(5)?,
                            r.get(6)?,
                        ))
                    },
                )
                .optional()
                .map_err(|e| e.to_string())?;
            let (title, started, ended, seconds, mode, exported, date) =
                row.ok_or("Meeting not found.")?;
            let candidate = candidates::for_meeting(c, &id).map_err(|e| e.to_string())?;
            let docs = if let Some(candidate) = &candidate {
                candidates::documents(c, &candidate.id)
                    .map_err(|e| e.to_string())?
                    .into_iter()
                    .map(|d| match d.original {
                        Some(data) => Doc { name: d.name, data },
                        None => Doc {
                            name: format!("{}.md", d.name),
                            data: d.text.into_bytes(),
                        },
                    })
                    .collect()
            } else {
                Vec::new()
            };
            let summary = match meetings::recap(c, &id).map_err(|e| e.to_string())? {
                Some(r) if r.has_content() => r.content,
                _ => meetings::chunks(c, &id)
                    .map_err(|e| e.to_string())?
                    .into_iter()
                    .map(|chunk| chunk.body)
                    .collect::<Vec<_>>()
                    .join("\n\n"),
            };
            let items = items::list(c, items::Scope::Meeting(&id), None)
                .map_err(|e| e.to_string())?
                .into_iter()
                .map(|i| Item {
                    kind: i.kind,
                    text: i.text,
                    owner: i.owner,
                    due: i.due,
                    status: i.status,
                    minor: i.minor,
                    filed: i.filed,
                })
                .collect();
            let names = meetings::speaker_names(c, &id).map_err(|e| e.to_string())?;
            let lines = meetings::lines(c, &id)
                .map_err(|e| e.to_string())?
                .into_iter()
                .map(|l| Line {
                    at: l.start_time,
                    speaker: meetings::label(&names, &l.who, l.speaker),
                    text: l.text,
                })
                .collect();
            let shots = screenshots::list(c, &id)
                .map_err(|e| e.to_string())?
                .into_iter()
                .map(|s| Shot {
                    taken_at: s.taken_at,
                    automatic: s.question == "[auto]",
                    question: s.question,
                    mime: s.mime,
                    data: s.data,
                })
                .collect();
            let previous = exports::tracked(c, &id).map_err(|e| e.to_string())?;
            // The privacy rule of `meetings::recent_corrections`: no names from interviews.
            let attendees =
                if matches!(mode.as_str(), "interview" | "interviewer") || candidate.is_some() {
                    Vec::new()
                } else {
                    meetings::attendees(c, &id).map_err(|e| e.to_string())?
                };
            let series = match items::meeting_series(c, &id).map_err(|e| e.to_string())? {
                Some(s) => items::series_get(c, &s)
                    .map_err(|e| e.to_string())?
                    .map(|s| s.name),
                None => None,
            };
            let tags = export::tags(&mode, series.as_deref());
            let export = Export {
                meeting_id: id.clone(),
                title,
                date,
                start: format!("{}Z", started.replace(' ', "T")),
                end: ended.map_or_else(String::new, |v| format!("{}Z", v.replace(' ', "T"))),
                duration: format!(
                    "{:02}:{:02}:{:02}",
                    seconds / 3600,
                    seconds / 60 % 60,
                    seconds % 60
                ),
                mode,
                attendees,
                series,
                tags,
                candidate: candidate.as_ref().map(|c| c.name.clone()),
                local_only: candidate.as_ref().is_some_and(|c| c.local_only),
                exported: format!("{}Z", exported.replace(' ', "T")),
                summary,
                items,
                lines,
                shots,
                docs,
                typed: typed_notes::list(c, &id)
                    .map_err(|e| e.to_string())?
                    .into_iter()
                    .map(|n| (n.t, n.text))
                    .collect(),
            };

            snapshot.commit().map_err(|e| e.to_string())?;
            let c = db.connection();
            let placed = export::place_tracked(&root, previous.as_ref(), &export)
                .map_err(|e| e.to_string())?;
            let folder = placed.path();
            // Remember the folder before filling it, so a failed fill never orphans it.
            let write_id =
                exports::begin_write(c, &id, &folder.to_string_lossy(), placed.verified())
                    .map_err(|e| e.to_string())?;
            let ownership = placed.fill(&export).map_err(|e| e.to_string())?;
            exports::publish(c, &id, &write_id, &ownership).map_err(|e| e.to_string())?;
            Ok::<_, String>(folder.to_owned())
        })
        .await
        .map_err(|e| e.to_string())?
        .inspect(|path| self.emit("export.done", json!({"meeting": meeting, "path": path})))
    }

    #[cfg(test)]
    pub(super) async fn finish_meeting_artifacts(
        self: &Arc<Self>,
        meeting: &str,
        export: bool,
        regenerate: bool,
    ) {
        let (job, named, language) = {
            let mut g = self.inner.lock();
            let kind = if regenerate {
                NotesJobKind::Regenerate
            } else {
                NotesJobKind::Finalize
            };
            let job = self.register_notes(&mut g, meeting, kind).unwrap();
            (
                job,
                g.named_meeting.as_deref() == Some(meeting),
                g.settings.response_language.clone(),
            )
        };
        self.write_meeting_artifacts(job, export, named, &language)
            .await;
    }

    /// Name the meeting, then summarise what is left and consolidate every chunk.
    pub(super) async fn write_meeting_artifacts(
        &self,
        mut job: NotesJob,
        export: bool,
        named: bool,
        fallback_language: &str,
    ) -> bool {
        let meeting = job.meeting.as_str();
        let regenerate = job.kind == NotesJobKind::Regenerate;
        let _serial = self.notes.lock().await;
        let (chain, language, body, local, interview, said, original_title) = {
            let mut g = self.inner.lock();
            let local = job.local(&mut g);
            let c = g.db.connection();
            let names = meetings::speaker_names(c, meeting).unwrap_or_default();
            (
                local
                    .as_ref()
                    .ok()
                    .map_or_else(Vec::new, |local| self.chain(&g.settings, false, *local)),
                meeting_answer_language(c, meeting, fallback_language),
                meetings::transcript_excerpt(c, meeting, 6000, &names).unwrap_or_default(),
                local,
                meetings::mode(c, meeting) == MeetingMode::Interviewer
                    || candidates::for_meeting(c, meeting).ok().flatten().is_some(),
                candidates::said(c, meeting),
                meetings::get(c, meeting)
                    .ok()
                    .flatten()
                    .map(|row| (row.title, row.line_count)),
            )
        };
        let finalize = || async {
            {
                let g = self.inner.lock();
                let c = g.db.connection();
                // Regenerate never merges items; it only clears `draft` on items it extracted
                // for the first time, so they carry over like any other.
                let _ = if team_items(c, meeting) && !regenerate {
                    recap::reconcile(c, meeting)
                } else {
                    items::finalize(c, meeting)
                };
            }
            self.emit("items.updated", json!({"meeting": meeting}));
            let (enabled, has_folder) = {
                let g = self.inner.lock();
                (
                    g.settings.export_meetings,
                    !g.settings.export_folder.trim().is_empty(),
                )
            };
            if export && enabled {
                if !has_folder {
                    self.emit("export.folder_needed", json!({"meeting": meeting}));
                } else if let Err(error) = self.export_meeting(meeting).await {
                    self.meeting_error(meeting, format!("Could not export the meeting: {error}"));
                }
            }
        };
        let authorize = |config: &ProviderConfig| job.authorize(config);
        let on_fallback = |result: &recap::Attempted| self.emit_fallback("recap", result);
        let provider = chain
            .split_first()
            .map(|(config, fallbacks)| recap::NotesProvider {
                config,
                fallbacks,
                authorize: &authorize,
                on_fallback: &on_fallback,
            });
        if !regenerate
            && !named
            && !body.trim().is_empty()
            && let Some((original_title, lines)) = original_title
            && lines >= MIN_TITLE_LINES
            && !chain.is_empty()
            && let Some(mut result) = titling::request_title(&chain, &authorize, &body).await
        {
            let title = neutral_title(std::mem::take(&mut result.text), interview, &said);
            let g = self.inner.lock();
            let _ = g.db.connection().execute(
                "UPDATE meetings SET title=?2 WHERE id=?1 AND title=?3",
                rusqlite::params![meeting, title, original_title],
            );
            self.emit_fallback("title", &result);
        }
        let mut saved_status = None;
        let result = recap::generate_attempt(
            &self.db_path,
            meeting,
            provider.as_ref().ok_or_else(|| match local {
                Ok(true) => no_model(true),
                Ok(false) => recap::NO_RECAP_PROVIDER.into(),
                Err(error) => error,
            }),
            &language,
            regenerate,
            !regenerate,
            |status| {
                if status == "ready" {
                    Self::refresh_restored_source(&mut self.inner.lock(), meeting);
                }
                if status == "pending" {
                    self.emit(
                        "notes.attempt_started",
                        json!({"meeting": meeting, "status": status}),
                    );
                } else {
                    saved_status = Some(status);
                }
            },
        )
        .await;
        if chat_leaves(&chain) {
            self.emit_state(&self.inner.lock());
        }
        let written = result.is_ok();
        if let Err(error) = result {
            self.meeting_error(
                meeting,
                format!("Could not write the meeting notes: {error}"),
            );
        }
        finalize().await;
        // Release the job before announcing completion so Retry can run immediately.
        job.saved_status = saved_status;
        drop(_serial);
        drop(job);
        written
    }
}
