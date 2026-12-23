//! Tests for provider routing.

use super::*;

fn ids(v: Vec<(String, String)>) -> Vec<String> {
    v.into_iter().map(|(i, _)| i).collect()
}

#[test]
fn typed_order_and_model_apply_to_the_chosen_provider_only() {
    let plan = plan_chain("claude-sub", "sonnet", false, |_| true);
    assert_eq!(
        ids(plan.clone()),
        [
            "claude-sub",
            "agy-sub",
            "opencode",
            "codex-sub",
            "ollama-cloud",
            "ollama"
        ]
    );
    assert_eq!(plan[0].1, "sonnet");
    assert_eq!(plan[1].1, "");
}

#[tokio::test]
async fn muted_mic_is_zeroed_and_the_remote_channel_kept() {
    let root = std::env::temp_dir().join(format!("nixarchy-mute-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&root).unwrap();
    let d = Daemon::new(Options {
        db_path: root.join("t.db"),
        vault_dir: root.clone(),
        capture: false,
    })
    .unwrap();
    let mut frames = [0.5, -0.5, 0.25, -0.25];
    d.route_audio(&mut frames);
    assert_eq!(frames, [0.5, -0.5, 0.25, -0.25]);
    d.inner.lock().mic = false;
    d.route_audio(&mut frames);
    assert_eq!(frames, [0.0, -0.5, 0.0, -0.25]);
}

#[tokio::test]
async fn profiles_documents_live_prompt_reset_and_overlay_settings() {
    let root = std::env::temp_dir().join(format!("nixarchy-r5-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&root).unwrap();
    let d = Daemon::new(Options {
        db_path: root.join("t.db"),
        vault_dir: root.clone(),
        capture: false,
    })
    .unwrap();
    let call = |cmd: &'static str, args: Value| {
        let d = d.clone();
        async move { d.handle(cmd, args, None).await }
    };
    call(
        "profiles.save",
        json!({"name": "Role", "personal_context": "I write Rust", "meeting_context": "Platform"}),
    )
    .await
    .unwrap();
    // A save without the optional fields keeps the stored text.
    call("profiles.save", json!({"name": "Role"}))
        .await
        .unwrap();
    let big = "a".repeat(40_000);
    for (name, text) in [
        ("cv.txt", "CV: five years of Rust"),
        ("jd.md", big.as_str()),
    ] {
        let path = root.join(name);
        std::fs::write(&path, text).unwrap();
        call("profiles.attach", json!({"name": "Role", "path": path}))
            .await
            .unwrap();
    }
    assert!(
        call(
            "profiles.attach",
            json!({"name": "Nope", "path": root.join("cv.txt")})
        )
        .await
        .is_err()
    );
    call("profiles.select", json!({"name": "Role"}))
        .await
        .unwrap();
    let list = call("profiles.list", json!({})).await.unwrap();
    assert_eq!(list[0]["selected"], true);
    assert_eq!(list[0]["personal_context"], "I write Rust");
    assert_eq!(list[0]["documents"][0]["name"], "jd.md");
    assert_eq!(list[0]["documents"][1]["chars"], 22);

    let (typed, live) = {
        let g = d.inner.lock();
        (
            {
                let (_, n, t) = d.cite_window(&g, None);
                d.system_prompt(&g, false, false, &n, &t, false, false)
            },
            {
                let (_, n, t) = d.cite_window(&g, None);
                d.system_prompt(&g, false, true, &n, &t, false, false)
            },
        )
    };
    // Newest document first, the budget is respected and the cut is disclosed.
    assert!(typed.find("jd.md").unwrap() < typed.find("cv.txt").unwrap_or(usize::MAX));
    assert!(live.contains(db::seed::DEFAULT_LIVE_ANSWER));
    assert!(live.contains(ResponseLength::Short.instruction()));
    assert!(live.contains("I write Rust") && live.contains("jd.md"));
    assert!(!typed.contains(db::seed::DEFAULT_LIVE_ANSWER));
    assert!(!typed.contains(ResponseLength::Short.instruction()));
    assert!(typed.contains(db::seed::DEFAULT_SYSTEM_PROMPT));
    assert!(
        !d.system_prompt(&d.inner.lock(), true, false, "", "", false, false)
            .contains("jd.md")
    );

    // Team meetings never queue an automatic answer, even for a question.
    {
        let mut g = d.inner.lock();
        g.settings.meeting_mode = MeetingMode::TeamMeeting;
        g.settings.auto_response = AutoResponse::Pauses;
        Daemon::completed_turn(&mut g, 1, Some("What do you think about this?".into()));
        assert!(g.pending_question.is_none());
        g.settings.meeting_mode = MeetingMode::General;
        Daemon::completed_turn(&mut g, 1, Some("What do you think about this?".into()));
        assert!(g.pending_question.is_some());
        g.pending_question = None;
    }

    // Prompts: live_answer is editable per mode and resets to the default.
    for (kind, mode) in [
        ("live_answer", "interview"),
        ("answer", "general"),
        ("recap", "general"),
        ("follow_up", "general"),
        ("answer", "team_meeting"),
        ("recap", "team_meeting"),
        ("live_answer", "team_meeting"),
        ("answer", "interviewer"),
        ("recap", "interviewer"),
        ("live_answer", "interviewer"),
    ] {
        let before = call("prompts.get", json!({"mode": mode, "kind": kind}))
            .await
            .unwrap()["text"]
            .clone();
        call(
            "prompts.set",
            json!({"mode": mode, "kind": kind, "text": "mine"}),
        )
        .await
        .unwrap();
        assert_eq!(
            call("prompts.get", json!({"mode": mode, "kind": kind}))
                .await
                .unwrap()["text"],
            "mine"
        );
        call("prompts.reset", json!({"mode": mode, "kind": kind}))
            .await
            .unwrap();
        assert_eq!(
            call("prompts.get", json!({"mode": mode, "kind": kind}))
                .await
                .unwrap()["text"],
            before
        );
    }
    assert!(
        call("prompts.reset", json!({"mode": "general", "kind": "x"}))
            .await
            .is_err()
    );

    // Rename, detach and delete.
    call("profiles.save", json!({"name": "Other"}))
        .await
        .unwrap();
    assert!(
        call(
            "profiles.rename",
            json!({"name": "Other", "new_name": "Role"})
        )
        .await
        .is_err()
    );
    call(
        "profiles.rename",
        json!({"name": "Other", "new_name": "Third"}),
    )
    .await
    .unwrap();
    let folder = std::env::temp_dir().join(format!("nm-pf-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&folder).unwrap();
    let set = call("profiles.folder", json!({"name": "Role", "path": folder}))
        .await
        .unwrap();
    let listed = call("profiles.list", json!({})).await.unwrap();
    let role = listed
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["name"] == "Role")
        .unwrap();
    assert_eq!(role["project_folder"], set["project_folder"]);
    assert!(
        call("profiles.folder", json!({"name": "Role", "path": "rel"}))
            .await
            .is_err()
    );
    call("profiles.folder", json!({"name": "Role", "path": ""}))
        .await
        .unwrap();
    std::fs::remove_dir_all(&folder).unwrap();
    let id = list[0]["documents"][0]["id"].clone();
    call("profiles.detach", json!({"name": "Role", "id": id}))
        .await
        .unwrap();
    assert!(
        call("profiles.detach", json!({"name": "Role", "id": id}))
            .await
            .is_err()
    );
    call("profiles.delete", json!({"name": "Role"}))
        .await
        .unwrap();
    assert!(
        !call("profiles.list", json!({}))
            .await
            .unwrap()
            .to_string()
            .contains("Role")
    );

    // Overlay geometry reaches the shell as integers.
    assert_eq!(
        call("settings.get", json!({})).await.unwrap()["overlay_w"],
        -1
    );
    call("settings.set", json!({"key": "overlay_w", "value": 700}))
        .await
        .unwrap();
    assert_eq!(
        call("settings.get", json!({})).await.unwrap()["overlay_w"],
        700
    );
    assert!(!MANAGED_SETTINGS.contains(&"overlay_w"));
    // The compact view's geometry is numeric and its flag a boolean (#138).
    let got = call("settings.get", json!({})).await.unwrap();
    assert_eq!(
        (got["compact_w"].clone(), got["overlay_compact"].clone()),
        (json!(-1), json!(false))
    );
    call("settings.set", json!({"key": "compact_w", "value": 420}))
        .await
        .unwrap();
    call(
        "settings.set",
        json!({"key": "overlay_compact", "value": true}),
    )
    .await
    .unwrap();
    let got = call("settings.get", json!({})).await.unwrap();
    assert_eq!(
        (got["compact_w"].clone(), got["overlay_compact"].clone()),
        (json!(420), json!(true))
    );
    std::fs::remove_dir_all(root).ok();
}

#[test]
fn live_never_uses_codex_or_agy() {
    let plan = plan_chain("claude-sub", "haiku", true, |_| true);
    assert_eq!(ids(plan.clone()), ["claude-sub", "ollama-cloud", "ollama"]);
    assert_eq!(plan[0].1, "haiku");
    // Even when codex is chosen for live, it is skipped.
    assert!(!ids(plan_chain("codex-sub", "", true, |_| true)).contains(&"codex-sub".to_owned()));
    // OpenCode joins a live chain only when it is the chosen provider.
    let chosen = plan_chain("opencode", "p/m", true, |_| true);
    assert_eq!(chosen[0], ("opencode".to_owned(), "p/m".to_owned()));
}

fn cli_config(id: &str) -> ProviderConfig {
    ProviderConfig::new(id, "", "m")
}

#[tokio::test]
async fn the_chain_moves_past_every_provider_that_cannot_start() {
    let chain: Vec<_> = ["a", "b", "c", "d"].map(cli_config).to_vec();
    let streamed = AtomicBool::new(false);
    let tried = std::cell::RefCell::new(Vec::new());
    let result = try_chain(&chain, &streamed, |i, config| {
        tried.borrow_mut().push(config.id.clone());
        async move {
            if i < 3 {
                Err(engine::ChatError::Cli(format!("{i} down")))
            } else {
                Ok("answer".to_owned())
            }
        }
    })
    .await;
    assert_eq!(result.unwrap(), "answer");
    assert_eq!(*tried.borrow(), ["a", "b", "c", "d"]);
}

#[tokio::test]
async fn the_chain_moves_on_after_a_429_before_streaming() {
    let chain = ["a", "b"].map(cli_config);
    let streamed = AtomicBool::new(false);
    let result = try_chain(&chain, &streamed, |i, _| async move {
        if i == 0 {
            Err(engine::ChatError::Status {
                status: 429,
                message: "rate limited".into(),
            })
        } else {
            Ok("answer".into())
        }
    })
    .await;
    assert_eq!(result.unwrap(), "answer");
}

#[tokio::test]
async fn the_chain_stops_after_text_streamed_or_on_a_400() {
    let chain: Vec<_> = ["a", "b", "c"].map(cli_config).to_vec();
    let streamed = AtomicBool::new(true);
    let calls = std::cell::Cell::new(0);
    let result = try_chain(&chain, &streamed, |_, _| {
        calls.set(calls.get() + 1);
        async { Err(engine::ChatError::Cli("died mid-answer".into())) }
    })
    .await;
    assert!(result.is_err() && calls.get() == 1);
    let streamed = AtomicBool::new(false);
    calls.set(0);
    let result = try_chain(&chain, &streamed, |_, _| {
        calls.set(calls.get() + 1);
        async {
            Err(engine::ChatError::Status {
                status: 400,
                message: "bad request".into(),
            })
        }
    })
    .await;
    assert!(result.is_err() && calls.get() == 1);
    // Every provider failing returns the last error.
    calls.set(0);
    let result = try_chain(&chain, &streamed, |i, _| {
        calls.set(calls.get() + 1);
        async move { Err(engine::ChatError::Cli(format!("down {i}"))) }
    })
    .await;
    assert_eq!(
        (calls.get(), result.unwrap_err().to_string()),
        (3, "down 2".into())
    );
}

#[test]
fn missing_binary_falls_through_and_ollama_stays_last_automatically() {
    let plan = plan_chain("claude-sub", "sonnet", false, |id| id != "claude-sub");
    assert_eq!(
        ids(plan),
        ["agy-sub", "opencode", "codex-sub", "ollama-cloud", "ollama"]
    );
    let plan = plan_chain("claude-sub", "", false, |id| id == "ollama");
    assert_eq!(ids(plan), ["ollama"]);
    // An explicit ollama is kept first.
    assert_eq!(plan_chain("ollama", "q", false, |_| true)[0].0, "ollama");
}

#[test]
fn suggestions_are_generated_only_capped_and_never_fixed_labels() {
    let generated: Vec<String> = [
        "Fact check",
        "What should I say?",
        "Who owns the rollout?",
        "who owns the rollout",
        "When is the deadline?",
        "What is the budget?",
        "Any risks?",
    ]
    .map(String::from)
    .into();
    assert_eq!(
        visible_follow_ups(&generated),
        [
            "Who owns the rollout?",
            "When is the deadline?",
            "What is the budget?"
        ]
    );
}

#[test]
fn managed_settings_are_not_searchable() {
    for key in ["chat_provider", "live_model", "recap_prompt_general"] {
        assert!(MANAGED_SETTINGS.contains(&key));
    }
}
