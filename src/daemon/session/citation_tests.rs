//! Tests for citations.

use super::*;

fn daemon() -> Arc<Daemon> {
    let root = std::env::temp_dir().join(format!("nm-cite-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&root).unwrap();
    Daemon::new(Options {
        db_path: root.join("t.db"),
        vault_dir: root,
        capture: false,
    })
    .unwrap()
}

#[test]
fn window_keeps_newest_notes_and_maps_labels_to_saved_lines() {
    let d = daemon();
    let mut g = d.inner.lock();
    let c = g.db.connection();
    let meeting = meetings::start(c, "Test", "", "en", None, MeetingMode::General).unwrap();
    let first = meetings::add_line(c, &meeting, "them", Some(0), "first", 2.0, 3.0).unwrap();
    let next = meetings::add_line(c, &meeting, "them", Some(0), "next", 12.0, 13.0).unwrap();
    meetings::add_chunk(
        c,
        &meeting,
        &meetings::NoteChunk {
            t0: 0.0,
            t1: 9.0,
            body: "x".repeat(6000),
            ..Default::default()
        },
    )
    .unwrap();
    meetings::add_chunk(
        c,
        &meeting,
        &meetings::NoteChunk {
            t0: 10.0,
            t1: 20.0,
            body: "newest".into(),
            ..Default::default()
        },
    )
    .unwrap();
    g.meeting_id = Some(meeting);
    g.transcript.push(Entry {
        text: "first".into(),
        who: "them",
        speaker: Some(0),
        id: Some(first),
        pending: None,
        t0: 2.0,
    });
    g.transcript.push(Entry {
        text: "unsaved".into(),
        who: "them",
        speaker: Some(0),
        id: None,
        pending: None,
        t0: 8.0,
    });
    g.transcript.push(Entry {
        text: "next".into(),
        who: "them",
        speaker: Some(0),
        id: Some(next.clone()),
        pending: None,
        t0: 12.0,
    });
    let (sources, notes, transcript) = d.cite_window(&g, None);
    assert!(notes.contains("[N1] (0:10–0:20) newest"));
    assert!(!notes.contains("[N2]") && !notes.contains(&"x".repeat(5900)));
    assert_eq!(
        sources
            .iter()
            .find(|(label, _)| label == "N1")
            .unwrap()
            .1
            .id,
        next
    );
    assert!(transcript.contains("[1] Speaker 1: first"));
    assert!(transcript.contains("Speaker 1: unsaved"));
    assert!(!transcript.contains("[2] Speaker 1: unsaved"));
    assert!(transcript.contains("[2] Speaker 1: next"));
    assert_eq!(
        sources.iter().find(|(label, _)| label == "2").unwrap().1.id,
        next
    );
    g.meeting_id = None;
    assert!(d.cite_window(&g, None).1.is_empty());
}

#[test]
fn quoted_line_is_first_citation_without_duplicating_recent_speech() {
    let d = daemon();
    let mut g = d.inner.lock();
    let (meeting, old, past_id, recent, entries) = {
        let c = g.db.connection();
        let meeting = meetings::start(c, "Current", "", "en", None, MeetingMode::General).unwrap();
        let old = meetings::add_line(c, &meeting, "them", None, "old words", 0.0, 1.0).unwrap();
        let mut entries = Vec::new();
        for i in 1..=21 {
            let id = meetings::add_line(
                c,
                &meeting,
                "them",
                None,
                &format!("line {i}"),
                i as f64,
                i as f64 + 1.0,
            )
            .unwrap();
            entries.push(Entry {
                text: format!("line {i}"),
                who: "them",
                speaker: None,
                id: Some(id),
                pending: None,
                t0: i as f64,
            });
        }
        let past = meetings::start(c, "Past", "", "en", None, MeetingMode::General).unwrap();
        let past_id = meetings::add_line(c, &past, "them", None, "past words", 0.0, 1.0).unwrap();
        let recent = meetings::line(c, entries.last().unwrap().id.as_deref().unwrap())
            .unwrap()
            .unwrap();
        (meeting, old, past_id, recent, entries)
    };
    g.meeting_id = Some(meeting);
    g.transcript = entries;
    for id in [&old, &past_id] {
        let quote = meetings::line(g.db.connection(), id).unwrap().unwrap();
        let (sources, _, transcript) = d.cite_window(&g, Some(quote));
        assert_eq!(
            sources.iter().find(|(label, _)| label == "1").unwrap().1.id,
            *id
        );
        assert!(transcript.contains("[1]"));
        assert_eq!(cited_sources("See [1].", &sources)[0].id, *id);
    }
    let (sources, _, transcript) = d.cite_window(&g, Some(recent.clone()));
    assert_eq!(
        sources
            .iter()
            .filter(|(_, source)| source.id == recent.id)
            .count(),
        1
    );
    assert_eq!(transcript.matches(&recent.text).count(), 1);
}

#[test]
fn citations_accept_only_offered_labels_in_first_use_order() {
    let d = daemon();
    let mut g = d.inner.lock();
    for label in ["1", "2", "N1"] {
        g.cite.push((
            label.into(),
            Source {
                kind: "line",
                id: label.into(),
                t0: 0.0,
                t1: 0.0,
                speaker: String::new(),
                snippet: String::new(),
            },
        ));
    }
    assert!(cited_sources("`arr[1]` and arr[2]\n```\nx[1]\n```", &g.cite).is_empty());
    let found = cited_sources("[N1] [3] [2] [N1] [1] [N99] [2] [123]", &g.cite);
    assert_eq!(
        found.iter().map(|s| s.id.as_str()).collect::<Vec<_>>(),
        ["N1", "2", "1"]
    );
}

#[test]
fn interviewer_completion_emits_sources_and_clears_them_on_failure_or_interrupt() {
    let d = daemon();
    let mut events = d.subscribe();
    {
        let mut g = d.inner.lock();
        g.settings.meeting_mode = MeetingMode::Interviewer;
        assert!(Daemon::guarded(&g));
        let g = &mut *g;
        g.chat.begin(Some(&g.db), "question").unwrap();
        g.chat.append_delta("Grounded [1].");
        g.turn = 1;
        g.cite.push((
            "1".into(),
            Source {
                kind: "line",
                id: "saved".into(),
                t0: 2.0,
                t1: 3.0,
                speaker: "Speaker 1".into(),
                snippet: "quote".into(),
            },
        ));
    }
    d.finish_turn(1, Ok(()), true);
    let first = events.try_recv().unwrap();
    let second = events.try_recv().unwrap();
    assert_eq!(first["event"], "answer.sources");
    assert_eq!(first["sources"][0]["id"], "saved");
    assert_eq!(second["event"], "answer.done");
    let now = d.now_get();
    assert_eq!(now["turn"], 1);
    assert_eq!(now["cite_max"], 1);
    assert_eq!(now["cite_notes"], 0);
    assert_eq!(now["sources"][0]["id"], "saved");
    let conversation = {
        let g = d.inner.lock();
        let id = g.chat.conversation_id().unwrap().to_owned();
        let rows = conversations::messages(g.db.connection(), &id).unwrap();
        let saved: Value =
            serde_json::from_str(rows.last().unwrap().sources.as_deref().unwrap()).unwrap();
        assert_eq!(saved["sources"][0]["id"], "saved");
        assert_eq!(saved["cite_max"], 1);
        assert_eq!(saved["cite_notes"], 0);
        id
    };
    let mut replay = d.subscribe();
    {
        let mut g = d.inner.lock();
        d.restore_chat(&mut g, &conversation).unwrap();
    }
    let history = replay.try_recv().unwrap();
    assert_eq!(history["event"], "history");
    assert_eq!(history["rows"][1]["sources"][0]["id"], "saved");
    assert!(history["rows"][0].get("sources").is_none());
    {
        let mut g = d.inner.lock();
        let g = &mut *g;
        g.chat.begin(Some(&g.db), "another").unwrap();
        g.turn = 2;
    }
    d.finish_turn(2, Err("failed".into()), true);
    assert!(d.now_get()["sources"].as_array().unwrap().is_empty());
    {
        let mut g = d.inner.lock();
        g.cite.push((
            "1".into(),
            Source {
                kind: "line",
                id: "saved".into(),
                t0: 0.0,
                t1: 0.0,
                speaker: String::new(),
                snippet: String::new(),
            },
        ));
        let first = g.cite[0].1.clone();
        g.answer_sources.push(first);
        d.interrupt(&mut g);
        assert!(g.cite.is_empty() && g.answer_sources.is_empty());
    }
}
