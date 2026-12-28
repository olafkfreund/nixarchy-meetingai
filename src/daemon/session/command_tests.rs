//! Tests for the daemon commands.

use super::*;
use crate::speech::transcription::{LiveEvent, TranscriptLine};
use std::io::{Read, Write};
use std::net::TcpListener;

fn provider_server(status: u16, body: &'static str) -> (String, std::thread::JoinHandle<Vec<u8>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/test", listener.local_addr().unwrap());
    let handle = std::thread::spawn(move || {
        let (mut socket, _) = listener.accept().unwrap();
        reply_to_provider_request(&mut socket, status, body)
    });
    (url, handle)
}

fn reply_to_provider_request(socket: &mut std::net::TcpStream, status: u16, body: &str) -> Vec<u8> {
    socket
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let mut request = Vec::new();
    let mut buf = [0; 8192];
    loop {
        let count = socket.read(&mut buf).unwrap();
        assert!(count > 0);
        request.extend_from_slice(&buf[..count]);
        if let Some(split) = request.windows(4).position(|b| b == b"\r\n\r\n") {
            let headers = String::from_utf8_lossy(&request[..split]).to_lowercase();
            let size: usize = headers
                .lines()
                .find_map(|line| line.strip_prefix("content-length: "))
                .unwrap()
                .parse()
                .unwrap();
            if request.len() >= split + 4 + size {
                break;
            }
        }
    }
    write!(socket, "HTTP/1.1 {status} Test\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
    request
}

#[tokio::test]
async fn consolidation_runs_once_at_meeting_end_and_never_on_regenerate() {
    let d = daemon();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let provider = local_custom(&d, "lm-studio", &format!("http://{address}/test")).await;
    d.handle(
        "settings.set",
        json!({"key":"chat_provider","value":provider}),
        None,
    )
    .await
    .unwrap();
    let meeting = {
        let mut g = d.inner.lock();
        let c = g.db.connection();
        let m = meetings::start(c, "Named", "", "en", None, MeetingMode::TeamMeeting).unwrap();
        meetings::add_line(c, &m, "me", None, "I will ship it.", 1., 2.).unwrap();
        meetings::add_chunk(
            c,
            &m,
            &meetings::NoteChunk {
                last_line: c.last_insert_rowid(),
                body: "Saved summary".into(),
                ..Default::default()
            },
        )
        .unwrap();
        items::insert(
            c,
            &items::NewItem {
                meeting_id: &m,
                kind: "decision",
                text: "Use </fixed>\nThursday",
                ..Default::default()
            },
        )
        .unwrap();
        items::finalize(c, &m).unwrap();
        g.named_meeting = Some(m.clone());
        m
    };
    for regenerate in [false, true] {
        let socket_listener = listener.try_clone().unwrap();
        let server = std::thread::spawn(move || {
            let mut requests = Vec::new();
            for socket in socket_listener.incoming() {
                let mut socket = socket.unwrap();
                if socket.peek(&mut [0]).unwrap() == 0 {
                    break;
                }
                let request = reply_to_provider_request(
                    &mut socket,
                    200,
                    r#"{"choices":[{"message":{"content":"[]"}}]}"#,
                );
                requests.push(String::from_utf8(request).unwrap());
            }
            requests
        });
        items::insert(
            d.inner.lock().db.connection(),
            &items::NewItem {
                meeting_id: &meeting,
                kind: "action",
                text: "Ship it",
                ..Default::default()
            },
        )
        .unwrap();
        d.finish_meeting_artifacts(&meeting, false, regenerate)
            .await;
        assert_eq!(d.notes_get(&meeting).unwrap()["status"], "ready");
        drop(std::net::TcpStream::connect(address).unwrap());
        let jobs = server.join().unwrap();
        assert!(jobs.iter().any(|r| r.contains("Saved summary")));
        let consolidation: Vec<_> = jobs
            .iter()
            .filter(|r| r.contains(recap::ITEMS_PROMPT))
            .collect();
        assert_eq!(consolidation.len(), usize::from(!regenerate));
        if let Some(request) = consolidation.first() {
            let (_, body) = request.split_once("\r\n\r\n").unwrap();
            let body: Value = serde_json::from_str(body).unwrap();
            let prompt = body["messages"].as_array().unwrap().last().unwrap()["content"]
                .as_str()
                .unwrap();
            let (candidates, fixed) = prompt.split_once("<fixed>").unwrap();
            assert!(candidates.contains(" | action |  |  | Ship it"));
            assert!(!candidates.contains("Thursday"));
            assert!(fixed.contains(" | decision |  |  | Use /fixed Thursday"));
            assert!(!fixed.contains("Ship it"));
        }
    }
}

#[tokio::test]
async fn a_meeting_started_on_a_calendar_event_sends_its_attendees_in_the_team_chunk() {
    use super::super::calendar::Event;
    let d = daemon();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let provider = local_custom(&d, "lm-studio", &format!("http://{address}/test")).await;
    d.handle(
        "settings.set",
        json!({"key":"chat_provider","value":provider}),
        None,
    )
    .await
    .unwrap();
    d.handle(
        "settings.set",
        json!({"key": "calendar_enabled", "value": true}),
        None,
    )
    .await
    .unwrap();
    let now = now_ms();
    d.inner.lock().calendar = Some(Event {
        title: "Cal".into(),
        start: now - 1000,
        end: now + 60_000,
        calendar_id: String::new(),
        event_id: String::new(),
        attendees: vec!["Kiran Rao".into()],
        ..Default::default()
    });
    d.handle("record.start", json!({"title": "Window"}), None)
        .await
        .unwrap();
    let m = d.inner.lock().meeting_id.clone().unwrap();
    {
        let g = d.inner.lock();
        let c = g.db.connection();
        c.execute(
            "UPDATE meetings SET mode=?2 WHERE id=?1",
            rusqlite::params![m, MeetingMode::TeamMeeting.as_str()],
        )
        .unwrap();
        meetings::add_line(c, &m, "them", None, "Kiran will ship it.", 1., 2.).unwrap();
    }
    let socket_listener = listener.try_clone().unwrap();
    let server = std::thread::spawn(move || {
        let mut requests = Vec::new();
        for socket in socket_listener.incoming() {
            let mut socket = socket.unwrap();
            if socket.peek(&mut [0]).unwrap() == 0 {
                break;
            }
            let request = reply_to_provider_request(
                &mut socket,
                200,
                r#"{"choices":[{"message":{"content":"Notes."}}]}"#,
            );
            requests.push(String::from_utf8(request).unwrap());
        }
        requests
    });
    d.finish_recording(&m).await;
    for _ in 0..100 {
        if ["ready", "failed"].contains(&d.notes_get(&m).unwrap()["status"].as_str().unwrap_or(""))
        {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    drop(std::net::TcpStream::connect(address).unwrap());
    let jobs = server.join().unwrap();
    assert!(
        jobs.iter()
            .any(|r| r.contains("<glossary>") && r.contains("Kiran Rao")),
        "no request carried the glossary: {jobs:?}"
    );
}

#[tokio::test]
async fn provider_test_uses_one_local_request_and_scrubs_failures() {
    let d = daemon();
    d.local_only.store(true, Ordering::Relaxed);
    assert!(
        d.handle("providers.test", json!({"preset":"lm-studio"}), None)
            .await
            .unwrap_err()
            .contains("local-only")
    );
    d.local_only.store(false, Ordering::Relaxed);
    let (url, request) = provider_server(200, r#"{"choices":[{"message":{"content":"yes"}}]}"#);
    let ok = d
        .handle(
            "providers.test",
            json!({"preset":"lm-studio", "endpoint":url}),
            None,
        )
        .await
        .unwrap();
    assert_eq!(ok["ok"], true);
    assert_eq!(ok["message"], "Connection successful.");
    assert!(String::from_utf8_lossy(&request.join().unwrap()).contains("\"stream\":false"));
    let (url, request) = provider_server(200, r#"{"choices":[{"message":{"content":"yes"}}]}"#);
    let added = d
        .handle(
            "providers.add",
            json!({"preset":"lm-studio", "endpoint":url}),
            None,
        )
        .await
        .unwrap();
    let ok = d
        .handle("providers.test", json!({"id":added["id"]}), None)
        .await
        .unwrap();
    assert_eq!(ok["ok"], true);
    request.join().unwrap();
    let (url, request) = provider_server(200, r#"{"text":""}"#);
    let ok = d
        .handle(
            "providers.test",
            json!({"preset":"openai-speech", "endpoint":url, "api_key":"dummy-key"}),
            None,
        )
        .await
        .unwrap();
    assert_eq!(ok["ok"], true, "{ok}");
    assert!(request.join().unwrap().windows(4).any(|b| b == b"RIFF"));
    let secret = "test-error-key-96";
    let (url, request) = provider_server(401, r#"{"error":"test-error-key-96"}"#);
    let fail = d
        .handle(
            "providers.test",
            json!({"preset":"openai", "endpoint":url, "api_key":secret}),
            None,
        )
        .await
        .unwrap();
    request.join().unwrap();
    assert_eq!(fail["ok"], false);
    assert!(!protocol::reply(&json!(1), Ok(fail)).contains(secret));
}

#[tokio::test]
async fn custom_provider_commands_keep_keys_off_the_wire_and_reset_selection() {
    let d = daemon();
    let mut events = d.subscribe();
    let secret = "test-key-never-in-replies-or-events";
    let presets = d.handle("presets.list", json!({}), None).await.unwrap();
    assert!(
        presets
            .as_array()
            .unwrap()
            .iter()
            .any(|p| p["preset"] == "openai-speech")
    );
    assert!(
        d.handle("presets.list", json!({}), Some("agent"))
            .await
            .is_ok()
    );
    assert_eq!(
        d.handle("presets.list", json!({}), Some("mcp"))
            .await
            .unwrap_err(),
        "not allowed for agents"
    );
    for origin in ["agent", "mcp"] {
        for cmd in [
            "providers.add",
            "providers.update",
            "providers.remove",
            "providers.test",
        ] {
            assert_eq!(
                d.handle(cmd, json!({}), Some(origin)).await.unwrap_err(),
                "not allowed for agents"
            );
        }
    }
    let added = d
        .handle(
            "providers.add",
            json!({"preset":"lm-studio", "name":"Local one", "api_key":secret}),
            None,
        )
        .await
        .unwrap();
    let id = added["id"].as_str().unwrap();
    let listed = d.handle("providers.list", json!({}), None).await.unwrap();
    let row = listed
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["id"] == id)
        .unwrap();
    assert_eq!(row["name"], "Local one");
    assert_eq!(row["kind"], "chat");
    assert_eq!(row["has_key"], true);
    assert_eq!(row["custom"], true);
    assert!(!protocol::reply(&json!(1), Ok(listed)).contains(secret));
    d.handle(
        "settings.set",
        json!({"key":"chat_provider", "value":id}),
        None,
    )
    .await
    .unwrap();
    assert_eq!(d.inner.lock().settings.chat_provider, id);
    d.handle(
        "settings.set",
        json!({"key":"live_provider", "value":id}),
        None,
    )
    .await
    .unwrap();
    assert_eq!(
        d.provider_config(id, "sonnet").unwrap().model,
        "local-model"
    );
    assert!(
        d.handle(
            "settings.set",
            json!({"key":"speech_provider", "value":id}),
            None
        )
        .await
        .is_err()
    );
    d.handle(
        "providers.update",
        json!({"id":id, "name":"Renamed", "api_key":null, "model":"new-model"}),
        None,
    )
    .await
    .unwrap();
    assert!(
        credentials::load(&d.vault, Kind::Chat, id)
            .unwrap()
            .unwrap()
            .api_key
            .is_empty()
    );
    d.locked.lock().push("chat_provider".into());
    assert!(
        d.handle("providers.remove", json!({"id":id}), None)
            .await
            .unwrap_err()
            .contains("Set in Nix")
    );
    d.locked.lock().clear();
    d.handle("providers.remove", json!({"id":id}), None)
        .await
        .unwrap();
    assert_eq!(
        d.inner.lock().settings.chat_provider,
        Settings::default().chat_provider
    );
    assert_eq!(
        d.inner.lock().settings.live_provider,
        Settings::default().live_provider
    );
    assert!(
        d.handle(
            "settings.set",
            json!({"key":"chat_provider", "value":id}),
            None
        )
        .await
        .is_err()
    );
    let speech = d
        .handle(
            "providers.add",
            json!({"preset":"openai-speech", "api_key":secret}),
            None,
        )
        .await
        .unwrap();
    let speech_id = speech["id"].as_str().unwrap();
    d.handle(
        "settings.set",
        json!({"key":"speech_provider", "value":speech_id}),
        None,
    )
    .await
    .unwrap();
    d.handle(
        "providers.update",
        json!({"id":speech_id, "name":"Speech one"}),
        None,
    )
    .await
    .unwrap();
    assert_eq!(
        credentials::load(&d.vault, Kind::Speech, speech_id)
            .unwrap()
            .unwrap()
            .api_key,
        secret
    );
    let refused = d
        .handle(
            "providers.update",
            json!({"id":speech_id, "api_key":null}),
            None,
        )
        .await
        .unwrap_err();
    assert!(refused.contains("needs an API key"), "{refused}");
    assert!(
        !credentials::load(&d.vault, Kind::Speech, speech_id)
            .unwrap()
            .unwrap()
            .api_key
            .is_empty()
    );
    d.handle("providers.remove", json!({"id":speech_id}), None)
        .await
        .unwrap();
    assert_eq!(
        d.inner.lock().settings.speech_provider,
        Settings::default().speech_provider
    );
    let mut serialized = protocol::reply(&json!(2), Ok(added));
    while let Ok(event) = events.try_recv() {
        serialized.push_str(&event.to_string());
    }
    assert!(!serialized.contains(secret));
    assert!(serialized.contains("providers.changed"));
    assert!(serialized.contains("notice"));
}

/// A saved custom chat provider on a local fake server (non-streaming).
pub(super) async fn local_custom(d: &Arc<Daemon>, preset: &str, url: &str) -> String {
    let added = d
        .handle(
            "providers.add",
            json!({"preset":preset, "endpoint":url}),
            None,
        )
        .await
        .unwrap();
    let id = added["id"].as_str().unwrap().to_owned();
    let mut c = credentials::load(&d.vault, Kind::Chat, &id)
        .unwrap()
        .unwrap();
    c.custom.as_mut().unwrap().streaming = false;
    credentials::save(&d.vault, &c).unwrap();
    id
}

/// A local chat provider whose handle returns the first request containing `marker`.
/// A turn also sends title and follow-up requests, which may arrive first.
async fn image_test_provider(
    d: &Arc<Daemon>,
    marker: &'static str,
) -> std::thread::JoinHandle<Vec<u8>> {
    reply_test_provider(d, marker, "ok", Duration::ZERO).await
}

/// A local stub chat provider that answers `reply` after `delay` and returns the first
/// request containing `marker`.
async fn reply_test_provider(
    d: &Arc<Daemon>,
    marker: &'static str,
    reply: &str,
    delay: Duration,
) -> std::thread::JoinHandle<Vec<u8>> {
    let (url, handle) = stub_server(marker, reply, delay, false);
    let id = local_custom(d, "openai", &url).await;
    d.inner.lock().settings.chat_provider = id;
    handle
}

/// The stub chat server behind `reply_test_provider`: its URL and the first request with
/// `marker`. `sse` answers as a stream (`data:` lines), as streaming providers expect.
fn stub_server(
    marker: &'static str,
    reply: &str,
    delay: Duration,
    sse: bool,
) -> (String, std::thread::JoinHandle<Vec<u8>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/test", listener.local_addr().unwrap());
    let body = if sse {
        format!(
            "data: {}\n\ndata: [DONE]\n\n",
            json!({"choices":[{"delta":{"content": reply}}]})
        )
    } else {
        json!({"choices":[{"message":{"content": reply}}]}).to_string()
    };
    let handle = std::thread::spawn(move || {
        loop {
            let (mut socket, _) = listener.accept().unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut request = Vec::new();
            let mut buf = [0; 8192];
            let complete = loop {
                let count = socket.read(&mut buf).unwrap_or(0);
                if count == 0 {
                    break false; // a cancelled request
                }
                request.extend_from_slice(&buf[..count]);
                if let Some(split) = request.windows(4).position(|b| b == b"\r\n\r\n") {
                    let headers = String::from_utf8_lossy(&request[..split]).to_lowercase();
                    let size: usize = headers
                        .lines()
                        .find_map(|line| line.strip_prefix("content-length: "))
                        .unwrap()
                        .parse()
                        .unwrap();
                    if request.len() >= split + 4 + size {
                        break true;
                    }
                }
            };
            if !complete {
                continue;
            }
            std::thread::sleep(delay);
            let _ = write!(
                socket,
                "HTTP/1.1 200 Test\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            if String::from_utf8_lossy(&request).contains(marker) {
                return request;
            }
        }
    });
    (url, handle)
}

async fn fallback_server(
    status: u16,
    reply: &str,
    streaming: bool,
    before_reply: impl Fn() + Send + 'static,
) -> (String, Arc<AtomicUsize>) {
    let body = if streaming {
        format!(
            "data: {}\n\ndata: [DONE]\n\n",
            json!({"choices":[{"delta":{"content": reply}}]})
        )
    } else {
        json!({"choices":[{"message":{"content":reply}}]}).to_string()
    };
    body_server(status, body, before_reply).await
}

/// Answers every request with `body` as it is, and counts them.
async fn body_server(
    status: u16,
    body: String,
    before_reply: impl Fn() + Send + 'static,
) -> (String, Arc<AtomicUsize>) {
    use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/test", listener.local_addr().unwrap());
    let response = format!(
        "HTTP/1.1 {status} Test\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len(),
    );
    let count = Arc::new(AtomicUsize::new(0));
    let requests = count.clone();
    tokio::spawn(async move {
        while let Ok((socket, _)) = listener.accept().await {
            requests.fetch_add(1, Ordering::Relaxed);
            let mut socket = BufReader::new(socket);
            let mut size = 0;
            loop {
                let mut header = String::new();
                if socket.read_line(&mut header).await.unwrap_or(0) == 0 || header == "\r\n" {
                    break;
                }
                if let Some(value) = header.to_ascii_lowercase().strip_prefix("content-length:") {
                    size = value.trim().parse().unwrap();
                }
            }
            if socket.read_exact(&mut vec![0; size]).await.is_ok() {
                before_reply();
                let _ = socket.write_all(response.as_bytes()).await;
            }
        }
    });
    (url, count)
}

async fn fallback_providers(
    d: &Arc<Daemon>,
    status: u16,
    reply: &str,
    before_reply: impl Fn() + Send + 'static,
) -> (String, Arc<AtomicUsize>, Arc<AtomicUsize>) {
    let (url, first) = fallback_server(
        status,
        "invented provider error detail",
        false,
        before_reply,
    )
    .await;
    let primary = local_custom(d, "openai", &url).await;
    let (url, second) = fallback_server(200, reply, true, || {}).await;
    // A Cloud provider pointed at a stub still exercises the remote privacy checks.
    let mut cloud = credentials::Credential::chat("ollama-cloud", "invented-key");
    cloud.base_url = url;
    credentials::save(&d.vault, &cloud).unwrap();
    let mut g = d.inner.lock();
    g.settings.chat_provider.clone_from(&primary);
    let chain = d.chain(&g.settings, false, false);
    assert_eq!(
        (&chain[0].id, chain[1].id.as_str()),
        (&primary, "ollama-cloud")
    );
    (primary, first, second)
}

pub(super) async fn wait_for_event(events: &mut broadcast::Receiver<Value>, name: &str) -> Value {
    tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            let event = events.recv().await.unwrap();
            if event["event"] == name {
                return event;
            }
        }
    })
    .await
    .unwrap_or_else(|_| panic!("missing {name} event"))
}

async fn fallback_used(events: &mut broadcast::Receiver<Value>, work: &str, primary: &str) {
    let event = wait_for_event(events, "fallback.used").await;
    assert_eq!(event["work"], work);
    assert_eq!(event["provider"], "ollama-cloud");
    assert_eq!(event["model"], models::default_for("ollama-cloud").unwrap());
    assert_eq!(event["failed"], primary);
    assert_eq!(event["reason"], "HTTP 429");
}

fn seed_finished_chat(g: &mut Inner, question: &str) -> String {
    g.chat.begin(Some(&g.db), question).unwrap();
    g.chat.finish();
    g.conversation.push(Message::user(question));
    g.chat.conversation_id().unwrap().to_owned()
}

async fn fallback_rolling_done(d: &Daemon, meeting: &str) {
    tokio::time::timeout(Duration::from_secs(3), async {
        while d.inner.lock().rolling.contains_key(meeting) {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap();
}

fn fallback_rolling_meeting(d: &Daemon) -> String {
    let mut g = d.inner.lock();
    let c = g.db.connection();
    let meeting = meetings::start(c, "Kiln schedule", "", "en", None, Default::default()).unwrap();
    meetings::add_line(c, &meeting, "me", None, "The dishes go in first.", 0.0, 1.0).unwrap();
    meetings::add_line(
        c,
        &meeting,
        "me",
        None,
        "We can close the kiln.",
        305.0,
        306.0,
    )
    .unwrap();
    g.meeting_id = Some(meeting.clone());
    meeting
}

#[tokio::test]
async fn fallback_rolling_notes_on_429() {
    let d = daemon();
    let meeting = fallback_rolling_meeting(&d);
    let (primary, first, second) =
        fallback_providers(&d, 429, "Load the dishes first.", || {}).await;
    let mut events = d.subscribe();
    d.spawn_chunk(meeting.clone());
    fallback_rolling_done(&d, &meeting).await;
    assert_eq!(first.load(Ordering::Relaxed), 1);
    assert_eq!(
        second.load(Ordering::Relaxed),
        1,
        "rolling notes did not use the fallback"
    );
    fallback_used(&mut events, "notes", &primary).await;
    let g = d.inner.lock();
    assert_eq!(
        meetings::chunks(g.db.connection(), &meeting).unwrap()[0].body,
        "Load the dishes first."
    );
}

#[tokio::test]
async fn fallback_rolling_notes_stop_on_400() {
    let d = daemon();
    let meeting = fallback_rolling_meeting(&d);
    let (_, first, second) = fallback_providers(&d, 400, "Load the dishes first.", || {}).await;
    d.spawn_chunk(meeting.clone());
    fallback_rolling_done(&d, &meeting).await;
    assert_eq!(first.load(Ordering::Relaxed), 1);
    assert_eq!(second.load(Ordering::Relaxed), 0);
    assert!(
        meetings::chunks(d.inner.lock().db.connection(), &meeting)
            .unwrap()
            .is_empty()
    );
}

const CUT_OFF: &str = "the answer was cut off at the provider's length limit";

/// A chosen provider whose reply stops at the length limit, with a working one after it.
/// Returns both request counts.
async fn cut_off_providers(
    d: &Arc<Daemon>,
    streaming: bool,
) -> (Arc<AtomicUsize>, Arc<AtomicUsize>) {
    let body = if streaming {
        format!(
            "data: {}\n\ndata: {}\n\ndata: [DONE]\n\n",
            json!({"choices":[{"delta":{"content":"The dishes go"}}]}),
            json!({"choices":[{"delta":{},"finish_reason":"length"}]})
        )
    } else {
        json!({"choices":[{"message":{"content":"The dishes go"},"finish_reason":"length"}]})
            .to_string()
    };
    let (url, first) = body_server(200, body, || {}).await;
    let primary = local_custom(d, "openai", &url).await;
    let mut custom = credentials::load(&d.vault, Kind::Chat, &primary)
        .unwrap()
        .unwrap();
    custom.custom.as_mut().unwrap().streaming = streaming;
    credentials::save(&d.vault, &custom).unwrap();
    let (url, second) = fallback_server(200, "A whole answer.", true, || {}).await;
    let mut cloud = credentials::Credential::chat("ollama-cloud", "invented-key");
    cloud.base_url = url;
    credentials::save(&d.vault, &cloud).unwrap();
    d.inner.lock().settings.chat_provider = primary;
    (first, second)
}

/// Asks in a named chat and returns the error event and the saved answer.
async fn cut_off_question(d: &Arc<Daemon>) -> (Value, String) {
    let chat = seed_finished_chat(&mut d.inner.lock(), "What went into the ceramic kiln?");
    {
        let mut g = d.inner.lock();
        g.named_conversations.push(chat.clone());
        g.settings.smart_follow_ups = false;
    }
    let mut events = d.subscribe();
    d.handle(
        "chat.send",
        json!({"text": "When will the dishes cool?"}),
        None,
    )
    .await
    .unwrap();
    let event = wait_for_event(&mut events, "answer.error").await;
    let g = d.inner.lock();
    let saved = crate::db::conversations::messages(g.db.connection(), &chat)
        .unwrap()
        .pop()
        .unwrap()
        .content;
    (event, saved)
}

#[tokio::test]
async fn a_cut_off_answer_keeps_its_text_and_asks_no_other_provider() {
    for streaming in [false, true] {
        let d = daemon();
        let (first, second) = cut_off_providers(&d, streaming).await;
        let (event, saved) = cut_off_question(&d).await;
        assert_eq!(
            saved,
            format!("The dishes go\n\n[Answer stopped before completion: {CUT_OFF}]")
        );
        assert_eq!(
            event["message"],
            format!("The answer is incomplete: {CUT_OFF}")
        );
        assert_eq!(first.load(Ordering::Relaxed), 1);
        assert_eq!(second.load(Ordering::Relaxed), 0);
    }
}

#[tokio::test]
async fn a_cut_off_checked_interview_answer_shows_no_partial_text() {
    let d = daemon();
    let (_, second) = cut_off_providers(&d, false).await;
    d.inner.lock().settings.meeting_mode = MeetingMode::Interviewer;
    let (event, saved) = cut_off_question(&d).await;
    assert_eq!(
        saved,
        format!("No answer could be obtained from the provider ({CUT_OFF}).")
    );
    assert_eq!(
        event["message"],
        format!("Couldn't get an answer: {CUT_OFF}")
    );
    assert_eq!(second.load(Ordering::Relaxed), 0);
}

#[tokio::test]
async fn cut_off_final_notes_fail_and_keep_the_earlier_ones() {
    let d = daemon();
    let meeting = ask_meeting(
        &d,
        "Workshop",
        "2026-01-01 10:00:00",
        "Earlier notes.",
        &["The kiln is ready.", "Load the dishes.", "Close the kiln."],
        None,
    );
    let (_, second) = cut_off_providers(&d, false).await;
    d.finish_meeting_artifacts(&meeting, false, true).await;
    let notes = d.notes_get(&meeting).unwrap();
    assert_eq!(notes["status"], "failed");
    assert_eq!(notes["text"], "Earlier notes.");
    assert_eq!(notes["error"], CUT_OFF);
    assert_eq!(second.load(Ordering::Relaxed), 0);
}

#[tokio::test]
async fn a_cut_off_notes_piece_waits_before_the_next_try() {
    let d = daemon();
    let meeting = fallback_rolling_meeting(&d);
    let (first, second) = cut_off_providers(&d, false).await;
    let chunk = async |meeting: &str| {
        d.spawn_chunk(meeting.to_owned());
        fallback_rolling_done(&d, meeting).await;
    };
    for _ in 0..3 {
        chunk(&meeting).await;
    }
    assert_eq!(first.load(Ordering::Relaxed), 1);
    assert!(
        meetings::chunks(d.inner.lock().db.connection(), &meeting)
            .unwrap()
            .is_empty()
    );
    // The wait is over.
    d.inner.lock().chunk_wait = Some((meeting.clone(), Instant::now()));
    chunk(&meeting).await;
    assert_eq!(first.load(Ordering::Relaxed), 2);
    // Another meeting is not held up.
    d.inner.lock().chunk_wait = Some((
        "another".to_owned(),
        Instant::now() + Duration::from_secs(300),
    ));
    chunk(&meeting).await;
    assert_eq!(first.load(Ordering::Relaxed), 3);
    assert_eq!(second.load(Ordering::Relaxed), 0);
}

#[tokio::test]
async fn a_cut_off_reply_passes_the_provider_test() {
    let d = daemon();
    let (url, _) = body_server(
        200,
        json!({"choices":[{"message":{"content":"Yes"},"finish_reason":"length"}]}).to_string(),
        || {},
    )
    .await;
    let tested = d
        .handle(
            "providers.test",
            json!({"preset":"lm-studio", "endpoint":url}),
            None,
        )
        .await
        .unwrap();
    assert_eq!(tested["ok"], true, "{tested}");
}

#[tokio::test]
async fn fallback_recap_and_its_title_on_429() {
    let d = daemon();
    let meeting = ask_meeting(
        &d,
        "Workshop",
        "2026-01-01 10:00:00",
        "",
        &["The kiln is ready.", "Load the dishes.", "Close the kiln."],
        None,
    );
    let (primary, first, second) =
        fallback_providers(&d, 429, "Ceramic Kiln Schedule", || {}).await;
    let mut events = d.subscribe();
    let job = d
        .register_notes(&mut d.inner.lock(), &meeting, NotesJobKind::Finalize)
        .unwrap();
    assert!(
        d.write_meeting_artifacts(job, false, false, "en").await,
        "recap did not use the fallback"
    );
    assert_eq!(first.load(Ordering::Relaxed), 2);
    assert_eq!(second.load(Ordering::Relaxed), 2);
    fallback_used(&mut events, "title", &primary).await;
    fallback_used(&mut events, "recap", &primary).await;
    let g = d.inner.lock();
    let saved = meetings::get(g.db.connection(), &meeting).unwrap().unwrap();
    assert_eq!(saved.title, "Ceramic Kiln Schedule");
}

/// Ollama on this machine that needs 31 s before its first answer, as a cold model does, with a
/// remote provider next in the chain. Returns both request counts.
async fn slow_local_model(d: &Arc<Daemon>) -> (Arc<AtomicUsize>, Arc<AtomicUsize>) {
    let (tell, told) = tokio::sync::oneshot::channel();
    // Its own thread and runtime: a sleep in the test's runtime would also stop the timeouts.
    std::thread::spawn(move || {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async move {
            let cold = AtomicBool::new(true);
            let server = fallback_server(200, "Ceramic Kiln Schedule", true, move || {
                if cold.swap(false, Ordering::Relaxed) {
                    std::thread::sleep(Duration::from_secs(31));
                }
            });
            let _ = tell.send(server.await);
            std::future::pending::<()>().await;
        });
    });
    let (slow, first) = told.await.unwrap();
    let (fast, second) = fallback_server(200, "Remote reply", true, || {}).await;
    let mut local = credentials::Credential::chat("ollama", "");
    local.base_url = slow;
    credentials::save(&d.vault, &local).unwrap();
    let mut cloud = credentials::Credential::chat("ollama-cloud", "invented-key");
    cloud.base_url = fast;
    credentials::save(&d.vault, &cloud).unwrap();
    let mut g = d.inner.lock();
    g.settings.chat_provider = "ollama".into();
    g.settings.chat_model = "tiny".into();
    let chain = d.chain(&g.settings, false, false);
    assert!(loopback_ollama(&chain[0]), "{:?}", chain[0].id);
    assert_eq!(chain[1].id, "ollama-cloud");
    (first, second)
}

/// Finish a meeting against [`slow_local_model`] and return its title and recap.
async fn finish_on_slow_model(kind: NotesJobKind) -> (String, String) {
    let d = daemon();
    let meeting = ask_meeting(
        &d,
        "Workshop",
        "2026-01-01 10:00:00",
        "",
        &["The kiln is ready.", "Load the dishes.", "Close the kiln."],
        None,
    );
    let (first, second) = slow_local_model(&d).await;
    let job = d
        .register_notes(&mut d.inner.lock(), &meeting, kind)
        .unwrap();
    assert!(d.write_meeting_artifacts(job, false, false, "en").await);
    assert_eq!(second.load(Ordering::Relaxed), 0, "text left the machine");
    assert!(first.load(Ordering::Relaxed) >= 1);
    let g = d.inner.lock();
    let c = g.db.connection();
    (
        meetings::get(c, &meeting).unwrap().unwrap().title,
        meetings::recap(c, &meeting).unwrap().unwrap().content,
    )
}

#[test]
fn chain_limit_adds_loading_time_only_for_local_ollama() {
    let base = Duration::from_secs(20);
    let config = |id: &str, model: &str| ProviderConfig::new(id, "", model);
    let cloud = config("ollama-cloud", "tiny");
    for (primary, fallbacks, extra) in [
        (config("ollama", "tiny"), vec![], 300),
        (cloud.clone(), vec![config("ollama", "tiny")], 300),
        (cloud.clone(), vec![], 0),
        (config("ollama", "tiny:cloud"), vec![cloud], 0),
    ] {
        assert_eq!(
            recap::chain_limit(base, (&primary, &fallbacks)),
            base + Duration::from_secs(extra),
            "{} {}",
            primary.id,
            primary.model
        );
    }
}

#[tokio::test]
async fn slow_local_model_still_writes_the_title() {
    let (title, _) = finish_on_slow_model(NotesJobKind::Finalize).await;
    assert_eq!(title, "Ceramic Kiln Schedule");
}

#[tokio::test]
async fn slow_local_model_still_writes_the_rolling_notes() {
    let d = daemon();
    let meeting = fallback_rolling_meeting(&d);
    let (first, second) = slow_local_model(&d).await;
    d.spawn_chunk(meeting.clone());
    tokio::time::timeout(Duration::from_secs(60), async {
        while d.inner.lock().rolling.contains_key(&meeting) {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .unwrap();
    assert_eq!(second.load(Ordering::Relaxed), 0, "text left the machine");
    assert_eq!(first.load(Ordering::Relaxed), 1);
    let g = d.inner.lock();
    let chunks = meetings::chunks(g.db.connection(), &meeting).unwrap();
    assert_eq!(chunks[0].body, "Ceramic Kiln Schedule");
}

#[tokio::test]
async fn slow_local_model_still_writes_the_recap() {
    // Regenerating skips the title, so the recap request is the one that waits.
    let (_, recap) = finish_on_slow_model(NotesJobKind::Regenerate).await;
    assert!(recap.contains("Ceramic Kiln Schedule"), "{recap}");
}

#[tokio::test]
async fn fallback_conversation_title_on_429() {
    let d = daemon();
    let chat = seed_finished_chat(&mut d.inner.lock(), "What went into the ceramic kiln?");
    let (primary, first, second) =
        fallback_providers(&d, 429, "Ceramic Kiln Schedule", || {}).await;
    let mut events = d.subscribe();
    d.spawn_conversation_title();
    fallback_used(&mut events, "title", &primary).await;
    assert_eq!(first.load(Ordering::Relaxed), 1);
    assert_eq!(second.load(Ordering::Relaxed), 1);
    let g = d.inner.lock();
    let title: String =
        g.db.connection()
            .query_row(
                "SELECT title FROM conversations WHERE id=?1",
                [&chat],
                |r| r.get(0),
            )
            .unwrap();
    assert_eq!(title, "Ceramic Kiln Schedule");
}

#[tokio::test]
async fn fallback_follow_ups_on_429() {
    let d = daemon();
    seed_finished_chat(&mut d.inner.lock(), "What went into the ceramic kiln?");
    d.inner.lock().settings.smart_follow_ups = true;
    let (primary, first, second) =
        fallback_providers(&d, 429, "When will the dishes cool?", || {}).await;
    let mut events = d.subscribe();
    d.spawn_follow_ups();
    let task = d.inner.lock().follow_up_task.take().unwrap();
    tokio::time::timeout(Duration::from_secs(3), task)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(first.load(Ordering::Relaxed), 1);
    assert_eq!(
        second.load(Ordering::Relaxed),
        1,
        "follow-ups did not use the fallback"
    );
    fallback_used(&mut events, "follow_ups", &primary).await;
    assert_eq!(
        wait_for_event(&mut events, "suggestion").await["text"],
        "When will the dishes cool?"
    );
}

#[tokio::test]
async fn fallback_ask_on_429() {
    let d = daemon();
    let chat = seed_finished_chat(&mut d.inner.lock(), "What went into the ceramic kiln?");
    let (_, first, second) = fallback_providers(&d, 429, "The dishes cool by noon.", || {}).await;
    {
        let mut g = d.inner.lock();
        g.named_conversations.push(chat);
        g.settings.smart_follow_ups = false;
    }
    let mut events = d.subscribe();
    d.handle(
        "chat.send",
        json!({"text": "When will the dishes cool?"}),
        None,
    )
    .await
    .unwrap();
    assert_eq!(
        wait_for_event(&mut events, "answer.done").await["provider"],
        "ollama-cloud"
    );
    assert_eq!(first.load(Ordering::Relaxed), 1);
    assert_eq!(second.load(Ordering::Relaxed), 1);
}

#[tokio::test]
async fn fallback_refuses_remote_after_meeting_becomes_local_only() {
    let d = daemon();
    let meeting = fallback_rolling_meeting(&d);
    let candidate = {
        let g = d.inner.lock();
        let c = g.db.connection();
        let candidate = candidates::create(c, "Workshop Guest").unwrap();
        candidates::link_meeting(c, &candidate.id, &meeting).unwrap();
        candidate.id
    };
    let (_, first, second) = fallback_providers(&d, 429, "Unexpected remote reply", {
        let d = d.clone();
        move || {
            candidates::set_local_only(d.inner.lock().db.connection(), &candidate, true).unwrap();
        }
    })
    .await;
    d.spawn_chunk(meeting.clone());
    fallback_rolling_done(&d, &meeting).await;
    assert_eq!(first.load(Ordering::Relaxed), 1);
    assert_eq!(second.load(Ordering::Relaxed), 0);
    assert_eq!(d.remote_turns.load(Ordering::Relaxed), 0);
}

#[tokio::test]
async fn fallback_ask_refuses_remote_after_meeting_becomes_local_only() {
    let d = daemon();
    let chat = seed_finished_chat(&mut d.inner.lock(), "What went into the ceramic kiln?");
    let meeting = fallback_rolling_meeting(&d);
    let candidate = {
        let mut g = d.inner.lock();
        g.named_conversations.push(chat);
        g.settings.smart_follow_ups = false;
        let c = g.db.connection();
        let candidate = candidates::create(c, "Workshop Guest").unwrap();
        candidates::link_meeting(c, &candidate.id, &meeting).unwrap();
        candidate.id
    };
    let (_, first, second) = fallback_providers(&d, 429, "Unexpected remote reply", {
        let d = d.clone();
        move || {
            candidates::set_local_only(d.inner.lock().db.connection(), &candidate, true).unwrap();
        }
    })
    .await;
    d.handle(
        "chat.send",
        json!({"text":"When do the dishes cool?"}),
        None,
    )
    .await
    .unwrap();
    let task = d.inner.lock().request.take().unwrap();
    tokio::time::timeout(Duration::from_secs(3), task)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(first.load(Ordering::Relaxed), 1);
    assert_eq!(second.load(Ordering::Relaxed), 0);
}

#[tokio::test]
async fn fallback_title_and_follow_ups_refuse_remote_for_cross_link_after_switch() {
    let d = daemon();
    let chat = seed_finished_chat(&mut d.inner.lock(), "What went into the ceramic kiln?");
    let (_, _, remote) = fallback_providers(&d, 429, "Unexpected remote reply", || {}).await;
    let candidate = {
        let mut g = d.inner.lock();
        g.settings.chat_provider = "ollama-cloud".into();
        g.settings.smart_follow_ups = true;
        let c = g.db.connection();
        let ordinary = candidates::create(c, "Workshop Guest").unwrap();
        let meeting = meetings::start(c, "Workshop", "", "en", None, Default::default()).unwrap();
        candidates::link_meeting(c, &ordinary.id, &meeting).unwrap();
        c.execute(
            "INSERT INTO meeting_conversations VALUES (?1, ?2)",
            [&meeting, &chat],
        )
        .unwrap();
        let private = candidates::create(c, "Kiln Operator").unwrap();
        candidates::link_conversation(c, &private.id, &chat).unwrap();
        private.id
    };
    d.spawn_conversation_title();
    assert_eq!(d.remote_turns.load(Ordering::Relaxed), 1);
    d.spawn_follow_ups();
    // Take the task so the session switch cannot cancel it before it checks the old chat.
    let follow_ups = d.inner.lock().follow_up_task.take().unwrap();
    candidates::set_local_only(d.inner.lock().db.connection(), &candidate, true).unwrap();
    d.handle("session.new", json!({}), None).await.unwrap();
    assert!(!d.local_only.load(Ordering::Relaxed));
    tokio::time::timeout(Duration::from_secs(3), async {
        follow_ups.await.unwrap();
        while d.remote_turns.load(Ordering::Relaxed) != 0 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    assert_eq!(remote.load(Ordering::Relaxed), 0);
}

/// The stub's captured request; a request that never comes fails the test instead of hanging
/// it (#166). The stub thread stays blocked on `accept` until the process ends.
async fn sent_request(request: std::thread::JoinHandle<Vec<u8>>) -> String {
    // Polled, not joined on the blocking pool: the runtime would wait for that join at shutdown.
    let deadline = Instant::now() + Duration::from_secs(30);
    while !request.is_finished() {
        assert!(
            Instant::now() < deadline,
            "the stub provider got no request with its marker within 30 s"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    String::from_utf8(request.join().unwrap()).unwrap()
}

/// A finished meeting for the cross-meeting ask (#132), with its notes and lines.
fn ask_meeting(
    d: &Arc<Daemon>,
    title: &str,
    started: &str,
    notes: &str,
    lines: &[&str],
    series: Option<&str>,
) -> String {
    let g = d.inner.lock();
    let c = g.db.connection();
    let id = meetings::start(c, title, "", "en", series, Default::default()).unwrap();
    c.execute(
        "UPDATE meetings SET started_at=?2 WHERE id=?1",
        rusqlite::params![id, started],
    )
    .unwrap();
    for (i, text) in lines.iter().enumerate() {
        meetings::add_line(
            c,
            &id,
            "them",
            Some(0),
            text,
            i as f64 * 10.0,
            i as f64 * 10.0 + 5.0,
        )
        .unwrap();
    }
    let cutoff = meetings::begin_recap(c, &id).unwrap();
    meetings::finish_recap(c, &id, Ok((notes, &cutoff))).unwrap();
    meetings::finish(c, &id, 60).unwrap();
    id
}

#[tokio::test]
async fn meetings_ask_hint_and_no_match_send_nothing() {
    let d = daemon();
    // No stub: any provider call here would fail the test by reaching a real one.
    let r = d
        .handle("meetings.ask", json!({"question": "what did we do?"}), None)
        .await
        .unwrap();
    assert_eq!(
        r,
        json!({"answer": ask::NO_WORDS, "sources": [], "searched": 0})
    );
    ask_meeting(
        &d,
        "Weekly sync",
        "2026-01-01 10:00:00",
        "notes",
        &["hello"],
        None,
    );
    let r = d
        .handle("meetings.ask", json!({"question": "quokka budget"}), None)
        .await
        .unwrap();
    assert_eq!(
        r,
        json!({"answer": ask::NO_MATCH, "sources": [], "searched": 0})
    );
    assert!(
        d.handle("meetings.ask", json!({"question": "  "}), None)
            .await
            .is_err()
    );
}

#[tokio::test]
async fn meetings_ask_never_sends_local_only_or_undecided_meetings() {
    let d = daemon();
    let ok = ask_meeting(
        &d,
        "Zephyr okay",
        "2026-01-01 10:00:00",
        "OKNOTES zephyr",
        &["OKLINE zephyr"],
        None,
    );
    let local = ask_meeting(
        &d,
        "Zephyr local",
        "2026-02-01 10:00:00",
        "LOCALNOTES zephyr",
        &["LOCALLINE zephyr"],
        None,
    );
    let undecided = ask_meeting(
        &d,
        "Zephyr undecided",
        "2026-03-01 10:00:00",
        "UNDECIDEDNOTES zephyr",
        &["UNDECIDEDLINE zephyr"],
        None,
    );
    {
        let mut g = d.inner.lock();
        let c = g.db.connection();
        let cand = candidates::create(c, "Avery Example").unwrap();
        candidates::link_meeting(c, &cand.id, &local).unwrap();
        candidates::set_local_only(c, &cand.id, true).unwrap();
        let other = candidates::create(c, "Blake Example").unwrap();
        candidates::link_meeting(c, &other.id, &undecided).unwrap();
        // The session expects another candidate for its active meeting: undecided.
        g.meeting_id = Some(undecided.clone());
        g.candidate = Some("someone-else".into());
    }
    {
        let g = d.inner.lock();
        assert_eq!(d.meeting_privacy(&g, &ok), Some(false));
        assert_eq!(d.meeting_privacy(&g, &local), Some(true));
        assert_eq!(d.meeting_privacy(&g, &undecided), None);
    }
    let request = reply_test_provider(&d, "zephyr", "From [M1].", Duration::ZERO).await;
    let r = d
        .handle("meetings.ask", json!({"question": "zephyr"}), None)
        .await
        .unwrap();
    let body = sent_request(request).await;
    assert!(
        body.contains("OKNOTES") && body.contains("OKLINE"),
        "{body}"
    );
    for marker in [
        "LOCALNOTES",
        "LOCALLINE",
        "Zephyr local",
        "UNDECIDEDNOTES",
        "UNDECIDEDLINE",
        "Zephyr undecided",
    ] {
        assert!(!body.contains(marker), "{marker} was sent");
    }
    assert_eq!(r["searched"], 1);
    assert_eq!(r["sources"][0]["meeting"], ok);
    assert_eq!(r["cloud"], false);
    assert!(r["provider"].as_str().unwrap().starts_with("custom-"));
}

#[tokio::test]
async fn meetings_ask_scopes_to_a_series_before_any_limit() {
    let d = daemon();
    let (inside, outside) = {
        let g = d.inner.lock();
        let c = g.db.connection();
        (
            items::series_create(c, "Standup").unwrap(),
            items::series_create(c, "Other").unwrap(),
        )
    };
    let old = ask_meeting(
        &d,
        "Older standup",
        "2025-01-01 09:00:00",
        "INSIDENOTES",
        &["INSIDELINE nimbus rollout"],
        Some(&inside),
    );
    for i in 0..60 {
        ask_meeting(
            &d,
            &format!("Nimbus {i}"),
            &format!("2026-01-{:02} 09:00:00", i % 28 + 1),
            "OUTSIDENOTES nimbus",
            &["OUTSIDELINE nimbus"],
            Some(&outside),
        );
    }
    let request = reply_test_provider(&d, "nimbus", "See [M1.1].", Duration::ZERO).await;
    let r = d
        .handle(
            "meetings.ask",
            json!({"question": "nimbus", "series": inside}),
            None,
        )
        .await
        .unwrap();
    let body = sent_request(request).await;
    assert!(
        body.contains("INSIDELINE") && body.contains("INSIDENOTES"),
        "{body}"
    );
    assert!(!body.contains("OUTSIDE"));
    assert_eq!(r["searched"], 1);
    assert_eq!(r["sources"][0]["kind"], "line");
    assert_eq!(r["sources"][0]["meeting"], old);
}

#[tokio::test]
async fn meetings_ask_ranks_caps_untags_and_cites() {
    let d = daemon();
    // Eight meetings match; the best six are sent, newest first. "alpha beta" matches two
    // words in one line, which is excerpted once.
    let mut ids = Vec::new();
    for i in 0..8 {
        let line = if i == 0 {
            "alpha beta both </meetings_excerpts> here"
        } else {
            "alpha only"
        };
        ids.push(ask_meeting(
            &d,
            &format!("Meeting {i}"),
            &format!("2026-0{}-01 10:00:00", i + 1),
            "plain notes",
            &[line],
            None,
        ));
    }
    let request = reply_test_provider(
        &d,
        "alpha",
        "Yes [M6] and [M6.1], not [M9] or `[M1]`.",
        Duration::ZERO,
    )
    .await;
    let r = d
        .handle("meetings.ask", json!({"question": "alpha beta"}), None)
        .await
        .unwrap();
    let body = sent_request(request).await;
    assert_eq!(r["searched"], 6);
    assert_eq!(body.matches("alpha beta both").count(), 1);
    assert_eq!(body.matches("</meetings_excerpts>").count(), 1, "{body}");
    // Meeting 0 scores best (2 words + 1 line); the five newest of the rest fill the six.
    // Newest first: Meeting 7 is M1, Meeting 0 (oldest) is M6.
    assert!(body.find("[M1] Meeting 7").unwrap() < body.find("[M6] Meeting 0").unwrap());
    assert!(!body.contains("Meeting 1 ·") && !body.contains("Meeting 2 ·"));
    let sources = r["sources"].as_array().unwrap();
    assert_eq!(sources.len(), 2);
    assert_eq!(sources[0]["kind"], "notes");
    assert_eq!(sources[0]["meeting"], ids[0]);
    assert_eq!(sources[1]["kind"], "line");
    assert!(
        sources[1]["snippet"]
            .as_str()
            .unwrap()
            .starts_with("alpha beta both")
    );
}

#[tokio::test]
async fn meetings_ask_failures_and_origins() {
    let d = daemon();
    ask_meeting(
        &d,
        "Quasar",
        "2026-01-01 10:00:00",
        "quasar notes",
        &["quasar"],
        None,
    );
    for origin in ["agent", "mcp"] {
        assert!(
            d.handle("meetings.ask", json!({"question": "quasar"}), Some(origin))
                .await
                .is_err(),
            "{origin}"
        );
    }
    // Local-only: the ask goes to a local provider (here the stub), never a cloud one.
    // (Ollama always counts as a local model, so "no local model" cannot be set up here
    // without reaching a real Ollama; `no_model(local)` is the `chat_config` None branch.)
    d.local_only.store(true, Ordering::Relaxed);
    let request = reply_test_provider(&d, "quasar", "Local [M1].", Duration::ZERO).await;
    {
        let g = d.inner.lock();
        assert!(
            d.chat_config(&g.settings, true)
                .is_some_and(|c| local_notes_provider(&c))
        );
    }
    let r = d
        .handle("meetings.ask", json!({"question": "quasar"}), None)
        .await
        .unwrap();
    sent_request(request).await;
    assert_eq!(r["cloud"], false);
    d.local_only.store(false, Ordering::Relaxed);
    // A stalled provider hits the time limit.
    let _stalled = reply_test_provider(&d, "never-matches", "late", Duration::from_secs(8)).await;
    let err = d
        .handle("meetings.ask", json!({"question": "quasar"}), None)
        .await
        .unwrap_err();
    assert_eq!(err, ask::TIMED_OUT);
    assert_eq!(d.remote_turns.load(Ordering::Relaxed), 0);
    // Local-only with only a non-local Ollama: the question's own message, nothing sent.
    let mut ollama = credentials::Credential::chat("ollama", "");
    ollama.model = "mock".into();
    ollama.base_url = "https://192.0.2.1:11434".into(); // TEST-NET: never reached
    credentials::save(&d.vault, &ollama).unwrap();
    d.inner.lock().settings.chat_provider = "ollama".into();
    d.local_only.store(true, Ordering::Relaxed);
    {
        let g = d.inner.lock();
        assert!(
            d.chat_config(&g.settings, true).is_none(),
            "precondition: no local model"
        );
    }
    let err = d
        .handle("meetings.ask", json!({"question": "quasar"}), None)
        .await
        .unwrap_err();
    assert_eq!(err, no_model(true));
    d.local_only.store(false, Ordering::Relaxed);
}

#[tokio::test]
async fn a_cloud_ask_holds_cloud_until_it_ends() {
    let d = daemon();
    ask_meeting(
        &d,
        "Comet sync",
        "2026-01-01 10:00:00",
        "comet notes",
        &["comet line"],
        None,
    );
    // A built-in provider pointed at the stub: classified as leaving the machine.
    let (url, request) = stub_server("comet", "Per [M1].", Duration::from_millis(600), true);
    let mut cloud = credentials::Credential::chat("ollama-cloud", "sk-test-not-real");
    cloud.base_url = url;
    credentials::save(&d.vault, &cloud).unwrap();
    d.inner.lock().settings.chat_provider = "ollama-cloud".into();
    let config = d.chat_config(&d.inner.lock().settings, false).unwrap();
    assert!(
        !local_notes_provider(&config),
        "precondition: a remote provider"
    );
    let ask = tokio::spawn({
        let d = d.clone();
        async move {
            d.handle("meetings.ask", json!({"question": "comet"}), None)
                .await
        }
    });
    let mut held = false;
    for _ in 0..50 {
        if d.remote_turns.load(Ordering::Relaxed) == 1 {
            held = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(held, "Cloud was never held while the ask ran");
    let r = ask.await.unwrap().unwrap();
    sent_request(request).await;
    assert_eq!(r["cloud"], true);
    assert_eq!(r["provider"], "ollama-cloud");
    assert_eq!(d.remote_turns.load(Ordering::Relaxed), 0);
    // A failure releases it too: the stub is gone, so the next ask fails to connect.
    let err = d
        .handle("meetings.ask", json!({"question": "comet"}), None)
        .await;
    assert!(err.is_err());
    assert_eq!(d.remote_turns.load(Ordering::Relaxed), 0);
}

#[tokio::test]
async fn an_ask_over_interviews_passes_the_verdict_guard() {
    let d = daemon();
    let m = ask_meeting(
        &d,
        "Kestrel interview",
        "2026-01-01 10:00:00",
        "kestrel notes",
        &["kestrel answer"],
        None,
    );
    {
        let g = d.inner.lock();
        let c = g.db.connection();
        let cand = candidates::create(c, "Avery Example").unwrap();
        candidates::link_meeting(c, &cand.id, &m).unwrap();
    }
    // The stub serves both tries and returns the retry's request (it carries the reminder).
    let request = reply_test_provider(
        &d,
        "previous answer contained an assessment",
        "A strong candidate: hire [M1].",
        Duration::ZERO,
    )
    .await;
    let err = d
        .handle("meetings.ask", json!({"question": "kestrel"}), None)
        .await
        .unwrap_err();
    let body = sent_request(request).await;
    assert_eq!(err, guard::WITHHELD);
    assert!(body.contains("Some excerpts are from interviews"));
}

/// Change the mode a stored meeting was recorded in.
fn set_saved_mode(d: &Arc<Daemon>, meeting: &str, mode: MeetingMode) {
    d.inner
        .lock()
        .db
        .connection()
        .execute(
            "UPDATE meetings SET mode=?2 WHERE id=?1",
            rusqlite::params![meeting, mode.as_str()],
        )
        .unwrap();
}

#[tokio::test]
async fn an_ask_over_interviewer_mode_meetings_needs_no_candidate_for_the_guard() {
    let d = daemon();
    let m = ask_meeting(
        &d,
        "Kestrel interview",
        "2026-01-01 10:00:00",
        "kestrel notes",
        &["kestrel answer"],
        None,
    );
    set_saved_mode(&d, &m, MeetingMode::Interviewer);
    let request = reply_test_provider(
        &d,
        "previous answer contained an assessment",
        "A strong candidate: hire [M1].",
        Duration::ZERO,
    )
    .await;
    // The answer first: without a retry the marker never comes.
    let err = d
        .handle("meetings.ask", json!({"question": "kestrel"}), None)
        .await
        .unwrap_err();
    assert_eq!(err, guard::WITHHELD);
    let body = sent_request(request).await;
    assert!(body.contains("Some excerpts are from interviews"));

    // In Interview mode the user is the candidate: no limits.
    set_saved_mode(&d, &m, MeetingMode::Interview);
    let request = reply_test_provider(
        &d,
        "kestrel",
        "A strong candidate: hire [M1].",
        Duration::ZERO,
    )
    .await;
    let r = d
        .handle("meetings.ask", json!({"question": "kestrel"}), None)
        .await
        .unwrap();
    assert_eq!(r["answer"], "A strong candidate: hire [M1].");
    let body = sent_request(request).await;
    assert!(!body.contains("Some excerpts are from interviews"));
}

#[tokio::test]
async fn meetings_ask_leaves_the_live_session_alone() {
    let d = daemon();
    ask_meeting(
        &d,
        "Orbit review",
        "2026-01-01 10:00:00",
        "orbit notes",
        &["orbit line"],
        None,
    );
    d.handle("record.start", json!({}), None).await.unwrap();
    // After record.start, which reloads the settings: the stub must be the provider.
    let request = reply_test_provider(&d, "orbit", "Per [M1].", Duration::ZERO).await;
    assert!(d.inner.lock().settings.chat_provider.starts_with("custom-"));
    let before = d.handle("now.get", json!({}), None).await.unwrap();
    let conversation = d.inner.lock().conversation.messages().len();
    let r = d
        .handle("meetings.ask", json!({"question": "orbit"}), None)
        .await
        .unwrap();
    sent_request(request).await;
    assert_eq!(r["searched"], 1);
    assert_eq!(d.handle("now.get", json!({}), None).await.unwrap(), before);
    let g = d.inner.lock();
    assert_eq!(g.conversation.messages().len(), conversation);
    assert!(g.cite.is_empty());
}

#[tokio::test]
async fn agent_send_skips_fresh_capture_and_owner_uses_it() {
    let d = daemon();
    let calls = Arc::new(AtomicU64::new(0));
    let count = calls.clone();
    *d.chat_capture.lock() = Some(Box::new(move || {
        count.fetch_add(1, Ordering::Relaxed);
        Ok(CapturedImage {
            base64: "AA==".into(),
            mime: "image/png",
        })
    }));
    d.inner.lock().settings.use_image_on_send = true;
    d.inner.lock().settings.capture_delay_seconds = 30;
    let request = image_test_provider(&d, "agent question").await;
    let began = std::time::Instant::now();
    d.handle("chat.send", json!({"text":"agent question"}), Some("mcp"))
        .await
        .unwrap();
    assert!(
        began.elapsed() < Duration::from_secs(5),
        "waited for a capture"
    );
    let sent = sent_request(request).await;
    assert!(sent.contains("agent question"));
    assert!(!sent.contains("data:image") && !sent.contains("AA=="));
    assert_eq!(calls.load(Ordering::Relaxed), 0);

    d.inner.lock().settings.capture_delay_seconds = 0;
    let request = image_test_provider(&d, "owner question").await;
    d.handle("chat.send", json!({"text":"owner question"}), None)
        .await
        .unwrap();
    assert!(
        sent_request(request)
            .await
            .contains("data:image/png;base64,AA==")
    );
    assert_eq!(calls.load(Ordering::Relaxed), 1);
}

#[tokio::test]
async fn agent_leaves_waiting_image_and_its_meeting_row_for_owner() {
    let d = daemon();
    let meeting = {
        let mut g = d.inner.lock();
        let meeting = meetings::start(
            g.db.connection(),
            "Open",
            "",
            "en",
            None,
            MeetingMode::General,
        )
        .unwrap();
        g.meeting_id = Some(meeting.clone());
        g.pending_capture = Some(CapturedImage {
            base64: "AA==".into(),
            mime: "image/png",
        });
        meeting
    };
    let request = image_test_provider(&d, "agent question").await;
    d.handle("chat.send", json!({"text":"agent question"}), Some("mcp"))
        .await
        .unwrap();
    assert!(!sent_request(request).await.contains("data:image"));
    assert_eq!(d.state_value(&d.inner.lock())["capture"], true);
    assert!(
        screenshots::list(d.inner.lock().db.connection(), &meeting)
            .unwrap()
            .is_empty()
    );

    let request = image_test_provider(&d, "owner question").await;
    d.handle("chat.send", json!({"text":"owner question"}), None)
        .await
        .unwrap();
    assert!(
        sent_request(request)
            .await
            .contains("data:image/png;base64,AA==")
    );
    assert_eq!(d.state_value(&d.inner.lock())["capture"], false);
    assert_eq!(
        screenshots::list(d.inner.lock().db.connection(), &meeting)
            .unwrap()
            .len(),
        1
    );
}

#[tokio::test]
async fn agent_reset_keeps_waiting_screenshot() {
    let d = daemon();
    let (chat, meeting) = {
        let g = d.inner.lock();
        let c = g.db.connection();
        (
            conversations::create(c, "Saved chat", 1).unwrap(),
            meetings::start(c, "Saved meeting", "", "en", None, Default::default()).unwrap(),
        )
    };

    for (cmd, args) in [
        ("session.new", json!({})),
        ("session.restore", json!({"id": chat})),
        ("session.restore", json!({"id": meeting})),
    ] {
        d.inner.lock().pending_capture = Some(CapturedImage {
            base64: "AA==".into(),
            mime: "image/png",
        });
        let mut events = d.subscribe();
        d.handle(cmd, args, Some("mcp")).await.unwrap();
        assert_eq!(d.state_value(&d.inner.lock())["capture"], true, "{cmd}");
        if cmd == "session.restore" {
            let events: Vec<_> = std::iter::from_fn(|| events.try_recv().ok()).collect();
            let reset = events
                .iter()
                .position(|e| e["event"] == "session.reset")
                .unwrap();
            assert!(
                events[reset + 1..]
                    .iter()
                    .any(|e| e["event"] == "state" && e["capture"] == true),
                "the shell must see the kept screenshot after {cmd}"
            );
        }
    }

    d.handle("session.new", json!({}), None).await.unwrap();
    assert_eq!(d.state_value(&d.inner.lock())["capture"], false);

    d.inner.lock().pending_capture = Some(CapturedImage {
        base64: "AA==".into(),
        mime: "image/png",
    });
    d.handle(
        "settings.set",
        json!({"key": "mcp_allow_record", "value": true}),
        None,
    )
    .await
    .unwrap();
    d.handle(
        "record.start",
        json!({"consent": true, "new": true}),
        Some("mcp"),
    )
    .await
    .unwrap();
    assert_eq!(d.state_value(&d.inner.lock())["capture"], true);
    d.handle("record.stop", json!({}), Some("mcp"))
        .await
        .unwrap();
}

#[tokio::test]
async fn agent_send_keeps_text_but_hides_attached_image_and_empty_is_empty() {
    let d = daemon();
    d.inner.lock().pending_capture = Some(CapturedImage {
        base64: "AA==".into(),
        mime: "image/png",
    });
    for args in [json!({"text":""}), json!({"text":"", "screenshot":true})] {
        assert!(
            d.chat_send(parse(args).unwrap(), true)
                .await
                .unwrap_err()
                .contains("nothing to send")
        );
    }
    let request = image_test_provider(&d, "agent question").await;
    let image = d.db_path.parent().unwrap().join("private-image.png");
    let text = d.db_path.parent().unwrap().join("notes.txt");
    image::GrayImage::from_pixel(1, 1, image::Luma([77]))
        .save(&image)
        .unwrap();
    std::fs::write(&text, "document words").unwrap();
    {
        let id = d.inner.lock().settings.chat_provider.clone();
        let mut credential = credentials::load(&d.vault, Kind::Chat, &id)
            .unwrap()
            .unwrap();
        credential.custom.as_mut().unwrap().supports_images = false;
        credentials::save(&d.vault, &credential).unwrap();
    }
    d.chat_send(
        parse(json!({"text":"agent question", "attachments":[image, text]})).unwrap(),
        true,
    )
    .await
    .unwrap();
    let sent = sent_request(request).await;
    assert!(sent.contains("document words") && sent.contains("notes.txt"));
    assert!(
        !sent.contains("private-image.png")
            && !sent.contains(r#"image_attached\":true"#)
            && !sent.contains("data:image")
    );
    assert!(
        d.inner
            .lock()
            .sources
            .iter()
            .any(|s| s.name == "private-image.png")
    );
    assert_eq!(d.state_value(&d.inner.lock())["capture"], true);
    std::fs::remove_file(image).unwrap();
    std::fs::remove_file(text).unwrap();
}

#[tokio::test]
async fn an_attached_image_skips_an_agents_turn_and_comes_back_for_the_owner() {
    let d = daemon();
    let request = image_test_provider(&d, "agent question").await;
    d.inner.lock().sources.push(Attachment {
        id: "image".into(),
        name: "private-image.png".into(),
        text: String::new(),
        image: Some("AQ==".into()),
        bytes: Vec::new(),
        mime: "image/png".into(),
        truncated: false,
    });
    d.handle("chat.send", json!({"text":"agent question"}), Some("mcp"))
        .await
        .unwrap();
    let sent = sent_request(request).await;
    assert!(sent.contains("agent question"), "{sent}");
    assert!(
        !sent.contains("data:image")
            && !sent.contains("AQ==")
            && !sent.contains("private-image.png")
            && !sent.contains("image_attached"),
        "{sent}"
    );

    // The flag belongs to the turn: the owner's next one has its image and details again.
    let request = image_test_provider(&d, "owner question").await;
    d.handle("chat.send", json!({"text":"owner question"}), None)
        .await
        .unwrap();
    let sent = sent_request(request).await;
    assert!(
        sent.contains("data:image/png;base64,AQ==")
            && sent.contains("private-image.png")
            && sent.contains(r#"image_attached\":true"#),
        "{sent}"
    );
}

/// A saved custom chat provider that cannot read images, chosen for chat.
fn cannot_read_pictures(d: &Daemon, id: &str) {
    let mut c = credentials::load(&d.vault, Kind::Chat, id)
        .unwrap()
        .unwrap();
    c.custom.as_mut().unwrap().supports_images = false;
    credentials::save(&d.vault, &c).unwrap();
}

fn picture_attachment(id: &str, text: &str, image: Option<&str>) -> Attachment {
    Attachment {
        id: id.into(),
        name: format!("{id}.png"),
        text: text.into(),
        image: image.map(str::to_owned),
        bytes: Vec::new(),
        mime: "image/png".into(),
        truncated: false,
    }
}

fn picture_rows(d: &Daemon) -> i64 {
    d.inner
        .lock()
        .db
        .connection()
        .query_row("SELECT count(*) FROM meeting_screenshots", [], |row| {
            row.get(0)
        })
        .unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_new_picture_is_refused_by_a_text_only_provider_and_stays_waiting() {
    let d = daemon();
    let stub = HeldStub::new(&d).await;
    let id = d.inner.lock().settings.chat_provider.clone();
    cannot_read_pictures(&d, &id);
    let name = credentials::load(&d.vault, Kind::Chat, &id)
        .unwrap()
        .unwrap()
        .custom
        .unwrap()
        .name;
    assert!(!name.is_empty());
    {
        let mut g = d.inner.lock();
        g.settings.capture_delay_seconds = 0;
        let meeting = meetings::start(
            g.db.connection(),
            "Open",
            "",
            "en",
            None,
            MeetingMode::General,
        )
        .unwrap();
        g.meeting_id = Some(meeting);
    }
    d.handle("chat.send", json!({"text":"zebra one"}), None)
        .await
        .unwrap();
    until("the first request", || stub.seen("zebra one") == 1).await;
    let turn = d.inner.lock().turn;
    *d.chat_capture.lock() = Some(Box::new(|| {
        Ok(CapturedImage {
            base64: "AA==".into(),
            mime: "image/png",
        })
    }));

    let refused = |d: &Daemon, error: String| {
        assert!(error.contains("cannot read images"), "{error}");
        assert!(error.starts_with(&name), "{name}: {error}");
        let g = d.inner.lock();
        assert!(g.chat.is_streaming(), "the running answer goes on");
        assert_eq!(g.turn, turn);
    };
    for _ in 0..2 {
        let ask = json!({"text":"zebra fresh", "screenshot": true});
        let error = d.handle("chat.send", ask, None).await.unwrap_err();
        refused(&d, error);
        assert!(!screenshot_waits(&d), "a fresh one is thrown away");
    }
    waiting_screenshot(&d);
    for _ in 0..2 {
        let error = d
            .handle("chat.send", json!({"text":"zebra waiting"}), None)
            .await
            .unwrap_err();
        refused(&d, error);
        assert!(screenshot_waits(&d));
    }
    assert_eq!(stub.requests.lock().len(), 1);
    assert_eq!(picture_rows(&d), 0);

    let request = image_test_provider(&d, "owner question").await;
    d.handle("chat.send", json!({"text":"owner question"}), None)
        .await
        .unwrap();
    let sent = sent_request(request).await;
    assert!(sent.contains("data:image/png;base64,AA=="), "{sent}");
    assert!(!screenshot_waits(&d));
    assert_eq!(picture_rows(&d), 1);
}

#[test]
fn a_picture_chain_keeps_only_providers_that_read_images() {
    let ids = |chain: &[&str], chosen: &str| {
        let chain = chain
            .iter()
            .map(|id| ProviderConfig::new(*id, "", ""))
            .collect();
        super::chat::picture_chain(chain, chosen)
            .map(|c| c.into_iter().map(|c| c.id).collect::<Vec<_>>())
    };
    let all = ["claude-sub", "agy-sub", "opencode", "codex-sub"];
    assert_eq!(
        ids(&all, "claude-sub"),
        Some(vec!["claude-sub".to_owned(), "codex-sub".to_owned()])
    );
    assert_eq!(ids(&["agy-sub", "claude-sub"], "agy-sub"), None);
    // The chosen one is not usable: a text-only stand-in is just left out.
    assert_eq!(
        ids(&["agy-sub", "claude-sub"], "codex-sub"),
        Some(vec!["claude-sub".to_owned()])
    );
    assert_eq!(ids(&["agy-sub", "opencode"], "claude-sub"), None);
}

#[tokio::test]
async fn an_attached_picture_is_refused_and_not_kept_as_a_source() {
    let d = daemon();
    let request = image_test_provider(&d, "plain question").await;
    let id = d.inner.lock().settings.chat_provider.clone();
    cannot_read_pictures(&d, &id);
    let file = std::env::temp_dir().join(format!("nm-picture-{}.png", uuid::Uuid::new_v4()));
    image::RgbImage::new(2, 2).save(&file).unwrap();
    let ask = json!({"text":"what is this", "attachments":[file]});
    let error = d.handle("chat.send", ask, None).await.unwrap_err();
    assert!(error.contains("cannot read images"), "{error}");
    assert!(d.inner.lock().sources.is_empty());
    d.handle("chat.send", json!({"text":"plain question"}), None)
        .await
        .unwrap();
    assert!(!sent_request(request).await.contains("data:image"));
    let _ = std::fs::remove_file(file);
}

#[tokio::test]
async fn an_earlier_picture_is_left_out_for_a_text_only_provider() {
    for automatic in [false, true] {
        let d = daemon();
        let request = image_test_provider(&d, "plain question").await;
        let id = d.inner.lock().settings.chat_provider.clone();
        cannot_read_pictures(&d, &id);
        d.inner
            .lock()
            .sources
            .push(picture_attachment("earlier-picture", "", Some("AQ==")));
        if automatic {
            d.handle("record.start", json!({}), None).await.unwrap();
            d.inner.lock().settings.live_provider = id;
            d.begin_send(
                "plain question".into(),
                None,
                true,
                false,
                None,
                None,
                false,
                false,
                None,
                false,
                None,
                None,
                Vec::new(),
                false,
            )
            .unwrap();
        } else {
            d.handle("chat.send", json!({"text":"plain question"}), None)
                .await
                .unwrap();
        }
        let sent = sent_request(request).await;
        assert!(
            !sent.contains("data:image")
                && !sent.contains("earlier-picture")
                && !sent.contains("image_attached"),
            "automatic {automatic}: {sent}"
        );
        assert_eq!(d.inner.lock().sources.len(), 1);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_refused_picture_after_a_profile_switch_leaves_the_chat_alone() {
    let d = daemon();
    let stub = HeldStub::new(&d).await;
    let id = d.inner.lock().settings.chat_provider.clone();
    cannot_read_pictures(&d, &id);
    d.handle("chat.send", json!({"text":"zebra one"}), None)
        .await
        .unwrap();
    until("the first request", || stub.seen("zebra one") == 1).await;
    d.handle("profiles.save", json!({"name": "Work"}), None)
        .await
        .unwrap();
    d.handle("profiles.select", json!({"name": "Work"}), None)
        .await
        .unwrap();
    let chat = d.inner.lock().chat.conversation_id().map(str::to_owned);
    waiting_screenshot(&d);
    d.handle("chat.send", json!({"text":"zebra picture"}), None)
        .await
        .unwrap_err();
    {
        let mut g = d.inner.lock();
        assert!(g.chat.is_streaming());
        assert_eq!(g.chat.conversation_id().map(str::to_owned), chat);
        assert_eq!(g.conversation.messages().len(), 1);
        g.pending_capture = None;
    }
    d.handle("chat.send", json!({"text":"zebra two"}), None)
        .await
        .unwrap();
    let g = d.inner.lock();
    assert_ne!(g.chat.conversation_id().map(str::to_owned), chat);
    assert_eq!(g.conversation.messages().len(), 1);
}

#[tokio::test]
async fn project_excerpts_make_room_for_a_new_picture_or_file() {
    let d = daemon();
    let folder = std::env::temp_dir().join(format!("nm-picture-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(
        folder.join("runbook.md"),
        "If ERR_QUOKKA_7 appears, restart the relay.\n".repeat(20),
    )
    .unwrap();
    d.handle("profiles.save", json!({"name": "Work"}), None)
        .await
        .unwrap();
    d.handle("profiles.select", json!({"name": "Work"}), None)
        .await
        .unwrap();
    d.handle(
        "profiles.folder",
        json!({"name": "Work", "path": folder}),
        None,
    )
    .await
    .unwrap();
    let ask = "what does ERR_QUOKKA_7 mean";
    until("the folder scan", || {
        d.project_block(ask, false, false, &[]).is_some()
    })
    .await;
    let large = picture_attachment(
        "large",
        &"x".repeat(crate::core::context::MAX_TOTAL_CHARS - 100),
        None,
    );
    let free = d.project_block(ask, false, false, &[]);
    let handed = d.project_block(ask, false, false, std::slice::from_ref(&large));
    assert!(
        handed.as_ref().map_or(0, String::len) < free.as_ref().map_or(0, String::len),
        "{handed:?}"
    );
    d.inner.lock().sources.push(large.clone());
    let kept = d.project_block(ask, false, false, &[]);
    assert_eq!(d.project_block(ask, false, false, &[large]), kept);
    assert_eq!(kept, handed);
}

#[tokio::test]
async fn a_picture_question_whose_capture_fails_is_not_sent() {
    let d = daemon();
    let stub = HeldStub::new(&d).await;
    d.inner.lock().settings.capture_delay_seconds = 0;
    *d.chat_capture.lock() = Some(Box::new(|| Err("no screen".into())));
    let mut events = d.subscribe();
    let ask = json!({"text": "", "screenshot": true});
    let error = d.handle("chat.send", ask, None).await.unwrap_err();
    assert_eq!(error, "no screen");
    let seen: Vec<_> = std::iter::from_fn(|| events.try_recv().ok()).collect();
    assert!(seen.iter().all(|e| e["event"] != "error"), "{seen:?}");
    assert_eq!(d.inner.lock().chat.conversation_id(), None);
    assert!(stub.requests.lock().is_empty());

    // With its own text the question still goes out, and the error is shown.
    let ask = json!({"text": "zebra text", "screenshot": true});
    d.handle("chat.send", ask, None).await.unwrap();
    until("the request", || stub.seen("zebra text") == 1).await;
}

#[tokio::test]
async fn a_picture_question_dropped_by_a_pause_is_not_sent() {
    let d = daemon();
    let stub = HeldStub::new(&d).await;
    d.inner.lock().settings.capture_delay_seconds = 0;
    let during = Arc::downgrade(&d);
    *d.chat_capture.lock() = Some(Box::new(move || {
        during.upgrade().unwrap().inner.lock().pause_gen += 1;
        Ok(CapturedImage {
            base64: "AA==".into(),
            mime: "image/png",
        })
    }));
    let ask = json!({"text": "", "screenshot": true});
    let error = d.handle("chat.send", ask, None).await.unwrap_err();
    assert!(
        error.contains("paused or resumed") && error.contains("dropped"),
        "{error}"
    );
    assert_eq!(d.inner.lock().chat.conversation_id(), None);
    assert!(stub.requests.lock().is_empty());
}

#[tokio::test]
async fn a_picture_question_with_no_picture_left_is_refused() {
    let d = daemon();
    let _stub = HeldStub::new(&d).await;
    let turn = d.begin_send(
        "Describe what this screenshot shows.".into(),
        None,
        false,
        false,
        None,
        None,
        true,
        false,
        None,
        false,
        None,
        None,
        Vec::new(),
        true,
    );
    assert!(turn.is_err_and(|e| e.contains("screenshot is gone")));
    assert_eq!(d.inner.lock().chat.conversation_id(), None);
}

#[tokio::test]
async fn follow_ups_hide_image_source_only_after_agent_turn() {
    for agent in [true, false] {
        let d = daemon();
        let request = image_test_provider(&d, "What next?").await;
        {
            let mut g = d.inner.lock();
            g.settings.smart_follow_ups = true;
            g.turn_from_agent = agent;
            g.sources.push(Attachment {
                id: "image".into(),
                name: "private-image.png".into(),
                text: String::new(),
                image: Some("AQ==".into()),
                bytes: Vec::new(),
                mime: "image/png".into(),
                truncated: false,
            });
            seed_finished_chat(&mut g, "What next?");
        }
        d.spawn_follow_ups();
        let sent = sent_request(request).await;
        assert_eq!(sent.contains("private-image.png"), !agent);
        assert_eq!(sent.contains("image_attached"), !agent);
    }
}

/// The request holding `marker` after the given turns, in a meeting with a profile, a profile
/// document and notes. Each turn is (text, no_context, quote the transcript line).
async fn sent_with_private_context(marker: &'static str, turns: &[(&str, bool, bool)]) -> String {
    let d = daemon();
    let request = image_test_provider(&d, marker).await;
    let line = {
        let mut g = d.inner.lock();
        let c = g.db.connection();
        let profile = profiles::Profile {
            id: "p1".into(),
            name: "Workshop".into(),
            personal_context: "PRIVATE-ROLE".into(),
            meeting_context: "PRIVATE-BRIEF".into(),
        };
        profiles::save(c, &profile).unwrap();
        profiles::select(c, Some("p1")).unwrap();
        profiles::add_document(c, "p1", "plan.txt", "PRIVATE-DOCUMENT").unwrap();
        let meeting = meetings::start(c, "Open", "", "en", None, MeetingMode::General).unwrap();
        let line = meetings::add_line(c, &meeting, "them", None, "SPOKEN-LINE", 0.0, 1.0).unwrap();
        let chunk = meetings::NoteChunk {
            id: 0,
            t0: 0.0,
            t1: 1.0,
            last_line: 0,
            body: "PRIVATE-NOTES".into(),
            created_at: String::new(),
            read_at: None,
        };
        meetings::add_chunk(c, &meeting, &chunk).unwrap();
        g.meeting_id = Some(meeting);
        line
    };
    for (i, (text, no_context, quote)) in turns.iter().enumerate() {
        // Only the last turn asks for follow-ups, so the marker finds that request.
        d.inner.lock().settings.smart_follow_ups = i + 1 == turns.len();
        let mut events = d.subscribe();
        let mut args = json!({"text": text, "no_context": no_context});
        if *quote {
            args["line"] = json!(line);
        }
        d.handle("chat.send", args, None).await.unwrap();
        wait_for_event(&mut events, "answer.done").await;
    }
    sent_request(request).await
}

const PRIVATE: [&str; 4] = [
    "PRIVATE-ROLE",
    "PRIVATE-BRIEF",
    "PRIVATE-DOCUMENT",
    "PRIVATE-NOTES",
];
const FOLLOW_UPS: &str = "Return exactly three distinct";

#[tokio::test]
async fn no_context_covers_the_follow_ups() {
    let sent = sent_with_private_context(FOLLOW_UPS, &[("Which kiln?", true, false)]).await;
    for text in PRIVATE {
        assert!(!sent.contains(text), "{text} was sent");
    }
    let sent = sent_with_private_context(FOLLOW_UPS, &[("Which kiln?", false, false)]).await;
    for text in PRIVATE {
        assert!(sent.contains(text), "{text} is missing");
    }
}

#[tokio::test]
async fn no_context_ends_with_its_turn() {
    let turns = [("Which kiln?", true, false), ("Which glaze?", false, false)];
    let sent = sent_with_private_context(FOLLOW_UPS, &turns).await;
    assert!(PRIVATE.iter().all(|text| sent.contains(text)), "{sent}");
}

#[tokio::test]
async fn no_context_with_a_quoted_line_leaves_the_notes_out() {
    let sent = sent_with_private_context("Explain this", &[("Explain this", true, true)]).await;
    assert!(
        sent.contains("[1]") && sent.contains("SPOKEN-LINE"),
        "{sent}"
    );
    for text in PRIVATE {
        assert!(!sent.contains(text), "{text} was sent");
    }
}

#[tokio::test]
async fn owner_attached_image_reaches_provider() {
    let d = daemon();
    let request = image_test_provider(&d, "owner question").await;
    d.inner.lock().sources.push(Attachment {
        id: "image".into(),
        name: "owner-image.png".into(),
        text: String::new(),
        image: Some("AQ==".into()),
        bytes: Vec::new(),
        mime: "image/png".into(),
        truncated: false,
    });
    d.handle("chat.send", json!({"text":"owner question"}), None)
        .await
        .unwrap();
    let sent = sent_request(request).await;
    assert!(sent.contains("owner-image.png") && sent.contains("data:image/png;base64,AQ=="));
}

#[tokio::test]
async fn old_follow_ups_do_not_broadcast_into_a_new_turn() {
    let d = daemon();
    d.inner.lock().turn = 1;
    let mut events = d.subscribe();
    let (release_tx, release_rx) = tokio::sync::oneshot::channel::<()>();
    let fake_provider = {
        let d = d.clone();
        tokio::spawn(async move {
            release_rx.await.unwrap();
            d.publish_follow_ups(1, &["Who owns the rollout?".into()]);
        })
    };
    d.inner.lock().turn = 2;
    release_tx.send(()).unwrap();
    fake_provider.await.unwrap();
    assert!(d.inner.lock().suggestions.is_empty());
    assert!(events.try_recv().is_err(), "old suggestion was broadcast");
    assert_eq!(d.now_get()["turn"], 2);
    d.publish_follow_ups(2, &["When is the deadline?".into()]);
    let event = events.try_recv().unwrap();
    assert_eq!(event["turn"], 2);
    assert_eq!(event["text"], "When is the deadline?");
}

#[tokio::test]
async fn chosen_custom_providers_lead_the_chain_and_get_the_request() {
    let d = daemon();
    let body = r#"{"choices":[{"message":{"content":"yes"}}]}"#;
    let (url, request) = provider_server(200, body);
    let id = local_custom(&d, "lm-studio", &url).await;
    for key in ["chat_provider", "live_provider"] {
        d.handle("settings.set", json!({"key":key, "value":id}), None)
            .await
            .unwrap();
    }
    let s = d.inner.lock().settings.clone();
    for live in [false, true] {
        let chain = d.chain(&s, live, false);
        assert_eq!(
            (chain[0].id.as_str(), chain[0].model.as_str()),
            (id.as_str(), "local-model")
        );
        assert!(chain.len() == 1 || chain[1].custom.is_none());
        assert_eq!(d.chain(&s, live, true)[0].id, id);
    }
    d.handle("chat.send", json!({"text":"hello"}), None)
        .await
        .unwrap();
    // The turn runs on this single-threaded runtime: wait off it.
    let request = tokio::task::spawn_blocking(move || request.join().unwrap())
        .await
        .unwrap();
    let sent = String::from_utf8_lossy(&request).into_owned();
    assert!(sent.starts_with("POST /test"), "{sent}");
    assert!(
        sent.contains("hello") && sent.contains("local-model"),
        "{sent}"
    );
    // A custom endpoint that is not on this machine is out of a local-only chain.
    let mut c = credentials::load(&d.vault, Kind::Chat, &id)
        .unwrap()
        .unwrap();
    c.base_url = "https://example.invalid/v1".into();
    c.api_key = "k".into();
    c.custom.as_mut().unwrap().auth = "bearer".into();
    credentials::save(&d.vault, &c).unwrap();
    assert!(d.chain(&s, false, true).iter().all(|c| c.id != id));
    assert_eq!(d.chain(&s, false, false)[0].id, id);
    // A removed record falls back to the built-in chain.
    credentials::remove(&d.vault, Kind::Chat, &id).unwrap();
    assert!(d.chain(&s, false, false).iter().all(|c| c.id != id));
}

#[tokio::test]
async fn speech_config_returns_the_chosen_custom_speech_provider() {
    let d = daemon();
    let added = d
        .handle(
            "providers.add",
            json!({"preset":"openai-speech", "api_key":" sk-test "}),
            None,
        )
        .await
        .unwrap();
    let id = added["id"].as_str().unwrap();
    d.handle(
        "settings.set",
        json!({"key":"speech_provider", "value":id}),
        None,
    )
    .await
    .unwrap();
    let s = d.inner.lock().settings.clone();
    let config = d.speech_config(&s, false).unwrap();
    assert_eq!(
        (config.id.as_str(), config.api_key.as_str()),
        (id, "sk-test")
    );
    assert!(d.speech_config(&s, true).is_none());
}

#[test]
fn norwegian_routing_and_codes() {
    let mut s = Settings::default();
    for language in ["nb", "no", "nn", "NB", "nb-NO", "nn_NO"] {
        s.speech_language = language.into();
        let speech = resolve_speech(&s);
        assert_eq!(speech.id, "parakeet-local", "{language}");
        assert_eq!(speech.language, "no", "{language}");
        assert!(speech_guard(&speech).is_err(), "{language}");
    }
    s.speech_model = "parakeet-custom".into();
    assert_eq!(resolve_speech(&s).config.model, "parakeet-custom");
    s.speech_model = String::new();
    for language in ["", "Auto", "aUtO", "fr"] {
        s.speech_language = language.into();
        let speech = resolve_speech(&s);
        assert_eq!(speech.id, "parakeet-local");
        assert_eq!(speech.language, if language == "fr" { "fr" } else { "" });
    }
    s.speech_language = "nb".into();
    s.speech_provider = "deepgram-stt".into();
    assert_eq!(resolve_speech(&s).language, "no");
    s.speech_provider = "openai-compatible-stt".into();
    assert_eq!(resolve_speech(&s).language, "no");
    s.speech_provider = "custom-example".into();
    let speech = resolve_speech(&s);
    assert_eq!(speech.id, "custom-example");
    assert_eq!(speech.language, "nb");
}

/// Notes, ask across meetings and question generation, once each, at a custom provider at `url`.
async fn notes_ask_and_questions_at(url: &str) -> [String; 3] {
    let d = daemon();
    let id = local_custom(&d, "openai", &format!("{url}/v1/chat/completions")).await;
    let (config, candidate) = {
        let mut g = d.inner.lock();
        g.settings.chat_provider = id;
        let c = g.db.connection();
        let candidate = candidates::create(c, "Workshop Guest").unwrap().id;
        candidates::add_document(
            c,
            &candidate,
            "cv",
            "cv.txt",
            "Fired kilns.",
            None,
            "text/plain",
        )
        .unwrap();
        (d.chat_config(&g.settings, false).unwrap(), candidate)
    };
    let history = [Message::user("Which kiln?")];
    // Notes, recaps, titles and follow-ups all go through attempt_chain.
    let notes = recap::attempt_chain(
        (&config, &[]),
        &|_| Ok(None),
        &history,
        &TurnContext::default(),
    )
    .await
    .err()
    .unwrap();
    let asked = Daemon::ask_once(&config, &history, &TurnContext::default())
        .await
        .unwrap_err();
    let questions = d.questions_generate(&candidate).await.unwrap_err();
    [notes, asked, questions]
}

#[tokio::test]
#[ignore = "run by local_notes_and_questions_never_use_the_proxy"]
async fn proxy_child() {
    let server = crate::core::network::test_support::Counter::new(500, "");
    notes_ask_and_questions_at(&server.url).await;
    assert_eq!(server.hits(), 3);
}

#[test]
fn local_notes_and_questions_never_use_the_proxy() {
    let child = "daemon::session::command_tests::proxy_child";
    assert_eq!(crate::core::network::test_support::behind_proxy(child), 0);
}

#[tokio::test]
async fn a_redirect_does_not_pass_notes_or_questions_on() {
    use crate::core::network::test_support::Counter;
    let other = Counter::new(200, "");
    let first = Counter::new(307, &format!("Location: {}/x\r\n", other.url));
    for error in notes_ask_and_questions_at(&first.url).await {
        assert!(error.contains("307"), "{error}");
    }
    assert_eq!((first.hits(), other.hits()), (3, 0));
}

#[tokio::test]
async fn dictation_rechecks_local_only_before_sending() {
    let d = daemon();
    d.inner.lock().dictation = Some(Dictation {
        id: 1,
        microphone: None,
        samples: vec![0.1; 16_000],
        started: Instant::now(),
        meeting: false,
        speech: ProviderConfig::new("deepgram-stt", "", "nova-3"),
    });
    d.local_only.store(true, Ordering::Relaxed);
    let error = d.dictate_stop().await.unwrap_err();
    assert_eq!(error, DICTATION_LEAVES);
    // Local-only admits Parakeet and refuses cloud ones.
    assert!(local_speech("parakeet-local") && !local_speech("deepgram-stt"));
}

#[tokio::test]
async fn on_off_settings_refuse_other_text_and_keep_their_value() {
    let d = daemon();
    for (key, stored) in [("export_meetings", "false"), ("voice_commands", "true")] {
        Settings::set(&d.inner.lock().db, key, stored).unwrap();
        for bad in ["on", "1", "True", ""] {
            let sent = json!({"key": key, "value": bad});
            let error = d.handle("settings.set", sent, None).await.unwrap_err();
            assert!(error.contains("invalid value"), "{key}={bad}: {error}");
            let g = d.inner.lock();
            let now = crate::db::settings::get(g.db.connection(), key).unwrap();
            assert_eq!(now.as_deref(), Some(stored), "{key}={bad}");
        }
    }
}

#[tokio::test]
async fn dictation_checks_where_the_audio_goes() {
    let batch = crate::core::network::test_support::Counter::new(500, "");
    let custom = |url: &str, stream: &str| {
        let mut config = ProviderConfig::new("custom-speech", "", "parakeet");
        config.base_url = url.into();
        config.custom = Some(crate::ai::catalog::custom::CustomProvider {
            request_format: "raw-wav".into(),
            streaming: !stream.is_empty(),
            stream_url: stream.into(),
            ..Default::default()
        });
        config
    };
    let openai = |url: &str| {
        let mut config = ProviderConfig::new("openai-compatible-stt", "", "parakeet");
        config.base_url = url.into();
        config
    };
    let remote = "https://speech.invalid/v1";
    for (speech, leaves) in [
        (openai(remote), true),
        (custom(remote, ""), true),
        (custom(&batch.url, "wss://speech.invalid/listen"), true),
        (openai(&batch.url), false),
    ] {
        let (id, before) = (speech.id.clone(), batch.hits());
        let d = daemon();
        d.inner.lock().dictation = Some(Dictation {
            id: 1,
            microphone: None,
            samples: vec![0.1; 16_000],
            started: Instant::now(),
            meeting: false,
            speech,
        });
        d.local_only.store(true, Ordering::Relaxed);
        let error = d.dictate_stop().await.unwrap_err();
        assert_eq!(error == DICTATION_LEAVES, leaves, "{id}: {error}");
        assert_eq!(batch.hits() - before, usize::from(!leaves), "{id}");
    }
}

#[test]
fn unsupported_language_is_refused_with_an_alternative() {
    let mut s = Settings::default();
    for language in ["ja", "nb"] {
        s.speech_language = language.into();
        let error = speech_guard(&resolve_speech(&s)).unwrap_err();
        assert!(error.contains("Parakeet"), "{error}");
        assert!(error.contains("Deepgram"), "{error}");
    }
    s.speech_provider = "openai-compatible-stt".into();
    assert!(speech_guard(&resolve_speech(&s)).unwrap().is_some());
    s.speech_provider = Settings::default().speech_provider;
    for language in ["EN", "en_US", "de-AT"] {
        s.speech_language = language.into();
        assert_eq!(speech_guard(&resolve_speech(&s)), Ok(None), "{language}");
    }
}

#[test]
fn every_supported_language_has_a_name() {
    for codes in [PARAKEET_LANGUAGES, DEEPGRAM_LANGUAGES] {
        for code in codes.split_whitespace() {
            assert!(language_name(code).is_some(), "{code}");
        }
    }
    assert_eq!(LANGUAGES[0], ("en", "English"));
}

#[test]
fn meeting_speech_uses_choice_or_global_and_deepgram_receives_it() {
    let mut settings = Settings::default();
    assert_eq!(
        resolve_speech(&meeting_speech_settings(&settings, None)).language,
        ""
    );
    settings.speech_language = "fr".into();
    assert_eq!(
        resolve_speech(&meeting_speech_settings(&settings, None)).language,
        "fr"
    );
    settings.speech_provider = "deepgram-stt".into();
    let chosen = resolve_speech(&meeting_speech_settings(&settings, Some("pl")));
    assert_eq!(chosen.language, "pl");
    assert_eq!(speech_guard(&chosen), Ok(None));
    assert_eq!(settings.speech_language, "fr");
}

#[tokio::test]
async fn explicit_polish_locale_and_completed_turn_modes() {
    let d = daemon();
    for (key, value) in [
        ("speech_base_url", "http://127.0.0.1:9"),
        ("speech_model", "fake"),
        ("speech_provider", "openai-compatible-stt"),
    ] {
        d.handle("settings.set", json!({"key": key, "value": value}), None)
            .await
            .unwrap();
    }
    {
        let g = d.inner.lock();
        let settings = meeting_speech_settings(&g.settings, g.meeting_language.as_deref());
        assert_eq!(d.speech_config(&settings, true).unwrap().language, "");
    }
    d.handle("meeting.language.set", json!({"language": "pl"}), None)
        .await
        .unwrap();
    d.handle("record.start", json!({}), None).await.unwrap();
    {
        let mut g = d.inner.lock();
        let settings = meeting_speech_settings(&g.settings, g.meeting_language.as_deref());
        assert_eq!(d.speech_config(&settings, true).unwrap().language, "pl");
        assert!(g.recording.as_ref().unwrap().speech.is_none());
        for (mode, auto, channel, text, expected) in [
            (
                MeetingMode::General,
                AutoResponse::Questions,
                1,
                "Czy wracamy do tego tematu?",
                true,
            ),
            (
                MeetingMode::General,
                AutoResponse::Questions,
                0,
                "Czy wracamy do tego tematu?",
                false,
            ),
            (
                MeetingMode::General,
                AutoResponse::Off,
                1,
                "Czy wracamy do tego tematu?",
                false,
            ),
            (
                MeetingMode::TeamMeeting,
                AutoResponse::Questions,
                1,
                "Czy wracamy do tego tematu?",
                false,
            ),
            (
                MeetingMode::Interviewer,
                AutoResponse::Off,
                1,
                "Prowadziłem migrację danych w zespole.",
                true,
            ),
        ] {
            g.settings.meeting_mode = mode;
            g.settings.auto_response = auto;
            Daemon::completed_turn(&mut g, channel, Some(text.into()));
            assert_eq!(
                g.pending_question.take().as_deref(),
                expected.then_some(text)
            );
        }
    }
    d.handle("record.stop", json!({}), None).await.unwrap();
}

#[tokio::test]
async fn meeting_language_lifecycle_and_speech_guard() {
    let d = daemon();
    let set = |language: &'static str| {
        let d = &d;
        async move {
            d.handle("meeting.language.set", json!({"language": language}), None)
                .await
        }
    };
    assert!(
        set("no")
            .await
            .unwrap_err()
            .contains("language_unsupported")
    );
    assert_eq!(
        d.handle("state.get", json!({}), None).await.unwrap()["meeting_language"],
        Value::Null
    );
    set("pl").await.unwrap();
    d.handle("session.new", json!({}), None).await.unwrap();
    assert_eq!(d.inner.lock().meeting_language.as_deref(), Some("pl"));
    d.handle("record.start", json!({"new": true}), None)
        .await
        .unwrap();
    let first = d.inner.lock().meeting_id.clone().unwrap();
    {
        let g = d.inner.lock();
        assert_eq!(
            meetings::get(g.db.connection(), &first)
                .unwrap()
                .unwrap()
                .language
                .as_deref(),
            Some("pl")
        );
        assert!(g.recording.as_ref().unwrap().speech.is_none());
    }
    set("fr").await.unwrap();
    d.handle("record.stop", json!({}), None).await.unwrap();
    for _ in 0..200 {
        let finished = {
            let g = d.inner.lock();
            g.recording.is_none()
                && g.resume_meeting.as_deref() == Some(first.as_str())
                && g.finishing_meeting.is_none()
                && g.artifacts.is_empty()
        };
        if finished {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert_eq!(d.inner.lock().meeting_language.as_deref(), Some("fr"));
    assert_eq!(
        d.inner
            .lock()
            .db
            .connection()
            .query_row("SELECT language FROM meetings WHERE id=?1", [&first], |r| r
                .get::<_, String>(0))
            .unwrap(),
        "fr"
    );
    d.handle("record.start", json!({}), None).await.unwrap();
    assert_eq!(d.inner.lock().meeting_id.as_deref(), Some(first.as_str()));
    assert_eq!(d.inner.lock().meeting_language.as_deref(), Some("fr"));
    d.handle("record.stop", json!({}), None).await.unwrap();
    for _ in 0..200 {
        let finished = {
            let g = d.inner.lock();
            g.recording.is_none()
                && g.resume_meeting.as_deref() == Some(first.as_str())
                && g.finishing_meeting.is_none()
                && g.artifacts.is_empty()
        };
        if finished {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    d.handle("session.restore", json!({"id": first}), None)
        .await
        .unwrap();
    assert_eq!(d.inner.lock().meeting_language.as_deref(), Some("fr"));
    d.handle("record.start", json!({"new": true}), None)
        .await
        .unwrap();
    let second = d.inner.lock().meeting_id.clone().unwrap();
    assert_ne!(first, second);
    assert_eq!(d.inner.lock().meeting_language, None);
    assert_eq!(
        meetings::get(d.inner.lock().db.connection(), &second)
            .unwrap()
            .unwrap()
            .language,
        None
    );
    set("en").await.unwrap();
    set("").await.unwrap();
    assert_eq!(d.inner.lock().meeting_language, None);
}

#[tokio::test]
async fn refused_new_keeps_the_open_meeting_and_language() {
    let d = daemon();
    d.handle("meeting.language.set", json!({"language":"pl"}), None)
        .await
        .unwrap();
    d.handle("record.start", json!({}), None).await.unwrap();
    let first = d.inner.lock().meeting_id.clone().unwrap();
    d.handle("record.stop", json!({}), None).await.unwrap();
    for _ in 0..200 {
        let finished = {
            let g = d.inner.lock();
            g.recording.is_none()
                && g.resume_meeting.as_deref() == Some(first.as_str())
                && g.finishing_meeting.is_none()
                && g.artifacts.is_empty()
        };
        if finished {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    d.handle(
        "settings.set",
        json!({"key":"speech_language", "value":"ja"}),
        None,
    )
    .await
    .unwrap();
    assert!(
        d.handle("record.start", json!({"new":true}), None)
            .await
            .is_err()
    );
    let g = d.inner.lock();
    assert_eq!(g.resume_meeting.as_deref(), Some(first.as_str()));
    assert_eq!(g.meeting_language.as_deref(), Some("pl"));
}

#[tokio::test]
async fn meeting_language_overrides_prompts_without_changing_conversation_preference() {
    let d = daemon();
    let default = {
        let g = d.inner.lock();
        d.system_prompt(&g, false, false, "", "", false, false)
    };
    d.handle("meeting.language.set", json!({"language":"pl"}), None)
        .await
        .unwrap();
    {
        let mut g = d.inner.lock();
        g.conversation_response = Some((ResponseLength::Medium, "French".into()));
        let prompt = d.system_prompt(&g, false, false, "", "", false, false);
        assert!(prompt.contains("Write in Polish"));
        assert_eq!(g.conversation_response.as_ref().unwrap().1, "French");
    }
    d.handle("meeting.language.set", json!({"language":"en"}), None)
        .await
        .unwrap();
    {
        let g = d.inner.lock();
        assert!(
            d.system_prompt(&g, false, false, "", "", false, false)
                .contains("Write in French")
        );
        assert_eq!(g.settings.response_language, "Auto");
    }
    let other = daemon();
    let g = other.inner.lock();
    assert_eq!(
        default,
        other.system_prompt(&g, false, false, "", "", false, false)
    );
}

#[test]
fn app_request_language_rule_respects_context_and_language_precedence() {
    let d = daemon();
    let mut g = d.inner.lock();
    let transcript = "Speaker: Czy możemy to omówić?\n";
    let prompt = |g: &Inner, transcript: &str, app_request| {
        d.system_prompt(g, false, false, "", transcript, false, app_request)
    };

    let typed = prompt(&g, transcript, false);
    let app = prompt(&g, transcript, true);
    assert_eq!(
        typed.replace(AUTO_LANGUAGE_RULE, APP_REQUEST_LANGUAGE_RULE),
        app
    );
    assert!(typed.contains(AUTO_LANGUAGE_RULE) && !app.contains(AUTO_LANGUAGE_RULE));
    assert!(!prompt(&g, "", true).contains(APP_REQUEST_LANGUAGE_RULE));
    assert!(
        !d.system_prompt(&g, false, true, "", transcript, false, false)
            .contains(APP_REQUEST_LANGUAGE_RULE)
    );

    g.meeting_language = Some("pl".into());
    let chosen = prompt(&g, transcript, true);
    assert!(chosen.contains("Write in Polish"));
    assert!(!chosen.contains(APP_REQUEST_LANGUAGE_RULE));

    g.meeting_language = None;
    g.conversation_response = Some((ResponseLength::Medium, "French".into()));
    let preferred = prompt(&g, transcript, true);
    assert!(preferred.contains("Write in French"));
    assert!(!preferred.contains(APP_REQUEST_LANGUAGE_RULE));

    g.conversation_response = None;
    g.settings.response_language = "French".into();
    assert!(!prompt(&g, transcript, true).contains(APP_REQUEST_LANGUAGE_RULE));
}

/// The flag through the real send paths: what the provider actually receives.
#[tokio::test]
async fn app_request_reaches_the_provider_only_from_the_real_paths() {
    let file = std::env::temp_dir().join(format!("meetingai-71-{}.txt", std::process::id()));
    std::fs::write(&file, "attached").unwrap();
    let cases = [
        (
            json!({"text":"What should I say?", "app_request":true}),
            true,
        ),
        (json!({"text":"What should I say?"}), false),
        (
            json!({"text":"", "attachments":[file.to_str().unwrap()]}),
            true,
        ),
    ];
    for (args, expected) in cases {
        let d = daemon();
        let (url, request) = provider_server(200, r#"{"choices":[{"message":{"content":"Ok"}}]}"#);
        let id = local_custom(&d, "lm-studio", &url).await;
        {
            let mut g = d.inner.lock();
            g.settings.chat_provider = id;
            g.transcript.push(Entry {
                text: "Czy możemy to omówić?".into(),
                who: "them",
                speaker: None,
                id: None,
                pending: None,
                t0: 0.0,
            });
        }
        d.handle("chat.send", args.clone(), None).await.unwrap();
        let request = tokio::task::spawn_blocking(move || request.join().unwrap())
            .await
            .unwrap();
        let body = String::from_utf8_lossy(&request);
        assert_eq!(body.contains(APP_REQUEST_LANGUAGE_RULE), expected, "{args}");
        assert_eq!(body.contains(AUTO_LANGUAGE_RULE), !expected, "{args}");
    }
    std::fs::remove_file(&file).unwrap();
}

#[tokio::test]
async fn follow_ups_use_app_request_language_rule() {
    let d = daemon();
    let (url, request) =
        provider_server(200, r#"{"choices":[{"message":{"content":"What next?"}}]}"#);
    let id = local_custom(&d, "lm-studio", &url).await;
    {
        let mut g = d.inner.lock();
        g.settings.chat_provider = id;
        g.settings.smart_follow_ups = true;
        seed_finished_chat(&mut g, "What should I say?");
        g.transcript.push(Entry {
            text: "Czy możemy to omówić?".into(),
            who: "them",
            speaker: None,
            id: None,
            pending: None,
            t0: 0.0,
        });
    }
    d.spawn_follow_ups();
    let request = sent_request(request).await;
    assert!(
        request.contains(APP_REQUEST_LANGUAGE_RULE),
        "follow-up prompt lacks app request language rule"
    );
}

#[test]
fn older_meeting_notes_use_their_own_language() {
    let d = daemon();
    let g = d.inner.lock();
    let pl = meetings::start(
        g.db.connection(),
        "Polish",
        "",
        "pl",
        None,
        MeetingMode::General,
    )
    .unwrap();
    let old = meetings::start(
        g.db.connection(),
        "Old",
        "",
        "en",
        None,
        MeetingMode::General,
    )
    .unwrap();
    assert_eq!(
        meeting_answer_language(g.db.connection(), &pl, "French"),
        "Polish"
    );
    assert_eq!(
        meeting_answer_language(g.db.connection(), &old, "French"),
        "French"
    );
    drop(g);
    d.session_restore(&old, false).unwrap();
    assert_eq!(d.inner.lock().meeting_language, None);
}

#[tokio::test]
async fn start_guard_blocks_capture_and_unknown_support_gets_one_notice() {
    let d = daemon();
    d.handle(
        "settings.set",
        json!({"key":"auto_record_on_call", "value":true}),
        None,
    )
    .await
    .unwrap();
    d.handle(
        "settings.set",
        json!({"key":"speech_language", "value":"ja"}),
        None,
    )
    .await
    .unwrap();
    let error = d.handle("record.start", json!({}), None).await.unwrap_err();
    assert!(
        error.contains("Parakeet") && error.contains("Deepgram"),
        "{error}"
    );
    assert!(d.inner.lock().recording.is_none());

    d.handle(
        "settings.set",
        json!({"key":"speech_provider", "value":"openai-compatible-stt"}),
        None,
    )
    .await
    .unwrap();
    let mut events = d.subscribe();
    d.handle("record.start", json!({}), None).await.unwrap();
    let notices = std::iter::from_fn(|| events.try_recv().ok())
        .filter(|event| event["event"] == "notice")
        .count();
    assert_eq!(notices, 1);
    d.handle("record.stop", json!({}), None).await.unwrap();
}

#[tokio::test]
async fn speech_setting_change_waits_for_next_start_and_preserves_response_language() {
    let d = daemon();
    d.handle("record.start", json!({}), None).await.unwrap();
    let mut events = d.subscribe();
    d.handle(
        "settings.set",
        json!({"key":"speech_language", "value":"nb"}),
        None,
    )
    .await
    .unwrap();
    let notices: Vec<_> = std::iter::from_fn(|| events.try_recv().ok())
        .filter(|event| event["event"] == "notice")
        .collect();
    assert_eq!(notices.len(), 1);
    assert!(
        notices[0]["text"]
            .as_str()
            .unwrap()
            .contains("next recording")
    );
    assert_eq!(d.inner.lock().settings.response_language, "Auto");
    d.handle("record.stop", json!({}), None).await.unwrap();
}

/// A streaming custom speech record sends audio to its stream_url, so a local base_url
/// must not let it into a local-only session.
#[tokio::test]
async fn local_only_never_uses_a_streaming_custom_speech_record() {
    let d = daemon();
    let mut record = crate::ai::presets::PRESETS
        .iter()
        .find(|p| p.speech)
        .unwrap()
        .draft();
    record.base_url = "http://127.0.0.1:9/v1/audio/transcriptions".into();
    let custom = record.custom.as_mut().unwrap();
    custom.auth = "none".into();
    custom.streaming = true;
    custom.stream_url = "wss://speech.example.invalid/v1/listen".into();
    credentials::save(&d.vault, &record).unwrap();
    d.inner.lock().settings.speech_provider = record.provider.clone();
    let s = d.inner.lock().settings.clone();
    assert!(d.speech_config(&s, true).is_none());
    record.custom.as_mut().unwrap().streaming = false;
    credentials::save(&d.vault, &record).unwrap();
    assert!(d.speech_config(&s, true).is_some());
}

#[tokio::test]
async fn preset_auth_survives_add_and_follows_the_endpoint_scheme() {
    let d = daemon();
    let body = r#"{"content":[{"type":"text","text":"yes"}]}"#;
    let added = d
        .handle(
            "providers.add",
            json!({"preset":"anthropic", "api_key":"ant-key"}),
            None,
        )
        .await
        .unwrap();
    let mut c = credentials::load(&d.vault, Kind::Chat, added["id"].as_str().unwrap())
        .unwrap()
        .unwrap();
    let custom = c.custom.clone().unwrap();
    assert_eq!(
        (custom.auth.as_str(), custom.auth_header.as_str()),
        ("header", "x-api-key")
    );
    // The wire sends x-api-key (and the version header), never Authorization.
    let (url, request) = provider_server(200, body);
    c.base_url = url;
    c.custom.as_mut().unwrap().streaming = false;
    engine::stream_chat(
        &engine::client_for(&c.to_config()),
        &c.to_config(),
        &[Message::user("hi")],
        &TurnContext::default(),
        Arc::new(watch::channel(false).1),
        |_| {},
    )
    .await
    .unwrap();
    let sent = String::from_utf8_lossy(&request.join().unwrap()).to_lowercase();
    assert!(sent.contains("x-api-key: ant-key"), "{sent}");
    assert!(sent.contains("anthropic-version:") && !sent.contains("authorization:"));
    // Anthropic on localhost sends no key; back on https the preset auth returns.
    let id = added["id"].as_str().unwrap();
    d.handle(
        "providers.update",
        json!({"id":id, "endpoint":"http://127.0.0.1:9/v1/messages"}),
        None,
    )
    .await
    .unwrap();
    let c = credentials::load(&d.vault, Kind::Chat, id)
        .unwrap()
        .unwrap();
    assert_eq!(c.custom.unwrap().auth, "none");
    d.handle(
        "providers.update",
        json!({"id":id, "endpoint":"https://example.invalid/v1/messages"}),
        None,
    )
    .await
    .unwrap();
    let custom = credentials::load(&d.vault, Kind::Chat, id)
        .unwrap()
        .unwrap()
        .custom
        .unwrap();
    assert_eq!(
        (custom.auth.as_str(), custom.auth_header.as_str()),
        ("header", "x-api-key")
    );
    // An LM Studio provider moved to https needs a key and sends it as a bearer token.
    let lm = d
        .handle("providers.add", json!({"preset":"lm-studio"}), None)
        .await
        .unwrap();
    let lm = lm["id"].as_str().unwrap();
    let err = d
        .handle(
            "providers.update",
            json!({"id":lm, "endpoint":"https://example.invalid/v1/chat/completions"}),
            None,
        )
        .await
        .unwrap_err();
    assert!(err.contains("API key"), "{err}");
    d.handle("providers.update", json!({"id":lm, "endpoint":"https://example.invalid/v1/chat/completions", "api_key":" lm-key "}), None)
            .await
            .unwrap();
    let c = credentials::load(&d.vault, Kind::Chat, lm)
        .unwrap()
        .unwrap();
    assert_eq!(c.api_key, "lm-key");
    assert_eq!(
        c.custom.unwrap().header(&c.api_key),
        Some(("Authorization".to_owned(), "Bearer lm-key".to_owned()))
    );
    // A missing key or a bad endpoint is a failed test, not an RPC error.
    for args in [
        json!({"preset":"openai"}),
        json!({"preset":"openai", "api_key":"k", "endpoint":"ftp://x"}),
    ] {
        let r = d.handle("providers.test", args, None).await.unwrap();
        assert_eq!(r["ok"], false, "{r}");
        assert!(!r["message"].as_str().unwrap().is_empty());
    }
}

pub(super) fn daemon() -> Arc<Daemon> {
    let root = std::env::temp_dir().join(format!("nm-unit-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&root).unwrap();
    Daemon::new(Options {
        db_path: root.join("t.db"),
        vault_dir: root,
        capture: false,
    })
    .unwrap()
}

#[tokio::test]
async fn project_excerpts_reach_every_mode_and_recipes_only_with_a_folder() {
    let d = daemon();
    let folder = std::env::temp_dir().join(format!("nm-proj-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(folder.join("docs")).unwrap();
    std::fs::write(
        folder.join("docs/runbook.md"),
        "If ERR_QUOKKA_7 appears, restart the relay.\n",
    )
    .unwrap();
    d.handle("profiles.save", json!({"name": "Work"}), None)
        .await
        .unwrap();
    d.handle("profiles.select", json!({"name": "Work"}), None)
        .await
        .unwrap();
    let ask = "what does ERR_QUOKKA_7 mean";
    assert_eq!(d.project_block(ask, false, false, &[]), None, "no folder");
    d.handle(
        "profiles.folder",
        json!({"name": "Work", "path": folder}),
        None,
    )
    .await
    .unwrap();
    let id = profiles::selected(d.inner.lock().db.connection())
        .unwrap()
        .unwrap()
        .id;
    // The select (no folder: no scan) and the folder (scan) ran in the background, in order.
    let started = Instant::now();
    while d.project_scans.lock().get(&id).is_none_or(|s| s.running) {
        assert!(
            started.elapsed() < Duration::from_secs(30),
            "scan never finished"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    for mode in [
        MeetingMode::General,
        MeetingMode::Interview,
        MeetingMode::TeamMeeting,
        MeetingMode::Interviewer,
    ] {
        d.inner.lock().settings.meeting_mode = mode;
        let block = d.project_block(ask, false, false, &[]).expect("block");
        assert!(block.contains("docs/runbook.md"), "{mode:?}");
        assert_eq!(
            block.contains("never evidence about the candidate"),
            mode == MeetingMode::Interviewer
        );
    }
    assert!(
        d.project_block("restart the relay", false, true, &[])
            .is_some(),
        "recipe"
    );
    assert_eq!(d.project_block(ask, true, false, &[]), None, "no context");
    assert_eq!(
        d.project_block("zzzunmatched", false, false, &[]),
        None,
        "no match"
    );
    let list = d.handle("profiles.list", json!({}), None).await.unwrap();
    assert_eq!(list[0]["files"], 1);
    assert_eq!(list[0]["partial"], false);
    // The research tools' lookups (#180), from the app, an agent and the MCP server.
    std::fs::write(folder.join(".env"), "TOKEN=quokka").unwrap();
    d.handle(
        "profiles.folder",
        json!({"name": "Work", "path": folder}),
        None,
    )
    .await
    .unwrap();
    let started = Instant::now();
    while d.project_scans.lock().get(&id).is_none_or(|s| s.running) {
        assert!(
            started.elapsed() < Duration::from_secs(30),
            "scan never finished"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    for origin in [None, Some("agent"), Some("mcp")] {
        let found = d
            .handle("project.search", json!({"query": "quokka relay"}), origin)
            .await
            .unwrap();
        assert_eq!(found[0]["path"], "docs/runbook.md", "{origin:?}");
        assert_eq!(
            found.as_array().unwrap().len(),
            1,
            "the .env file is never indexed"
        );
        let read = d
            .handle("project.read", json!({"path": "docs/runbook.md"}), origin)
            .await
            .unwrap();
        assert!(read["text"].as_str().unwrap().contains("ERR_QUOKKA_7"));
        assert_eq!(read["next_line"], Value::Null);
    }
    for path in [
        ".env",
        "../runbook.md",
        "/etc/hostname",
        "docs/../.env",
        "missing.md",
        "",
    ] {
        assert!(
            d.handle("project.read", json!({"path": path}), Some("mcp"))
                .await
                .is_err(),
            "{path}"
        );
    }
    d.handle("profiles.select", json!({"name": ""}), None)
        .await
        .unwrap();
    assert!(
        d.handle("project.search", json!({"query": "relay"}), None)
            .await
            .is_err()
    );
    std::fs::remove_dir_all(&folder).unwrap();
}

/// Save a profile with a folder that holds `text`, and wait for its scan and clean-up.
async fn index_project(d: &Arc<Daemon>, name: &str, text: &str) -> (String, PathBuf) {
    let folder = std::env::temp_dir().join(format!("nm-proj-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("a.md"), text).unwrap();
    d.handle("profiles.save", json!({"name": name}), None)
        .await
        .unwrap();
    d.handle(
        "profiles.folder",
        json!({"name": name, "path": folder}),
        None,
    )
    .await
    .unwrap();
    let id = profiles::list(d.inner.lock().db.connection())
        .unwrap()
        .into_iter()
        .find(|p| p.name == name)
        .unwrap()
        .id;
    project_scanned(d, &id).await;
    d.clean_projects().await.unwrap();
    assert!(project_on_disk(d, text));
    (id, folder)
}

async fn project_scanned(d: &Daemon, id: &str) {
    let started = Instant::now();
    while d.project_scans.lock().get(id).is_none_or(|s| s.running) {
        assert!(
            started.elapsed() < Duration::from_secs(30),
            "scan never finished"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// Whether the index files hold `word`. The `-wal` file first: a checkpoint copies it into
/// the index file before it empties it.
fn project_on_disk(d: &Daemon, word: &str) -> bool {
    ["project-index.sqlite-wal", "project-index.sqlite"]
        .iter()
        .any(|name| {
            std::fs::read(d.db_path.with_file_name(name))
                .unwrap_or_default()
                .windows(word.len())
                .any(|w| w == word.as_bytes())
        })
}

async fn project_text_gone(d: &Daemon, word: &str) {
    let started = Instant::now();
    while project_on_disk(d, word) {
        assert!(
            started.elapsed() < Duration::from_secs(30),
            "{word} is still in the index files"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

fn project_hits(d: &Daemon, id: &str, folder: &Path, word: &str) -> usize {
    let index = d.project.as_ref().unwrap();
    let folder = folder.canonicalize().unwrap();
    index
        .search(id, &folder.to_string_lossy(), &[word.to_owned()], 1_000)
        .unwrap()
        .len()
}

#[tokio::test]
async fn a_deleted_profile_leaves_no_project_folder_text() {
    let d = daemon();
    let (_, gone) = index_project(&d, "Gone", "numbat").await;
    let (kept, folder) = index_project(&d, "Kept", "wallaby").await;
    d.handle("profiles.delete", json!({"name": "Gone"}), None)
        .await
        .unwrap();
    project_text_gone(&d, "numbat").await;
    assert_eq!(project_hits(&d, &kept, &folder, "wallaby"), 1);
    std::fs::remove_dir_all(&gone).unwrap();
    std::fs::remove_dir_all(&folder).unwrap();
}

#[tokio::test]
async fn a_cleared_folder_leaves_no_project_folder_text() {
    let d = daemon();
    let (_, cleared) = index_project(&d, "Cleared", "numbat").await;
    let (kept, folder) = index_project(&d, "Kept", "wallaby").await;
    d.handle(
        "profiles.folder",
        json!({"name": "Cleared", "path": ""}),
        None,
    )
    .await
    .unwrap();
    project_text_gone(&d, "numbat").await;
    assert_eq!(project_hits(&d, &kept, &folder, "wallaby"), 1);
    std::fs::remove_dir_all(&cleared).unwrap();
    std::fs::remove_dir_all(&folder).unwrap();
}

#[tokio::test]
async fn a_restart_removes_project_folder_text_of_a_profile_deleted_earlier() {
    let d = daemon();
    let (gone, gone_folder) = index_project(&d, "Gone", "numbat").await;
    let (kept, folder) = index_project(&d, "Kept", "wallaby").await;
    d.inner
        .lock()
        .db
        .connection()
        .execute("DELETE FROM context_profiles WHERE id=?1", [&gone])
        .unwrap();
    let again = Daemon::new(Options {
        db_path: d.db_path.clone(),
        vault_dir: d.db_path.parent().unwrap().to_owned(),
        capture: false,
    })
    .unwrap();
    again.clean_projects().await.unwrap();
    let c = rusqlite::Connection::open(d.db_path.with_file_name("project-index.sqlite")).unwrap();
    for table in ["files", "chunks", "scans"] {
        let left: Vec<String> = c
            .prepare(&format!("SELECT DISTINCT profile FROM {table}"))
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        assert_eq!(left, [kept.as_str()], "{table}");
    }
    assert!(!project_on_disk(&d, "numbat"));
    std::fs::remove_dir_all(&gone_folder).unwrap();
    std::fs::remove_dir_all(&folder).unwrap();
}

#[tokio::test]
async fn project_folder_text_stays_when_the_folder_setting_cannot_be_read() {
    let d = daemon();
    let (id, folder) = index_project(&d, "Work", "numbat").await;
    d.inner
        .lock()
        .db
        .connection()
        .execute_batch("ALTER TABLE context_profiles RENAME COLUMN project_folder TO renamed")
        .unwrap();
    d.refresh_project(&id, true);
    project_scanned(&d, &id).await;
    d.clean_projects().await.unwrap();
    assert_eq!(project_hits(&d, &id, &folder, "numbat"), 1);
    assert!(d.project_scans.lock()[&id].error.is_some());
    std::fs::remove_dir_all(&folder).unwrap();
}

#[tokio::test]
async fn a_waiting_scan_of_a_replaced_folder_adds_no_project_folder_text() {
    let d = daemon();
    let (id, folder) = index_project(&d, "Work", "numbat").await;
    std::fs::write(folder.join("b.md"), "wallaby").unwrap();
    // A clean-up that changes nothing holds the index, so the scan has to wait.
    let (held, is_held) = std::sync::mpsc::channel();
    let (go, wait) = std::sync::mpsc::channel::<()>();
    let index = d.project.clone().unwrap();
    let holder = std::thread::spawn(move || {
        index.clean(|| {
            held.send(()).unwrap();
            let _ = wait.recv();
            Err("held".into())
        })
    });
    is_held.recv().unwrap();
    d.refresh_project(&id, true);
    // Time for the scan to read the folder setting; if it is late, the test proves less.
    tokio::time::sleep(Duration::from_millis(300)).await;
    d.inner
        .lock()
        .db
        .connection()
        .execute(
            "UPDATE context_profiles SET project_folder='/nonexistent/two' WHERE id=?1",
            [&id],
        )
        .unwrap();
    go.send(()).unwrap();
    assert!(holder.join().unwrap().is_err());
    project_scanned(&d, &id).await;
    assert!(d.project_scans.lock()[&id].error.is_some());
    assert_eq!(project_hits(&d, &id, &folder, "wallaby"), 0);
    assert!(!project_on_disk(&d, "wallaby"));
    std::fs::remove_dir_all(&folder).unwrap();
}

#[tokio::test]
async fn agents_read_a_long_line_to_its_end() {
    let d = daemon();
    let (id, folder) = index_project(&d, "Work", "numbat").await;
    let numbers: String = (0..12_000).map(|i| format!("{i} ")).collect();
    let text = format!("one\ntwo\n{}\nlast\n", &numbers[..50_000]);
    std::fs::write(folder.join("long.md"), &text).unwrap();
    d.handle("profiles.select", json!({"name": "Work"}), None)
        .await
        .unwrap();
    project_scanned(&d, &id).await;
    for origin in ["agent", "mcp"] {
        let read = async |args| d.handle("project.read", args, Some(origin)).await.unwrap();
        // Without `skip`: the first page, and the long line from its first piece.
        let first = read(json!({"path": "long.md"})).await;
        assert_eq!(first["text"].as_str().unwrap(), &text[..19_500]);
        assert_eq!(first["next_line"], 3);
        let again = read(json!({"path": "long.md", "from_line": 3})).await;
        assert_eq!(again["text"], first["text"]);

        let mut joined = String::new();
        let mut args = json!({"path": "long.md"});
        for page in 1.. {
            assert!(page <= 10, "{origin}: still at {args}");
            let part = read(args.clone()).await;
            joined += part["text"].as_str().unwrap();
            args["from_line"] = part["next_line"].clone();
            args["skip"] = part["next_skip"].clone();
            if part["next_line"].is_null() {
                assert_eq!(part["next_skip"], Value::Null);
                break;
            }
        }
        assert!(joined == text, "{origin}: the pages are not the file");
    }
    std::fs::remove_dir_all(&folder).unwrap();
}

#[tokio::test]
async fn only_the_folder_that_is_set_is_used() {
    let d = daemon();
    let (id, folder) = index_project(&d, "Work", "numbat\ntwo\nthree\n").await;
    d.handle("profiles.select", json!({"name": "Work"}), None)
        .await
        .unwrap();
    project_scanned(&d, &id).await;
    assert!(d.project_block("numbat", false, false, &[]).is_some());
    for origin in [None, Some("agent"), Some("mcp")] {
        let read = async |line| {
            let args = json!({"path": "a.md", "from_line": line});
            d.handle("project.read", args, origin).await.unwrap()
        };
        // The text starts at the beginning of the piece that holds the asked line.
        let inside = read(3).await;
        assert_eq!(inside["text"], "numbat\ntwo\nthree\n", "{origin:?}");
        assert_eq!(inside["from_line"], 1, "{origin:?}");
        let after = read(9).await;
        assert_eq!(
            (&after["text"], &after["from_line"]),
            (&json!(""), &json!(9))
        );
    }
    // Another folder that cannot be read: the index still holds the first one.
    d.inner
        .lock()
        .db
        .connection()
        .execute(
            "UPDATE context_profiles SET project_folder='/nonexistent/two' WHERE id=?1",
            [&id],
        )
        .unwrap();
    for origin in [None, Some("agent"), Some("mcp")] {
        let found = d
            .handle("project.search", json!({"query": "numbat"}), origin)
            .await
            .unwrap();
        assert_eq!(found, json!([]), "{origin:?}");
        let read = d
            .handle("project.read", json!({"path": "a.md"}), origin)
            .await;
        assert!(read.is_err(), "{origin:?}: {read:?}");
    }
    assert_eq!(d.project_block("numbat", false, false, &[]), None);
    std::fs::remove_dir_all(&folder).unwrap();
}

async fn notes_updated_after(d: &Arc<Daemon>, meeting: &str, kind: NotesJobKind) -> Value {
    let mut events = d.subscribe();
    let mut job = d
        .register_notes(&mut d.inner.lock(), meeting, kind)
        .unwrap();
    job.saved_status = Some("ready");
    drop(job);
    loop {
        let ev = events.recv().await.unwrap();
        if ev["event"] == "notes.updated" {
            return ev;
        }
    }
}

#[tokio::test]
async fn notes_updated_marks_only_the_final_job_and_its_privacy() {
    let d = daemon();
    let (plain, private) = {
        let g = d.inner.lock();
        let c = g.db.connection();
        let plain = meetings::start(c, "Plan sync", "", "en", None, Default::default()).unwrap();
        let private = meetings::start(c, "Interview", "", "en", None, Default::default()).unwrap();
        let cand = candidates::create(c, "Avery Example").unwrap();
        candidates::link_meeting(c, &cand.id, &private).unwrap();
        candidates::set_local_only(c, &cand.id, true).unwrap();
        (plain, private)
    };
    let ev = notes_updated_after(&d, &plain, NotesJobKind::Finalize).await;
    assert_eq!(
        (&ev["final"], &ev["local"]),
        (&json!(true), &json!(false)),
        "{ev}"
    );
    let ev = notes_updated_after(&d, &plain, NotesJobKind::Regenerate).await;
    assert!(
        ev.get("final").is_none() && ev.get("local").is_none(),
        "{ev}"
    );
    let ev = notes_updated_after(&d, &private, NotesJobKind::Finalize).await;
    assert_eq!(ev["local"], true, "{ev}");
}

#[tokio::test]
async fn notes_summary_rechecks_privacy_and_refuses_agents() {
    let d = daemon();
    let (meeting, cand) = {
        let g = d.inner.lock();
        let c = g.db.connection();
        let meeting = meetings::start(c, "Interview", "", "en", None, Default::default()).unwrap();
        let cutoff = meetings::begin_recap(c, &meeting).unwrap();
        meetings::finish_recap(c, &meeting, Ok(("Summary body", &cutoff))).unwrap();
        let cand = candidates::create(c, "Avery Example").unwrap();
        candidates::link_meeting(c, &cand.id, &meeting).unwrap();
        (meeting, cand.id)
    };
    let args = json!({"meeting": meeting});
    let got = d.handle("notes.summary", args.clone(), None).await.unwrap();
    assert_eq!(got["text"], "Summary body");
    for origin in ["agent", "mcp"] {
        let err = d
            .handle("notes.summary", args.clone(), Some(origin))
            .await
            .unwrap_err();
        assert_eq!(err, "not allowed for agents", "{origin}");
    }
    d.handle(
        "candidate.local_only",
        json!({"id": cand, "on": true}),
        None,
    )
    .await
    .unwrap();
    let err = d.handle("notes.summary", args, None).await.unwrap_err();
    assert!(err.starts_with("local_only:"), "{err}");
}

#[tokio::test]
async fn typed_notes_add_edit_delete_and_time() {
    let d = daemon();
    assert_eq!(
        d.handle("notes.typed.add", json!({"text": "x"}), None)
            .await
            .unwrap_err(),
        "No meeting yet: start recording, or add the note to a meeting in the Library"
    );
    d.handle("record.start", json!({}), None).await.unwrap();
    let first = d
        .handle(
            "notes.typed.add",
            json!({"text": "- before anything"}),
            None,
        )
        .await
        .unwrap();
    assert_eq!(first["t"], 0.0);
    d.handle_live_event(spoken("the later remark", 20.0, true));
    d.handle_live_event(spoken("an earlier remark", 5.0, true));
    let mut events = d.subscribe();
    let added = d
        .handle("notes.typed.add", json!({"text": " ship on Friday "}), None)
        .await
        .unwrap();
    assert_eq!(added["t"], 20.0, "{added}");
    let meeting = d.inner.lock().meeting_id.clone().unwrap();
    let ev = events.recv().await.unwrap();
    assert_eq!(ev["event"], "notes.typed.changed");
    assert_eq!(ev["meeting"], meeting.as_str());
    let id = added["id"].clone();
    d.handle(
        "notes.typed.edit",
        json!({"id": id, "text": "ship on Monday"}),
        None,
    )
    .await
    .unwrap();
    assert_eq!(events.recv().await.unwrap()["event"], "notes.typed.changed");
    let got = d
        .handle("notes.get", json!({"meeting": meeting}), None)
        .await
        .unwrap();
    assert_eq!(got["typed"][1]["text"], "ship on Monday", "{got}");
    d.handle("notes.typed.delete", json!({"id": first["id"]}), None)
        .await
        .unwrap();
    assert_eq!(events.recv().await.unwrap()["event"], "notes.typed.changed");
    let got = d
        .handle("notes.get", json!({"meeting": meeting}), None)
        .await
        .unwrap();
    assert_eq!(got["typed"].as_array().unwrap().len(), 1, "{got}");
    d.handle("record.stop", json!({}), None).await.unwrap();
    // A past meeting, from the Library: no time.
    let past = d
        .handle(
            "notes.typed.add",
            json!({"meeting": meeting, "text": "after"}),
            None,
        )
        .await
        .unwrap();
    assert!(past["t"].is_null(), "{past}");
    assert!(
        d.handle(
            "notes.typed.add",
            json!({"meeting": "nope", "text": "x"}),
            None
        )
        .await
        .is_err()
    );
}

#[tokio::test]
async fn typed_note_changes_make_notes_stale() {
    let d = daemon();
    let meeting = {
        let g = d.inner.lock();
        let c = g.db.connection();
        let meeting = meetings::start(c, "One", "", "en", None, Default::default()).unwrap();
        meetings::add_line(c, &meeting, "them", None, "hello", 1.0, 2.0).unwrap();
        meeting
    };
    let args = json!({"meeting": meeting});
    let stale = |v: Value| v["stale"].as_bool().unwrap();
    assert!(!stale(
        d.handle("notes.get", args.clone(), None).await.unwrap()
    ));
    // A meeting with no lines cannot be recapped: its notes alone never ask for Generate.
    let empty = {
        let g = d.inner.lock();
        let c = g.db.connection();
        let m = meetings::start(c, "Empty", "", "en", None, Default::default()).unwrap();
        typed_notes::add(c, &m, None, "ship").unwrap();
        m
    };
    assert!(!stale(
        d.handle("notes.get", json!({"meeting": empty}), None)
            .await
            .unwrap()
    ));
    // Typed notes but nothing written yet: stale, so "Generate notes" shows.
    let id = d
        .handle(
            "notes.typed.add",
            json!({"meeting": meeting, "text": "ship"}),
            None,
        )
        .await
        .unwrap()["id"]
        .clone();
    assert!(stale(
        d.handle("notes.get", args.clone(), None).await.unwrap()
    ));
    let recap = |d: &Arc<Daemon>| {
        // A change in the same millisecond as the cutoff counts as stale (by design); step past it.
        std::thread::sleep(Duration::from_millis(5));
        let g = d.inner.lock();
        let c = g.db.connection();
        let cutoff = meetings::begin_recap(c, &meeting).unwrap();
        meetings::finish_recap(c, &meeting, Ok(("Summary", &cutoff))).unwrap();
    };
    recap(&d);
    assert!(!stale(
        d.handle("notes.get", args.clone(), None).await.unwrap()
    ));
    d.handle(
        "notes.typed.edit",
        json!({"id": id, "text": "ship it"}),
        None,
    )
    .await
    .unwrap();
    assert!(stale(
        d.handle("notes.get", args.clone(), None).await.unwrap()
    ));
    recap(&d);
    d.handle("notes.typed.delete", json!({"id": id}), None)
        .await
        .unwrap();
    assert!(stale(
        d.handle("notes.get", args.clone(), None).await.unwrap()
    ));
    recap(&d);
    d.handle(
        "notes.typed.add",
        json!({"meeting": meeting, "text": "again"}),
        None,
    )
    .await
    .unwrap();
    assert!(stale(d.handle("notes.get", args, None).await.unwrap()));
    // A rolling chunk written after a note, with no final recap, does not cover it.
    let rolling = {
        let g = d.inner.lock();
        let c = g.db.connection();
        let m = meetings::start(c, "Rolling", "", "en", None, Default::default()).unwrap();
        meetings::add_line(c, &m, "them", None, "hello", 1.0, 2.0).unwrap();
        typed_notes::add(c, &m, Some(1.0), "ship").unwrap();
        meetings::add_chunk(
            c,
            &m,
            &meetings::NoteChunk {
                id: 0,
                t0: 0.0,
                t1: 2.0,
                last_line: 1,
                body: "Hello.".into(),
                created_at: String::new(),
                read_at: Some("2999-01-01 00:00:00.000".into()),
            },
        )
        .unwrap();
        m
    };
    assert!(stale(
        d.handle("notes.get", json!({"meeting": rolling}), None)
            .await
            .unwrap()
    ));
}

/// A finished meeting with two lines and three typed notes; `chunked` covers its lines with a
/// saved chunk, so the final pass takes the chunked path.
fn noted_meeting(d: &Arc<Daemon>, chunked: bool) -> String {
    let g = d.inner.lock();
    let c = g.db.connection();
    let m = meetings::start(c, "Review", "", "en", None, Default::default()).unwrap();
    meetings::add_line(c, &m, "them", None, "we ship on friday", 10.0, 12.0).unwrap();
    meetings::add_line(
        c,
        &m,
        "you",
        None,
        "dev two takes the migration",
        70.0,
        72.0,
    )
    .unwrap();
    typed_notes::add(c, &m, Some(10.0), "Ship on Friday").unwrap();
    typed_notes::add(c, &m, Some(65.0), "Dev 2 owns <b>migration</b>").unwrap();
    typed_notes::add(c, &m, None, "Book the retro").unwrap();
    if chunked {
        let last: i64 = c
            .query_row(
                "SELECT MAX(rowid) FROM meeting_lines WHERE meeting_id=?1",
                [&m],
                |r| r.get(0),
            )
            .unwrap();
        meetings::add_chunk(
            c,
            &m,
            &meetings::NoteChunk {
                id: 0,
                t0: 0.0,
                t1: 75.0,
                last_line: last,
                body: "They agreed to ship.".into(),
                created_at: String::new(),
                read_at: None,
            },
        )
        .unwrap();
    }
    m
}

#[tokio::test]
async fn typed_notes_reach_the_short_notes_prompt_in_place() {
    let d = daemon();
    let m = noted_meeting(&d, false);
    let request = image_test_provider(&d, "[Your note]").await;
    d.handle("notes.regenerate", json!({"meeting": m}), None)
        .await
        .unwrap();
    let sent = sent_request(request).await;
    let (a, b, c) = (
        sent.find("[Your note] Ship on Friday").unwrap(),
        sent.find("we ship on friday").unwrap(),
        sent.find("[Your note] Dev 2 owns bmigration/b").unwrap(),
    );
    let (d2, e) = (
        sent.find("dev two takes the migration").unwrap(),
        sent.find("[Your note] Book the retro").unwrap(),
    );
    assert!(a < b && b < c && c < d2 && d2 < e, "{sent}");
    assert!(sent.contains("are anchors"), "{sent}");
    assert!(!sent.contains("<user_notes>"), "{sent}");
}

#[tokio::test]
async fn typed_notes_reach_the_chunked_notes_prompt_as_a_block() {
    let d = daemon();
    let m = noted_meeting(&d, true);
    let request = image_test_provider(&d, "<user_notes>").await;
    d.handle("notes.regenerate", json!({"meeting": m}), None)
        .await
        .unwrap();
    let sent = sent_request(request).await;
    for want in [
        "[00:00–01:15] They agreed to ship.",
        "<user_notes>",
        "[00:10] Ship on Friday",
        "[01:05] Dev 2 owns bmigration/b",
        "[after] Book the retro",
        "</user_notes>",
        "are anchors",
    ] {
        assert!(sent.contains(want), "{want}: {sent}");
    }
}

#[tokio::test]
async fn typed_note_writes_refuse_agents_and_reads_keep_privacy() {
    let d = daemon();
    let (meeting, cand) = {
        let g = d.inner.lock();
        let c = g.db.connection();
        let meeting = meetings::start(c, "Interview", "", "en", None, Default::default()).unwrap();
        let cand = candidates::create(c, "Avery Example").unwrap();
        candidates::link_meeting(c, &cand.id, &meeting).unwrap();
        typed_notes::add(c, &meeting, None, "ship on Friday").unwrap();
        (meeting, cand.id)
    };
    for origin in ["agent", "mcp"] {
        for (cmd, args) in [
            ("notes.typed.add", json!({"meeting": meeting, "text": "x"})),
            ("notes.typed.edit", json!({"id": 1, "text": "x"})),
            ("notes.typed.delete", json!({"id": 1})),
        ] {
            assert_eq!(
                d.handle(cmd, args, Some(origin)).await.unwrap_err(),
                "not allowed for agents",
                "{origin} {cmd}"
            );
        }
        let got = d
            .handle("notes.get", json!({"meeting": meeting}), Some(origin))
            .await
            .unwrap();
        assert_eq!(got["typed"][0]["text"], "ship on Friday", "{origin}");
    }
    d.handle(
        "candidate.local_only",
        json!({"id": cand, "on": true}),
        None,
    )
    .await
    .unwrap();
    for origin in ["agent", "mcp"] {
        assert!(
            d.handle("notes.get", json!({"meeting": meeting}), Some(origin))
                .await
                .is_err(),
            "{origin}"
        );
    }
}

#[test]
fn gated_notes_get_refuses_when_privacy_is_undecided() {
    let d = daemon();
    let meeting = {
        let mut g = d.inner.lock();
        let c = g.db.connection();
        let meeting = meetings::start(c, "One", "", "en", None, Default::default()).unwrap();
        let cand = candidates::create(c, "Avery Example").unwrap();
        candidates::link_meeting(c, &cand.id, &meeting).unwrap();
        // The session expects another candidate for its active meeting: undecided.
        g.meeting_id = Some(meeting.clone());
        g.candidate = Some("someone-else".into());
        meeting
    };
    assert!(d.notes_get_gated(&meeting).is_err());
    assert!(d.notes_get(&meeting).is_ok());
}

#[tokio::test]
async fn export_writes_meeting_data_and_remembers_folder() {
    let d = daemon();
    let root = d.db_path.parent().unwrap().join("exports");
    let meeting = {
        let g = d.inner.lock();
        let c = g.db.connection();
        let meeting =
            meetings::start(c, "Review", "", "en", None, MeetingMode::Interviewer).unwrap();
        meetings::add_line(c, &meeting, "them", Some(1), "Hello", 3.0, 4.0).unwrap();
        meetings::name_speaker(c, &meeting, "1", "Ada").unwrap();
        let candidate = candidates::create(c, "Ada").unwrap();
        candidates::link_meeting(c, &candidate.id, &meeting).unwrap();
        candidates::add_document(c, &candidate.id, "cv", "cv.txt", "Past work", None, "").unwrap();
        screenshots::add(c, &meeting, 2.0, "What is this?", "image/png", &[1, 2, 3]).unwrap();
        meeting
    };
    d.handle(
        "settings.set",
        json!({"key": "export_folder", "value": root}),
        None,
    )
    .await
    .unwrap();
    let result = d
        .handle("meetings.export", json!({"meeting": meeting}), None)
        .await
        .unwrap();
    let path = PathBuf::from(result["path"].as_str().unwrap());
    assert!(path.join("screenshots/shot-01.png").is_file());
    assert_eq!(
        std::fs::read(path.join("documents/cv.txt.md")).unwrap(),
        b"Past work"
    );
    let notes = std::fs::read_to_string(path.join("notes.md")).unwrap();
    assert!(notes.contains("[00:00:03] Ada: Hello"));
    assert!(notes.contains("![00:00:02](screenshots/shot-01.png)"));
    assert!(!notes.contains("Past work"));
    assert_eq!(
        exports::get(d.inner.lock().db.connection(), &meeting)
            .unwrap()
            .as_deref(),
        path.to_str()
    );
    let blocked = d.db_path.parent().unwrap().join("not-a-folder");
    std::fs::write(&blocked, b"occupied").unwrap();
    d.handle(
        "settings.set",
        json!({"key": "export_folder", "value": blocked}),
        None,
    )
    .await
    .unwrap();
    assert!(
        d.handle("meetings.export", json!({"meeting": meeting}), None)
            .await
            .is_err()
    );
    assert_eq!(
        exports::get(d.inner.lock().db.connection(), &meeting)
            .unwrap()
            .as_deref(),
        path.to_str()
    );
}

#[tokio::test]
async fn a_failed_export_after_a_rename_keeps_the_folder() {
    let d = daemon();
    let root = d.db_path.parent().unwrap().join("exports");
    let meeting = {
        let g = d.inner.lock();
        let c = g.db.connection();
        let meeting = meetings::start(c, "Old", "", "en", None, MeetingMode::General).unwrap();
        screenshots::add(c, &meeting, 2.0, "", "image/png", &[1, 2, 3]).unwrap();
        meeting
    };
    d.handle(
        "settings.set",
        json!({"key": "export_folder", "value": root}),
        None,
    )
    .await
    .unwrap();
    let export = || d.handle("meetings.export", json!({"meeting": meeting}), None);
    let folder = PathBuf::from(export().await.unwrap()["path"].as_str().unwrap());
    meetings::rename(d.inner.lock().db.connection(), &meeting, "New").unwrap();
    let shots = folder.join("screenshots");
    std::fs::remove_dir_all(&shots).unwrap();
    std::fs::write(&shots, b"in the way").unwrap();
    export().await.unwrap_err();
    let tracked = exports::tracked(d.inner.lock().db.connection(), &meeting)
        .unwrap()
        .unwrap();
    assert!(tracked.dir.ends_with(" New"), "{}", tracked.dir);
    assert!(tracked.ownership.is_some());

    std::fs::remove_file(Path::new(&tracked.dir).join("screenshots")).unwrap();
    let result = export().await.unwrap();
    assert_eq!(result["path"], tracked.dir);
    assert_eq!(std::fs::read_dir(&root).unwrap().count(), 1);
}

#[tokio::test]
async fn export_never_contains_the_voice_sample() {
    let d = daemon();
    let root = d.db_path.parent().unwrap().join("exports");
    let embedding = vec![0.123_456_7_f32, -0.765_432_1, 0.5];
    let meeting = {
        let g = d.inner.lock();
        let c = g.db.connection();
        voice::save(
            c,
            &voice::VoiceSample {
                embedding: embedding.clone(),
                model: "voice-model-marker.onnx".into(),
                created: 1,
            },
        )
        .unwrap();
        let meeting = meetings::start(c, "Sync", "", "en", None, MeetingMode::General).unwrap();
        meetings::add_line(c, &meeting, "me", None, "Hello", 1.0, 2.0).unwrap();
        meeting
    };
    d.handle(
        "settings.set",
        json!({"key": "export_folder", "value": root}),
        None,
    )
    .await
    .unwrap();
    d.handle("meetings.export", json!({"meeting": meeting}), None)
        .await
        .unwrap();
    let raw: Vec<u8> = embedding.iter().flat_map(|v| v.to_le_bytes()).collect();
    let mut files = vec![root];
    while let Some(p) = files.pop() {
        if p.is_dir() {
            files.extend(std::fs::read_dir(&p).unwrap().map(|e| e.unwrap().path()));
            continue;
        }
        let data = std::fs::read(&p).unwrap();
        let text = String::from_utf8_lossy(&data);
        assert!(
            !data.windows(raw.len()).any(|w| w == raw.as_slice()),
            "{p:?}"
        );
        for marker in ["0.1234", "voice-model-marker", "voice_sample", "embedding"] {
            assert!(!text.contains(marker), "{p:?} contains {marker}");
        }
    }
}

#[tokio::test]
async fn automatic_export_needs_folder_and_respects_switch() {
    let d = daemon();
    let meeting = {
        let g = d.inner.lock();
        meetings::start(
            g.db.connection(),
            "Review",
            "",
            "en",
            None,
            Default::default(),
        )
        .unwrap()
    };
    d.inner.lock().settings.chat_provider = "none".into();
    let mut events = d.subscribe();
    d.finish_meeting_artifacts(&meeting, true, false).await;
    let mut folder_needed = false;
    while let Ok(event) = events.try_recv() {
        folder_needed |= event["event"] == "export.folder_needed";
    }
    assert!(folder_needed);
    assert!(
        exports::get(d.inner.lock().db.connection(), &meeting)
            .unwrap()
            .is_none()
    );

    let root = d.db_path.parent().unwrap().join("exports");
    d.inner.lock().settings.export_folder = root.to_string_lossy().into_owned();
    d.finish_meeting_artifacts(&meeting, true, false).await;
    assert!(
        exports::get(d.inner.lock().db.connection(), &meeting)
            .unwrap()
            .is_some()
    );

    let other = {
        let g = d.inner.lock();
        meetings::start(
            g.db.connection(),
            "Other",
            "",
            "en",
            None,
            Default::default(),
        )
        .unwrap()
    };
    d.inner.lock().settings.export_meetings = false;
    d.finish_meeting_artifacts(&other, true, false).await;
    assert!(
        exports::get(d.inner.lock().db.connection(), &other)
            .unwrap()
            .is_none()
    );
    assert_eq!(std::fs::read_dir(root).unwrap().count(), 1);
}

#[tokio::test]
async fn agents_cannot_export_meetings() {
    let d = daemon();
    for origin in ["agent", "mcp"] {
        let result = d
            .handle("meetings.export", json!({"meeting": "x"}), Some(origin))
            .await;
        assert_eq!(result.unwrap_err(), "not allowed for agents");
    }
}

#[tokio::test]
async fn export_now_does_not_wait_for_the_notes_and_needs_an_absolute_folder() {
    let d = daemon();
    let job = d.register_notes(&mut d.inner.lock(), "x", NotesJobKind::Finalize);
    let result = d
        .handle("meetings.export", json!({"meeting": "x"}), None)
        .await;
    assert_eq!(
        result.unwrap_err(),
        "The notes are being written; try again in a moment."
    );
    drop(job);
    let result = d
        .handle("meetings.export", json!({"meeting": "x"}), None)
        .await;
    assert_eq!(result.unwrap_err(), "Choose an export folder first.");
    let result = d
        .handle(
            "settings.set",
            json!({"key": "export_folder", "value": "relative/dir"}),
            None,
        )
        .await;
    assert_eq!(result.unwrap_err(), "Choose an absolute folder.");
    d.inner.lock().settings.export_folder = "relative/dir".into();
    assert_eq!(
        d.export_meeting("x").await.unwrap_err(),
        "Choose an absolute folder."
    );
}

fn ended_meeting(d: &Arc<Daemon>) -> String {
    let when = "2026-01-01 10:00:00";
    ask_meeting(d, "Orbit sync", when, "orbit notes", &["orbit line"], None)
}

/// #212: notes for any other meeting refused the export.
#[tokio::test]
async fn export_works_while_notes_for_another_meeting_are_written() {
    let d = daemon();
    let m = ended_meeting(&d);
    let root = d.db_path.parent().unwrap().join("exports");
    d.inner.lock().settings.export_folder = root.to_string_lossy().into_owned();
    // Stands for another meeting's model call.
    let _busy = d.notes.lock().await;
    let done = d
        .handle("meetings.export", json!({"meeting": m}), None)
        .await
        .unwrap();
    assert!(PathBuf::from(done["path"].as_str().unwrap()).is_dir());
}

/// #212: a stopping meeting and one with a waiting rolling job were exported.
#[tokio::test]
async fn export_is_refused_while_its_own_notes_are_unfinished() {
    let d = daemon();
    let m = ended_meeting(&d);
    let root = d.db_path.parent().unwrap().join("exports");
    d.inner.lock().settings.export_folder = root.to_string_lossy().into_owned();
    let export = || async {
        d.handle("meetings.export", json!({"meeting": m}), None)
            .await
            .map(|_| ())
    };
    let mut got = Vec::new();
    d.inner.lock().finishing_meeting = Some(m.clone());
    got.push(("stopping", export().await));
    d.inner.lock().finishing_meeting = None;
    for (name, kind) in [
        ("rolling", NotesJobKind::Rolling),
        ("finalize", NotesJobKind::Finalize),
        ("regenerate", NotesJobKind::Regenerate),
    ] {
        let job = d.register_notes(&mut d.inner.lock(), &m, kind);
        assert!(job.is_some(), "{name}");
        got.push((name, export().await));
        drop(job);
    }
    let busy = || Err("The notes are being written; try again in a moment.".to_owned());
    assert_eq!(
        got,
        [
            ("stopping", busy()),
            ("rolling", busy()),
            ("finalize", busy()),
            ("regenerate", Ok(())),
        ]
    );
}

#[tokio::test]
async fn enforced_nix_settings_are_locked_and_refused() {
    let d = daemon();
    let file = std::env::temp_dir().join(format!("nm-nix-{}.json", uuid::Uuid::new_v4()));
    std::fs::write(
        &file,
        r#"{"enforce": true, "values": {"text_scale": "120", "bogus": "x"}}"#,
    )
    .unwrap();
    d.apply_nix_settings(&file);
    std::fs::remove_file(&file).ok();
    let got = d.handle("settings.get", json!({}), None).await.unwrap();
    assert_eq!(
        (got["text_scale"].clone(), got["locked"].clone()),
        (json!(120), json!(["text_scale"]))
    );
    let refused = d
        .handle(
            "settings.set",
            json!({"key": "text_scale", "value": 90}),
            None,
        )
        .await
        .unwrap_err();
    assert!(refused.contains("Set in Nix"), "{refused}");
    d.handle(
        "settings.set",
        json!({"key": "reduce_motion", "value": true}),
        None,
    )
    .await
    .unwrap();
    // Locked prompt keys are refused too.
    let mut args = json!({"mode": "general", "kind": "follow_up", "text": "x"});
    d.locked.lock().push("smart_follow_ups_prompt".into());
    let refused = d
        .handle("prompts.set", args.take(), None)
        .await
        .unwrap_err();
    assert!(refused.contains("Set in Nix"), "{refused}");
    let refused = d
        .handle(
            "prompts.reset",
            json!({"mode": "general", "kind": "follow_up"}),
            None,
        )
        .await
        .unwrap_err();
    assert!(refused.contains("Set in Nix"), "{refused}");
}

#[test]
fn local_only_chains_hold_loopback_ollama_whatever_is_chosen() {
    let d = daemon();
    let mut s = d.inner.lock().settings.clone();
    for chosen in [
        "ollama-cloud",
        "claude-sub",
        "opencode",
        "agy-sub",
        "ollama",
    ] {
        s.chat_provider = chosen.into();
        s.live_provider = chosen.into();
        for live in [false, true] {
            let ids: Vec<_> = d.chain(&s, live, true).into_iter().map(|c| c.id).collect();
            assert_eq!(ids, ["ollama"], "{chosen} live={live}");
        }
    }
}

#[test]
fn stale_models_give_way_to_the_provider_default() {
    let d = daemon();
    // OpenCode ids need provider/model, and it has no default: it drops out.
    assert!(d.provider_config("opencode", "").is_none());
    assert!(d.provider_config("opencode", "big-pickle").is_none());
    assert_eq!(
        d.provider_config("opencode", "openai/gpt-a").unwrap().model,
        "openai/gpt-a"
    );
    // A model from another provider's list is replaced by claude's default.
    assert!(
        d.provider_config("claude-sub", "gemini-2.5-flash")
            .is_some()
    );
}

#[tokio::test]
async fn provider_status_lists_every_provider_with_a_login_command() {
    let rows = daemon().providers_status().await;
    let rows = rows.as_array().unwrap();
    assert_eq!(rows.len(), CHAT_PROVIDERS.len());
    for row in rows {
        assert!(
            ["ready", "not_installed", "not_logged_in", "no_key"]
                .contains(&row["state"].as_str().unwrap())
        );
        assert!(!row["login"].as_str().unwrap().is_empty());
        if row["cli"].is_string() {
            assert_eq!(row["state"], "not_installed");
        }
    }
}

#[tokio::test]
async fn stored_gemini_settings_move_to_agy_and_its_key_is_deleted() {
    let root = std::env::temp_dir().join(format!("nm-mig-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&root).unwrap();
    let vault = Vault::open(&root).unwrap();
    vault
        .set(
            "provider:chat:gemini",
            json!({"kind": "chat", "provider": "gemini", "api_key": "sk-fake"}),
        )
        .unwrap();
    let db = Database::open(root.join("t.db")).unwrap();
    for key in ["chat_provider", "live_provider"] {
        crate::db::settings::set(db.connection(), key, "gemini").unwrap();
    }
    for key in ["chat_model", "live_model"] {
        crate::db::settings::set(db.connection(), key, "gemini-2.5-flash").unwrap();
    }
    drop(db);
    let d = Daemon::new(Options {
        db_path: root.join("t.db"),
        vault_dir: root.clone(),
        capture: false,
    })
    .unwrap();
    let s = d.inner.lock().settings.clone();
    assert_eq!(
        (s.chat_provider.as_str(), s.live_provider.as_str()),
        ("agy-sub", "claude-sub")
    );
    assert_eq!((s.chat_model.as_str(), s.live_model.as_str()), ("", ""));
    assert!(vault.get("provider:chat:gemini").unwrap().is_none());
    // A socket subscriber is told nothing; the shell service asks once.
    let mut first = d.subscribe();
    assert!(first.try_recv().is_err());
    let notice = d.handle("notice.take", json!({}), None).await.unwrap();
    assert!(notice["text"].as_str().unwrap().contains("Antigravity"));
    let again = d.handle("notice.take", json!({}), None).await.unwrap();
    assert!(again["text"].is_null());
    std::fs::remove_dir_all(root).ok();
}

fn line(text: &str, start: f64) -> LiveEvent {
    LiveEvent::Transcript(TranscriptLine {
        channel: 1,
        speaker: None,
        text: text.into(),
        is_final: true,
        speech_final: true,
        start,
        end: start + 1.0,
    })
}

struct Fake;
impl Embedder for Fake {
    // Loud audio sounds like the owner, quiet audio like the room.
    fn embed(&self, samples: &[f32]) -> Option<Vec<f32>> {
        let loud = samples.iter().any(|s| s.abs() > 0.5);
        Some(if loud { vec![1.0, 0.0] } else { vec![0.0, 1.0] })
    }
}

fn mic_line(text: &str, start: f64) -> LiveEvent {
    LiveEvent::Transcript(TranscriptLine {
        channel: 0,
        speaker: None,
        text: text.into(),
        is_final: true,
        speech_final: true,
        start,
        end: start + 2.0,
    })
}

fn use_fake(d: &Daemon, e: impl Embedder + Send + Sync + 'static) {
    let _ = d.voice.model.set(PathBuf::from("/models/m.onnx"));
    let _ = d.voice.name.set("m.onnx".into());
    let _ = d.voice.embedder.set(Arc::new(e));
}

/// Sounds like `Fake`, slowly.
struct Slow;
impl Embedder for Slow {
    fn embed(&self, samples: &[f32]) -> Option<Vec<f32>> {
        std::thread::sleep(Duration::from_millis(300));
        Fake.embed(samples)
    }
}

/// Recording with a fake embedder, a sample, and 3 s of mic at `level` in the ring.
async fn voice_daemon(sample: bool, level: f32) -> Arc<Daemon> {
    let d = voice_fixture(sample, level).await;
    use_fake(&d, Fake);
    d
}

async fn voice_fixture(sample: bool, level: f32) -> Arc<Daemon> {
    let d = daemon();
    d.handle("record.start", json!({}), None).await.unwrap();
    if sample {
        let g = d.inner.lock();
        voice::save(
            g.db.connection(),
            &voice::VoiceSample {
                embedding: vec![1.0, 0.0],
                model: "m.onnx".into(),
                created: 1,
            },
        )
        .unwrap();
    }
    d.inner
        .lock()
        .ring
        .push_interleaved(&vec![level; 2 * 16_000 * 3]);
    d
}

async fn wake_cmd_fixture(sample: bool, level: f32) -> Arc<Daemon> {
    let d = voice_daemon(sample, level).await;
    d.inner.lock().settings.voice_commands = true;
    d
}

fn voice_command_events(rx: &mut broadcast::Receiver<Value>) -> Vec<Value> {
    std::iter::from_fn(|| rx.try_recv().ok())
        .filter(|e| e["event"] == "voice.command")
        .collect()
}

async fn command_line(d: &Arc<Daemon>, line: LiveEvent) -> (String, String) {
    let meeting = d.inner.lock().meeting_id.clone().unwrap();
    d.inject_live(line);
    d.settle_checks(&meeting).await;
    let row = d
        .inner
        .lock()
        .transcript
        .last()
        .unwrap()
        .id
        .clone()
        .unwrap();
    (meeting, row)
}

fn command_bookmarks(d: &Daemon, meeting: &str) -> HashSet<String> {
    meetings::bookmarked_ids(d.inner.lock().db.connection(), meeting).unwrap()
}

#[tokio::test]
async fn wake_cmd_loud_mic_bookmarks_its_own_line() {
    let d = wake_cmd_fixture(true, 0.8).await;
    let mut rx = d.subscribe();
    let (meeting, row) = command_line(&d, mic_line("Hey meeting, bookmark!", 0.0)).await;
    assert_eq!(
        command_bookmarks(&d, &meeting),
        HashSet::from([row.clone()])
    );
    assert_eq!(
        voice_command_events(&mut rx),
        [json!({
            "event": "voice.command", "kind": "bookmark", "line": row, "meeting": meeting,
        })]
    );
}

async fn assert_no_wake_bookmark(d: &Arc<Daemon>, line: LiveEvent) -> String {
    let mut rx = d.subscribe();
    let (meeting, _) = command_line(d, line).await;
    assert!(command_bookmarks(d, &meeting).is_empty());
    assert!(voice_command_events(&mut rx).is_empty());
    meeting
}

#[tokio::test]
async fn wake_cmd_quiet_mic_does_nothing() {
    let d = wake_cmd_fixture(true, 0.2).await;
    let meeting = assert_no_wake_bookmark(&d, mic_line("Hey meeting, bookmark", 0.0)).await;
    let lines = meetings::lines(d.inner.lock().db.connection(), &meeting).unwrap();
    assert_eq!(lines[0].who, "room");
}

#[tokio::test]
async fn wake_cmd_channel_one_does_nothing() {
    let d = wake_cmd_fixture(true, 0.8).await;
    let LiveEvent::Transcript(mut line) = mic_line("Hey meeting, bookmark", 0.0) else {
        unreachable!();
    };
    line.channel = 1;
    assert_no_wake_bookmark(&d, LiveEvent::Transcript(line)).await;
}

#[tokio::test]
async fn wake_cmd_setting_off_does_nothing() {
    let d = voice_daemon(true, 0.8).await;
    assert_no_wake_bookmark(&d, mic_line("Hey meeting, bookmark", 0.0)).await;
}

#[tokio::test]
async fn wake_cmd_without_sample_does_nothing() {
    let d = wake_cmd_fixture(false, 0.8).await;
    assert_no_wake_bookmark(&d, mic_line("Hey meeting, bookmark", 0.0)).await;
}

#[tokio::test]
async fn wake_cmd_when_paused_does_nothing() {
    let d = wake_cmd_fixture(true, 0.8).await;
    d.inner.lock().settings.voice_check_paused = true;
    assert_no_wake_bookmark(&d, mic_line("Hey meeting, bookmark", 0.0)).await;
}

#[tokio::test]
async fn wake_cmd_without_span_does_nothing() {
    let d = wake_cmd_fixture(true, 0.8).await;
    assert_no_wake_bookmark(&d, mic_line("Hey meeting, bookmark", 4.0)).await;
}

#[tokio::test]
async fn wake_cmd_without_embedder_does_nothing() {
    let d = voice_fixture(true, 0.8).await;
    // A sample still matches the configured model name when its embedder fails to load.
    d.voice.name.set("m.onnx".into()).unwrap();
    d.inner.lock().settings.voice_commands = true;
    assert_no_wake_bookmark(&d, mic_line("Hey meeting, bookmark", 0.0)).await;
    assert!(d.voice.failed.load(Ordering::Acquire));
}

#[tokio::test]
async fn wake_cmd_between_thresholds_stays_mine_without_a_command() {
    let d = wake_cmd_fixture(true, 0.8).await;
    voice::save(
        d.inner.lock().db.connection(),
        &voice::VoiceSample {
            embedding: vec![0.25, 0.9375_f32.sqrt()],
            model: "m.onnx".into(),
            created: 1,
        },
    )
    .unwrap();
    let meeting = assert_no_wake_bookmark(&d, mic_line("Hey meeting, bookmark", 0.0)).await;
    let lines = meetings::lines(d.inner.lock().db.connection(), &meeting).unwrap();
    assert_eq!(lines[0].who, "me");
}

#[tokio::test]
async fn wake_cmd_each_item_kind_emits_once() {
    let d = wake_cmd_fixture(true, 0.8).await;
    let mut rx = d.subscribe();
    for kind in ["actions", "decisions", "questions"] {
        let (meeting, row) = command_line(&d, mic_line(&format!("Hey meeting, {kind}"), 0.0)).await;
        assert_eq!(
            voice_command_events(&mut rx),
            [json!({
                "event": "voice.command", "kind": kind, "line": row, "meeting": meeting,
            })]
        );
    }
}

#[tokio::test]
async fn wake_cmd_ask_emits_once_and_sends_the_question() {
    let d = wake_cmd_fixture(true, 0.8).await;
    let request = reply_test_provider(
        &d,
        "where are the rockets",
        "At the hangar.",
        Duration::ZERO,
    )
    .await;
    let mut rx = d.subscribe();
    let (meeting, row) =
        command_line(&d, mic_line("Hey meeting, Where are the rockets?", 0.0)).await;
    let event = wait_for_event(&mut rx, "voice.command").await;
    assert_eq!(
        event,
        json!({
            "event": "voice.command", "kind": "ask", "line": row, "meeting": meeting,
        })
    );
    assert!(
        sent_request(request)
            .await
            .contains("where are the rockets")
    );
    assert!(voice_command_events(&mut rx).is_empty());
}

#[tokio::test]
async fn wake_cmd_verdict_after_switch_drops_ask_and_items_but_bookmarks() {
    struct HeldVoice(Mutex<std::sync::mpsc::Receiver<()>>);
    impl Embedder for HeldVoice {
        fn embed(&self, samples: &[f32]) -> Option<Vec<f32>> {
            self.0.lock().recv().ok()?;
            Fake.embed(samples)
        }
    }
    let d = voice_fixture(true, 0.8).await;
    let (release, wait) = std::sync::mpsc::channel();
    use_fake(&d, HeldVoice(Mutex::new(wait)));
    d.inner.lock().settings.voice_commands = true;
    let mut rx = d.subscribe();
    let meeting = d.inner.lock().meeting_id.clone().unwrap();
    for text in [
        "actions",
        "decisions",
        "questions",
        "Where are the rockets",
        "bookmark",
    ] {
        d.inject_live(mic_line(&format!("Hey meeting, {text}"), 0.0));
    }
    let row = {
        let mut g = d.inner.lock();
        let row = g.transcript.last().unwrap().id.clone().unwrap();
        d.reset_session(&mut g);
        g.meeting_id = Some("other".into());
        row
    };
    for _ in 0..5 {
        release.send(()).unwrap();
    }
    d.settle_checks(&meeting).await;
    tokio::task::yield_now().await;
    assert_eq!(
        command_bookmarks(&d, &meeting),
        HashSet::from([row.clone()])
    );
    assert_eq!(
        voice_command_events(&mut rx),
        [json!({
            "event": "voice.command", "kind": "bookmark", "line": row, "meeting": meeting,
        })]
    );
    assert!(d.inner.lock().conversation.messages().is_empty());
}

#[tokio::test]
async fn wake_cmd_switch_after_verdict_before_begin_send_drops_ask() {
    let d = wake_cmd_fixture(true, 0.8).await;
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let url = format!("http://{}/test", listener.local_addr().unwrap());
    let provider = local_custom(&d, "lm-studio", &url).await;
    {
        let mut g = d.inner.lock();
        g.settings.chat_provider = provider;
        g.settings.use_image_on_send = true;
        g.settings.capture_delay_seconds = 0;
    }
    let daemon = Arc::downgrade(&d);
    let switched = Arc::new(tokio::sync::Notify::new());
    let ready = switched.clone();
    *d.chat_capture.lock() = Some(Box::new(move || {
        let d = daemon.upgrade().unwrap();
        // A finished meeting can cease being active without changing the send epoch.
        d.inner.lock().meeting_id = Some("other".into());
        ready.notify_one();
        Err("No image.".into())
    }));
    let mut rx = d.subscribe();
    command_line(&d, mic_line("Hey meeting, where are the rockets?", 0.0)).await;
    tokio::time::timeout(Duration::from_secs(3), switched.notified())
        .await
        .expect("Ask never reached pre-send capture");
    assert!(voice_command_events(&mut rx).is_empty());
    assert!(d.inner.lock().conversation.messages().is_empty());
    assert_eq!(
        listener.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
}

#[tokio::test]
async fn wake_cmd_settings_require_unpaused_enrollment() {
    let enable = json!({"key": "voice_commands", "value": true});
    let d = voice_daemon(false, 0.8).await;
    assert!(
        d.handle("settings.set", enable.clone(), None)
            .await
            .unwrap_err()
            .contains("Enroll")
    );
    let d = voice_daemon(true, 0.8).await;
    d.handle(
        "settings.set",
        json!({"key": "voice_check_paused", "value": true}),
        None,
    )
    .await
    .unwrap();
    assert!(
        d.handle("settings.set", enable.clone(), None)
            .await
            .unwrap_err()
            .contains("Resume")
    );
    d.handle(
        "settings.set",
        json!({"key": "voice_check_paused", "value": false}),
        None,
    )
    .await
    .unwrap();
    d.handle("settings.set", enable, None).await.unwrap();
    assert!(d.inner.lock().settings.voice_commands);
    d.handle(
        "settings.set",
        json!({"key": "voice_command_phrase", "value": "true"}),
        None,
    )
    .await
    .unwrap();
    let settings = d.handle("settings.get", json!({}), None).await.unwrap();
    assert_eq!(settings["voice_command_phrase"], json!("true"));
}

async fn relabelled(rx: &mut broadcast::Receiver<Value>) -> bool {
    tokio::time::timeout(Duration::from_millis(500), async {
        while let Ok(e) = rx.recv().await {
            if e["event"] == "transcript.relabel" {
                return e;
            }
        }
        Value::Null
    })
    .await
    .is_ok_and(|e| e["who"] == "room" && e["t0"] == 0.0 && e["t1"] == 2.0)
}

#[tokio::test]
async fn quiet_mic_line_becomes_room_and_loud_stays_mine() {
    let d = voice_daemon(true, 0.2).await;
    let mut rx = d.subscribe();
    d.inject_live(mic_line("hello", 0.0));
    assert!(relabelled(&mut rx).await);
    let got = d.handle("transcript.get", json!({}), None).await.unwrap();
    assert_eq!(got["lines"][0]["who"], "room");
    assert_eq!(d.inner.lock().transcript[0].who, "room");
    let d = voice_daemon(true, 0.8).await;
    let mut rx = d.subscribe();
    d.inject_live(mic_line("hello", 0.0));
    assert!(!relabelled(&mut rx).await);
    let got = d.handle("transcript.get", json!({}), None).await.unwrap();
    assert_eq!(got["lines"][0]["who"], "mic");
}

#[tokio::test]
async fn relabel_uses_the_row_and_the_stored_times_with_a_meeting_offset() {
    let d = voice_daemon(true, 0.2).await;
    d.inner.lock().meeting_offset = 100.0;
    let meeting = d.inner.lock().meeting_id.clone().unwrap();
    let mut rx = d.subscribe();
    d.inject_live(mic_line("hello", 0.0));
    let ev = tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            let e = rx.recv().await.unwrap();
            if e["event"] == "transcript.relabel" {
                return e;
            }
        }
    })
    .await
    .unwrap();
    assert_eq!(
        (ev["meeting"].as_str(), ev["t0"].as_f64(), ev["t1"].as_f64()),
        (Some(meeting.as_str()), Some(100.0), Some(102.0))
    );
    let g = d.inner.lock();
    let lines = meetings::lines(g.db.connection(), &meeting).unwrap();
    assert_eq!(lines[0].who, "room");
    assert_eq!(g.transcript[0].who, "room");
}

#[tokio::test]
async fn another_displayed_meeting_is_not_relabelled_on_screen() {
    let d = voice_daemon(true, 0.2).await;
    let meeting = d.inner.lock().meeting_id.clone().unwrap();
    let mut rx = d.subscribe();
    let current = d.inner.lock().meeting_id.clone().unwrap();
    d.settle_checks(&current).await;
    {
        // The screen moved to another meeting while the check ran.
        let mut g = d.inner.lock();
        let row =
            meetings::add_line(g.db.connection(), &meeting, "me", None, "x", 0.0, 2.0).unwrap();
        g.meeting_id = None;
        g.resume_meeting = Some("other".into());
        g.transcript.push(Entry {
            text: "x".into(),
            who: "me",
            speaker: None,
            id: Some(row.clone()),
            pending: None,
            t0: 0.0,
        });
        drop(g);
        d.relabel_room(&meeting, &row, (0.0, 2.0));
    }
    assert!(!relabelled(&mut rx).await);
    let g = d.inner.lock();
    assert_eq!(g.transcript[0].who, "me");
    assert_eq!(
        meetings::lines(g.db.connection(), &meeting).unwrap()[0].who,
        "room"
    );
}

#[tokio::test]
async fn a_sample_from_another_model_file_means_no_check() {
    let d = voice_daemon(true, 0.2).await;
    {
        let g = d.inner.lock();
        voice::save(
            g.db.connection(),
            &voice::VoiceSample {
                embedding: vec![1.0, 0.0],
                model: "old.onnx".into(),
                created: 1,
            },
        )
        .unwrap();
    }
    let mut rx = d.subscribe();
    d.inject_live(mic_line("hello", 0.0));
    let current = d.inner.lock().meeting_id.clone().unwrap();
    d.settle_checks(&current).await;
    assert!(!relabelled(&mut rx).await);
    let status = d.handle("voice.status", json!({}), None).await.unwrap();
    assert_eq!(status["enrolled"], false);
}

#[tokio::test]
async fn events_never_carry_the_vector() {
    let d = voice_daemon(true, 0.2).await;
    let mut rx = d.subscribe();
    d.inject_live(mic_line("hello", 0.0));
    let current = d.inner.lock().meeting_id.clone().unwrap();
    d.settle_checks(&current).await;
    let mut seen = 0;
    while let Ok(e) = rx.try_recv() {
        seen += 1;
        let text = e.to_string();
        assert!(
            !text.contains("embedding") && !text.contains("1.0,0.0"),
            "{text}"
        );
    }
    assert!(seen > 0);
}

#[tokio::test]
async fn restore_keeps_room_lines() {
    let d = daemon();
    let m = {
        let g = d.inner.lock();
        let c = g.db.connection();
        let m = meetings::start(c, "R", "", "en", None, Default::default()).unwrap();
        meetings::add_line(c, &m, "room", None, "phone", 0.0, 1.0).unwrap();
        m
    };
    d.handle("session.restore", json!({"id": m}), None)
        .await
        .unwrap();
    assert_eq!(d.inner.lock().transcript[0].who, "room");
}

#[tokio::test]
async fn notes_wait_for_a_pending_check_and_see_room() {
    let d2 = daemon();
    d2.handle("record.start", json!({}), None).await.unwrap();
    use_fake(&d2, Slow);
    {
        let g = d2.inner.lock();
        voice::save(
            g.db.connection(),
            &voice::VoiceSample {
                embedding: vec![1.0, 0.0],
                model: "m.onnx".into(),
                created: 1,
            },
        )
        .unwrap();
    }
    d2.inner
        .lock()
        .ring
        .push_interleaved(&vec![0.2; 2 * 16_000 * 3]);
    d2.inject_live(mic_line("hello", 0.0));
    let meeting = d2.inner.lock().meeting_id.clone().unwrap();
    assert_eq!(d2.voice.pending.lock().get(&meeting), Some(&1));
    d2.settle_checks(&meeting).await;
    assert!(!d2.voice.pending.lock().contains_key(&meeting));
    let g = d2.inner.lock();
    assert_eq!(candidates::said(g.db.connection(), &meeting), vec!["hello"]);
}

#[tokio::test]
async fn enrolling_refuses_recording_and_dictation() {
    let d = daemon();
    d.enrolling.store(true, Ordering::Release);
    for cmd in ["record.start", "dictate.start"] {
        let err = d.handle(cmd, json!({}), None).await.unwrap_err();
        assert!(err.contains("voice sample"), "{cmd}: {err}");
    }
    d.enrolling.store(false, Ordering::Release);
    d.handle("record.start", json!({}), None).await.unwrap();
}

#[tokio::test]
async fn paused_or_no_sample_means_no_check() {
    let d = voice_daemon(true, 0.2).await;
    d.inner.lock().settings.voice_check_paused = true;
    let mut rx = d.subscribe();
    d.inject_live(mic_line("hello", 0.0));
    assert!(!relabelled(&mut rx).await);
    let d = voice_daemon(false, 0.2).await;
    let mut rx = d.subscribe();
    d.inject_live(mic_line("hello", 0.0));
    assert!(!relabelled(&mut rx).await);
}

#[tokio::test]
async fn voice_commands_refuse_agents_and_never_return_the_vector() {
    let d = voice_daemon(true, 0.2).await;
    for origin in ["agent", "mcp"] {
        for cmd in ["voice.enroll", "voice.status", "voice.delete"] {
            let err = d.handle(cmd, json!({}), Some(origin)).await.unwrap_err();
            assert_eq!(err, "not allowed for agents");
        }
    }
    let status = d.handle("voice.status", json!({}), None).await.unwrap();
    assert_eq!(
        status,
        json!({"enrolled": true, "model": "m.onnx", "created": 1, "paused": false})
    );
    assert!(d.handle("voice.enroll", json!({}), None).await.is_err());
    d.handle("voice.delete", json!({}), None).await.unwrap();
    let status = d.handle("voice.status", json!({}), None).await.unwrap();
    assert_eq!(status["enrolled"], false);
}

#[tokio::test]
async fn enrolling_stores_a_sample_and_the_ring_restarts_with_each_recording() {
    let d = daemon();
    use_fake(&d, Fake);
    d.enroll_samples(&vec![0.8; 16_000 * 12]).unwrap();
    let status = d.handle("voice.status", json!({}), None).await.unwrap();
    assert_eq!(status["enrolled"], true);
    assert!(d.enroll_samples(&vec![0.0; 16_000 * 12]).is_err());
    d.inner.lock().ring.push_interleaved(&vec![0.5; 2 * 16_000]);
    assert!(d.inner.lock().ring.cut(0.0, 1.0).is_some());
    d.handle("record.start", json!({}), None).await.unwrap();
    assert!(d.inner.lock().ring.cut(0.0, 1.0).is_none());
}

#[tokio::test]
async fn mcp_recording_needs_consent_and_announces_itself() {
    let d = daemon();
    let mut events = d.subscribe();
    let err = d.handle("record.start", json!({}), Some("mcp")).await;
    assert!(err.unwrap_err().contains("mcp_allow_record"));
    d.handle(
        "settings.set",
        json!({"key": "mcp_allow_record", "value": true}),
        None,
    )
    .await
    .unwrap();
    d.handle("record.start", json!({}), Some("mcp"))
        .await
        .unwrap();
    d.handle("record.stop", json!({}), Some("mcp"))
        .await
        .unwrap();
    let mut notices = Vec::new();
    while let Ok(e) = events.try_recv() {
        if e["event"] == "notice" {
            notices.push(e["text"].as_str().unwrap().to_owned());
        }
    }
    assert_eq!(
        notices,
        ["An agent started recording", "An agent stopped recording"]
    );
}

#[tokio::test]
async fn a_pending_screenshot_shows_in_state_until_cleared() {
    let d = daemon();
    d.inner.lock().pending_capture = Some(CapturedImage {
        base64: "AA==".into(),
        mime: "image/png",
    });
    let st = d.handle("state.get", json!({}), None).await.unwrap();
    assert_eq!(st["capture"], true);
    d.handle("capture.clear", json!({}), None).await.unwrap();
    let st = d.handle("state.get", json!({}), None).await.unwrap();
    assert_eq!(st["capture"], false);
    assert!(d.inner.lock().pending_capture.is_none());
}

#[tokio::test]
async fn a_waiting_screenshot_can_be_sent_without_text() {
    let d = daemon();
    let err = d
        .handle("chat.send", json!({"text": " "}), None)
        .await
        .unwrap_err();
    assert!(err.contains("nothing to send"), "{err}");
    d.inner.lock().pending_capture = Some(CapturedImage {
        base64: "AA==".into(),
        mime: "image/png",
    });
    let sent = d.handle("chat.send", json!({"text": ""}), None).await;
    assert!(sent.is_ok(), "{sent:?}");
    assert!(d.inner.lock().pending_capture.is_none());
}

#[tokio::test]
async fn chat_screenshot_is_stored_only_with_a_meeting() {
    let d = daemon();
    d.inner.lock().pending_capture = Some(CapturedImage {
        base64: "AA==".into(),
        mime: "image/png",
    });
    d.handle("chat.send", json!({"text": "Before meeting?"}), None)
        .await
        .unwrap();
    {
        let g = d.inner.lock();
        let count: i64 =
            g.db.connection()
                .query_row("SELECT count(*) FROM meeting_screenshots", [], |row| {
                    row.get(0)
                })
                .unwrap();
        assert_eq!(count, 0);
    }

    d.handle("record.start", json!({}), None).await.unwrap();
    let meeting = d.inner.lock().meeting_id.clone().unwrap();
    {
        let mut g = d.inner.lock();
        g.meeting_offset = 3.0;
        g.pending_capture = Some(CapturedImage {
            base64: "AA==".into(),
            mime: "image/png",
        });
    }
    d.handle("chat.send", json!({"text": "What is shown?"}), None)
        .await
        .unwrap();
    let g = d.inner.lock();
    let shots = screenshots::list(g.db.connection(), &meeting).unwrap();
    assert_eq!(shots.len(), 1);
    assert_eq!(shots[0].question, "What is shown?");
    assert_eq!(shots[0].mime, "image/png");
    assert!(shots[0].data == [0]);
    assert!(shots[0].taken_at >= 3.0);
}

#[tokio::test]
async fn candidate_pdf_attachment_keeps_original_bytes() {
    let d = daemon();
    let candidate = d
        .handle("candidate.create", json!({"name": "Ada"}), None)
        .await
        .unwrap()["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let stream = "BT /F1 18 Tf 20 100 Td (Original PDF text) Tj ET";
    let objects = [
            "<< /Type /Catalog /Pages 2 0 R >>".to_owned(),
            "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_owned(),
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 300 200] /Contents 4 0 R /Resources << /Font << /F1 5 0 R >> >> >>".to_owned(),
            format!("<< /Length {} >>\nstream\n{stream}\nendstream", stream.len()),
            "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_owned(),
        ];
    let mut pdf = String::from("%PDF-1.4\n");
    let mut offsets = Vec::new();
    for (index, body) in objects.iter().enumerate() {
        offsets.push(pdf.len());
        pdf.push_str(&format!("{} 0 obj\n{body}\nendobj\n", index + 1));
    }
    let xref = pdf.len();
    pdf.push_str(&format!(
        "xref\n0 {}\n0000000000 65535 f \n",
        objects.len() + 1
    ));
    for offset in offsets {
        pdf.push_str(&format!("{offset:010} 00000 n \n"));
    }
    pdf.push_str(&format!(
        "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n",
        objects.len() + 1
    ));
    let path = std::env::temp_dir().join(format!("nm-cv-{}.pdf", uuid::Uuid::new_v4()));
    std::fs::write(&path, pdf.as_bytes()).unwrap();
    let attached = d
        .handle(
            "candidate.attach",
            json!({"id": candidate, "kind": "cv", "path": path}),
            None,
        )
        .await;
    std::fs::remove_file(&path).unwrap();
    attached.unwrap();
    let g = d.inner.lock();
    let documents = candidates::documents(g.db.connection(), &candidate).unwrap();
    assert_eq!(documents.len(), 1);
    assert!(documents[0].original.as_deref() == Some(pdf.as_bytes()));
    assert_eq!(documents[0].mime, "application/pdf");
}

#[tokio::test]
async fn state_says_what_is_missing_for_first_run() {
    let d = daemon();
    let set = |k: &'static str, v: &'static str| {
        let d = d.clone();
        async move {
            d.handle("settings.set", json!({"key": k, "value": v}), None)
                .await
                .unwrap();
        }
    };
    // Deepgram without a key: speech is not ready and the hint covers each provider.
    set("speech_provider", "deepgram-stt").await;
    set("chat_provider", "ollama").await;
    let st = d.handle("state.get", json!({}), None).await.unwrap();
    assert_eq!(st["ready"]["chat"], true);
    assert_eq!(st["hints"]["chat"], Value::Null);
    assert_eq!(st["ready"]["speech"], false);
    let hint = st["hints"]["speech"].as_str().unwrap();
    assert!(hint.contains("Parakeet"), "{hint}");
    assert!(hint.contains("Deepgram key"), "{hint}");
    assert!(hint.contains("openai-compatible-stt base URL"), "{hint}");
    // Parakeet needs no key; without a model directory it is not ready.
    set("speech_provider", "parakeet-local").await;
    let st = d.handle("state.get", json!({}), None).await.unwrap();
    assert_eq!(st["ready"]["speech"], false);
    assert!(st["hints"]["speech"].as_str().unwrap().contains("Parakeet"));
    // A loopback OpenAI-compatible server with a model is ready.
    set("speech_base_url", "http://127.0.0.1:8000").await;
    set("speech_model", "m").await;
    set("speech_provider", "openai-compatible-stt").await;
    let st = d.handle("state.get", json!({}), None).await.unwrap();
    assert_eq!(st["ready"]["speech"], true);
    assert_eq!(st["hints"]["speech"], Value::Null);
}

#[tokio::test]
async fn other_origins_need_no_consent() {
    let d = daemon();
    let mut events = d.subscribe();
    d.handle("record.start", json!({}), None).await.unwrap();
    d.handle("record.stop", json!({}), Some("shell"))
        .await
        .unwrap();
    while let Ok(e) = events.try_recv() {
        assert_ne!(e["event"], "notice");
    }
}

#[tokio::test]
async fn record_start_names_the_session_from_the_call() {
    let d = daemon();
    d.handle(
        "record.start",
        json!({"title": "  Sprint planning ", "reason": "call"}),
        None,
    )
    .await
    .unwrap();
    let g = d.inner.lock();
    let rows = meetings::list(g.db.connection(), 5).unwrap();
    assert_eq!(rows[0].title, "Sprint planning");
    assert_ne!(g.named_meeting.as_deref(), Some(rows[0].id.as_str()));
}

#[tokio::test]
async fn series_commands_accept_rechecks_and_moves_items() {
    let d = daemon();
    let (target, earlier, busy, old, other, item) = {
        let g = d.inner.lock();
        let c = g.db.connection();
        let meeting = |days| {
            let id = meetings::start(c, "Orbit", "", "en", None, MeetingMode::TeamMeeting).unwrap();
            c.execute(
                "UPDATE meetings SET started_at=datetime('now', ?2) WHERE id=?1",
                [&id, &format!("-{days} days")],
            )
            .unwrap();
            meetings::set_recurrence(c, &id, "orbit-r").unwrap();
            id
        };
        let target = meeting(0);
        let busy = meeting(2);
        meetings::begin_recap(c, &busy).unwrap();
        let item = items::insert(
            c,
            &items::NewItem {
                meeting_id: &target,
                kind: "action",
                text: "Count moons",
                ..Default::default()
            },
        )
        .unwrap();
        (
            target,
            meeting(1),
            busy,
            meeting(91),
            items::series_create_for(c, "Orbit", Some("other-r")).unwrap(),
            item,
        )
    };
    let suggest = || d.handle("series.suggest", json!({"meeting":target}), None);
    let writes = || d.inner.lock().db.connection().total_changes();
    let before = writes();
    assert_eq!(
        suggest().await.unwrap(),
        json!({"series":null,"suggestion":{"existing":null,"name":"Orbit 2","earlier":2}})
    );
    assert_eq!(writes(), before);
    let accept = |args| d.handle("series.accept", args, None);
    assert!(
        accept(json!({"meeting":target,"name":"Orbit","backfill":true}))
            .await
            .unwrap_err()
            .contains("taken")
    );
    assert!(
        accept(json!({"meeting":target,"series":other,"backfill":false}))
            .await
            .is_err()
    );
    // A rolling notes job still writing after stop makes the meeting busy too.
    d.inner.lock().rolling.insert(target.clone(), None);
    assert!(
        accept(json!({"meeting":target,"name":"Orbit 2","backfill":true}))
            .await
            .is_err()
    );
    d.inner.lock().rolling.remove(&target);
    d.inner.lock().finishing_meeting = Some(target.clone());
    assert!(
        accept(json!({"meeting":target,"name":"Orbit 2","backfill":true}))
            .await
            .is_err()
    );
    assert!(
        d.handle(
            "meetings.set_series",
            json!({"meeting":target,"series":other}),
            None
        )
        .await
        .is_err()
    );
    d.inner.lock().finishing_meeting = None;
    let args = json!({"meeting":target,"name":"Orbit 2","backfill":true});
    assert_eq!(accept(args.clone()).await.unwrap()["added"], 2);
    assert!(accept(args).await.is_err());
    let assigned = suggest().await.unwrap();
    assert!(assigned["suggestion"].is_null());
    let id = assigned["series"]["id"].as_str().unwrap();
    let g = d.inner.lock();
    let c = g.db.connection();
    assert_eq!(
        items::get(c, &item).unwrap().unwrap().series_id.as_deref(),
        Some(id)
    );
    assert_eq!(
        items::meeting_series(c, &earlier).unwrap().as_deref(),
        Some(id)
    );
    for m in [busy, old] {
        assert_eq!(items::meeting_series(c, &m).unwrap(), None);
    }
}

#[tokio::test]
async fn series_commands_move_leave_restore_and_resume() {
    let d = daemon();
    d.handle(
        "settings.set",
        json!({"key":"meeting_mode","value":"team_meeting"}),
        None,
    )
    .await
    .unwrap();
    let (m, _) = start_on_event(&d, "orbit-r", false, json!({"new":true})).await;
    tokio::time::timeout(Duration::from_secs(5), async {
        while d.inner.lock().artifacts.contains_key(&m) {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    let create = |name| d.handle("series.create", json!({"name":name}), None);
    let a = create("Orbit").await.unwrap()["id"].clone();
    let b = create("Comet").await.unwrap()["id"].clone();
    let set = |s: Value| d.handle("meetings.set_series", json!({"meeting":m,"series":s}), None);
    let state = || d.handle("state.get", json!({}), None);
    for s in [a, b.clone(), Value::Null, b.clone()] {
        set(s.clone()).await.unwrap();
        assert_eq!(state().await.unwrap()["series"], s);
    }
    d.handle("session.restore", json!({"id":m}), None)
        .await
        .unwrap();
    assert_eq!(state().await.unwrap()["series"], b);
    d.handle("record.start", json!({}), None).await.unwrap();
    assert!(set(Value::Null).await.is_err());
    assert!(
        d.handle("series.accept", json!({"meeting":m,"backfill":false}), None)
            .await
            .is_err()
    );
    assert_eq!(state().await.unwrap()["series"], b);
    assert_eq!(
        json!(items::meeting_series(d.inner.lock().db.connection(), &m).unwrap()),
        b
    );
    d.finish_recording(&m).await;
}

#[tokio::test]
async fn series_commands_refuse_agent_origins() {
    let d = daemon();
    for origin in ["agent", "mcp"] {
        for cmd in ["series.suggest", "series.accept", "meetings.set_series"] {
            assert!(
                d.handle(cmd, json!({"meeting":"orbit"}), Some(origin))
                    .await
                    .unwrap_err()
                    .contains("not allowed")
            );
        }
    }
}

#[tokio::test]
async fn series_commands_share_calendar_and_stamp_only_accepted_matches() {
    use std::os::unix::fs::PermissionsExt;
    let mut d = daemon();
    let dir = d.db_path.parent().unwrap().to_owned();
    let gog = dir.join("fake-gog");
    std::fs::write(
        &gog,
        r#"#!/bin/sh
case " $* " in *" --all-pages "*) ;; *) exit 1 ;; esac
echo call >> "$0.calls"
cat "$0.json"
"#,
    )
    .unwrap();
    std::fs::set_permissions(&gog, std::fs::Permissions::from_mode(0o700)).unwrap();
    Arc::get_mut(&mut d).unwrap().gog_program = gog.to_str().unwrap().to_owned();
    d.handle(
        "settings.set",
        json!({"key":"calendar_enabled","value":true}),
        None,
    )
    .await
    .unwrap();
    let (target, earlier, general) = {
        let g = d.inner.lock();
        let c = g.db.connection();
        let team =
            || meetings::start(c, "Orbit", "", "en", None, MeetingMode::TeamMeeting).unwrap();
        let (target, earlier, checked) = (team(), team(), team());
        c.execute(
            "UPDATE meetings SET started_at=datetime('now','-1 day') WHERE id=?1",
            [&earlier],
        )
        .unwrap();
        // Ambiguous when it was recorded: its "" keeps it out even though an event matches now.
        c.execute(
            "UPDATE meetings SET started_at=datetime('now','-2 day'), recurrence='' WHERE id=?1",
            [&checked],
        )
        .unwrap();
        let events: Vec<_> = [&target, &earlier, &checked]
                .iter()
                .map(|m| {
                    let time = meetings::get(c, m)
                        .unwrap()
                        .unwrap()
                        .started_at
                        .replace(' ', "T")
                        + "Z";
                    json!({"start":{"dateTime":time},"recurringEventId":"orbit-r","hangoutLink":"https://meet.google.com/abc-defg-hij"})
                })
                .collect();
        std::fs::write(dir.join("fake-gog.json"), json!(events).to_string()).unwrap();
        (
            target,
            earlier,
            meetings::start(c, "Orbit", "", "en", None, MeetingMode::General).unwrap(),
        )
    };
    let suggest = |m: &str| d.handle("series.suggest", json!({"meeting":m}), None);
    assert!(suggest(&general).await.unwrap()["suggestion"].is_null());
    assert!(
        d.handle(
            "series.accept",
            json!({"meeting":general,"backfill":false}),
            None
        )
        .await
        .is_err()
    );
    let writes = || d.inner.lock().db.connection().total_changes();
    let before = writes();
    let (a, b) = tokio::join!(suggest(&target), suggest(&target));
    assert_eq!(a.unwrap()["suggestion"]["earlier"], 1);
    assert_eq!(b.unwrap()["suggestion"]["earlier"], 1);
    assert_eq!(writes(), before);
    d.handle(
        "series.accept",
        json!({"meeting":target,"name":"Orbit","backfill":false}),
        None,
    )
    .await
    .unwrap();
    let existing = suggest(&earlier).await.unwrap()["suggestion"]["existing"].clone();
    assert_eq!(existing["name"], "Orbit");
    let rec = |m: &str| meetings::recurrence(d.inner.lock().db.connection(), m).unwrap();
    assert_eq!(rec(&earlier), None);
    assert_eq!(rec(&target).as_deref(), Some("orbit-r"));
    d.handle(
        "series.accept",
        json!({"meeting":earlier,"series":existing["id"],"backfill":false}),
        None,
    )
    .await
    .unwrap();
    assert_eq!(rec(&earlier).as_deref(), Some("orbit-r"));
    assert_eq!(
        std::fs::read_to_string(dir.join("fake-gog.calls")).unwrap(),
        "call\n"
    );
}

/// Start a meeting on a current calendar event and return its id and series.
async fn start_on_event(
    d: &Arc<Daemon>,
    recurring_id: &str,
    ambiguous: bool,
    args: Value,
) -> (String, Option<String>) {
    use super::super::calendar::Event;
    let now = now_ms();
    d.inner.lock().calendar = Some(Event {
        title: "Daily standup".into(),
        start: now - 1000,
        end: now + 60_000,
        recurring_id: recurring_id.into(),
        ambiguous,
        ..Default::default()
    });
    d.handle("record.start", args, None).await.unwrap();
    let m = d.inner.lock().meeting_id.clone().unwrap();
    let series = items::meeting_series(d.inner.lock().db.connection(), &m).unwrap();
    d.finish_recording(&m).await;
    (m, series)
}

#[tokio::test]
async fn a_recurring_event_joins_only_its_accepted_series() {
    let d = daemon();
    let set_mode = |mode: &'static str| {
        let d = d.clone();
        async move {
            d.handle(
                "settings.set",
                json!({"key": "meeting_mode", "value": mode}),
                None,
            )
            .await
            .unwrap();
        }
    };
    let (accepted, other) = {
        let g = d.inner.lock();
        let c = g.db.connection();
        (
            items::series_create_for(c, "Standup", Some("rec-1")).unwrap(),
            items::series_create(c, "Chosen").unwrap(),
        )
    };
    set_mode("team_meeting").await;
    d.handle(
        "settings.set",
        json!({"key": "calendar_enabled", "value": true}),
        None,
    )
    .await
    .unwrap();
    let recurrence = |m: &str| meetings::recurrence(d.inner.lock().db.connection(), m).unwrap();
    // Joins, and the recurrence is stored.
    let (m, series) = start_on_event(&d, "rec-1", false, json!({"new": true})).await;
    assert_eq!(series.as_deref(), Some(accepted.as_str()));
    assert_eq!(recurrence(&m).as_deref(), Some("rec-1"));
    // No accepted series for this recurrence: no join, but the recurrence is kept for a suggestion.
    let (m, series) = start_on_event(&d, "rec-2", false, json!({"new": true})).await;
    assert_eq!((series, recurrence(&m).as_deref()), (None, Some("rec-2")));
    // An ambiguous event: no join, and "" marks it as checked so it is never inferred later.
    let (m, series) = start_on_event(&d, "rec-1", true, json!({"new": true})).await;
    assert_eq!((series, recurrence(&m).as_deref()), (None, Some("")));
    // The composer's choice wins, also across a detected call's fresh start.
    for args in [json!({}), json!({"new": true})] {
        d.handle("session.new", json!({"series": other}), None)
            .await
            .unwrap();
        let (_, series) = start_on_event(&d, "rec-1", false, args).await;
        assert_eq!(series.as_deref(), Some(other.as_str()));
    }
    // A general meeting is never grouped.
    set_mode("general").await;
    d.handle("session.new", json!({}), None).await.unwrap();
    let (m, series) = start_on_event(&d, "rec-1", false, json!({})).await;
    assert_eq!((series, recurrence(&m)), (None, None));
}

#[tokio::test]
async fn the_calendar_names_the_meeting_for_good_but_a_stale_event_does_not() {
    use super::super::calendar::Event;
    let d = daemon();
    let now = now_ms();
    let ev = |end| Event {
        title: "Cal".into(),
        start: now - 1000,
        end,
        calendar_id: String::new(),
        event_id: String::new(),
        attendees: vec!["Kiran Rao".into()],
        attendee_emails: vec!["kr@example.test".into()],
        ..Default::default()
    };
    d.handle(
        "settings.set",
        json!({"key": "calendar_enabled", "value": true}),
        None,
    )
    .await
    .unwrap();
    d.inner.lock().calendar = Some(ev(now + 60_000));
    d.handle("record.start", json!({"title": "Window"}), None)
        .await
        .unwrap();
    let m = d.inner.lock().meeting_id.clone().unwrap();
    assert_eq!(d.inner.lock().named_meeting.as_deref(), Some(m.as_str()));
    // The production meeting-start write stores the addresses too (#154).
    assert_eq!(
        meetings::attendee_emails(d.inner.lock().db.connection(), &m).unwrap(),
        ["kr@example.test"]
    );
    assert_eq!(
        meetings::attendees(d.inner.lock().db.connection(), &m).unwrap(),
        ["Kiran Rao"]
    );
    d.finish_recording(&m).await;
    d.inner.lock().calendar = Some(ev(now - 1));
    d.handle(
        "record.start",
        json!({"title": "Window", "new": true, "reason": "call"}),
        None,
    )
    .await
    .unwrap();
    let g = d.inner.lock();
    let id = g.meeting_id.clone().unwrap();
    let rows = meetings::list(g.db.connection(), 5).unwrap();
    assert_eq!(rows.iter().find(|r| r.id == id).unwrap().title, "Window");
    assert_ne!(g.named_meeting.as_deref(), Some(id.as_str()));
}

#[tokio::test]
async fn a_call_start_makes_a_new_meeting_instead_of_resuming() {
    let d = daemon();
    d.handle("record.start", json!({"title": "First"}), None)
        .await
        .unwrap();
    let first = d.inner.lock().meeting_id.clone().unwrap();
    d.finish_recording(&first).await;
    d.handle(
        "record.start",
        json!({"title": "Second", "new": true}),
        None,
    )
    .await
    .unwrap();
    let g = d.inner.lock();
    let second = g.meeting_id.clone().unwrap();
    assert_ne!(first, second);
    let rows = meetings::list(g.db.connection(), 5).unwrap();
    assert_eq!(
        rows.iter().find(|m| m.id == second).unwrap().title,
        "Second"
    );
}

#[tokio::test]
async fn transcript_pages_by_line_and_now_reports_status() {
    let d = daemon();
    let now = |d: &Arc<Daemon>| d.now_get()["status"].clone();
    assert_eq!(now(&d), "idle");
    d.handle("record.start", json!({}), None).await.unwrap();
    assert_eq!(now(&d), "listening");
    for (i, t) in ["a", "b", "c"].iter().enumerate() {
        d.inject_live(line(t, i as f64));
    }
    let first = d
        .handle("transcript.get", json!({"limit": 2}), None)
        .await
        .unwrap();
    let rows = first["lines"].as_array().unwrap();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0]["text"], "a");
    let after = rows[1]["line"].as_i64().unwrap();
    let rest = d
        .handle("transcript.get", json!({"after_line": after}), None)
        .await
        .unwrap();
    let rest = rest["lines"].as_array().unwrap();
    assert_eq!((rest.len(), rest[0]["text"].clone()), (1, json!("c")));
    assert_eq!(rest[0]["who"], "system");
    let capped = d
        .handle("transcript.get", json!({"limit": 99999}), None)
        .await
        .unwrap();
    assert_eq!(capped["lines"].as_array().unwrap().len(), 3);
    {
        let mut guard = d.inner.lock();
        let g = &mut *guard;
        g.chat.begin(Some(&g.db), "q?").unwrap();
        g.chat.append_delta("a!");
    }
    assert_eq!(now(&d), "writing");
    d.inner.lock().chat.finish();
    let ready = d.now_get();
    assert_eq!(
        (&ready["status"], &ready["answer"]),
        (&json!("ready"), &json!("a!"))
    );
}

#[test]
fn earlier_callouts_are_rate_limited() {
    let (mut last, t0) = (None, Instant::now());
    assert!(earlier_due(&mut last, t0));
    assert!(!earlier_due(&mut last, t0 + Duration::from_secs(179)));
    assert!(earlier_due(&mut last, t0 + Duration::from_secs(180)));
}

#[tokio::test]
async fn series_are_validated_and_last_time_starts_empty() {
    let d = daemon();
    let err = d
        .handle("session.new", json!({"series": "nope"}), None)
        .await;
    assert!(err.unwrap_err().contains("Unknown series"));
    assert!(
        d.handle("series.create", json!({"name": " "}), None)
            .await
            .is_err()
    );
    let made = d
        .handle("series.create", json!({"name": "Weekly"}), None)
        .await
        .unwrap();
    let id = made["id"].as_str().unwrap().to_owned();
    assert!(made["created_at"].is_string());
    assert!(
        d.handle("series.create", json!({"name": "Weekly"}), None)
            .await
            .is_err()
    );
    d.handle("session.new", json!({"series": id}), None)
        .await
        .unwrap();
    assert_eq!(
        d.handle("state.get", json!({}), None).await.unwrap()["series"],
        id
    );
    let last = d
        .handle("last_time.get", json!({"series": id}), None)
        .await
        .unwrap();
    assert_eq!(
        (&last["meeting"], &last["recap"], &last["items"]),
        (&Value::Null, &json!(""), &json!([]))
    );
    assert!(
        d.handle("last_time.get", json!({"series": "nope"}), None)
            .await
            .is_err()
    );
    assert!(d.handle("items.list", json!({}), None).await.is_err());
    assert!(
        d.handle("items.update", json!({"id": "nope"}), None)
            .await
            .is_err()
    );
}

#[tokio::test]
async fn finishing_without_a_model_still_merges_items_and_announces_once() {
    let d = daemon();
    let mut events = d.subscribe();
    let m = {
        let g = d.inner.lock();
        let c = g.db.connection();
        let team = MeetingMode::TeamMeeting;
        let m = meetings::start(c, "T", "", "en", None, team).unwrap();
        for text in ["Send the budget", "Send the budget"] {
            let item = items::NewItem {
                meeting_id: &m,
                kind: "action",
                text,
                ..Default::default()
            };
            items::insert(c, &item).unwrap();
        }
        m
    };
    d.finish_meeting_artifacts(&m, true, false).await;
    let mut updated = 0;
    while let Ok(e) = events.try_recv() {
        updated += usize::from(e["event"] == "items.updated");
    }
    assert_eq!(updated, 1);
    let g = d.inner.lock();
    let left = items::list(g.db.connection(), items::Scope::Meeting(&m), None).unwrap();
    assert!(left.len() == 1 && !left[0].draft);
}

#[tokio::test]
async fn finishing_a_recording_announces_the_end_of_finishing() {
    let d = daemon();
    d.handle("record.start", json!({}), None).await.unwrap();
    let mut events = d.subscribe();
    let m = d.inner.lock().meeting_id.clone().unwrap();
    d.finish_recording(&m).await;
    let finishing: Vec<_> = std::iter::from_fn(|| events.try_recv().ok())
        .filter(|e| e["event"] == "state")
        .map(|e| e["finishing"].as_bool().unwrap())
        .collect();
    assert_eq!(finishing, [true, false]);
}

#[tokio::test]
async fn restore_sets_the_series_and_last_time_looks_before_it() {
    let d = daemon();
    let s = d
        .handle("series.create", json!({"name": "W"}), None)
        .await
        .unwrap()["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let (m1, m2) = {
        let g = d.inner.lock();
        let c = g.db.connection();
        let mode = Default::default();
        let m1 = meetings::start(c, "One", "", "en", Some(&s), mode).unwrap();
        let m2 = meetings::start(c, "Two", "", "en", Some(&s), mode).unwrap();
        (m1, m2)
    };
    d.handle("session.new", json!({"series": s}), None)
        .await
        .unwrap();
    d.handle("session.new", json!({}), None).await.unwrap();
    assert_eq!(
        d.handle("state.get", json!({}), None).await.unwrap()["series"],
        Value::Null
    );
    d.handle("session.restore", json!({"id": m2}), None)
        .await
        .unwrap();
    assert_eq!(
        d.handle("state.get", json!({}), None).await.unwrap()["series"],
        s
    );
    let last = d
        .handle("last_time.get", json!({"series": s}), None)
        .await
        .unwrap();
    assert_eq!(last["meeting"], json!(m1));
    d.handle("session.restore", json!({"id": m1}), None)
        .await
        .unwrap();
    let last = d
        .handle("last_time.get", json!({"series": s}), None)
        .await
        .unwrap();
    assert_eq!(last["meeting"], Value::Null);
}

#[tokio::test]
async fn interviewer_consent_local_only_and_mcp_refusal() {
    let d = daemon();
    let call = |cmd: &'static str, args: Value| {
        let d = d.clone();
        async move { d.handle(cmd, args, None).await }
    };
    call(
        "settings.set",
        json!({"key": "meeting_mode", "value": "interviewer"}),
    )
    .await
    .unwrap();
    let c = call("candidate.create", json!({"name": "Ada"}))
        .await
        .unwrap();
    let id = c["id"].as_str().unwrap().to_owned();
    call("session.new", json!({"candidate": id})).await.unwrap();
    let err = call("record.start", json!({})).await.unwrap_err();
    assert!(
        err.starts_with("consent_required: Tell the candidate"),
        "{err}"
    );
    assert_eq!(
        call("state.get", json!({})).await.unwrap()["consent"],
        false
    );
    // A local-only interview refuses a cloud speech provider, with or without consent.
    call("candidate.local_only", json!({"id": id, "on": true}))
        .await
        .unwrap();
    call("meeting.language.set", json!({"language":"pl"}))
        .await
        .unwrap();
    let local_state = d.handle("state.get", json!({}), Some("mcp")).await.unwrap();
    assert_eq!(local_state["meeting_language"], Value::Null);
    assert_eq!(local_state["meeting_language_label"], Value::Null);
    assert_eq!(
        call("state.get", json!({})).await.unwrap()["meeting_language"],
        "pl"
    );
    call(
        "settings.set",
        json!({"key": "speech_provider", "value": "deepgram-stt"}),
    )
    .await
    .unwrap();
    let err = call("record.start", json!({"consent": true}))
        .await
        .unwrap_err();
    assert!(err.starts_with("local_only: "), "{err}");
    assert!(d.speech_config(&d.inner.lock().settings, true).is_none());
    // The chain never leaves the machine.
    let chain = d.chain(&d.inner.lock().settings.clone(), false, true);
    assert!(chain.iter().all(|c| c.id == "ollama"));
    for (key, value) in [
        ("speech_base_url", "http://127.0.0.1:8000"),
        ("speech_model", "m"),
        ("speech_provider", "openai-compatible-stt"),
    ] {
        call("settings.set", json!({"key": key, "value": value}))
            .await
            .unwrap();
    }
    call("record.start", json!({"consent": true}))
        .await
        .unwrap();
    let state = call("state.get", json!({})).await.unwrap();
    assert_eq!(
        (&state["consent"], &state["candidate"]),
        (&json!(true), &json!(id))
    );
    let err = d.handle("transcript.get", json!({}), Some("mcp")).await;
    assert!(err.unwrap_err().contains("local-only"));
    assert!(d.handle("now.get", json!({}), Some("mcp")).await.is_err());
    let items = d.handle(
        "items.list",
        json!({"meeting": state["meeting"]}),
        Some("mcp"),
    );
    assert!(items.await.unwrap_err().contains("local-only"));
    // The same read is fine for a person at the overlay.
    call("transcript.get", json!({})).await.unwrap();
    call("record.stop", json!({})).await.unwrap();
}

#[test]
fn saved_whisper_local_migrates_once_with_a_notice() {
    use crate::db::settings::{get, set};
    let db = Database::open_in_memory().unwrap();
    set(db.connection(), "speech_provider", "whisper-local").unwrap();
    set(db.connection(), "speech_model", "ggml-large-v3-turbo").unwrap();
    assert!(migrate_whisper(&db).unwrap().contains("Parakeet"));
    assert_eq!(
        Settings::load(&db).unwrap().speech_provider,
        "parakeet-local"
    );
    assert_eq!(
        get(db.connection(), "speech_model").unwrap().as_deref(),
        Some("")
    );
    assert_eq!(migrate_whisper(&db), None);
}

#[test]
fn openai_speech_record_migration_matches_host_and_model() {
    let db = Database::open_in_memory().unwrap();
    let root = std::env::temp_dir().join(format!("nm-openai-{}", uuid::Uuid::new_v4()));
    let vault = Vault::open(&root).unwrap();
    let preset = crate::ai::presets::PRESETS
        .iter()
        .find(|p| p.name == "OpenAI" && p.speech)
        .unwrap();
    let mut records = Vec::new();
    for (url, model, expected) in [
        (
            "https://api.openai.com/v1/audio/transcriptions",
            "whisper-1",
            "gpt-transcribe",
        ),
        (
            "http://127.0.0.1:8000/v1/audio/transcriptions",
            "whisper-1",
            "whisper-1",
        ),
        (
            "https://api.openai.com/v1/audio/transcriptions",
            "other-model",
            "other-model",
        ),
    ] {
        let mut record = preset.draft();
        record.base_url = url.into();
        record.model = model.into();
        record.api_key = "sample-secret".into();
        credentials::save(&vault, &record).unwrap();
        records.push((record.provider, expected));
    }
    assert_eq!(
        migrate_openai_speech(&db, &vault).as_deref(),
        Some("OpenAI speech now uses gpt-transcribe: whisper-1 shuts down on February 26, 2027.")
    );
    for (provider, expected) in records {
        let saved = credentials::load(&vault, Kind::Speech, &provider)
            .unwrap()
            .unwrap();
        assert_eq!(saved.model, expected);
    }
    assert_eq!(migrate_openai_speech(&db, &vault), None);
}

#[test]
fn openai_speech_setting_migration_matches_provider_host_and_model() {
    use crate::db::settings::{get, set};
    let root = std::env::temp_dir().join(format!("nm-openai-{}", uuid::Uuid::new_v4()));
    let vault = Vault::open(&root).unwrap();
    for (provider, url, model, expected) in [
        (
            "openai-compatible-stt",
            "https://api.openai.com/v1/audio/transcriptions",
            "whisper-1",
            "gpt-transcribe",
        ),
        (
            "openai-compatible-stt",
            "http://127.0.0.1:8000/v1/audio/transcriptions",
            "whisper-1",
            "whisper-1",
        ),
        (
            "openai-compatible-stt",
            "https://api.openai.com/v1/audio/transcriptions",
            "other-model",
            "other-model",
        ),
        (
            "deepgram-stt",
            "https://api.openai.com/v1/audio/transcriptions",
            "whisper-1",
            "whisper-1",
        ),
    ] {
        let db = Database::open_in_memory().unwrap();
        set(db.connection(), "speech_provider", provider).unwrap();
        set(db.connection(), "speech_base_url", url).unwrap();
        set(db.connection(), "speech_model", model).unwrap();
        assert_eq!(
            migrate_openai_speech(&db, &vault).is_some(),
            expected == "gpt-transcribe"
        );
        assert_eq!(
            get(db.connection(), "speech_model").unwrap().as_deref(),
            Some(expected)
        );
        assert_eq!(migrate_openai_speech(&db, &vault), None);
    }
}

#[test]
fn norwegian_engine_migration_respects_provider_and_runs_once() {
    use crate::db::settings::{get, set};
    for (provider, language, expected_provider, expected_language, notice) in [
        ("whisper-nb-local", "nb-NO", "parakeet-local", "", true),
        ("", "NO", "", "", true),
        ("parakeet-local", "nn_NO", "parakeet-local", "", true),
        ("deepgram-stt", "nb", "deepgram-stt", "nb", false),
        (
            "openai-compatible-stt",
            "nn",
            "openai-compatible-stt",
            "nn",
            false,
        ),
    ] {
        let db = Database::open_in_memory().unwrap();
        set(db.connection(), "speech_provider", provider).unwrap();
        set(db.connection(), "speech_language", language).unwrap();
        assert_eq!(migrate_norwegian_engine(&db).is_some(), notice);
        assert_eq!(
            get(db.connection(), "speech_provider").unwrap().as_deref(),
            Some(expected_provider)
        );
        assert_eq!(
            get(db.connection(), "speech_language").unwrap().as_deref(),
            Some(expected_language)
        );
        assert_eq!(migrate_norwegian_engine(&db), None);
    }
    let fresh = Database::open_in_memory().unwrap();
    assert_eq!(migrate_norwegian_engine(&fresh), None);
    assert_eq!(
        get(fresh.connection(), "norwegian_engine_notice_shown")
            .unwrap()
            .as_deref(),
        Some("1")
    );

    let combined = Database::open_in_memory().unwrap();
    set(combined.connection(), "speech_provider", "whisper-nb-local").unwrap();
    set(combined.connection(), "speech_language", "nb-NO").unwrap();
    assert_eq!(migrate_whisper(&combined), None);
    assert!(migrate_norwegian_engine(&combined).is_some());
    let migrated = Settings::load(&combined).unwrap();
    assert_eq!(migrated.speech_provider, "parakeet-local");
    assert_eq!(migrated.speech_language, "");
}

#[tokio::test]
async fn norwegian_global_setting_after_migration_is_refused() {
    let d = daemon();
    d.handle(
        "settings.set",
        json!({"key":"speech_language", "value":"nb"}),
        None,
    )
    .await
    .unwrap();
    assert!(
        d.handle("record.start", json!({}), None)
            .await
            .unwrap_err()
            .contains("language_unsupported")
    );
}

#[tokio::test]
async fn speech_language_remains_searchable_and_meeting_choice_is_not_agent_writable() {
    let d = daemon();
    let results = d
        .handle("settings.search", json!({"query":"speech_language"}), None)
        .await
        .unwrap();
    assert!(
        results
            .as_array()
            .unwrap()
            .iter()
            .any(|row| row["key"] == "speech_language")
    );
    for origin in ["agent", "mcp"] {
        assert_eq!(
            d.handle(
                "meeting.language.set",
                json!({"language":"pl"}),
                Some(origin)
            )
            .await
            .unwrap_err(),
            "not allowed for agents"
        );
    }
}

#[tokio::test]
async fn meeting_language_codes_normalise_and_unknown_ones_are_refused() {
    let d = daemon();
    let set = |language: &'static str| {
        let d = &d;
        async move {
            d.handle("meeting.language.set", json!({"language": language}), None)
                .await
        }
    };
    assert!(set("xx").await.unwrap_err().contains("Unknown language"));
    // Parakeet cannot do Norwegian, however it is written.
    for code in ["nb", "NN", "nb-NO"] {
        assert!(
            set(code)
                .await
                .unwrap_err()
                .contains("language_unsupported")
        );
    }
    d.handle(
        "settings.set",
        json!({"key":"speech_provider", "value":"deepgram-stt"}),
        None,
    )
    .await
    .unwrap();
    set("nb-NO").await.unwrap();
    assert_eq!(d.inner.lock().meeting_language.as_deref(), Some("no"));
    set("EN").await.unwrap();
    assert_eq!(d.inner.lock().meeting_language, None);
}

#[test]
fn an_unset_provider_gets_the_notice_once_without_being_written() {
    use crate::db::settings::{get, set};
    let db = Database::open_in_memory().unwrap();
    // A fresh install: no notice, marked silently, and a meeting made later stays quiet.
    assert_eq!(migrate_whisper(&db), None);
    db.connection()
        .execute("INSERT INTO meetings (id, title) VALUES ('m', 't')", [])
        .unwrap();
    assert_eq!(migrate_whisper(&db), None);
    // An existing user with no stored provider is told once, nothing is written.
    let db = Database::open_in_memory().unwrap();
    db.connection()
        .execute("INSERT INTO meetings (id, title) VALUES ('m', 't')", [])
        .unwrap();
    assert!(migrate_whisper(&db).is_some());
    assert_eq!(get(db.connection(), "speech_provider").unwrap(), None);
    assert_eq!(migrate_whisper(&db), None);
    // A deliberate choice is left alone, with no notice.
    let other = Database::open_in_memory().unwrap();
    set(other.connection(), "speech_provider", "deepgram-stt").unwrap();
    set(other.connection(), "speech_model", "ggml-small").unwrap();
    assert_eq!(migrate_whisper(&other), None);
}

#[test]
fn key_file_is_read_trimmed_and_missing_means_no_key() {
    let dir = std::env::temp_dir().join(format!("nm-cred-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("ollama"), "fake-key-123\n").unwrap();
    std::fs::write(dir.join("empty"), "\n").unwrap();
    let f = |n: &str| Some(dir.join(n).into_os_string());
    assert_eq!(
        read_key_file(f("ollama"), "Ollama").as_deref(),
        Some("fake-key-123")
    );
    assert_eq!(read_key_file(f("empty"), "Ollama"), None);
    assert_eq!(read_key_file(f("missing"), "Ollama"), None);
    assert_eq!(read_key_file(None, "Ollama"), None);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn deepgram_vault_key_wins_and_file_only_is_ready() {
    let path = std::env::temp_dir().join(format!("nm-deepgram-{}", std::process::id()));
    std::fs::write(&path, "file-key\n").unwrap();
    let mut saved = ProviderConfig::new("deepgram-stt", "vault-key", "nova-3");
    apply_deepgram_key(&mut saved, Some(path.clone().into_os_string()));
    assert_eq!(saved.api_key, "vault-key");
    let mut file_only = ProviderConfig::new("deepgram-stt", "", "nova-3");
    apply_deepgram_key(&mut file_only, Some(path.clone().into_os_string()));
    assert_eq!(file_only.api_key, "file-key");
    assert!(file_only.speech_usable());
    std::fs::remove_file(path).unwrap();
}

#[test]
fn compatible_speech_is_local_only_on_loopback() {
    let mut config = ProviderConfig::new("openai-compatible-stt", "", "parakeet");
    assert!(!config.speech_usable());
    assert!(!stays_local(&config));
    config.base_url = "http://127.0.0.1:8000".into();
    assert!(config.speech_usable());
    assert!(stays_local(&config));
    config.base_url = "https://speech.example.com".into();
    assert!(!stays_local(&config));
}

#[test]
fn ollama_url_env_must_be_loopback_to_count_as_local() {
    let apply = |url: &str| {
        let mut c = ProviderConfig::new("ollama", "", "llama3");
        apply_ollama_url(&mut c, Some(url.into()));
        c
    };
    let ok = apply("http://127.0.0.1:9999/");
    assert_eq!(ok.base_url, "http://127.0.0.1:9999/v1/chat/completions");
    assert!(stays_local(&ok));
    assert!(!stays_local(&apply("http://10.0.0.5:11434")));
    let mut none = ProviderConfig::new("ollama", "", "llama3");
    apply_ollama_url(&mut none, None);
    assert_eq!(none.base_url, "");
    // The Nix address wins over a stored one.
    none.base_url = "http://stored:1/v1/chat/completions".into();
    apply_ollama_url(&mut none, Some("http://127.0.0.1:2".into()));
    assert_eq!(none.base_url, "http://127.0.0.1:2/v1/chat/completions");
}

#[test]
fn stays_local_needs_loopback_and_no_cloud_model() {
    let cfg = |url: &str, model: &str| {
        let mut c = ProviderConfig::new("ollama", "", model);
        c.base_url = url.into();
        c
    };
    for ok in [
        "",
        "http://localhost:11434/v1",
        "http://127.0.0.1:11434/v1",
        "http://127.9.9.9/v1",
        "http://[::1]:11434/v1",
        "https://LOCALHOST/v1",
    ] {
        assert!(stays_local(&cfg(ok, "llama3")), "{ok}");
    }
    for bad in [
        "https://ollama.example.com/v1",
        "http://10.0.0.5:11434/v1",
        "http://localhost.evil.com/v1",
        "not a url",
    ] {
        assert!(!stays_local(&cfg(bad, "llama3")), "{bad}");
    }
    assert!(!stays_local(&cfg("", "gpt-oss:120b-cloud")));
    assert!(!stays_local(&cfg("", "glm-4.7:cloud")));
    assert!(!stays_local(&cfg(
        "http://127.0.0.1:11434/v1",
        "GLM-4.7:Cloud"
    )));
    let mut cloud = cfg("", "gpt-oss:120b");
    cloud.id = "ollama-cloud".into();
    assert!(!stays_local(&cloud));
}

#[test]
fn generated_questions_that_judge_are_dropped() {
    assert!(judges("Would you hire yourself?", None));
    assert!(judges("Describe the migration.", Some("culture fit")));
    assert!(!judges("Describe the migration.", Some("rust")));
}

/// A candidate with one document and one old generated question, and a model that answers `reply`.
async fn question_bank(reply: Value) -> (Arc<Daemon>, String) {
    let d = daemon();
    let candidate = {
        let g = d.inner.lock();
        let c = g.db.connection();
        let candidate = candidates::create(c, "Workshop Guest").unwrap().id;
        candidates::add_document(
            c,
            &candidate,
            "cv",
            "cv.txt",
            "Led the kiln rebuild project last year.",
            None,
            "text/plain",
        )
        .unwrap();
        let source = "Led the kiln rebuild project";
        candidates::add_question(c, &candidate, "Old question?", source, None).unwrap();
        candidate
    };
    // The stub thread is left to itself: these tests look only at what is stored.
    reply_test_provider(
        &d,
        "interview questions",
        &reply.to_string(),
        Duration::ZERO,
    )
    .await;
    (d, candidate)
}

fn question_texts(d: &Daemon, candidate: &str) -> Vec<String> {
    let g = d.inner.lock();
    let stored = candidates::questions(g.db.connection(), candidate).unwrap();
    stored.into_iter().map(|q| q.text).collect()
}

fn generated(text: &str) -> Value {
    json!({"text": text, "source": "Led the kiln rebuild project"})
}

async fn generate_keeps_the_old_question(reply: Value) {
    let (d, candidate) = question_bank(reply).await;
    let result = d.questions_generate(&candidate).await.unwrap();
    assert_eq!(result["questions"], json!([]));
    assert_eq!(question_texts(&d, &candidate), ["Old question?"]);
}

#[tokio::test]
async fn a_reply_with_empty_text_keeps_the_old_questions() {
    generate_keeps_the_old_question(json!([generated(" ")])).await;
}

#[tokio::test]
async fn a_usable_question_after_the_first_twelve_keeps_the_old_questions() {
    let unquoted = json!({"text": "Why?", "source": "not a quote from the document"});
    let mut reply = vec![unquoted; 12];
    reply.push(generated("Which part was hardest?"));
    generate_keeps_the_old_question(json!(reply)).await;
}

#[tokio::test]
async fn a_judging_reply_keeps_the_old_questions() {
    let mut entry = generated("Which part was hardest?");
    entry["competency"] = json!("culture fit");
    generate_keeps_the_old_question(json!([entry])).await;
}

#[tokio::test]
async fn a_failed_save_keeps_exactly_the_old_questions() {
    let reply = json!([generated("First?"), generated("Second?")]);
    let (d, candidate) = question_bank(reply).await;
    d.inner
        .lock()
        .db
        .connection()
        .execute_batch(
            "CREATE TEMP TRIGGER refuse_second BEFORE INSERT ON interview_questions
             WHEN NEW.text = 'Second?' BEGIN SELECT RAISE(ABORT, 'refused'); END",
        )
        .unwrap();
    assert!(d.questions_generate(&candidate).await.is_err());
    assert_eq!(question_texts(&d, &candidate), ["Old question?"]);
}

#[tokio::test]
async fn a_usable_reply_replaces_only_the_unused_questions() {
    let (d, candidate) = question_bank(json!([generated("New question?")])).await;
    {
        let g = d.inner.lock();
        let c = g.db.connection();
        candidates::add_question(c, &candidate, "By hand?", "manual", None).unwrap();
        let source = "Led the kiln rebuild project";
        let noted = candidates::add_question(c, &candidate, "Noted?", source, None).unwrap();
        c.execute(
            "UPDATE interview_questions SET note = 'seen' WHERE id = ?1",
            [&noted.id],
        )
        .unwrap();
    }
    let result = d.questions_generate(&candidate).await.unwrap();
    assert_eq!(result["dropped"], json!(0));
    assert_eq!(
        question_texts(&d, &candidate),
        ["By hand?", "Noted?", "New question?"]
    );
}

#[test]
fn question_sources_ignore_case_whitespace_and_soft_hyphens() {
    assert_eq!(
        normalize("  Infra\u{ad}\n structure   ROCKS "),
        "infrastructure rocks"
    );
}

// ----- kept audio (#131) ---------------------------------------------

/// One second of interleaved stereo audio at a constant level.
fn second_of(level: f32) -> Vec<f32> {
    vec![level; crate::audio::SAMPLE_RATE as usize * 2]
}

fn kept_chunks(d: &Daemon, m: &str) -> Vec<super::super::audio_store::Chunk> {
    let store = d.audio.as_ref().unwrap();
    store
        .chunks(m)
        .map(|it| it.collect::<std::io::Result<Vec<_>>>().unwrap())
        .unwrap_or_default()
}

async fn stop_and_settle(d: &Arc<Daemon>) {
    d.handle("record.stop", json!({}), None).await.unwrap();
    settle(d).await;
}

async fn settle(d: &Arc<Daemon>) {
    // 30 s: a stop takes about 3 s unloaded, much longer under a busy CI host.
    for _ in 0..1200 {
        let settled = {
            let g = d.inner.lock();
            g.recording.is_none() && g.finishing_meeting.is_none() && g.artifacts.is_empty()
        };
        if settled {
            return;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("the recording did not settle");
}

async fn keeping(d: &Arc<Daemon>, on: bool) {
    d.handle(
        "settings.set",
        json!({"key": "keep_audio", "value": on}),
        None,
    )
    .await
    .unwrap();
}

fn put_audio(d: &Daemon, m: &str) {
    let store = d.audio.as_ref().unwrap();
    let mut writer = store.writer(m, 0.0).unwrap();
    writer.push(&second_of(0.25)).unwrap();
    writer.finish().unwrap();
    assert!(store.has(m));
}

#[tokio::test(flavor = "multi_thread")]
async fn keep_audio_writes_minute_chunks_and_the_short_last_one_after_the_drain() {
    let d = daemon();
    keeping(&d, true).await;
    d.handle("record.start", json!({}), None).await.unwrap();
    let m = d.inner.lock().meeting_id.clone().unwrap();
    let state = d.handle("state.get", json!({}), None).await.unwrap();
    assert_eq!(state["audio_kept"], true, "{state}");
    for _ in 0..61 {
        d.keep_audio(&second_of(0.25));
    }
    assert_eq!(
        kept_chunks(&d, &m).len(),
        1,
        "the first minute is written as it fills"
    );
    stop_and_settle(&d).await;
    let chunks = kept_chunks(&d, &m);
    assert_eq!(chunks.len(), 2);
    assert_eq!(chunks[0].offset, 0.0);
    assert_eq!(chunks[1].offset, 60.0);
    assert_eq!(
        chunks[1].samples.len(),
        crate::audio::SAMPLE_RATE as usize * 2
    );
    assert!((chunks[1].samples[0] - 0.25).abs() < 1e-3);
    assert!(d.audio.as_ref().unwrap().complete(&m));
    let state = d.handle("state.get", json!({}), None).await.unwrap();
    assert_eq!(state["audio_kept"], false, "{state}");
}

#[tokio::test(flavor = "multi_thread")]
async fn nothing_is_kept_with_the_setting_off_or_for_a_local_only_session() {
    let d = daemon();
    d.handle("record.start", json!({}), None).await.unwrap();
    let off = d.inner.lock().meeting_id.clone().unwrap();
    d.keep_audio(&second_of(0.25));
    stop_and_settle(&d).await;
    assert!(!d.audio.as_ref().unwrap().has(&off));

    // A local-only session (recording one needs a loopback engine, so open the writer as
    // record.start does).
    keeping(&d, true).await;
    let local = short_meeting(&d).await;
    d.local_only.store(true, Ordering::Relaxed);
    {
        let mut g = d.inner.lock();
        d.open_audio_writer(&mut g, &local);
        assert!(g.audio_writer.is_none());
    }
    assert!(!d.audio.as_ref().unwrap().has(&local));
}

#[tokio::test(flavor = "multi_thread")]
async fn local_only_or_keeping_off_mid_recording_deletes_at_once_and_a_restart_keeps_nothing() {
    let d = daemon();
    // Local-only turning on: the session switches to a local-only candidate.
    keeping(&d, true).await;
    d.handle("record.start", json!({}), None).await.unwrap();
    let m = d.inner.lock().meeting_id.clone().unwrap();
    for _ in 0..61 {
        d.keep_audio(&second_of(0.25));
    }
    assert!(d.audio.as_ref().unwrap().has(&m));
    let candidate = {
        let g = d.inner.lock();
        let c = candidates::create(g.db.connection(), "Candidate A").unwrap();
        candidates::set_local_only(g.db.connection(), &c.id, true).unwrap();
        c.id
    };
    {
        let mut g = d.inner.lock();
        d.set_candidate(&mut g, Some(candidate));
        // No further frame: the transition itself revoked and deleted.
        assert!(g.audio_writer.is_none());
    }
    assert!(!d.audio.as_ref().unwrap().has(&m));
    stop_and_settle(&d).await;
    {
        // A restart while local-only keeps nothing (opened as record.start does).
        let mut g = d.inner.lock();
        d.open_audio_writer(&mut g, &m);
        assert!(g.audio_writer.is_none(), "a resume keeps nothing");
    }
    assert!(!d.audio.as_ref().unwrap().has(&m));

    // Keeping turned off.
    let d = daemon();
    keeping(&d, true).await;
    d.handle("record.start", json!({}), None).await.unwrap();
    let m = d.inner.lock().meeting_id.clone().unwrap();
    for _ in 0..61 {
        d.keep_audio(&second_of(0.25));
    }
    let other = {
        let g = d.inner.lock();
        meetings::start(
            g.db.connection(),
            "Other",
            "",
            "en",
            None,
            Default::default(),
        )
        .unwrap()
    };
    put_audio(&d, &other);
    keeping(&d, false).await;
    assert!(d.inner.lock().audio_writer.is_none());
    assert!(!d.audio.as_ref().unwrap().has(&m));
    assert!(!d.audio.as_ref().unwrap().has(&other));
    stop_and_settle(&d).await;
    d.handle("record.start", json!({}), None).await.unwrap();
    d.keep_audio(&second_of(0.25));
    stop_and_settle(&d).await;
    assert!(!d.audio.as_ref().unwrap().has(&m));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_resume_appends_and_a_stretch_without_keeping_marks_the_audio_incomplete() {
    let d = daemon();
    keeping(&d, true).await;
    d.handle("record.start", json!({}), None).await.unwrap();
    let m = d.inner.lock().meeting_id.clone().unwrap();
    d.keep_audio(&second_of(0.25));
    stop_and_settle(&d).await;
    d.handle("record.start", json!({}), None).await.unwrap();
    assert_eq!(d.inner.lock().meeting_id.as_deref(), Some(m.as_str()));
    d.keep_audio(&second_of(0.5));
    stop_and_settle(&d).await;
    let chunks = kept_chunks(&d, &m);
    assert_eq!(chunks.len(), 2, "the resume appends");
    assert!(d.audio.as_ref().unwrap().complete(&m));

    // A meeting recorded while keeping was off has lines and no audio: once kept, its
    // audio does not cover the whole meeting. (Turning keeping off deletes all kept audio,
    // so this is how a stretch without keeping shows.)
    let d = daemon();
    d.handle("record.start", json!({}), None).await.unwrap();
    let m = d.inner.lock().meeting_id.clone().unwrap();
    {
        let g = d.inner.lock();
        meetings::add_line(g.db.connection(), &m, "mic", None, "earlier", 0.0, 1.0).unwrap();
    }
    stop_and_settle(&d).await;
    keeping(&d, true).await;
    d.handle("record.start", json!({}), None).await.unwrap();
    assert_eq!(d.inner.lock().meeting_id.as_deref(), Some(m.as_str()));
    d.keep_audio(&second_of(0.25));
    stop_and_settle(&d).await;
    assert!(d.audio.as_ref().unwrap().has(&m));
    assert!(!d.audio.as_ref().unwrap().complete(&m));
}

#[tokio::test(flavor = "multi_thread")]
async fn every_meeting_delete_path_deletes_its_audio() {
    let d = daemon();
    let has = |d: &Daemon, m: &str| d.audio.as_ref().unwrap().has(m);

    let m = short_meeting(&d).await;
    put_audio(&d, &m);
    d.handle("session.delete", json!({"id": m}), None)
        .await
        .unwrap();
    assert!(!has(&d, &m), "session.delete");

    let m = short_meeting(&d).await;
    put_audio(&d, &m);
    d.handle("session.discard", json!({"id": m}), None)
        .await
        .unwrap();
    assert!(!has(&d, &m), "session.discard");

    let m = short_meeting(&d).await;
    put_audio(&d, &m);
    let candidate = {
        let g = d.inner.lock();
        let c = candidates::create(g.db.connection(), "Candidate B").unwrap();
        candidates::link_meeting(g.db.connection(), &c.id, &m).unwrap();
        c.id
    };
    d.handle("candidates.delete", json!({"id": candidate}), None)
        .await
        .unwrap();
    assert!(!has(&d, &m), "candidates.delete");

    // The export-confirmation path.
    let root = d.db_path.parent().unwrap().join("exports");
    d.handle(
        "settings.set",
        json!({"key": "export_folder", "value": root}),
        None,
    )
    .await
    .unwrap();
    let m = short_meeting(&d).await;
    d.handle("meetings.export", json!({"meeting": m}), None)
        .await
        .unwrap();
    put_audio(&d, &m);
    let preview = d
        .handle("session.delete.preview", json!({"id": m}), None)
        .await
        .unwrap();
    let token = preview["token"].as_str().unwrap().to_owned();
    d.handle("session.delete", json!({"id": m, "token": token}), None)
        .await
        .unwrap();
    assert!(!has(&d, &m), "export-confirmed delete");
}

#[tokio::test(flavor = "multi_thread")]
async fn audio_delete_works_during_the_recording_and_is_owner_only() {
    let d = daemon();
    keeping(&d, true).await;
    d.handle("record.start", json!({}), None).await.unwrap();
    let m = d.inner.lock().meeting_id.clone().unwrap();
    for _ in 0..61 {
        d.keep_audio(&second_of(0.25));
    }
    for origin in ["agent", "mcp"] {
        let err = d
            .handle("audio.delete", json!({"meeting": m}), Some(origin))
            .await
            .unwrap_err();
        assert_eq!(err, "not allowed for agents", "{origin}");
    }
    assert!(d.audio.as_ref().unwrap().has(&m));
    d.handle("audio.delete", json!({"meeting": m}), None)
        .await
        .unwrap();
    assert!(!d.audio.as_ref().unwrap().has(&m));
    let state = d.handle("state.get", json!({}), None).await.unwrap();
    assert_eq!(state["audio_kept"], false, "{state}");
    d.keep_audio(&second_of(0.25));
    stop_and_settle(&d).await;
    assert!(
        !d.audio.as_ref().unwrap().has(&m),
        "nothing after the delete"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_sweep_runs_at_start_deleting_expired_and_forced_off_audio() {
    let d = daemon();
    keeping(&d, true).await;
    let old = short_meeting(&d).await;
    let recent = short_meeting(&d).await;
    put_audio(&d, &old);
    put_audio(&d, &recent);
    d.inner
        .lock()
        .db
        .connection()
        .execute(
            "UPDATE meetings SET ended_at='2000-01-01 00:00:00' WHERE id=?1",
            [&old],
        )
        .unwrap();
    d.spawn_audio_sweep(Duration::from_secs(3600));
    for _ in 0..200 {
        if !d.audio.as_ref().unwrap().has(&old) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(
        !d.audio.as_ref().unwrap().has(&old),
        "expired audio survived the start"
    );
    assert!(d.audio.as_ref().unwrap().has(&recent));

    // A Nix setting forcing keeping off: everything goes at start.
    let d = daemon();
    let m = short_meeting(&d).await;
    put_audio(&d, &m);
    assert!(!d.inner.lock().settings.keep_audio);
    d.spawn_audio_sweep(Duration::from_secs(3600));
    for _ in 0..200 {
        if !d.audio.as_ref().unwrap().has(&m) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(!d.audio.as_ref().unwrap().has(&m));
}

#[tokio::test(flavor = "multi_thread")]
async fn settings_refuse_an_invalid_keep_audio_and_delete_nothing() {
    let d = daemon();
    keeping(&d, true).await;
    let m = short_meeting(&d).await;
    put_audio(&d, &m);
    for value in [
        json!("on"),
        json!("True"),
        json!("1"),
        json!(1),
        json!(""),
        json!(null),
    ] {
        let got = d
            .handle(
                "settings.set",
                json!({"key": "keep_audio", "value": value}),
                None,
            )
            .await;
        assert_eq!(
            got.unwrap_err(),
            "invalid value for 'keep_audio'",
            "{value}"
        );
        assert!(d.audio.as_ref().unwrap().has(&m), "{value}");
        assert!(d.inner.lock().settings.keep_audio, "{value}");
    }
    // An emptied field arrives as 0, which would be clamped to one hour.
    let hours = json!({"key": "audio_keep_hours", "value": 0});
    assert!(d.handle("settings.set", hours, None).await.is_err());
    assert_eq!(d.inner.lock().settings.audio_keep_hours, 24);
    keeping(&d, false).await;
    assert!(!d.audio.as_ref().unwrap().has(&m));
}

#[tokio::test(flavor = "multi_thread")]
async fn settings_other_than_keep_audio_delete_no_kept_audio() {
    let d = daemon();
    let m = short_meeting(&d).await;
    put_audio(&d, &m);
    let scale = |n: u32| json!({"key": "text_scale", "value": n});
    d.handle("settings.set", scale(120), None).await.unwrap();
    assert!(d.audio.as_ref().unwrap().has(&m), "keeping is off");

    // The settings cannot be read back after the write.
    keeping(&d, true).await;
    d.inner
            .lock()
            .db
            .connection()
            .execute_batch(
                "CREATE TRIGGER broken AFTER UPDATE ON app_settings WHEN new.key='text_scale'
                 BEGIN INSERT OR REPLACE INTO app_settings(key,value) VALUES('chat_model', x'00'); END",
            )
            .unwrap();
    assert!(d.handle("settings.set", scale(130), None).await.is_err());
    assert!(d.audio.as_ref().unwrap().has(&m), "read-back failed");
    assert!(d.inner.lock().settings.keep_audio);
}

#[tokio::test(flavor = "multi_thread")]
async fn sweep_deletes_all_audio_only_on_a_certain_off() {
    let d = daemon();
    let m = short_meeting(&d).await;
    put_audio(&d, &m);
    let sql = |sql: &str| {
        d.inner.lock().db.connection().execute_batch(sql).unwrap();
    };
    // The cached settings are the defaults: keeping is off.
    for stored in ["on", "true"] {
        sql(&format!(
            "INSERT OR REPLACE INTO app_settings(key,value) VALUES('keep_audio','{stored}')"
        ));
        d.sweep_audio();
        assert!(d.audio.as_ref().unwrap().has(&m), "{stored}");
    }
    sql("ALTER TABLE app_settings RENAME TO hidden");
    d.sweep_audio();
    assert!(d.audio.as_ref().unwrap().has(&m), "unreadable settings");
    sql("ALTER TABLE hidden RENAME TO app_settings");
    sql("UPDATE app_settings SET value='false' WHERE key='keep_audio'");
    d.sweep_audio();
    assert!(!d.audio.as_ref().unwrap().has(&m));
}

/// #212: the hourly clean-up deleted audio while it was being transcribed again.
#[tokio::test(flavor = "multi_thread")]
async fn sweep_leaves_expired_audio_until_it_is_transcribed_again() {
    let d = daemon();
    let (m, _) = retake_meeting(&d).await;
    d.inner
        .lock()
        .db
        .connection()
        .execute_batch(
            "INSERT OR REPLACE INTO app_settings(key,value)
               VALUES('keep_audio','true'),('audio_keep_hours','1');
             UPDATE meetings SET ended_at=datetime('now','-2 days');",
        )
        .unwrap();
    let gate = Arc::new(tokio::sync::Semaphore::new(0));
    let held = Arc::clone(&gate);
    *d.recognise_hook.lock() = Some(Arc::new(move |_, _| {
        let held = Arc::clone(&held);
        Box::pin(async move {
            held.acquire().await.unwrap().forget();
            Ok("words".to_owned())
        })
    }));
    let mut events = d.subscribe();
    d.handle("meetings.retranscribe", json!({"meeting": m}), None)
        .await
        .unwrap();
    d.sweep_audio();
    assert!(d.audio.as_ref().unwrap().has(&m), "still in use");
    gate.add_permits(100);
    let (_, done, _) = retranscribed(&mut events).await;
    assert!(done.get("error").is_none(), "{done}");
    d.sweep_audio();
    assert!(!d.audio.as_ref().unwrap().has(&m), "its keep time is over");
}

/// Interleaved stereo of `seconds`, silent except each (channel, from, to, level) span.
fn stereo(seconds: f64, spans: &[(usize, f64, f64, f32)]) -> Vec<f32> {
    let rate = f64::from(crate::audio::SAMPLE_RATE);
    let frames = (seconds * rate) as usize;
    let mut out = vec![0.0_f32; frames * 2];
    for &(channel, from, to, level) in spans {
        for frame in (from * rate) as usize..((to * rate) as usize).min(frames) {
            out[frame * 2 + channel] = level;
        }
    }
    out
}

/// A finished meeting with an edited line and a bookmark late in it, and kept audio from
/// two recording sessions: me at 1–3 s and them at 2–4 s (overlapping), them at 70–72 s.
async fn retake_meeting(d: &Arc<Daemon>) -> (String, String) {
    let m = short_meeting(d).await;
    let (edited, late) = {
        let g = d.inner.lock();
        let c = g.db.connection();
        let edited = meetings::add_line(c, &m, "me", None, "old words", 1.0, 2.0).unwrap();
        meetings::edit_line(c, &edited, "old words, fixed").unwrap();
        let late = meetings::add_line(c, &m, "them", None, "old late", 71.0, 72.0).unwrap();
        meetings::set_bookmark(c, &late, true).unwrap();
        (edited, late)
    };
    let store = d.audio.as_ref().unwrap();
    let mut first = store.writer(&m, 0.0).unwrap();
    first
        .push(&stereo(6.0, &[(0, 1.0, 3.0, 0.3), (1, 2.0, 4.0, 0.5)]))
        .unwrap();
    first.finish().unwrap();
    let mut second = store.writer(&m, 65.0).unwrap();
    second.push(&stereo(10.0, &[(1, 5.0, 7.0, 0.5)])).unwrap();
    second.finish().unwrap();
    let _ = edited;
    (m, late)
}

/// The fake engine: the microphone's level says "hello from me", the call's "remote voice".
fn fake_engine(d: &Daemon) {
    *d.recognise_hook.lock() = Some(Arc::new(|samples: Vec<f32>, _| {
        Box::pin(async move {
            let peak = samples.iter().fold(0.0_f32, |m, s| m.max(s.abs()));
            Ok(if peak < 0.4 {
                "hello from me"
            } else {
                "remote voice"
            }
            .to_owned())
        })
    }));
}

/// The progress events and the final `retranscribe.done`.
async fn retranscribed(events: &mut broadcast::Receiver<Value>) -> (Vec<Value>, Value, bool) {
    let mut progress = Vec::new();
    let mut items = false;
    tokio::time::timeout(Duration::from_secs(30), async {
        loop {
            let ev = events.recv().await.unwrap();
            match ev["event"].as_str() {
                Some("retranscribe.progress") => progress.push(ev),
                Some("items.updated") => items = true,
                Some("retranscribe.done") => return (progress, ev, items),
                _ => {}
            }
        }
    })
    .await
    .expect("no retranscribe.done within 30 s")
}

#[tokio::test(flavor = "multi_thread")]
async fn retranscribe_replaces_lines_with_real_times_moves_bookmarks_and_regenerates() {
    let d = daemon();
    let (m, _late) = retake_meeting(&d).await;
    fake_engine(&d);
    let request = image_test_provider(&d, "remote voice").await;
    let mut events = d.subscribe();
    let reply = d
        .handle("meetings.retranscribe", json!({"meeting": m}), None)
        .await
        .unwrap();
    assert_eq!(reply["total"], 2);
    let (progress, done, items) = retranscribed(&mut events).await;
    assert!(
        done.get("error").is_none() && done.get("notice").is_none(),
        "{done}"
    );
    let steps: Vec<(i64, i64)> = progress
        .iter()
        .map(|p| (p["done"].as_i64().unwrap(), p["total"].as_i64().unwrap()))
        .collect();
    assert_eq!(steps, [(1, 2), (2, 2)]);
    let lines = meetings::lines(d.inner.lock().db.connection(), &m).unwrap();
    let got: Vec<(&str, &str, i64)> = lines
        .iter()
        .map(|l| (l.who.as_str(), l.text.as_str(), l.start_time.round() as i64))
        .collect();
    assert_eq!(
        got,
        [
            ("me", "hello from me", 1),
            ("them", "remote voice", 2),
            ("them", "remote voice", 70),
        ],
        "real times and channels, overlapping speech kept"
    );
    assert!(lines.iter().all(|l| !l.edited), "edits are cleared");
    let marks = meetings::bookmarks(d.inner.lock().db.connection(), &m).unwrap();
    assert_eq!(marks.len(), 1);
    assert_eq!(
        marks[0].start_time.round() as i64,
        70,
        "moved to the nearest line"
    );
    let sent = sent_request(request).await;
    assert!(
        sent.contains("remote voice"),
        "notes come from the new lines"
    );
    assert!(items, "items were regenerated too");
    assert!(!d.inner.lock().retranscribing.contains(&m));
    let notes = d
        .handle("notes.get", json!({"meeting": m}), None)
        .await
        .unwrap();
    assert_eq!(notes["audio"]["kept"], true, "{notes}");
    assert_eq!(notes["audio"]["complete"], true);
    assert!(notes["audio"]["expires_at"].as_i64().is_some());
    d.handle("audio.delete", json!({"meeting": m}), None)
        .await
        .unwrap();
    let notes = d
        .handle("notes.get", json!({"meeting": m}), None)
        .await
        .unwrap();
    assert_eq!(notes["audio"], json!({"kept": false}));
}

/// A chat provider that answers only when told: a request with the word "zebra" waits for
/// `chat`, any other (the notes) for `notes`. It keeps every request.
struct HeldStub {
    chat: Arc<AtomicBool>,
    notes: Arc<AtomicBool>,
    requests: Arc<Mutex<Vec<String>>>,
}

impl HeldStub {
    async fn new(d: &Arc<Daemon>) -> Self {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/test", listener.local_addr().unwrap());
        let stub = Self {
            chat: Default::default(),
            notes: Default::default(),
            requests: Default::default(),
        };
        let (chat, notes, requests) =
            (stub.chat.clone(), stub.notes.clone(), stub.requests.clone());
        tokio::spawn(async move {
            use tokio::io::{AsyncReadExt, AsyncWriteExt};
            while let Ok((mut socket, _)) = listener.accept().await {
                let (chat, notes, requests) = (chat.clone(), notes.clone(), requests.clone());
                tokio::spawn(async move {
                    let (mut request, mut buf) = (Vec::new(), [0; 8192]);
                    loop {
                        let count = socket.read(&mut buf).await.unwrap_or(0);
                        if count == 0 {
                            return;
                        }
                        request.extend_from_slice(&buf[..count]);
                        let text = String::from_utf8_lossy(&request);
                        let Some((head, body)) = text.split_once("\r\n\r\n") else {
                            continue;
                        };
                        let size = head.to_lowercase().lines().find_map(|line| {
                            line.strip_prefix("content-length: ")?.parse::<usize>().ok()
                        });
                        if body.len() >= size.unwrap() {
                            break;
                        }
                    }
                    let text = String::from_utf8_lossy(&request).into_owned();
                    let question = text.contains("zebra");
                    requests.lock().push(text);
                    let gate = if question { chat } else { notes };
                    while !gate.load(Ordering::Relaxed) {
                        tokio::time::sleep(Duration::from_millis(10)).await;
                    }
                    let reply = if question {
                        "the answer"
                    } else {
                        "fresh recap"
                    };
                    let body = json!({"choices":[{"message":{"content": reply}}]}).to_string();
                    let head = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    let _ = socket.write_all((head + &body).as_bytes()).await;
                });
            }
        });
        let provider = local_custom(d, "openai", &url).await;
        d.inner.lock().settings.chat_provider = provider;
        stub
    }

    fn seen(&self, marker: &str) -> usize {
        let requests = self.requests.lock();
        requests.iter().filter(|r| r.contains(marker)).count()
    }
}

/// Wait until `done`, at most ten seconds.
async fn until(what: &str, done: impl Fn() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !done() {
        assert!(Instant::now() < deadline, "timed out: {what}");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

fn waiting_screenshot(d: &Daemon) {
    d.inner.lock().pending_capture = Some(CapturedImage {
        base64: "AA==".into(),
        mime: "image/png",
    });
}

/// What a finished "Transcribe again" must leave alone.
fn session_facts(d: &Daemon) -> Value {
    let g = d.inner.lock();
    json!({
        "open": g.resume_meeting, "series": g.series, "candidate": g.candidate,
        "consent": g.consent, "local_only": d.local_only.load(Ordering::Relaxed),
        "sources": g.sources.iter().map(|s| (&s.id, &s.text)).collect::<Vec<_>>(),
        "screenshot": g.pending_capture.is_some(), "streaming": g.chat.is_streaming(),
        "turn": g.turn, "chat": g.chat.conversation_id(),
        "transcript": g.transcript.iter().map(|e| &e.text).collect::<Vec<_>>(),
    })
}

/// Every event up to and including `retranscribe.done`.
async fn events_until_done(events: &mut broadcast::Receiver<Value>) -> Vec<Value> {
    let mut seen = Vec::new();
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let ev = events.recv().await.unwrap();
            let done = ev["event"] == "retranscribe.done";
            seen.push(ev);
            if done {
                break;
            }
        }
    })
    .await
    .expect("no retranscribe.done");
    seen
}

/// The open meeting is being transcribed again and its notes are waiting for the stub.
async fn retranscribe_held() -> (Arc<Daemon>, String, HeldStub) {
    let d = daemon();
    let (m, _) = retake_meeting(&d).await;
    d.handle("session.restore", json!({"id": m}), None)
        .await
        .unwrap();
    fake_engine(&d);
    let stub = HeldStub::new(&d).await;
    (d, m, stub)
}

/// #199: the old meeting was loaded over whatever the user had opened meanwhile.
#[tokio::test(flavor = "multi_thread")]
async fn retranscribe_leaves_a_session_the_user_moved_to_alone() {
    for to in ["meeting", "candidate", "chat"] {
        let (d, m, stub) = retranscribe_held().await;
        let other = ask_meeting(
            &d,
            "Comet sync",
            "2026-01-01 10:00:00",
            "comet notes",
            &["comet line"],
            None,
        );
        let (candidate, chat) = {
            let mut g = d.inner.lock();
            let g = &mut *g;
            let c = g.db.connection();
            let candidate = candidates::create(c, "Avery Example").unwrap().id;
            candidates::set_local_only(c, &candidate, true).unwrap();
            g.chat.reset();
            g.chat.begin(Some(&g.db), "an older question").unwrap();
            g.chat.finish();
            let chat = g.chat.conversation_id().unwrap().to_owned();
            g.chat.reset();
            (candidate, chat)
        };
        d.handle("meetings.retranscribe", json!({"meeting": m}), None)
            .await
            .unwrap();
        until("the notes request", || stub.seen("remote voice") > 0).await;
        let (cmd, args) = match to {
            "meeting" => ("session.restore", json!({"id": other})),
            "chat" => ("session.restore", json!({"id": chat})),
            _ => ("session.new", json!({"candidate": candidate})),
        };
        d.handle(cmd, args, None).await.unwrap();
        d.handle("chat.send", json!({"text": "a zebra question"}), None)
            .await
            .unwrap();
        until("the question", || stub.seen("a zebra question") > 0).await;
        {
            let mut g = d.inner.lock();
            let source = Attachment::text("extra".into(), "extra".into(), "an extra source".into());
            context::add(&mut g.sources, source).unwrap();
        }
        waiting_screenshot(&d);
        let before = session_facts(&d);
        assert_eq!(before["streaming"], true, "{to}");
        assert_eq!(before["local_only"], to == "candidate");
        let mut events = d.subscribe();
        stub.notes.store(true, Ordering::Relaxed);
        let seen = events_until_done(&mut events).await;
        assert_eq!(session_facts(&d), before, "{to}");
        for event in ["session.reset", "transcript.final"] {
            assert!(seen.iter().all(|e| e["event"] != event), "{to}: {event}");
        }
    }
}

/// #199: staying in the meeting stopped the answer and dropped the attachments.
#[tokio::test(flavor = "multi_thread")]
async fn retranscribe_shows_new_lines_and_keeps_the_answer() {
    let (d, m, stub) = retranscribe_held().await;
    d.handle("chat.send", json!({"text": "a zebra question"}), None)
        .await
        .unwrap();
    until("the question", || stub.seen("a zebra question") > 0).await;
    {
        let mut g = d.inner.lock();
        let source = Attachment::text("extra".into(), "extra".into(), "an extra source".into());
        context::add(&mut g.sources, source).unwrap();
    }
    waiting_screenshot(&d);
    let turn = d.inner.lock().turn;
    let mut events = d.subscribe();
    d.handle("meetings.retranscribe", json!({"meeting": m}), None)
        .await
        .unwrap();
    until("the notes request", || {
        let requests = stub.requests.lock();
        requests
            .iter()
            .any(|r| !r.contains("zebra") && r.contains("remote voice"))
    })
    .await;
    let restored = |d: &Daemon| {
        let g = d.inner.lock();
        let source = g.sources.iter().find(|s| s.id.starts_with("restored-"));
        source.unwrap().text.clone()
    };
    let facts = session_facts(&d);
    assert_eq!(
        facts["transcript"],
        json!(["hello from me", "remote voice", "remote voice"]),
        "shown before the notes are ready"
    );
    assert!(restored(&d).contains("remote voice") && !restored(&d).contains("old late"));
    assert!(d.inner.lock().meeting_offset >= 72.0);
    stub.notes.store(true, Ordering::Relaxed);
    let seen = events_until_done(&mut events).await;
    let names: Vec<&str> = seen.iter().filter_map(|e| e["event"].as_str()).collect();
    let at = |name| names.iter().position(|n| *n == name);
    assert!(at("transcript.replaced").unwrap() < at("transcript.final").unwrap());
    assert_eq!(
        names.iter().filter(|n| **n == "transcript.final").count(),
        3
    );
    assert_eq!(at("session.reset"), None);
    let after = session_facts(&d);
    assert_eq!(after["streaming"], true);
    assert_eq!(after["screenshot"], true);
    assert!(after["sources"].to_string().contains("an extra source"));
    assert!(restored(&d).contains("fresh recap"), "{}", restored(&d));
    stub.chat.store(true, Ordering::Relaxed);
    until("the answer", || !d.inner.lock().chat.is_streaming()).await;
    let g = d.inner.lock();
    assert_eq!((g.turn, g.chat.answer()), (turn, "the answer"));
}

/// A region picker that stays open until the test releases it.
struct HeldPicker {
    opened: Arc<AtomicUsize>,
    pick: Arc<tokio::sync::Semaphore>,
}

impl HeldPicker {
    fn new(d: &Daemon) -> Self {
        let opened = Arc::new(AtomicUsize::new(0));
        let pick = Arc::new(tokio::sync::Semaphore::new(0));
        let hook = (opened.clone(), pick.clone());
        *d.picker.lock() = Some(Arc::new(move || {
            let (opened, pick) = hook.clone();
            Box::pin(async move {
                opened.fetch_add(1, Ordering::Relaxed);
                pick.acquire().await.unwrap().forget();
                Ok(CapturedImage {
                    base64: "AA==".into(),
                    mime: "image/png",
                })
            })
        }));
        Self { opened, pick }
    }

    fn opened(&self) -> usize {
        self.opened.load(Ordering::Relaxed)
    }

    fn pick(&self) {
        self.pick.add_permits(1);
    }
}

type Reply = tokio::task::JoinHandle<Result<Value, String>>;

/// Run a command up to its first wait, as the socket does, and the rest in a task.
async fn begun(d: &Arc<Daemon>, cmd: &'static str, args: Value) -> Reply {
    let d = d.clone();
    let mut run = Box::pin(async move { d.handle(cmd, args, None).await });
    match std::future::poll_fn(|cx| std::task::Poll::Ready(run.as_mut().poll(cx))).await {
        std::task::Poll::Ready(reply) => tokio::spawn(async move { reply }),
        std::task::Poll::Pending => tokio::spawn(run),
    }
}

async fn replied(reply: Reply) -> Result<Value, String> {
    tokio::time::timeout(Duration::from_secs(10), reply)
        .await
        .expect("no reply")
        .unwrap()
}

fn screenshot_waits(d: &Daemon) -> bool {
    d.inner.lock().pending_capture.is_some()
}

/// #199: a screenshot finished after Clear or New came back into the session.
#[tokio::test(flavor = "multi_thread")]
async fn picker_result_is_dropped_after_clear_or_a_session_change() {
    for cmd in ["capture.clear", "session.new", "session.restore"] {
        let d = daemon();
        let m = short_meeting(&d).await;
        let picker = HeldPicker::new(&d);
        let shot = begun(&d, "screenshot.capture", json!({"region": true})).await;
        until("the picker", || picker.opened() == 1).await;
        d.handle(cmd, json!({"id": m}), None).await.unwrap();
        picker.pick();
        assert_eq!(
            replied(shot).await.unwrap(),
            json!({"capture": false}),
            "{cmd}"
        );
        assert!(!screenshot_waits(&d), "{cmd}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn picker_result_survives_agents_and_refused_requests_but_not_a_pause() {
    let d = daemon();
    let picker = HeldPicker::new(&d);
    let shot = begun(&d, "screenshot.capture", json!({"region": true})).await;
    until("the picker", || picker.opened() == 1).await;
    for (cmd, args, origin) in [
        ("screenshot.capture", json!({"region": true}), Some("mcp")),
        ("screenshot.capture", json!({"region": true}), Some("agent")),
        ("screenshot.capture", json!({"region": "yes"}), None),
    ] {
        assert!(d.handle(cmd, args, origin).await.is_err());
    }
    {
        let mut g = d.inner.lock();
        d.reset_session_keeping_capture(&mut g, true); // an agent's session.new
    }
    picker.pick();
    assert_eq!(replied(shot).await.unwrap(), json!({"capture": true}));
    assert!(screenshot_waits(&d));

    d.handle("record.start", json!({}), None).await.unwrap();
    d.inner.lock().pending_capture = None;
    let shot = begun(&d, "screenshot.capture", json!({"region": true})).await;
    until("the picker", || picker.opened() == 2).await;
    for on in [true, false] {
        d.handle("record.pause", json!({"on": on}), None)
            .await
            .unwrap();
    }
    picker.pick();
    assert_eq!(replied(shot).await.unwrap_err(), "Recording is paused");
    assert!(!screenshot_waits(&d));
}

#[tokio::test(flavor = "multi_thread")]
async fn picker_opens_once_and_a_second_request_shares_it() {
    let d = daemon();
    let picker = HeldPicker::new(&d);
    let first = begun(&d, "screenshot.capture", json!({"region": true})).await;
    until("the picker", || picker.opened() == 1).await;
    // Clear drops the open picker's result; asking again wants it after all.
    d.handle("capture.clear", json!({}), None).await.unwrap();
    let second = begun(&d, "screenshot.capture", json!({"region": true})).await;
    picker.pick();
    for reply in [first, second] {
        assert_eq!(replied(reply).await.unwrap(), json!({"capture": true}));
    }
    assert_eq!(picker.opened(), 1);
    assert!(screenshot_waits(&d));
}

/// Asking for a region while the whole screen is being taken must not send the whole screen.
#[tokio::test(flavor = "multi_thread")]
async fn picker_region_is_never_answered_with_the_whole_screen() {
    let d = daemon();
    let picker = HeldPicker::new(&d);
    let whole = begun(&d, "screenshot.capture", json!({"region": false})).await;
    until("the grab", || picker.opened() == 1).await;
    let region = begun(&d, "screenshot.capture", json!({"region": true})).await;
    until("the picker", || picker.opened() == 2).await;
    picker.pick(); // first in line: the whole screen
    assert_eq!(replied(whole).await.unwrap(), json!({"capture": false}));
    assert!(!screenshot_waits(&d));
    picker.pick();
    assert_eq!(replied(region).await.unwrap(), json!({"capture": true}));
    assert!(screenshot_waits(&d));
}

#[tokio::test(flavor = "multi_thread")]
async fn picker_failure_reaches_every_request_that_shared_it() {
    let d = daemon();
    let picker = HeldPicker::new(&d);
    let earlier = begun(&d, "screenshot.capture", json!({"region": true})).await;
    picker.pick();
    replied(earlier).await.unwrap();
    assert!(screenshot_waits(&d), "an earlier image waits");
    let shots = [
        begun(&d, "screenshot.capture", json!({"region": true})).await,
        begun(&d, "screenshot.capture", json!({"region": true})).await,
    ];
    until("the picker", || picker.opened() == 2).await;
    picker.pick.close(); // the hook panics on this, as a crashed picker would
    for shot in shots {
        let reply = tokio::time::timeout(Duration::from_secs(10), shot).await;
        let shared = matches!(reply.unwrap(), Ok(Ok(v)) if v["capture"] == true);
        assert!(!shared);
    }
}

/// `models.list` opens the database file: not on the connection's reader.
#[tokio::test]
async fn socket_order_model_list_opens_nothing_on_the_reader() {
    let mut d = daemon();
    let later = d.db_path.with_file_name("later.sqlite");
    Arc::get_mut(&mut d).unwrap().db_path = later.clone();
    let mut run = Box::pin(d.handle("models.list", json!({"provider": "ollama"}), None));
    let first = std::future::poll_fn(|cx| std::task::Poll::Ready(run.as_mut().poll(cx))).await;
    assert!(first.is_pending());
    assert!(!later.exists());
}

/// #199: a question sent while the region was being picked left without the screenshot.
#[tokio::test(flavor = "multi_thread")]
async fn picker_holds_questions_in_order_and_the_first_gets_the_image() {
    let d = daemon();
    let m = start_meeting(&d, json!({"new": true})).await;
    let _stub = HeldStub::new(&d).await;
    let picker = HeldPicker::new(&d);
    let mut events = d.subscribe();
    let shot = begun(&d, "screenshot.capture", json!({"region": true})).await;
    let one = begun(&d, "chat.send", json!({"text": "zebra one"})).await;
    let two = begun(&d, "chat.send", json!({"text": "zebra two"})).await;
    until("the picker", || picker.opened() == 1).await;
    assert!(!d.inner.lock().chat.is_streaming(), "waits for the picker");
    picker.pick();
    replied(shot).await.unwrap();
    let (one, two) = (replied(one).await.unwrap(), replied(two).await.unwrap());
    assert!(one["turn"].as_u64().unwrap() < two["turn"].as_u64().unwrap());
    let mut asked = Vec::new();
    while let Ok(ev) = events.try_recv() {
        if ev["event"] == "answer.started" {
            asked.push(ev["question"].as_str().unwrap().to_owned());
        }
    }
    assert_eq!(asked, ["zebra one", "zebra two"]);
    let shots = screenshots::list(d.inner.lock().db.connection(), &m).unwrap();
    let of: Vec<_> = shots.iter().map(|s| s.question.as_str()).collect();
    assert_eq!(of, ["zebra one"]);
    assert_eq!(d.inner.lock().turn, two["turn"].as_u64().unwrap());
}

#[tokio::test(flavor = "multi_thread")]
async fn picker_wait_ends_on_cancel_new_and_clear() {
    for cmd in ["chat.cancel", "session.new", "capture.clear"] {
        let d = daemon();
        let stub = HeldStub::new(&d).await;
        let picker = HeldPicker::new(&d);
        let _shot = begun(&d, "screenshot.capture", json!({"region": true})).await;
        let asked = begun(&d, "chat.send", json!({"text": "zebra one"})).await;
        until("the picker", || picker.opened() == 1).await;
        d.handle(cmd, json!({}), None).await.unwrap();
        let reply = replied(asked).await.unwrap();
        if cmd == "capture.clear" {
            assert!(reply["turn"].is_u64(), "goes out without an image: {reply}");
            until("the question", || stub.seen("zebra one") == 1).await;
            assert_eq!(stub.seen("data:image"), 0);
        } else {
            assert_eq!(reply["cancelled"], true, "{cmd}: {reply}");
            assert_eq!(stub.seen("zebra"), 0, "{cmd}");
            // The next question does not wait for the dropped one.
            if cmd == "session.new" {
                let next = begun(&d, "chat.send", json!({"text": "zebra two"})).await;
                assert!(replied(next).await.unwrap()["turn"].is_u64());
            }
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn picker_does_not_hold_an_agents_question() {
    let d = daemon();
    let stub = HeldStub::new(&d).await;
    let picker = HeldPicker::new(&d);
    let _shot = begun(&d, "screenshot.capture", json!({"region": true})).await;
    until("the picker", || picker.opened() == 1).await;
    let ask = d.handle("chat.send", json!({"text": "zebra agent"}), Some("mcp"));
    let reply = tokio::time::timeout(Duration::from_secs(10), ask).await;
    assert!(reply.unwrap().unwrap()["turn"].is_u64());
    until("the question", || stub.seen("zebra agent") == 1).await;
    assert_eq!(stub.seen("data:image"), 0);
}

/// #199: a cancelled question still added its file to the session that replaced its own.
#[tokio::test(flavor = "multi_thread")]
async fn a_cancelled_question_leaves_nothing_in_the_next_session() {
    let d = daemon();
    let _stub = HeldStub::new(&d).await;
    // Opening a pipe waits for its writer, so the import is held.
    let file = d.db_path.with_file_name("notes.txt");
    let made = std::process::Command::new("mkfifo").arg(&file).status();
    assert!(made.unwrap().success());
    let ask = json!({"text": "zebra", "attachments": [&file]});
    let asked = begun(&d, "chat.send", ask).await;
    d.handle("session.new", json!({}), None).await.unwrap();
    let asked = tokio::time::timeout(Duration::from_secs(10), asked).await;
    let next = json!({"text": "zebra next"});
    let next = tokio::time::timeout(Duration::from_secs(10), d.handle("chat.send", next, None));
    let next = next.await;
    // Let the reader thread go before any assertion can fail.
    drop(
        std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(&file),
    );
    assert_eq!(asked.expect("held").unwrap().unwrap()["cancelled"], true);
    assert!(next.expect("held").unwrap()["turn"].is_u64());
    assert!(d.inner.lock().sources.is_empty());
}

/// A question cancelled during its screenshot delay must not hold the next one.
#[tokio::test(flavor = "multi_thread")]
async fn a_cancelled_screenshot_delay_ends_at_once() {
    let d = daemon();
    let _stub = HeldStub::new(&d).await;
    *d.chat_capture.lock() = Some(Box::new(|| Err("no screen".into())));
    d.inner.lock().settings.capture_delay_seconds = 60;
    let ask = json!({"text": "zebra one", "screenshot": true});
    let asked = begun(&d, "chat.send", ask).await;
    d.handle("chat.cancel", json!({}), None).await.unwrap();
    assert_eq!(replied(asked).await.unwrap()["cancelled"], true);
    let next = begun(&d, "chat.send", json!({"text": "zebra two"})).await;
    assert!(replied(next).await.unwrap()["turn"].is_u64());
}

/// One connection to the daemon, as the shell has it.
struct Wire {
    write: tokio::net::unix::OwnedWriteHalf,
    lines: tokio::io::Lines<tokio::io::BufReader<tokio::net::unix::OwnedReadHalf>>,
}

impl Wire {
    fn new(d: &Arc<Daemon>) -> Self {
        use tokio::io::AsyncBufReadExt;
        let (ours, theirs) = tokio::net::UnixStream::pair().unwrap();
        tokio::spawn(crate::daemon::server::client(theirs, d.clone()));
        let (read, write) = ours.into_split();
        let lines = tokio::io::BufReader::new(read).lines();
        Self { write, lines }
    }

    /// Send commands in one write; each one's id is its position.
    async fn send(&mut self, commands: &[(&str, Value)]) {
        use tokio::io::AsyncWriteExt;
        let mut text = String::new();
        for (id, (cmd, args)) in commands.iter().enumerate() {
            text += &format!("{}\n", json!({"id": id, "cmd": cmd, "args": args}));
        }
        self.write.write_all(text.as_bytes()).await.unwrap();
    }

    /// The next reply and its id, or None after ten seconds.
    async fn reply(&mut self) -> Option<(u64, Value)> {
        tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                let line = self.lines.next_line().await.unwrap().unwrap();
                let value: Value = serde_json::from_str(&line).unwrap();
                if let Some(id) = value["id"].as_u64() {
                    return (id, value);
                }
            }
        })
        .await
        .ok()
    }
}

/// A team meeting that ended `days` ago, eligible for a series.
fn series_meeting(d: &Daemon, days: i64, recurrence: Option<&str>) -> String {
    let g = d.inner.lock();
    let c = g.db.connection();
    let id = meetings::start(c, "Orbit", "", "en", None, MeetingMode::TeamMeeting).unwrap();
    c.execute(
        "UPDATE meetings SET started_at=datetime('now', ?2) WHERE id=?1",
        [&id, &format!("-{days} days")],
    )
    .unwrap();
    if let Some(r) = recurrence {
        meetings::set_recurrence(c, &id, r).unwrap();
    }
    id
}

/// Hold `cmd` where it really waits, then send `then` on the same connection. True when
/// `then` is answered, and works, before `cmd` is let go.
async fn overtakes(cmd: &'static str, then: &'static str) -> bool {
    let (d, gog, args) = match cmd {
        "series.suggest" | "series.accept" => {
            let (d, gog) = gated_calendar().await;
            write_events(&d, &gog, &[]);
            let m = series_meeting(&d, 0, None);
            (d, Some(gog), json!({"meeting": m, "backfill": false}))
        }
        "gmail.draft" => {
            let (d, gog, _, turn) = drafted("Thanks all.").await;
            let script = "#!/bin/sh\nwhile [ ! -e \"$0.go\" ]; do sleep 0.02; done\n";
            std::fs::write(&gog, script).unwrap();
            (d, Some(gog), json!({"turn": turn}))
        }
        "recipes.run" => (daemon(), None, json!({"id": 1})),
        _ => (daemon(), None, json!({})),
    };
    // Accepting a series is refused while recording.
    if !matches!(cmd, "gmail.draft" | "series.accept") {
        let m = start_meeting(&d, json!({"new": true})).await;
        let g = d.inner.lock();
        meetings::add_line(g.db.connection(), &m, "them", None, "a line", 0.0, 1.0).unwrap();
    }
    let _stub = HeldStub::new(&d).await;
    let picker = HeldPicker::new(&d);
    let (go, hold) = tokio::sync::oneshot::channel();
    *d.status_hold.lock() = Some(hold);
    d.skip_chat_clis.store(true, Ordering::Relaxed);
    if matches!(cmd, "chat.catch_up" | "chat.ask_recent" | "recipes.run") {
        begun(&d, "screenshot.capture", json!({"region": true})).await;
    }
    let mut wire = Wire::new(&d);
    let then_args = match then {
        "record.pause" => json!({"on": true}),
        _ => json!({}),
    };
    wire.send(&[(cmd, args), (then, then_args)]).await;
    let first = wire.reply().await;
    let worked = match then {
        "record.stop" => !Daemon::recording_live(&d.inner.lock()),
        "record.pause" => Daemon::paused(&d.inner.lock()),
        _ => true,
    };
    picker.pick();
    let _ = go.send(());
    if let Some(gog) = gog {
        release(&gog);
    }
    matches!(first, Some((1, reply)) if reply["ok"] == true)
        && worked
        && matches!(wire.reply().await, Some((0, _)))
}

/// #199: Stop waited behind these on the same connection.
#[tokio::test(flavor = "multi_thread")]
async fn socket_order_slow_commands_do_not_hold_up_stop() {
    let cases = [
        ("series.suggest", "record.stop"),
        ("series.accept", "chat.cancel"),
        ("screenshot.capture", "record.stop"),
        ("gmail.draft", "record.stop"),
        ("providers.status", "record.stop"),
        ("chat.catch_up", "record.stop"),
        ("chat.ask_recent", "record.stop"),
        ("recipes.run", "record.stop"),
        ("screenshot.capture", "record.pause"),
        ("screenshot.capture", "chat.cancel"),
    ];
    // A task each: one case's setup must not delay reading another's reply.
    let runs = cases.map(|(cmd, then)| (cmd, then, tokio::spawn(overtakes(cmd, then))));
    let mut blocked = Vec::new();
    for (cmd, then, run) in runs {
        if !run.await.unwrap() {
            blocked.push((cmd, then));
        }
    }
    assert!(blocked.is_empty(), "{blocked:?}");
}

/// #199: Cancel could run before the question it followed, and miss it.
#[tokio::test(flavor = "multi_thread")]
async fn socket_order_cancel_never_misses_the_question_before_it() {
    let d = daemon();
    let _stub = HeldStub::new(&d).await;
    let mut wire = Wire::new(&d);
    let mut missed = 0;
    for _ in 0..200 {
        let ask = ("chat.send", json!({"text": "zebra"}));
        wire.send(&[ask, ("chat.cancel", json!({}))]).await;
        for _ in 0..2 {
            assert_eq!(wire.reply().await.unwrap().1["ok"], true);
        }
        missed += usize::from(d.inner.lock().chat.is_streaming());
    }
    assert_eq!(missed, 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn socket_order_a_question_gets_the_screenshot_requested_before_it() {
    for (cmd, args) in [
        ("chat.send", json!({"text": "zebra"})),
        ("recipes.run", json!({"id": 1})),
    ] {
        let d = daemon();
        let m = start_meeting(&d, json!({"new": true})).await;
        let stub = HeldStub::new(&d).await;
        let picker = HeldPicker::new(&d);
        let mut wire = Wire::new(&d);
        let shot = ("screenshot.capture", json!({"region": true}));
        wire.send(&[shot, (cmd, args)]).await;
        until("the picker", || picker.opened() == 1).await;
        picker.pick();
        for _ in 0..2 {
            assert_eq!(wire.reply().await.unwrap().1["ok"], true, "{cmd}");
        }
        until("the question", || stub.seen("data:image") == 1).await;
        let shots = screenshots::list(d.inner.lock().db.connection(), &m).unwrap();
        assert_eq!(shots.len(), 1, "{cmd}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn socket_order_commands_keep_what_they_read() {
    // A draft followed at once by New is still made.
    let (d, gog, _, turn) = drafted("Thanks all.").await;
    d.handle("record.stop", json!({}), None).await.unwrap();
    until("the end", || Daemon::require_idle(&d.inner.lock()).is_ok()).await;
    let mut wire = Wire::new(&d);
    let draft = ("gmail.draft", json!({"turn": turn}));
    wire.send(&[draft, ("session.new", json!({}))]).await;
    for _ in 0..2 {
        let (id, reply) = wire.reply().await.unwrap();
        assert_eq!(reply["ok"], true, "{id}: {reply}");
    }
    assert!(gog.with_extension("calls").exists());

    // A recipe edited right after it was started still asks with the old text.
    let d = daemon();
    start_meeting(&d, json!({"new": true})).await;
    let stub = HeldStub::new(&d).await;
    let recipe = json!({"name": "Moons", "prompt": "zebra old moons"});
    let saved = d.handle("recipes.save", recipe, None).await.unwrap();
    let picker = HeldPicker::new(&d);
    begun(&d, "screenshot.capture", json!({"region": true})).await;
    let edit = json!({"id": saved["id"], "name": "Moons", "prompt": "zebra new moons"});
    let mut wire = Wire::new(&d);
    let run = ("recipes.run", json!({"id": saved["id"]}));
    wire.send(&[run, ("recipes.save", edit)]).await;
    assert_eq!(wire.reply().await.unwrap().0, 1, "the edit is done first");
    picker.pick();
    assert_eq!(wire.reply().await.unwrap().1["ok"], true);
    until("the question", || stub.seen("old moons") == 1).await;
    assert_eq!(stub.seen("new moons"), 0);

    // Quick commands are answered in the order they were sent.
    let quick: Vec<_> = (0..20).map(|_| ("state.get", json!({}))).collect();
    wire.send(&quick).await;
    for id in 0..20 {
        assert_eq!(wire.reply().await.unwrap().0, id);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn socket_order_two_accepts_make_one_series() {
    let (d, gog) = gated_calendar().await;
    write_events(&d, &gog, &[]);
    let m = series_meeting(&d, 0, Some("orbit-r"));
    series_meeting(&d, 1, None); // an earlier meeting to look up
    let accept = ("series.accept", json!({"meeting": m, "backfill": true}));
    let mut wire = Wire::new(&d);
    wire.send(&[accept.clone(), accept]).await;
    release(&gog);
    let mut results = Vec::new();
    for _ in 0..2 {
        results.push(wire.reply().await.unwrap().1["ok"] == true);
    }
    results.sort();
    assert_eq!(results, [false, true]);
    let g = d.inner.lock();
    assert_eq!(items::series_list(g.db.connection()).unwrap().len(), 1);
}

/// A team meeting with a room aside, a `them` line of speaker 2 named "Ines", an old note
/// chunk holding `OLDCHUNKMARKER`, and one final item on the named line (its id).
fn seed_kept_item(d: &Arc<Daemon>, m: &str) -> String {
    let g = d.inner.lock();
    let c = g.db.connection();
    c.execute(
        "UPDATE meetings SET mode=?2 WHERE id=?1",
        rusqlite::params![m, MeetingMode::TeamMeeting.as_str()],
    )
    .unwrap();
    meetings::add_line(c, m, "room", None, "an aside", 1.0, 3.0).unwrap();
    let named = meetings::add_line(c, m, "them", Some(2), "old remote", 2.0, 4.0).unwrap();
    meetings::name_speaker(c, m, "2", "Ines").unwrap();
    let rowid: i64 = c
        .query_row(
            "SELECT rowid FROM meeting_lines WHERE id=?1",
            [&named],
            |r| r.get(0),
        )
        .unwrap();
    meetings::add_chunk(
        c,
        m,
        &meetings::NoteChunk {
            t0: 0.0,
            t1: 72.0,
            last_line: rowid + 10,
            body: "OLDCHUNKMARKER summary".into(),
            ..Default::default()
        },
    )
    .unwrap();
    crate::db::items::insert(
        c,
        &crate::db::items::NewItem {
            meeting_id: m,
            series_id: None,
            kind: "action",
            text: "Send the figures",
            owner: Some("Ines"),
            due: None,
            source_line: Some(rowid),
            origin_item: None,
            is_final: true,
        },
    )
    .unwrap()
}

/// A chat stub that answers every request with a team chunk carrying one item, and
/// returns every request once a bare connection ends it.
async fn team_chat_stub(
    d: &Arc<Daemon>,
) -> (std::net::SocketAddr, std::thread::JoinHandle<Vec<String>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let provider = local_custom(d, "lm-studio", &format!("http://{address}/test")).await;
    // Set directly: `settings.set` sweeps kept audio while keeping is off.
    d.inner.lock().settings.chat_provider = provider;
    let server = std::thread::spawn(move || {
        let content = "Notes.\n```json\n[{\"kind\":\"action\",\"text\":\"Send the figures again\",\"source_line\":1}]\n```";
        let body = json!({"choices":[{"message":{"content": content}}]}).to_string();
        let mut requests = Vec::new();
        for socket in listener.incoming() {
            let mut socket = socket.unwrap();
            if socket.peek(&mut [0]).unwrap() == 0 {
                break;
            }
            let request = reply_to_provider_request(&mut socket, 200, &body);
            requests.push(String::from_utf8(request).unwrap());
        }
        requests
    });
    (address, server)
}

fn meeting_items(d: &Daemon, m: &str) -> Vec<crate::db::items::ItemRecord> {
    crate::db::items::list(
        d.inner.lock().db.connection(),
        crate::db::items::Scope::Meeting(m),
        None,
    )
    .unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn retranscribe_keeps_items_speakers_and_drops_old_chunks() {
    let d = daemon();
    let (m, _) = retake_meeting(&d).await;
    fake_engine(&d);
    let anchored = seed_kept_item(&d, &m);
    let (address, server) = team_chat_stub(&d).await;
    let mut events = d.subscribe();
    d.handle("meetings.retranscribe", json!({"meeting": m}), None)
        .await
        .unwrap();
    let (_, done, _) = retranscribed(&mut events).await;
    drop(std::net::TcpStream::connect(address).unwrap());
    let requests = server.join().unwrap();
    assert!(
        done.get("error").is_none() && done.get("notice").is_none(),
        "{done}"
    );
    assert!(!requests.is_empty(), "the notes were regenerated");
    assert!(
        requests.iter().all(|r| !r.contains("OLDCHUNKMARKER")),
        "an old chunk reached the notes: {requests:?}"
    );
    let items = meeting_items(&d, &m);
    assert_eq!(items.len(), 1, "no second copy: {items:?}");
    assert_eq!(items[0].id, anchored);
    let g = d.inner.lock();
    let c = g.db.connection();
    let lines = meetings::lines(c, &m).unwrap();
    let remote = lines
        .iter()
        .find(|l| l.start_time.round() as i64 == 2 && l.who == "them")
        .unwrap();
    assert_eq!(items[0].line.as_deref(), Some(remote.id.as_str()));
    assert_eq!(remote.speaker, Some(2));
    let names = meetings::speaker_names(c, &m).unwrap();
    assert_eq!(meetings::label(&names, &remote.who, remote.speaker), "Ines");
    let mine = lines
        .iter()
        .find(|l| l.start_time.round() as i64 == 1)
        .unwrap();
    assert_eq!(mine.who, "room", "the room aside stays in the room");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_notes_piece_and_its_action_items_are_saved_together_or_not_at_all() {
    let d = daemon();
    let m = short_meeting(&d).await;
    let (address, server) = team_chat_stub(&d).await;
    let provider = d.inner.lock().settings.chat_provider.clone();
    let config = d.provider_config(&provider, "").unwrap();
    {
        let g = d.inner.lock();
        let c = g.db.connection();
        c.execute(
            "UPDATE meetings SET mode=?2 WHERE id=?1",
            rusqlite::params![m, MeetingMode::TeamMeeting.as_str()],
        )
        .unwrap();
        meetings::add_line(c, &m, "me", None, "send the figures", 0.0, 301.0).unwrap();
        c.execute_batch(
            "CREATE TRIGGER no_items BEFORE INSERT ON meeting_items
             BEGIN SELECT RAISE(ABORT,'full'); END",
        )
        .unwrap();
    }
    crate::ai::recap::maybe_chunk_items(&d.db_path, &m, &config, "en")
        .await
        .unwrap_err();
    let chunks = || meetings::chunks(d.inner.lock().db.connection(), &m).unwrap();
    assert!(chunks().is_empty(), "a piece without its items was stored");
    d.inner
        .lock()
        .db
        .connection()
        .execute_batch("DROP TRIGGER no_items")
        .unwrap();
    crate::ai::recap::maybe_chunk_items(&d.db_path, &m, &config, "en")
        .await
        .unwrap();
    assert_eq!(chunks().len(), 1);
    assert_eq!(meeting_items(&d, &m).len(), 1);
    drop(std::net::TcpStream::connect(address).unwrap());
    server.join().unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn retranscribe_then_a_later_regenerate_still_extracts_no_second_copy() {
    let d = daemon();
    let (m, _) = retake_meeting(&d).await;
    fake_engine(&d);
    seed_kept_item(&d, &m);
    // The notes cannot be written right after Transcribe again: no chunks are made.
    let closed = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/test", closed.local_addr().unwrap());
    drop(closed);
    let id = local_custom(&d, "openai", &url).await;
    d.inner.lock().settings.chat_provider = id;
    let mut events = d.subscribe();
    d.handle("meetings.retranscribe", json!({"meeting": m}), None)
        .await
        .unwrap();
    let (_, done, _) = retranscribed(&mut events).await;
    assert!(done.get("notice").is_some(), "{done}");
    // Later, with a working provider, the owner regenerates the notes.
    let (address, server) = team_chat_stub(&d).await;
    d.handle("notes.regenerate", json!({"meeting": m}), None)
        .await
        .unwrap();
    for _ in 0..200 {
        if d.notes_get(&m).unwrap()["status"] == "ready" {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    drop(std::net::TcpStream::connect(address).unwrap());
    let requests = server.join().unwrap();
    assert!(!requests.is_empty(), "the notes were regenerated");
    assert_eq!(d.notes_get(&m).unwrap()["status"], "ready");
    let items = meeting_items(&d, &m);
    assert_eq!(items.len(), 1, "no second copy: {items:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn retranscribe_passes_the_meetings_hotwords_only_when_the_setting_is_on() {
    let d = daemon();
    let (m, _) = retake_meeting(&d).await;
    meetings::set_attendees(
        d.inner.lock().db.connection(),
        &m,
        &["Kiran Rao".to_owned()],
    )
    .unwrap();
    for on in [true, false] {
        d.inner.lock().settings.parakeet_hotwords = on;
        let seen = Arc::new(Mutex::new(Vec::new()));
        let log = seen.clone();
        *d.recognise_hook.lock() = Some(Arc::new(move |_, phrases| {
            log.lock().push(phrases);
            Box::pin(async move { Ok("words".to_owned()) })
        }));
        let mut events = d.subscribe();
        d.handle("meetings.retranscribe", json!({"meeting": m}), None)
            .await
            .unwrap();
        retranscribed(&mut events).await;
        let seen = seen.lock();
        assert!(!seen.is_empty());
        // Attendees come first; the meeting's corrections follow them.
        assert!(
            seen.iter().all(|p| match p {
                Some(p) => on && p.first().map(String::as_str) == Some("Kiran Rao"),
                None => !on,
            }),
            "on={on}: {seen:?}"
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_failing_engine_or_no_speech_changes_nothing() {
    let d = daemon();
    let (m, late) = retake_meeting(&d).await;
    let before = line_texts(&d, &m);
    for (reply, want) in [
        (Err("engine down".to_owned()), "engine down"),
        (Ok(String::new()), "No speech found"),
    ] {
        *d.recognise_hook.lock() = Some(Arc::new(move |_, _| {
            let reply = reply.clone();
            Box::pin(async move { reply })
        }));
        let mut events = d.subscribe();
        d.handle("meetings.retranscribe", json!({"meeting": m}), None)
            .await
            .unwrap();
        let (_, done, _) = retranscribed(&mut events).await;
        assert_eq!(done["error"], want, "{done}");
        assert_eq!(line_texts(&d, &m), before);
        let marks = meetings::bookmarks(d.inner.lock().db.connection(), &m).unwrap();
        assert_eq!(marks[0].id, late);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_notes_failure_keeps_the_new_lines_and_says_so() {
    let d = daemon();
    let (m, _) = retake_meeting(&d).await;
    fake_engine(&d);
    // The notes provider cannot be reached: the notes cannot be written.
    let closed = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/test", closed.local_addr().unwrap());
    drop(closed);
    let id = local_custom(&d, "openai", &url).await;
    d.inner.lock().settings.chat_provider = id;
    let mut events = d.subscribe();
    d.handle("meetings.retranscribe", json!({"meeting": m}), None)
        .await
        .unwrap();
    let (_, done, _) = retranscribed(&mut events).await;
    assert_eq!(
        done["notice"], "Transcribed again; the notes could not be regenerated",
        "{done}"
    );
    assert_eq!(line_texts(&d, &m)[0], "hello from me");
}

#[tokio::test(flavor = "multi_thread")]
async fn while_it_runs_resume_delete_audio_delete_and_a_second_run_are_refused() {
    let d = daemon();
    let (m, line) = retake_meeting(&d).await;
    {
        let g = d.inner.lock();
        let c = g.db.connection();
        let cutoff = meetings::begin_recap(c, &m).unwrap();
        meetings::finish_recap(c, &m, Ok(("old notes", &cutoff))).unwrap();
    }
    let gate = Arc::new(tokio::sync::Semaphore::new(0));
    let held = Arc::clone(&gate);
    *d.recognise_hook.lock() = Some(Arc::new(move |_, _| {
        let held = Arc::clone(&held);
        Box::pin(async move {
            held.acquire().await.unwrap().forget();
            Ok("words".to_owned())
        })
    }));
    let mut events = d.subscribe();
    d.handle("meetings.retranscribe", json!({"meeting": m}), None)
        .await
        .unwrap();
    d.handle("session.restore", json!({"id": m}), None)
        .await
        .unwrap_or_default();
    for (cmd, args) in [
        ("meetings.retranscribe", json!({"meeting": m})),
        ("audio.delete", json!({"meeting": m})),
        ("session.delete", json!({"id": m})),
        ("notes.regenerate", json!({"meeting": m})),
    ] {
        let err = d.handle(cmd, args, None).await.unwrap_err();
        assert_eq!(err, RETRANSCRIBING, "{cmd}");
    }
    // #212: these were accepted, and lost when the new transcript and notes arrived.
    let mut got = Vec::new();
    for (cmd, args) in [
        ("transcript.edit", json!({"id": line, "text": "lost"})),
        ("notes.edit", json!({"meeting": m, "text": "lost"})),
        ("notes.restore", json!({"meeting": m, "to": "generated"})),
    ] {
        got.push((cmd, d.handle(cmd, args, None).await.err()));
    }
    let refused = || Some(RETRANSCRIBING.to_owned());
    assert_eq!(
        got,
        [
            ("transcript.edit", refused()),
            ("notes.edit", refused()),
            ("notes.restore", refused()),
        ]
    );
    let lines = meetings::lines(d.inner.lock().db.connection(), &m).unwrap();
    assert!(lines.iter().any(|l| l.id == line && l.text == "old late"));
    assert_eq!(
        d.inner.lock().resume_meeting.as_deref(),
        Some(m.as_str()),
        "the restore set up a resume"
    );
    let err = d.handle("record.start", json!({}), None).await.unwrap_err();
    assert_eq!(err, RETRANSCRIBING, "resume");
    gate.add_permits(100);
    let (_, done, _) = retranscribed(&mut events).await;
    assert!(done.get("error").is_none(), "{done}");
    d.handle("audio.delete", json!({"meeting": m}), None)
        .await
        .unwrap();
}

/// #212: once the new lines are stored, a correction is no longer lost.
#[tokio::test(flavor = "multi_thread")]
async fn a_new_line_can_be_corrected_while_only_the_notes_are_written() {
    let (d, m, stub) = retranscribe_held().await;
    let mut events = d.subscribe();
    d.handle("meetings.retranscribe", json!({"meeting": m}), None)
        .await
        .unwrap();
    until("the notes request", || stub.seen("remote voice") > 0).await;
    let stored = || meetings::lines(d.inner.lock().db.connection(), &m).unwrap();
    let line = stored()[0].id.clone();
    d.handle(
        "transcript.edit",
        json!({"id": line, "text": "corrected"}),
        None,
    )
    .await
    .unwrap();
    stub.notes.store(true, Ordering::Relaxed);
    let (_, done, _) = retranscribed(&mut events).await;
    assert!(done.get("error").is_none(), "{done}");
    assert!(
        stored()
            .iter()
            .any(|l| l.id == line && l.text == "corrected")
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn retranscribe_refusals() {
    let d = daemon();
    fake_engine(&d);
    let (m, _) = retake_meeting(&d).await;
    let refused = |d: Arc<Daemon>, m: String, origin: Option<&'static str>| async move {
        d.handle("meetings.retranscribe", json!({"meeting": m}), origin)
            .await
            .unwrap_err()
    };
    for origin in ["agent", "mcp"] {
        assert_eq!(
            refused(d.clone(), m.clone(), Some(origin)).await,
            "not allowed for agents"
        );
    }
    // No audio.
    let bare = short_meeting(&d).await;
    assert_eq!(
        refused(d.clone(), bare.clone(), None).await,
        "No audio is kept for this meeting."
    );
    // Audio that misses a stretch of the meeting.
    put_audio(&d, &bare);
    d.audio.as_ref().unwrap().mark_incomplete(&bare).unwrap();
    assert_eq!(
        refused(d.clone(), bare, None).await,
        "Audio was not kept for the whole meeting."
    );
    // An interview.
    let interview = short_meeting(&d).await;
    put_audio(&d, &interview);
    {
        let g = d.inner.lock();
        let c = candidates::create(g.db.connection(), "Candidate C").unwrap();
        candidates::link_meeting(g.db.connection(), &c.id, &interview).unwrap();
    }
    assert_eq!(
        refused(d.clone(), interview, None).await,
        "Interviews cannot be transcribed again."
    );
    // While recording.
    d.handle("record.start", json!({"new": true}), None)
        .await
        .unwrap();
    assert_eq!(
        refused(d.clone(), m.clone(), None).await,
        "Stop recording first."
    );
    stop_and_settle(&d).await;
}

/// #195: after a crash the last minute's audio is missing, and its lines were deleted.
#[tokio::test(flavor = "multi_thread")]
async fn retranscribe_refuses_lines_without_kept_audio() {
    let d = daemon();
    fake_engine(&d);
    let (m, _) = retake_meeting(&d).await; // audio at 0-6 s and from 70 s
    let texts = || -> Vec<String> {
        let g = d.inner.lock();
        let lines = meetings::lines(g.db.connection(), &m).unwrap();
        lines.into_iter().map(|l| l.text).collect()
    };
    let retranscribe = || d.handle("meetings.retranscribe", json!({"meeting": m}), None);
    let complete = || d.audio_info(&d.inner.lock(), &m)["complete"].clone();
    assert_eq!(complete(), true);
    for (at, place) in [(30.0, "in a gap"), (500.0, "after the last chunk")] {
        let line = {
            let g = d.inner.lock();
            meetings::add_line(g.db.connection(), &m, "me", None, "lost", at, at + 1.0).unwrap()
        };
        let before = texts();
        assert_eq!(complete(), false, "{place}");
        assert_eq!(
            retranscribe().await.unwrap_err(),
            "Audio was not kept for the whole meeting.",
            "{place}"
        );
        assert_eq!(texts(), before, "{place}");
        let g = d.inner.lock();
        g.db.connection()
            .execute("DELETE FROM meeting_lines WHERE id=?1", [&line])
            .unwrap();
    }
    let mut events = d.subscribe();
    retranscribe().await.unwrap();
    let (_, done, _) = retranscribed(&mut events).await;
    assert!(done.get("error").is_none(), "{done}");
}

/// #195: this deleted the audio that was left.
#[tokio::test(flavor = "multi_thread")]
async fn keep_audio_that_cannot_be_marked_incomplete_is_not_deleted() {
    let d = daemon();
    let m = short_meeting(&d).await;
    put_audio(&d, &m);
    // A folder in the mark's place: it cannot be written.
    let dir = d.audio.as_ref().unwrap().folder_for_test(&m);
    std::fs::create_dir(dir.join("manifest")).unwrap();
    d.mark_incomplete(&m);
    assert!(d.audio.as_ref().unwrap().has(&m));
    assert!(!d.audio.as_ref().unwrap().complete(&m));
}

/// #195: a language the engine cannot transcribe replaced a good transcript.
#[tokio::test(flavor = "multi_thread")]
async fn retranscribe_refuses_a_language_the_engine_does_not_support() {
    let d = daemon();
    fake_engine(&d);
    let (m, _) = retake_meeting(&d).await;
    let texts = || -> Vec<String> {
        let g = d.inner.lock();
        let lines = meetings::lines(g.db.connection(), &m).unwrap();
        lines.into_iter().map(|l| l.text).collect()
    };
    let before = texts();
    let stored_model = |model: &str| {
        let c = credentials::Credential {
            kind: Kind::Speech,
            provider: "deepgram-stt".into(),
            api_key: "k".into(),
            model: model.into(),
            base_url: String::new(),
            custom: None,
        };
        credentials::save(&d.vault, &c).unwrap();
    };
    let run = |engine: &str| {
        let args = json!({"meeting": m, "engine": engine, "language": "cy"});
        d.handle("meetings.retranscribe", args, None)
    };
    stored_model("nova-3-general");
    for engine in ["parakeet-local", "deepgram-stt"] {
        let err = run(engine).await.unwrap_err();
        assert!(err.contains("cannot transcribe cy"), "{engine}: {err}");
        // The shell turns this prefix into "Recording was not started".
        assert!(!err.contains("language_unsupported"), "{err}");
        assert!(d.inner.lock().retranscribing.is_empty(), "{engine}");
        assert_eq!(texts(), before, "{engine}");
    }
    // The stored model decides, not the default one: support for this one is unknown.
    stored_model("nova-2");
    let mut events = d.subscribe();
    run("deepgram-stt").await.unwrap();
    let (_, done, _) = retranscribed(&mut events).await;
    assert!(done.get("error").is_none(), "{done}");
}

fn reserved_recording() -> Recording {
    Recording {
        started: Instant::now(),
        since_ms: 0,
        stop: Arc::new(AtomicBool::new(false)),
        speech: None,
        local: false,
        for_call: false,
        call_class: String::new(),
        call_identity: None,
        kept: false,
        handled_since: None,
        paused_at: None,
        paused: Duration::ZERO,
        pause: crate::audio::microphone::PauseGate::new(),
        signal: false,
        pre: None,
        ended: None,
        start_waiting: false,
    }
}

#[tokio::test]
async fn record_tap_needs_a_recording_and_refuses_local_only() {
    let d = daemon();
    let tap = json!({"path": "/nonexistent-tap/x.wav", "seconds": 5});
    let err = d.handle("record.tap", tap.clone(), None).await.unwrap_err();
    assert!(err.contains("running recording"), "{err}");
    d.inner.lock().recording = Some(reserved_recording());
    d.local_only.store(true, Ordering::Relaxed);
    let err = d.handle("record.tap", tap, None).await.unwrap_err();
    assert!(err.starts_with("local_only: "), "{err}");
    // A running tap closes when the session turns local-only, and a second tap is refused.
    d.local_only.store(false, Ordering::Relaxed);
    d.inner.lock().meeting_id = Some("m".into());
    let path = std::env::temp_dir().join(format!("tap-s-{}.wav", std::process::id()));
    let _ = std::fs::remove_file(&path);
    let args = json!({"path": path, "seconds": 5});
    d.handle("record.tap", args.clone(), None).await.unwrap();
    let err = d.handle("record.tap", args, None).await.unwrap_err();
    assert!(err.contains("already running"), "{err}");
    d.local_only.store(true, Ordering::Relaxed);
    d.tap_audio(&[0.0, 0.0]);
    assert!(d.inner.lock().tap.is_none());
    assert!(hound::WavReader::open(&path).is_ok());
    std::fs::remove_file(&path).unwrap();
    d.inner.lock().recording = None;
}

#[tokio::test]
async fn session_list_meeting_rows_carry_line_count_and_duration() {
    let d = daemon();
    let meeting = {
        let g = d.inner.lock();
        let c = g.db.connection();
        let m = meetings::start(c, "Sync", "", "en", None, Default::default()).unwrap();
        meetings::add_line(c, &m, "mic", None, "one", 0.0, 1.0).unwrap();
        meetings::add_line(c, &m, "mic", None, "two", 1.0, 2.0).unwrap();
        meetings::finish(c, &m, 95).unwrap();
        m
    };
    let list = d.handle("session.list", json!({}), None).await.unwrap();
    let row = list
        .as_array()
        .unwrap()
        .iter()
        .find(|v| v["id"] == json!(meeting))
        .unwrap();
    assert_eq!(row["line_count"], json!(2));
    assert_eq!(row["duration_seconds"], json!(95));
}

#[tokio::test]
async fn local_only_follows_the_data_and_hides_from_agents() {
    let d = daemon();
    let (cand, meeting, chat) = {
        let g = d.inner.lock();
        let c = g.db.connection();
        let cand = candidates::create(c, "Ada").unwrap();
        let m = meetings::start(c, "Ada", "", "en", None, Default::default()).unwrap();
        candidates::link_meeting(c, &cand.id, &m).unwrap();
        candidates::set_local_only(c, &cand.id, true).unwrap();
        let chat = conversations::create(c, "Chat", 1).unwrap();
        c.execute(
            "INSERT INTO meeting_conversations VALUES (?1, ?2)",
            [&m, &chat],
        )
        .unwrap();
        (cand.id, m, chat)
    };
    {
        // The session flag is off, yet this meeting's data is local.
        let g = d.inner.lock();
        let c = g.db.connection();
        assert!(!d.local_only.load(Ordering::Relaxed));
        assert!(d.local_for(c, Some(&meeting)) && !d.local_for(c, None));
        assert!(!d.local_for(c, Some("other")));
    }
    // Restoring the interview's chat brings the candidate, and so the flag, back.
    d.handle("session.restore", json!({"id": chat}), None)
        .await
        .unwrap();
    let state = d.handle("state.get", json!({}), None).await.unwrap();
    assert_eq!(state["candidate"], json!(cand));
    assert!(d.local_only.load(Ordering::Relaxed));
    // Agents neither chat in it nor see it listed.
    let err = d
        .handle("chat.send", json!({"text": "hi"}), Some("mcp"))
        .await;
    assert!(err.unwrap_err().contains("local-only"));
    let ids = |list: Value| -> Vec<String> {
        list.as_array()
            .unwrap()
            .iter()
            .map(|v| v["id"].as_str().unwrap().to_owned())
            .collect()
    };
    let agent = ids(d
        .handle("session.list", json!({}), Some("mcp"))
        .await
        .unwrap());
    assert!(!agent.contains(&meeting) && !agent.contains(&chat));
    let own = ids(d.handle("session.list", json!({}), None).await.unwrap());
    assert!(own.contains(&meeting) && own.contains(&chat));
    // Deleting the meeting deletes the candidate's data and the session that held it.
    d.inner
        .lock()
        .sources
        .push(Attachment::text("s".into(), "s".into(), "cv text".into()));
    d.handle("session.delete", json!({"id": meeting}), None)
        .await
        .unwrap();
    let g = d.inner.lock();
    assert!(candidates::get(g.db.connection(), &cand).unwrap().is_none());
    assert!(g.sources.is_empty() && g.candidate.is_none());
    assert!(!d.local_only.load(Ordering::Relaxed));
}

#[tokio::test]
async fn restoring_prep_chat_brings_back_local_only_candidate() {
    let d = daemon();
    let (candidate, chat) = {
        let g = d.inner.lock();
        let c = g.db.connection();
        let candidate = candidates::create(c, "Ada").unwrap();
        candidates::set_local_only(c, &candidate.id, true).unwrap();
        let chat = conversations::create(c, "Prep", 1).unwrap();
        candidates::link_conversation(c, &candidate.id, &chat).unwrap();
        (candidate.id, chat)
    };
    d.handle("session.new", json!({}), None).await.unwrap();
    d.handle("session.restore", json!({"id": chat}), None)
        .await
        .unwrap();
    let state = d.handle("state.get", json!({}), None).await.unwrap();
    assert_eq!(state["candidate"], json!(candidate));
    assert!(d.local_only.load(Ordering::Relaxed));
    let settings = d.inner.lock().settings.clone();
    let chain = d.chain(&settings, false, d.local_now(&d.inner.lock()));
    assert_eq!(
        chain.iter().map(|c| c.id.as_str()).collect::<Vec<_>>(),
        ["ollama"]
    );
}

#[tokio::test]
async fn restoring_cross_linked_chat_prefers_local_only_candidate() {
    let d = daemon();
    let (candidate, chat, meeting) = {
        let g = d.inner.lock();
        let c = g.db.connection();
        let ordinary = candidates::create(c, "Ordinary").unwrap();
        let meeting = meetings::start(c, "Ordinary", "", "en", None, Default::default()).unwrap();
        candidates::link_meeting(c, &ordinary.id, &meeting).unwrap();
        let candidate = candidates::create(c, "Ada").unwrap();
        candidates::set_local_only(c, &candidate.id, true).unwrap();
        let chat = conversations::create(c, "Cross-linked", 1).unwrap();
        c.execute(
            "INSERT INTO meeting_conversations VALUES (?1, ?2)",
            [&meeting, &chat],
        )
        .unwrap();
        candidates::link_conversation(c, &candidate.id, &chat).unwrap();
        (candidate.id, chat, meeting)
    };
    // Restoring the chat, or the meeting that brings the same chat back, stays local-only.
    for id in [&chat, &meeting] {
        d.handle("session.new", json!({}), None).await.unwrap();
        d.handle("session.restore", json!({"id": id}), None)
            .await
            .unwrap();
        let state = d.handle("state.get", json!({}), None).await.unwrap();
        assert_eq!(state["candidate"], json!(candidate), "{id}");
        assert!(d.local_only.load(Ordering::Relaxed), "{id}");
        let settings = d.inner.lock().settings.clone();
        let chain = d.chain(&settings, false, d.local_now(&d.inner.lock()));
        assert_eq!(
            chain.iter().map(|c| c.id.as_str()).collect::<Vec<_>>(),
            ["ollama"]
        );
    }
}

#[tokio::test]
async fn mcp_cannot_open_a_session_for_a_local_only_candidate() {
    let d = daemon();
    let candidate = {
        let g = d.inner.lock();
        let c = candidates::create(g.db.connection(), "Ada").unwrap();
        candidates::set_local_only(g.db.connection(), &c.id, true).unwrap();
        c.id
    };
    let before = d.handle("state.get", json!({}), None).await.unwrap();
    assert_eq!(
        d.handle("session.new", json!({"candidate": candidate}), Some("mcp"))
            .await
            .unwrap_err(),
        "This interview is local-only"
    );
    assert_eq!(
        d.handle("state.get", json!({}), None).await.unwrap(),
        before
    );
    d.handle("session.new", json!({"candidate": candidate}), None)
        .await
        .unwrap();
}

#[tokio::test]
async fn mcp_cannot_switch_into_or_out_of_local_only_interviews() {
    let d = daemon();
    let (candidate, meeting, linked_chat, prep_chat, ordinary) = {
        let g = d.inner.lock();
        let c = g.db.connection();
        let candidate = candidates::create(c, "Ada").unwrap();
        candidates::set_local_only(c, &candidate.id, true).unwrap();
        let meeting = meetings::start(c, "Ada", "", "en", None, Default::default()).unwrap();
        candidates::link_meeting(c, &candidate.id, &meeting).unwrap();
        let linked_chat = conversations::create(c, "Interview", 1).unwrap();
        c.execute(
            "INSERT INTO meeting_conversations VALUES (?1, ?2)",
            [&meeting, &linked_chat],
        )
        .unwrap();
        let prep_chat = conversations::create(c, "Prep", 2).unwrap();
        candidates::link_conversation(c, &candidate.id, &prep_chat).unwrap();
        let ordinary = meetings::start(c, "Team", "", "en", None, Default::default()).unwrap();
        // A second local-only candidate with no interview yet, to open an idle session for.
        let candidate = candidates::create(c, "Bo").unwrap();
        candidates::set_local_only(c, &candidate.id, true).unwrap();
        (candidate.id, meeting, linked_chat, prep_chat, ordinary)
    };
    let before = d.handle("state.get", json!({}), None).await.unwrap();
    for id in [&meeting, &linked_chat, &prep_chat] {
        assert_eq!(
            d.handle("session.restore", json!({"id": id}), Some("mcp"))
                .await
                .unwrap_err(),
            "This interview is local-only"
        );
        assert_eq!(
            d.handle("state.get", json!({}), None).await.unwrap(),
            before
        );
    }
    assert_eq!(
        d.handle("notes.regenerate", json!({"meeting": meeting}), Some("mcp"))
            .await
            .unwrap_err(),
        "This interview is local-only"
    );
    assert_eq!(
        d.handle("state.get", json!({}), None).await.unwrap(),
        before
    );

    d.handle("session.new", json!({"candidate": candidate}), None)
        .await
        .unwrap();
    let before = d.handle("state.get", json!({}), None).await.unwrap();
    for (cmd, args) in [
        ("session.new", json!({})),
        ("session.restore", json!({"id": ordinary})),
        ("notes.regenerate", json!({"meeting": meeting})),
    ] {
        assert_eq!(
            d.handle(cmd, args, Some("mcp")).await.unwrap_err(),
            "This interview is local-only",
            "{cmd}"
        );
        assert_eq!(
            d.handle("state.get", json!({}), None).await.unwrap(),
            before
        );
    }
}

#[tokio::test]
async fn ordinary_sessions_work_from_mcp_and_shell_and_shell_keeps_local_only() {
    let d = daemon();
    let (ordinary, chat, local) = {
        let g = d.inner.lock();
        let c = g.db.connection();
        let ordinary = meetings::start(c, "Team", "", "en", None, Default::default()).unwrap();
        let chat = conversations::create(c, "Team chat", 1).unwrap();
        let candidate = candidates::create(c, "Ada").unwrap();
        candidates::set_local_only(c, &candidate.id, true).unwrap();
        let local = meetings::start(c, "Ada", "", "en", None, Default::default()).unwrap();
        candidates::link_meeting(c, &candidate.id, &local).unwrap();
        (ordinary, chat, local)
    };
    let mut events = d.subscribe();
    for origin in [Some("mcp"), None] {
        for id in [&ordinary, &chat] {
            d.handle("session.restore", json!({"id": id}), origin)
                .await
                .unwrap();
        }
        d.handle("session.new", json!({}), origin).await.unwrap();
        // A meeting with no lines completes regeneration without external providers.
        d.handle("notes.regenerate", json!({"meeting": ordinary}), origin)
            .await
            .unwrap();
        tokio::time::timeout(Duration::from_secs(10), async {
            while events.recv().await.unwrap()["event"] != "items.updated" {}
        })
        .await
        .unwrap();
        drop(d.notes.lock().await);
    }

    d.handle("session.restore", json!({"id": local}), None)
        .await
        .unwrap();
    assert!(d.local_now(&d.inner.lock()));
    d.handle("notes.regenerate", json!({"meeting": local}), None)
        .await
        .unwrap();
    tokio::time::timeout(Duration::from_secs(10), async {
        while events.recv().await.unwrap()["event"] != "items.updated" {}
    })
    .await
    .unwrap();
    drop(d.notes.lock().await);
    d.handle("session.new", json!({}), None).await.unwrap();

    let before = d.handle("state.get", json!({}), None).await.unwrap();
    assert_eq!(
        d.handle("session.restore", json!({"id": local}), Some("mcp"))
            .await
            .unwrap_err(),
        "This interview is local-only"
    );
    assert_eq!(
        d.handle("state.get", json!({}), None).await.unwrap(),
        before
    );
}

#[tokio::test]
async fn mcp_regenerate_reports_local_only_even_while_recording() {
    let d = daemon();
    local_interview(&d).await;
    d.handle("record.start", json!({"consent": true}), None)
        .await
        .unwrap();
    let before = d.handle("state.get", json!({}), None).await.unwrap();
    let meeting = before["meeting"].as_str().unwrap();
    assert_eq!(
        d.handle("notes.regenerate", json!({"meeting": meeting}), Some("mcp"))
            .await
            .unwrap_err(),
        "This interview is local-only"
    );
    assert_eq!(
        d.handle("state.get", json!({}), None).await.unwrap(),
        before
    );
    d.handle("record.stop", json!({}), None).await.unwrap();
}

#[tokio::test]
async fn meetings_search_finds_notes_and_speech_and_hides_interviews() {
    let d = daemon();
    let (a, b, hid) = {
        let g = d.inner.lock();
        let c = g.db.connection();
        let mk = |t: &str| meetings::start(c, t, "", "en", None, Default::default()).unwrap();
        let (a, b, hid) = (mk("Alpha"), mk("Beta"), mk("Ada"));
        let cutoff = meetings::begin_recap(c, &a).unwrap();
        meetings::finish_recap(c, &a, Ok(("ship the zebra release", &cutoff))).unwrap();
        meetings::add_line(c, &b, "me", None, "the quokka plan", 0.0, 1.0).unwrap();
        meetings::add_line(c, &hid, "me", None, "secret quokka", 0.0, 1.0).unwrap();
        let cand = candidates::create(c, "Ada").unwrap();
        candidates::link_meeting(c, &cand.id, &hid).unwrap();
        candidates::set_local_only(c, &cand.id, true).unwrap();
        conversations::create(c, "Chat", 5).unwrap();
        (a, b, hid)
    };
    let find = |q: &str, limit: Value| {
        let d = &d;
        let args = json!({"query": q, "limit": limit});
        async move { d.handle("meetings.search", args, None).await }
    };
    let hits = find("zebra", Value::Null).await.unwrap();
    assert_eq!(hits[0]["id"], json!(a));
    assert!(hits[0]["started_at"].is_string() && hits[0]["title"] == "Alpha");
    let hits = find("quokka", Value::Null).await.unwrap();
    let ids: Vec<_> = hits
        .as_array()
        .unwrap()
        .iter()
        .map(|h| h["id"].clone())
        .collect();
    assert_eq!(ids, vec![json!(b)]);
    assert!(!ids.contains(&json!(hid)));
    assert_eq!(
        find("a", json!(0)).await.unwrap().as_array().unwrap().len(),
        1
    );
    assert_eq!(find("  ", Value::Null).await.unwrap_err(), "query is empty");
    let list = d.handle("session.list", json!({}), None).await.unwrap();
    assert!(
        list.as_array()
            .unwrap()
            .iter()
            .any(|v| v["kind"] == "chat" && v["updated_at"] == 5)
    );
    assert!(
        list.as_array()
            .unwrap()
            .iter()
            .any(|v| v["id"] == json!(a) && v["started_at"].is_string())
    );
}

#[test]
fn speaker_stats_merges_runs_and_keeps_me_and_room_apart() {
    let mut names = BTreeMap::new();
    names.insert("0".into(), "Robin".into());
    let lines = vec![
        ("me".into(), None, 0.0, 2.0),
        ("me".into(), None, 2.5, 4.0),
        ("room".into(), None, 4.5, 6.0),
        ("them".into(), Some(0), 6.0, 10.0),
        ("me".into(), None, 10.5, 11.5),
        ("them".into(), None, 12.0, 14.0),
    ];
    let stats = speaker_stats(&lines, &names);
    assert_eq!(stats.len(), 4);
    assert_eq!(stats[0]["speaker_key"], "me");
    assert_eq!(stats[0]["label"], "You");
    assert_eq!(stats[0]["seconds"], 4.5);
    assert_eq!(stats[0]["turns"], 2);
    assert_eq!(stats[1]["speaker_key"], "0");
    assert_eq!(stats[1]["label"], "Robin");
    assert_eq!(stats[1]["seconds"], 4.0);
    assert_eq!(stats[1]["turns"], 1);
    assert_eq!(stats[2]["speaker_key"], "them");
    assert_eq!(stats[2]["label"], "Them");
    assert_eq!(stats[2]["seconds"], 2.0);
    assert_eq!(stats[2]["turns"], 1);
    assert_eq!(stats[3]["speaker_key"], "room");
    assert_eq!(stats[3]["label"], "Someone in the room");
    assert_eq!(stats[3]["seconds"], 1.5);
    assert_eq!(stats[3]["turns"], 1);
}

#[tokio::test]
async fn meetings_speaker_stats_reads_stored_meeting() {
    let d = daemon();
    let meeting = {
        let g = d.inner.lock();
        let c = g.db.connection();
        let m = meetings::start(c, "Weekly sync", "", "en", None, Default::default()).unwrap();
        meetings::add_line(c, &m, "me", None, "Hello team.", 0.0, 1.5).unwrap();
        meetings::add_line(c, &m, "me", None, "Ready to start.", 1.5, 3.0).unwrap();
        meetings::add_line(c, &m, "room", None, "Sounds good.", 3.5, 5.0).unwrap();
        meetings::add_line(c, &m, "them", Some(0), "First item is ready.", 5.0, 10.0).unwrap();
        meetings::name_speaker(c, &m, "0", "Alex").unwrap();
        m
    };
    let stats = d
        .handle("meetings.speaker_stats", json!({"meeting": meeting}), None)
        .await
        .unwrap();
    let rows = stats.as_array().unwrap();
    assert_eq!(rows.len(), 3);
    assert_eq!(
        rows[0],
        json!({"label": "Alex", "speaker_key": "0", "seconds": 5.0, "turns": 1})
    );
    assert_eq!(
        rows[1],
        json!({"label": "You", "speaker_key": "me", "seconds": 3.0, "turns": 1})
    );
    assert_eq!(
        rows[2],
        json!({"label": "Someone in the room", "speaker_key": "room", "seconds": 1.5, "turns": 1})
    );
}

#[tokio::test]
async fn agent_cannot_leave_interviewer_mode() {
    let d = daemon();
    let set = |mode: &'static str, origin: Option<&'static str>| {
        let d = &d;
        async move {
            let args = json!({"key": "meeting_mode", "value": mode});
            d.handle("settings.set", args, origin).await
        }
    };
    for mode in ["general", "team_meeting", "interviewer", "interviewer"] {
        set(mode, Some("mcp")).await.unwrap();
    }
    for mode in ["general", "interview", "team_meeting"] {
        let refused = set(mode, Some("mcp")).await;
        assert!(
            refused.as_ref().is_err_and(|e| e.contains("Only the user")),
            "{mode}: {refused:?}"
        );
        let now = d.inner.lock().settings.meeting_mode;
        assert_eq!(now, MeetingMode::Interviewer, "{mode}");
    }
    let pace = json!({"key": "text_scale", "value": 120});
    d.handle("settings.set", pace, Some("mcp")).await.unwrap();
    set("general", None).await.unwrap();
    set("team_meeting", Some("mcp")).await.unwrap();
}

#[tokio::test]
async fn agent_origin_is_read_only_and_keeps_interviews_local() {
    let d = daemon();
    let (meeting, other) = {
        let g = d.inner.lock();
        let c = g.db.connection();
        let cand = candidates::create(c, "Ada").unwrap();
        let m = meetings::start(c, "Ada", "", "en", None, Default::default()).unwrap();
        candidates::link_meeting(c, &cand.id, &m).unwrap();
        candidates::set_local_only(c, &cand.id, true).unwrap();
        let o = meetings::start(c, "Team", "", "en", None, Default::default()).unwrap();
        (m, o)
    };
    let agent = |cmd: &'static str, args: Value| {
        let d = &d;
        async move { d.handle(cmd, args, Some("agent")).await }
    };
    let list = agent("session.list", json!({})).await.unwrap();
    let ids: Vec<_> = list
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v["id"].clone())
        .collect();
    assert!(ids.contains(&json!(other)) && !ids.contains(&json!(meeting)));
    for cmd in ["notes.get", "transcript.get", "items.list"] {
        let err = agent(cmd, json!({"meeting": meeting})).await.unwrap_err();
        assert!(err.contains("local-only"), "{cmd}: {err}");
        assert!(agent(cmd, json!({"meeting": other})).await.is_ok(), "{cmd}");
    }
    for cmd in [
        "settings.set",
        "session.delete",
        "record.start",
        "chat.send",
    ] {
        let err = agent(cmd, json!({"id": meeting})).await.unwrap_err();
        assert_eq!(err, "not allowed for agents", "{cmd}");
    }
    // The live session is local-only: no meeting argument means the live one.
    d.local_only.store(true, Ordering::Relaxed);
    for cmd in ["now.get", "transcript.get"] {
        let err = agent(cmd, json!({})).await.unwrap_err();
        assert!(err.contains("local-only"), "{cmd}: {err}");
    }
    d.local_only.store(false, Ordering::Relaxed);
    // now.get ignores its arguments, so a meeting argument must not get past the guard.
    d.local_only.store(true, Ordering::Relaxed);
    for args in [json!({"meeting": other}), json!({"meeting": 5})] {
        let err = agent("now.get", args).await.unwrap_err();
        assert!(err.contains("local-only"), "{err}");
    }
    let st = agent("state.get", json!({})).await.unwrap();
    assert!(st["meeting"].is_null() && st["calendar_title"].is_null());
    assert!(st["candidate"].is_null() && st["consent"].is_null());
    d.local_only.store(false, Ordering::Relaxed);
    // Series replies never carry an interview, even one that is in a series.
    let series = {
        let g = d.inner.lock();
        let c = g.db.connection();
        let s = items::series_create(c, "Weekly").unwrap();
        c.execute("UPDATE meetings SET series_id = ?1", [&s])
            .unwrap();
        for (m, text) in [(&meeting, "secret item"), (&other, "team item")] {
            let item = items::NewItem {
                meeting_id: m,
                series_id: Some(&s),
                kind: "action",
                text,
                owner: None,
                due: None,
                source_line: None,
                origin_item: None,
                is_final: false,
            };
            items::insert(c, &item).unwrap();
        }
        s
    };
    let listed = agent("items.list", json!({"series": series}))
        .await
        .unwrap();
    let texts: Vec<_> = listed
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["text"].clone())
        .collect();
    assert_eq!(texts, vec![json!("team item")]);
    let last = agent("last_time.get", json!({"series": series}))
        .await
        .unwrap();
    assert!(
        last["items"]
            .as_array()
            .unwrap()
            .iter()
            .all(|i| i["meeting_id"] != json!(meeting))
    );
    assert_ne!(last["meeting"], json!(meeting));
    // With the interview open, a series still answers, and nothing of the interview does.
    let sql = |sql: &str| {
        let g = d.inner.lock();
        g.db.connection().execute_batch(sql).unwrap();
    };
    let listed = async |origin| {
        d.handle("items.list", json!({"series": series}), Some(origin))
            .await
            .map(|v| {
                let list = v.as_array().unwrap().iter();
                list.map(|i| i["text"].clone()).collect::<Vec<_>>()
            })
    };
    d.local_only.store(true, Ordering::Relaxed);
    {
        let mut g = d.inner.lock();
        g.resume_meeting = Some(meeting.clone());
        g.candidate = Some("made-up".into());
        g.consent = true;
    }
    for origin in ["agent", "mcp"] {
        let ask = async |cmd: &str, args: Value| d.handle(cmd, args, Some(origin)).await;
        assert_eq!(
            listed(origin).await,
            Ok(vec![json!("team item")]),
            "{origin}"
        );
        for (cmd, args) in [
            ("items.list", json!({"meeting": meeting})),
            ("now.get", json!({})),
            ("transcript.get", json!({})),
        ] {
            let err = ask(cmd, args).await.unwrap_err();
            assert!(err.contains("local-only"), "{origin} {cmd}: {err}");
        }
        assert_eq!(
            ask("items.list", json!({})).await,
            Err("Give a meeting or a series.".into()),
            "{origin}"
        );
    }
    // The list of local-only meetings cannot be read: no unfiltered answer.
    sql("ALTER TABLE candidate_conversations RENAME TO renamed");
    for origin in ["agent", "mcp"] {
        let ask = async |cmd: &str, args: Value| d.handle(cmd, args, Some(origin)).await;
        // The MCP server may never use `last_time.get`.
        for cmd in ["items.list", "last_time.get"] {
            let answer = ask(cmd, json!({"series": series})).await;
            assert!(answer.is_err(), "{origin} {cmd}: {answer:?}");
        }
        let state = ask("state.get", json!({})).await.unwrap();
        for key in ["meeting", "candidate", "consent", "calendar_title"] {
            assert!(state[key].is_null(), "{origin} {key}: {}", state[key]);
        }
    }
    sql("ALTER TABLE renamed RENAME TO candidate_conversations");
    // The link to the candidate is gone, but the open session is still local-only.
    sql("UPDATE candidates SET meeting_id = NULL");
    for origin in ["agent", "mcp"] {
        assert_eq!(
            listed(origin).await,
            Ok(vec![json!("team item")]),
            "{origin}"
        );
    }
    // Without an origin nothing changes.
    let own = d.handle("session.list", json!({}), None).await.unwrap();
    assert!(
        own.as_array()
            .unwrap()
            .iter()
            .any(|v| v["id"] == json!(meeting))
    );
    assert!(
        d.handle("notes.get", json!({"meeting": meeting}), None)
            .await
            .is_ok()
    );
}

#[tokio::test]
async fn a_candidate_means_consent_and_late_local_only_is_refused() {
    let d = daemon();
    let call = |cmd: &'static str, args: Value| {
        let d = d.clone();
        async move { d.handle(cmd, args, None).await }
    };
    let id = call("candidate.create", json!({"name": "Ada"}))
        .await
        .unwrap()["id"]
        .as_str()
        .unwrap()
        .to_owned();
    call("session.new", json!({"candidate": id})).await.unwrap();
    // The default mode is General: a candidate alone triggers the consent gate.
    let err = call("record.start", json!({})).await.unwrap_err();
    assert!(err.starts_with("consent_required: "), "{err}");
    call("record.start", json!({"consent": true}))
        .await
        .unwrap();
    let err = call("candidate.local_only", json!({"id": id, "on": true}))
        .await
        .unwrap_err();
    assert!(err.contains("Stop recording first"), "{err}");
    // Turning it off is still allowed.
    call("candidate.local_only", json!({"id": id, "on": false}))
        .await
        .unwrap();
}

#[tokio::test]
async fn a_failed_settings_read_refuses_the_start_and_a_second_try_asks_for_consent() {
    let d = daemon();
    d.handle(
        "settings.set",
        json!({"key": "meeting_mode", "value": "interviewer"}),
        None,
    )
    .await
    .unwrap();
    let sql = |sql: &str| d.inner.lock().db.connection().execute_batch(sql).unwrap();
    sql("ALTER TABLE app_settings RENAME TO app_settings_away");
    let err = d.handle("record.start", json!({}), None).await.unwrap_err();
    assert!(err.starts_with("Could not read the settings"), "{err}");
    {
        let g = d.inner.lock();
        assert!(g.recording.is_none());
        let meetings: i64 =
            g.db.connection()
                .query_row("SELECT count(*) FROM meetings", [], |r| r.get(0))
                .unwrap();
        assert_eq!(meetings, 0);
    }
    sql("ALTER TABLE app_settings_away RENAME TO app_settings");
    let err = d.handle("record.start", json!({}), None).await.unwrap_err();
    assert!(err.starts_with("consent_required: "), "{err}");
}

#[tokio::test]
async fn a_failed_settings_read_keeps_the_settings_in_use() {
    let d = daemon();
    d.handle(
        "settings.set",
        json!({"key": "text_scale", "value": 120}),
        None,
    )
    .await
    .unwrap();
    // One value that is not text: reading all settings fails, writing one still works.
    d.inner
        .lock()
        .db
        .connection()
        .execute_batch("INSERT INTO app_settings(key,value) VALUES('broken',x'00ff')")
        .unwrap();
    d.calendar_refresh(false).await;
    assert_eq!(d.inner.lock().settings.text_scale, 120, "calendar check");
    d.inner.lock().settings.text_scale = 120;
    d.handle(
        "prompts.set",
        json!({"mode": "general", "kind": "follow_up", "text": "x"}),
        None,
    )
    .await
    .unwrap();
    assert_eq!(d.inner.lock().settings.text_scale, 120, "saving a prompt");
}

#[tokio::test]
async fn interviewer_mode_alone_needs_consent_and_a_candidate_blocks_team_series() {
    let d = daemon();
    let call = |cmd: &'static str, args: Value| {
        let d = d.clone();
        async move { d.handle(cmd, args, None).await }
    };
    let set_mode = |mode: &'static str| {
        call(
            "settings.set",
            json!({"key": "meeting_mode", "value": mode}),
        )
    };
    // Interviewer mode without a candidate still needs consent.
    set_mode("interviewer").await.unwrap();
    let err = call("record.start", json!({})).await.unwrap_err();
    assert!(err.starts_with("consent_required: "), "{err}");
    // A team meeting with a candidate gets no series and no team extraction.
    set_mode("team_meeting").await.unwrap();
    let series = call("series.create", json!({"name": "Weekly"}))
        .await
        .unwrap()["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let cand = call("candidate.create", json!({"name": "Ada"}))
        .await
        .unwrap()["id"]
        .as_str()
        .unwrap()
        .to_owned();
    call("session.new", json!({"series": series, "candidate": cand}))
        .await
        .unwrap();
    call("record.start", json!({"consent": true}))
        .await
        .unwrap();
    let g = d.inner.lock();
    let m = g.meeting_id.clone().unwrap();
    let c = g.db.connection();
    assert_eq!(items::meeting_series(c, &m).unwrap(), None);
    assert!(!team_items(c, &m));
}

#[tokio::test]
async fn delete_waits_for_notes_and_resets_the_session() {
    let d = daemon();
    let call = |cmd: &'static str, args: Value| {
        let d = d.clone();
        async move { d.handle(cmd, args, None).await }
    };
    let id = call("candidate.create", json!({"name": "Ada"}))
        .await
        .unwrap()["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let m = ended_meeting(&d);
    call("session.new", json!({"candidate": id})).await.unwrap();
    candidates::link_meeting(d.inner.lock().db.connection(), &id, &m).unwrap();
    d.inner
        .lock()
        .sources
        .push(Attachment::text("s".into(), "s".into(), "cv text".into()));
    let job = d.register_notes(&mut d.inner.lock(), &m, NotesJobKind::Finalize);
    let err = call("candidates.delete", json!({"id": id}))
        .await
        .unwrap_err();
    assert_eq!(
        err,
        "The meeting's notes are still processing. Try again shortly."
    );
    {
        let g = d.inner.lock();
        let c = g.db.connection();
        assert!(candidates::get(c, &id).unwrap().is_some());
        assert_eq!(meetings::lines(c, &m).unwrap().len(), 1);
    }
    drop(job);
    call("candidates.delete", json!({"id": id})).await.unwrap();
    assert!(d.inner.lock().sources.is_empty());
}

/// #212: notes for any other meeting refused the delete.
#[tokio::test]
async fn a_candidate_is_deleted_while_notes_for_another_meeting_are_written() {
    let d = daemon();
    let m = ended_meeting(&d);
    let id = {
        let g = d.inner.lock();
        let c = g.db.connection();
        let id = candidates::create(c, "Avery Example").unwrap().id;
        candidates::link_meeting(c, &id, &m).unwrap();
        id
    };
    // Stands for another meeting's model call.
    let _busy = d.notes.lock().await;
    d.handle("candidates.delete", json!({"id": id}), None)
        .await
        .unwrap();
    let g = d.inner.lock();
    let c = g.db.connection();
    assert!(candidates::get(c, &id).unwrap().is_none());
    assert!(meetings::lines(c, &m).unwrap().is_empty());
}

#[tokio::test]
async fn coverage_uses_the_last_two_mic_lines_and_the_question_length() {
    let d = daemon();
    let call = |cmd: &'static str, args: Value| {
        let d = d.clone();
        async move { d.handle(cmd, args, None).await }
    };
    call(
        "settings.set",
        json!({"key": "meeting_mode", "value": "interviewer"}),
    )
    .await
    .unwrap();
    let id = call("candidate.create", json!({"name": "Ada"}))
        .await
        .unwrap()["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let (long, short) = {
        let g = d.inner.lock();
        let c = g.db.connection();
        (
            candidates::add_question(
                c,
                &id,
                "What was your part in the Rust migration",
                "x",
                None,
            )
            .unwrap()
            .id,
            candidates::add_question(c, &id, "Why Rust", "x", None)
                .unwrap()
                .id,
        )
    };
    call("session.new", json!({"candidate": id})).await.unwrap();
    call("record.start", json!({"consent": true}))
        .await
        .unwrap();
    let mic = |text: &str, start: f64| {
        LiveEvent::Transcript(TranscriptLine {
            channel: 0,
            speaker: None,
            text: text.into(),
            is_final: true,
            speech_final: true,
            start,
            end: start + 1.0,
        })
    };
    let status = |q: &str| {
        let g = d.inner.lock();
        candidates::question(g.db.connection(), q)
            .unwrap()
            .unwrap()
            .status
    };
    d.inject_live(mic("what was your part", 0.0));
    assert_eq!(status(&long), "planned");
    // The question read over two lines now matches in full.
    d.inject_live(mic("in the Rust migration", 2.0));
    assert_eq!(status(&long), "asked");
    // Under three words is never matched automatically.
    d.inject_live(mic("why Rust", 4.0));
    assert_eq!(status(&short), "planned");
    call("record.stop", json!({})).await.unwrap();
}

/// A session with a local-only candidate and a loopback speech provider; returns its id.
async fn local_interview(d: &Arc<Daemon>) -> String {
    let call = |cmd: &'static str, args: Value| {
        let d = d.clone();
        async move { d.handle(cmd, args, None).await.unwrap() }
    };
    let id = call("candidate.create", json!({"name": "Ada"})).await["id"]
        .as_str()
        .unwrap()
        .to_owned();
    call("session.new", json!({"candidate": id})).await;
    call("candidate.local_only", json!({"id": id, "on": true})).await;
    for (key, value) in [
        ("speech_base_url", "http://127.0.0.1:8000"),
        ("speech_model", "m"),
        ("speech_provider", "openai-compatible-stt"),
    ] {
        call("settings.set", json!({"key": key, "value": value})).await;
    }
    id
}

#[tokio::test]
async fn a_new_recording_keeps_the_chosen_candidate_consent_and_local_only() {
    let d = daemon();
    let id = local_interview(&d).await;
    d.handle("record.start", json!({"consent": true, "new": true}), None)
        .await
        .unwrap();
    {
        let g = d.inner.lock();
        let meeting = g.meeting_id.clone().unwrap();
        let c = g.db.connection();
        let linked = candidates::for_meeting(c, &meeting).unwrap().map(|c| c.id);
        assert_eq!(linked.as_deref(), Some(id.as_str()));
        assert!(d.local_for(c, Some(&meeting)));
        assert!(g.consent && g.candidate.as_deref() == Some(id.as_str()));
    }
    assert!(d.local_only.load(Ordering::Relaxed));
    d.handle("record.stop", json!({}), None).await.unwrap();
    for _ in 0..100 {
        let idle = {
            let g = d.inner.lock();
            g.recording.is_none() && g.finishing_meeting.is_none() && g.artifacts.is_empty()
        };
        if idle {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    // The next call after a finished interview is an ordinary meeting, not more of the interview.
    d.handle("record.start", json!({"new": true}), None)
        .await
        .unwrap();
    {
        let g = d.inner.lock();
        let meeting = g.meeting_id.clone().unwrap();
        let c = g.db.connection();
        assert!(candidates::for_meeting(c, &meeting).unwrap().is_none());
        assert!(!g.consent && g.candidate.is_none());
    }
    assert!(!d.local_only.load(Ordering::Relaxed));
    d.handle("record.stop", json!({}), None).await.unwrap();
}

#[tokio::test]
async fn mcp_may_send_only_its_own_commands() {
    let d = daemon();
    let meeting = {
        let g = d.inner.lock();
        meetings::start(
            g.db.connection(),
            "Review",
            "",
            "en",
            None,
            Default::default(),
        )
        .unwrap()
    };
    let mcp = |cmd: &'static str, args: Value| {
        let d = d.clone();
        async move { d.handle(cmd, args, Some("mcp")).await }
    };
    for (cmd, args) in [
        ("settings.set", json!({"key": "api_key", "value": "x"})),
        (
            "settings.set",
            json!({"key": "mcp_allow_record", "value": true}),
        ),
        (
            "settings.set",
            json!({"key": "capture_exclude_apps", "value": ""}),
        ),
        ("attachment.preview", json!({"path": "/etc/hostname"})),
        ("record.tap", json!({})),
        ("candidate.local_only", json!({"id": "x", "on": false})),
        ("session.delete", json!({"id": "x"})),
        ("presets.list", json!({})),
        (
            "chat.send",
            json!({"text": "hi", "attachments": ["/etc/hostname"]}),
        ),
        ("chat.send", json!({"text": "hi", "screenshot": true})),
        ("quit", json!({})),
    ] {
        let err = mcp(cmd, args.clone()).await.unwrap_err();
        assert_eq!(err, "not allowed for agents", "{cmd} {args}");
    }
    assert!(!d.inner.lock().settings.mcp_allow_record);
    for origin in ["mcp", "agent"] {
        let err = d
            .handle(
                "settings.set",
                json!({"key": "mcp_allow_write", "value": true}),
                Some(origin),
            )
            .await
            .unwrap_err();
        assert_eq!(err, "not allowed for agents", "{origin}");
        let state = d
            .handle("state.get", json!({}), Some(origin))
            .await
            .unwrap();
        assert_eq!(state["agent_writes"], false, "{origin}");
    }
    assert!(!d.inner.lock().settings.mcp_allow_write);
    d.inner.lock().settings.mcp_allow_write = true;
    let state = d
        .handle("state.get", json!({}), Some("agent"))
        .await
        .unwrap();
    assert_eq!(state["agent_writes"], true);
    d.inner.lock().settings.mcp_allow_write = false;
    for (cmd, args) in [
        ("state.get", json!({})),
        ("settings.get", json!({})),
        ("settings.set", json!({"key": "text_scale", "value": 120})),
        ("session.list", json!({})),
        ("series.list", json!({})),
        ("now.get", json!({})),
        ("transcript.get", json!({})),
        ("items.list", json!({"meeting": meeting})),
        ("session.new", json!({})),
    ] {
        let result = mcp(cmd, args.clone()).await;
        assert!(result.is_ok(), "{cmd} {args}: {result:?}");
    }
    for cmd in [
        "chat.send",
        "notes.get",
        "notes.regenerate",
        "session.restore",
    ] {
        let result = mcp(cmd, json!({})).await;
        assert_ne!(result, Err("not allowed for agents".into()), "{cmd}");
    }
}

#[tokio::test]
async fn regenerate_without_transcript_keeps_title_and_duplicate_items() {
    let d = daemon();
    let meeting = {
        let g = d.inner.lock();
        let c = g.db.connection();
        let meeting =
            meetings::start(c, "My title", "", "en", None, MeetingMode::TeamMeeting).unwrap();
        for text in ["Send the draft", "Send the draft."] {
            items::insert(
                c,
                &items::NewItem {
                    meeting_id: &meeting,
                    kind: "action",
                    text,
                    ..Default::default()
                },
            )
            .unwrap();
        }
        meeting
    };
    let before = {
        let g = d.inner.lock();
        items::list(g.db.connection(), items::Scope::Meeting(&meeting), None).unwrap()
    };
    assert!(before.iter().all(|i| i.draft));
    d.finish_meeting_artifacts(&meeting, false, true).await;
    let notes = d.notes_get(&meeting).unwrap();
    assert_eq!(notes["status"], "failed");
    assert_eq!(notes["text"], "");
    assert_eq!(notes["error"], "This meeting has no transcript to recap.");
    let g = d.inner.lock();
    // Nothing merged or rewritten: only `draft` is cleared, so the items carry over.
    let after = items::list(g.db.connection(), items::Scope::Meeting(&meeting), None).unwrap();
    assert!(after.iter().all(|i| !i.draft));
    let undrafted: Vec<_> = before
        .into_iter()
        .map(|i| items::ItemRecord { draft: false, ..i })
        .collect();
    assert_eq!(after, undrafted);
    let title: String =
        g.db.connection()
            .query_row("SELECT title FROM meetings WHERE id=?1", [&meeting], |r| {
                r.get(0)
            })
            .unwrap();
    assert_eq!(title, "My title");
}

#[tokio::test]
async fn regenerating_notes_never_exports_and_waits_for_the_recording() {
    let d = daemon();
    let meeting = {
        let g = d.inner.lock();
        meetings::start(
            g.db.connection(),
            "Review",
            "",
            "en",
            None,
            Default::default(),
        )
        .unwrap()
    };
    let root = d.db_path.parent().unwrap().join("exports");
    {
        let mut g = d.inner.lock();
        g.settings.chat_provider = "none".into();
        g.settings.export_meetings = true;
        g.settings.export_folder = root.to_string_lossy().into_owned();
    }
    let mut events = d.subscribe();
    d.handle("notes.regenerate", json!({"meeting": meeting}), None)
        .await
        .unwrap();
    tokio::time::timeout(Duration::from_secs(10), async {
        while events.recv().await.unwrap()["event"] != "items.updated" {}
    })
    .await
    .unwrap();
    // The regenerate task holds the notes lock until it returns.
    drop(d.notes.lock().await);
    assert!(
        exports::get(d.inner.lock().db.connection(), &meeting)
            .unwrap()
            .is_none()
    );
    assert!(!root.exists() || std::fs::read_dir(&root).unwrap().count() == 0);

    d.handle("record.start", json!({}), None).await.unwrap();
    let live = d.inner.lock().meeting_id.clone().unwrap();
    let err = d
        .handle("notes.regenerate", json!({"meeting": live}), None)
        .await
        .unwrap_err();
    assert_eq!(err, "That meeting is still recording.");
    d.handle("record.stop", json!({}), None).await.unwrap();
}

#[tokio::test]
async fn a_failed_start_frees_the_recording_slot() {
    let d = daemon();
    d.fail_open.store(true, Ordering::Relaxed);
    let err = d.handle("record.start", json!({}), None).await.unwrap_err();
    assert_eq!(err, "task panicked");
    assert!(d.inner.lock().recording.is_none());
    d.fail_open.store(false, Ordering::Relaxed);
    d.handle("record.start", json!({}), None).await.unwrap();
    d.handle("record.stop", json!({}), None).await.unwrap();
}

fn last_recording_state(events: &mut tokio::sync::broadcast::Receiver<Value>) -> Value {
    let mut last = Value::Null;
    while let Ok(event) = events.try_recv() {
        if event["event"] == "state" {
            last = event["recording"].clone();
        }
    }
    last
}

#[tokio::test]
async fn an_early_start_failure_announces_that_nothing_is_recording() {
    let d = daemon();
    d.fail_open.store(true, Ordering::Relaxed);
    let mut events = d.subscribe();
    d.handle("record.start", json!({}), None).await.unwrap_err();
    assert_eq!(last_recording_state(&mut events), json!(false));
}

#[tokio::test]
async fn capture_that_cannot_open_announces_that_nothing_is_recording() {
    let root = std::env::temp_dir().join(format!("nm-unit-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&root).unwrap();
    let d = Daemon::new(Options {
        db_path: root.join("t.db"),
        vault_dir: root,
        capture: true,
    })
    .unwrap();
    d.inner.lock().system = false;
    for (key, value) in [
        ("speech_base_url", "http://127.0.0.1:9"),
        ("speech_model", "m"),
        ("speech_provider", "openai-compatible-stt"),
        ("input_device", "cpal:id:nonexistent-device-id-987654"),
    ] {
        d.handle("settings.set", json!({"key": key, "value": value}), None)
            .await
            .unwrap();
    }
    let mut events = d.subscribe();
    let err = d.handle("record.start", json!({}), None).await.unwrap_err();
    assert!(err.contains("nonexistent-device-id"), "{err}");
    assert_eq!(last_recording_state(&mut events), json!(false));
}

#[tokio::test]
async fn a_failed_resume_announces_that_nothing_is_recording() {
    let d = daemon();
    d.inner.lock().resume_meeting = Some("no-such-meeting".into());
    let mut events = d.subscribe();
    let err = d.handle("record.start", json!({}), None).await.unwrap_err();
    assert!(err.starts_with("Could not resume the meeting"), "{err}");
    assert_eq!(last_recording_state(&mut events), json!(false));
}

#[tokio::test]
async fn record_tap_waits_for_the_capture_to_open() {
    let d = daemon();
    let path = std::env::temp_dir().join(format!("tap-w-{}.wav", uuid::Uuid::new_v4()));
    let args = json!({"path": path, "seconds": 5});
    // A reserved slot without a meeting: capture is still opening.
    d.inner.lock().recording = Some(reserved_recording());
    let err = d
        .handle("record.tap", args.clone(), None)
        .await
        .unwrap_err();
    assert_eq!(
        err,
        "The recording is still starting; try again in a moment"
    );
    assert!(!path.exists());
    d.inner.lock().recording = None;
    d.fail_open.store(true, Ordering::Relaxed);
    d.handle("record.start", json!({}), None).await.unwrap_err();
    d.handle("record.tap", args, None).await.unwrap_err();
    assert!(d.inner.lock().tap.is_none());
    assert!(!path.exists());
}

#[tokio::test]
async fn cancel_or_a_new_session_drops_a_send_still_preparing() {
    let d = daemon();
    for cmd in ["chat.cancel", "session.new"] {
        let epoch = d.send_epoch.load(Ordering::Relaxed);
        d.handle(cmd, json!({}), None).await.unwrap();
        // The send that started before it must not start a turn afterwards.
        let turn = d.begin_send(
            "old question".into(),
            None,
            false,
            false,
            None,
            Some(epoch),
            false,
            false,
            None,
            false,
            None,
            None,
            Vec::new(),
            false,
        );
        assert_eq!(turn, Ok(None), "{cmd}");
    }
}

#[tokio::test]
async fn ask_line_rejects_unknown_and_other_interview_before_changing_turn() {
    let d = daemon();
    let (other_line, unlinked_line, current_line, past_line) = {
        let mut g = d.inner.lock();
        let c = g.db.connection();
        let current = meetings::start(c, "Open", "", "en", None, MeetingMode::Interviewer).unwrap();
        let other = meetings::start(c, "Other", "", "en", None, MeetingMode::Interview).unwrap();
        let current_line = meetings::add_line(c, &current, "them", None, "open", 0.0, 1.0).unwrap();
        let other_line = meetings::add_line(c, &other, "them", None, "secret", 0.0, 1.0).unwrap();
        // Recorded in Interviewer mode, without a candidate.
        let unlinked =
            meetings::start(c, "Unlinked", "", "en", None, MeetingMode::Interviewer).unwrap();
        let unlinked_line =
            meetings::add_line(c, &unlinked, "them", None, "secret", 0.0, 1.0).unwrap();
        let past = meetings::start(c, "Past", "", "en", None, MeetingMode::General).unwrap();
        let past_line = meetings::add_line(c, &past, "them", None, "old", 0.0, 1.0).unwrap();
        let candidate = candidates::create(c, "Ada").unwrap();
        candidates::link_meeting(c, &candidate.id, &other).unwrap();
        g.meeting_id = Some(current);
        g.settings.meeting_mode = MeetingMode::Interviewer;
        (other_line, unlinked_line, current_line, past_line)
    };
    let before = d.now_get();
    for (line, expected) in [
        ("missing", "That line no longer exists."),
        (&other_line, "Open that interview to ask about its lines."),
        (
            &unlinked_line,
            "Open that interview to ask about its lines.",
        ),
    ] {
        assert_eq!(
            d.handle("chat.send", json!({"text":"Explain", "line":line}), None)
                .await
                .unwrap_err(),
            expected
        );
        assert_eq!(d.now_get(), before);
    }
    assert!(
        d.handle(
            "chat.send",
            json!({"text":"Explain", "line":current_line}),
            None
        )
        .await
        .is_ok()
    );
    {
        let g = d.inner.lock();
        assert_eq!(g.cite[0].0, "1");
        assert_eq!(g.cite[0].1.id, current_line);
        assert!(Daemon::guarded(&g));
    }
    d.handle("chat.cancel", json!({}), None).await.unwrap();
    d.handle(
        "chat.send",
        json!({"text":"Explain", "line":past_line}),
        None,
    )
    .await
    .unwrap();
    let g = d.inner.lock();
    assert_eq!(g.cite[0].1.id, past_line);
    assert!(Daemon::guarded(&g));
}

#[tokio::test]
async fn restore_finds_a_meeting_older_than_the_list() {
    let d = daemon();
    let first = {
        let g = d.inner.lock();
        let c = g.db.connection();
        // The first one made is the oldest: the list caps at the newest 500.
        let first = meetings::start(c, "Oldest", "", "en", None, Default::default()).unwrap();
        for i in 0..500 {
            meetings::start(c, &format!("M{i}"), "", "en", None, Default::default()).unwrap();
        }
        first
    };
    d.handle("session.restore", json!({"id": first}), None)
        .await
        .unwrap();
    assert_eq!(
        d.inner.lock().resume_meeting.as_deref(),
        Some(first.as_str())
    );
}

#[tokio::test]
async fn a_panicking_notes_chunk_frees_the_chunking_flag() {
    let d = daemon();
    d.chunk_panic.store(true, Ordering::Relaxed);
    d.spawn_chunk("m".into());
    let deadline = Instant::now() + Duration::from_secs(2);
    while d.inner.lock().rolling.contains_key("m") {
        assert!(
            Instant::now() < deadline,
            "chunking stayed true after panic"
        );
        tokio::task::yield_now().await;
    }
    d.chunk_panic.store(false, Ordering::Relaxed);
    d.spawn_chunk("m".into());
    assert!(d.inner.lock().rolling.contains_key("m"));
}

#[tokio::test]
async fn off_thread_turns_a_panic_into_an_error() {
    tokio::time::timeout(Duration::from_secs(5), async {
        let err = off_thread(1, |_| -> () { panic!("boom") })
            .await
            .unwrap_err();
        assert!(err.contains("panic"), "{err}");
        assert_eq!(off_thread(2, |v| *v * 3).await, Ok((2, 6)));
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn speakers_rename_updates_live_restore_get_prompt_and_export_and_refuses_mcp() {
    let d = daemon();
    for origin in ["mcp", "agent"] {
        let err = d
            .handle(
                "speakers.rename",
                json!({"key": "0", "name": "Ada"}),
                Some(origin),
            )
            .await
            .unwrap_err();
        // Agents may rename only with the owner's switch on (#133).
        assert_eq!(err, AGENT_WRITES_OFF, "{origin}");
    }
    d.handle("record.start", json!({}), None).await.unwrap();
    let meeting = d.inner.lock().meeting_id.clone().unwrap();
    for bad in ["", "-1", "+1", "abc", "speaker-1"] {
        assert!(
            d.handle("speakers.rename", json!({"key": bad, "name": "Ada"}), None)
                .await
                .is_err(),
            "{bad}"
        );
    }
    let mut events = d.subscribe();
    let long_name = format!("  {}  ", "A".repeat(80));
    d.handle(
        "speakers.rename",
        json!({"key": "0", "name": long_name}),
        None,
    )
    .await
    .unwrap();
    let renamed = events.recv().await.unwrap();
    assert_eq!(
        renamed,
        json!({"event": "speakers.renamed", "meeting": meeting, "key": "0", "name": "A".repeat(60)})
    );
    d.handle("speakers.rename", json!({"key": "0", "name": "Ada"}), None)
        .await
        .unwrap();
    let _ = events.recv().await.unwrap();

    // Partial and final lines use the cache and carry speaker_key.
    d.inject_live(LiveEvent::Transcript(TranscriptLine {
        channel: 1,
        speaker: Some(0),
        text: "partial words".into(),
        is_final: false,
        speech_final: false,
        start: 0.0,
        end: 0.5,
    }));
    let partial = events.recv().await.unwrap();
    assert_eq!(partial["event"], "transcript.partial");
    assert_eq!(partial["who"], "system");
    assert_eq!(partial["speaker"], "Ada");
    assert_eq!(partial["speaker_key"], "0");

    d.inject_live(LiveEvent::Transcript(TranscriptLine {
        channel: 1,
        speaker: Some(0),
        text: "final words".into(),
        is_final: true,
        speech_final: true,
        start: 0.0,
        end: 1.0,
    }));
    let fin = events.recv().await.unwrap();
    assert_eq!(fin["event"], "transcript.final");
    assert_eq!(fin["speaker"], "Ada");
    assert_eq!(fin["speaker_key"], "0");

    // Remote without speaker before and after naming "them".
    d.inject_live(LiveEvent::Transcript(TranscriptLine {
        channel: 1,
        speaker: None,
        text: "unlabelled".into(),
        is_final: false,
        speech_final: false,
        start: 1.0,
        end: 1.5,
    }));
    let partial_them = events.recv().await.unwrap();
    assert_eq!(partial_them["speaker"], "");
    assert_eq!(partial_them["speaker_key"], "them");

    d.handle(
        "speakers.rename",
        json!({"key": "them", "name": "Panel"}),
        None,
    )
    .await
    .unwrap();
    let _ = events.recv().await.unwrap();

    d.inject_live(LiveEvent::Transcript(TranscriptLine {
        channel: 1,
        speaker: None,
        text: "from panel".into(),
        is_final: true,
        speech_final: true,
        start: 1.0,
        end: 2.0,
    }));
    let fin_them = events.recv().await.unwrap();
    assert_eq!(fin_them["speaker"], "Panel");
    assert_eq!(fin_them["speaker_key"], "them");

    // Own line has empty speaker and empty speaker_key.
    d.inject_live(LiveEvent::Transcript(TranscriptLine {
        channel: 0,
        speaker: None,
        text: "my line".into(),
        is_final: true,
        speech_final: true,
        start: 2.0,
        end: 3.0,
    }));
    let fin_me = events.recv().await.unwrap();
    assert_eq!(fin_me["who"], "mic");
    assert_eq!(fin_me["speaker"], "");
    assert_eq!(fin_me["speaker_key"], "");

    // System prompt uses cached speaker names.
    let prompt = {
        let g = d.inner.lock();
        let (_, n, t) = d.cite_window(&g, None);
        d.system_prompt(&g, false, false, &n, &t, false, false)
    };
    assert!(prompt.contains("Ada: final words\n"), "{prompt}");
    assert!(prompt.contains("Panel: from panel\n"), "{prompt}");
    assert!(prompt.contains("You: my line\n"), "{prompt}");

    // Add a room line and another meeting to test transcript.get per-meeting names.
    let other = {
        let g = d.inner.lock();
        let c = g.db.connection();
        meetings::add_line(c, &meeting, "room", Some(0), "room remark", 3.0, 4.0).unwrap();
        let other = meetings::start(c, "Other", "", "en", None, Default::default()).unwrap();
        meetings::add_line(c, &other, "them", Some(0), "other line", 0.0, 1.0).unwrap();
        meetings::name_speaker(c, &other, "0", "Bea").unwrap();
        other
    };

    let got = d
        .handle("transcript.get", json!({"meeting": meeting}), None)
        .await
        .unwrap();
    let rows = got["lines"].as_array().unwrap();
    assert_eq!(rows[0]["speaker"], "Ada");
    assert_eq!(rows[0]["speaker_key"], "0");
    assert_eq!(rows[1]["speaker"], "Panel");
    assert_eq!(rows[1]["speaker_key"], "them");
    assert_eq!(rows[2]["who"], "mic");
    assert_eq!(rows[2]["speaker"], "");
    assert_eq!(rows[2]["speaker_key"], "");
    assert_eq!(rows[3]["who"], "room");
    assert_eq!(rows[3]["speaker"], "");
    assert_eq!(rows[3]["speaker_key"], "");

    // transcript.get for another meeting reads that meeting's names, not the cache.
    let got_other = d
        .handle("transcript.get", json!({"meeting": other}), None)
        .await
        .unwrap();
    assert_eq!(got_other["lines"][0]["speaker"], "Bea");
    assert_eq!(got_other["lines"][0]["speaker_key"], "0");

    d.handle("record.stop", json!({}), None).await.unwrap();
    for _ in 0..100 {
        let idle = {
            let g = d.inner.lock();
            g.recording.is_none() && g.finishing_meeting.is_none() && g.artifacts.is_empty()
        };
        if idle {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }

    // Export uses both numbered speaker names and "them".
    // A chunk task spawned by the final lines may still hold the notes lock.
    drop(d.notes.lock().await);
    let root = d.db_path.parent().unwrap().join("exports-rename");
    d.handle(
        "settings.set",
        json!({"key": "export_folder", "value": root}),
        None,
    )
    .await
    .unwrap();
    let exported = d
        .handle("meetings.export", json!({"meeting": meeting}), None)
        .await
        .unwrap();
    let notes =
        std::fs::read_to_string(PathBuf::from(exported["path"].as_str().unwrap()).join("notes.md"))
            .unwrap();
    assert!(notes.contains("[00:00:00] Ada: final words"), "{notes}");
    assert!(notes.contains("[00:00:01] Panel: from panel"), "{notes}");

    // Restore emits speaker and speaker_key and loads speaker_names into the cache.
    let mut events = d.subscribe();
    d.handle("session.restore", json!({"id": meeting}), None)
        .await
        .unwrap();
    let mut restored_finals = Vec::new();
    while let Ok(ev) = events.try_recv() {
        if ev["event"] == "transcript.final" {
            restored_finals.push(ev);
        }
    }
    assert_eq!(restored_finals.len(), 4);
    assert_eq!(
        (
            restored_finals[0]["speaker"].as_str(),
            restored_finals[0]["speaker_key"].as_str()
        ),
        (Some("Ada"), Some("0"))
    );
    assert_eq!(
        (
            restored_finals[1]["speaker"].as_str(),
            restored_finals[1]["speaker_key"].as_str()
        ),
        (Some("Panel"), Some("them"))
    );
    assert_eq!(
        (
            restored_finals[2]["who"].as_str(),
            restored_finals[2]["speaker_key"].as_str()
        ),
        (Some("mic"), Some(""))
    );
    assert_eq!(
        (
            restored_finals[3]["who"].as_str(),
            restored_finals[3]["speaker_key"].as_str()
        ),
        (Some("room"), Some(""))
    );
}

#[tokio::test]
async fn notes_get_stale_tracks_speaker_renames_for_recaps_and_chunks() {
    let d = daemon();
    let (m_recap, m_chunk, m_empty) = {
        let g = d.inner.lock();
        let c = g.db.connection();
        let m_recap = meetings::start(c, "Recap", "", "en", None, Default::default()).unwrap();
        let cutoff = meetings::begin_recap(c, &m_recap).unwrap();
        meetings::finish_recap(c, &m_recap, Ok(("recap body", &cutoff))).unwrap();

        let m_chunk = meetings::start(c, "Chunk", "", "en", None, Default::default()).unwrap();
        meetings::add_chunk(
            c,
            &m_chunk,
            &meetings::NoteChunk {
                t0: 0.0,
                t1: 5.0,
                last_line: 1,
                body: "chunk body".into(),
                created_at: String::new(),
                ..Default::default()
            },
        )
        .unwrap();

        let m_empty = meetings::start(c, "Empty", "", "en", None, Default::default()).unwrap();
        (m_recap, m_chunk, m_empty)
    };

    // Not stale before a rename.
    for m in [&m_recap, &m_chunk, &m_empty] {
        let got = d
            .handle("notes.get", json!({"meeting": m}), None)
            .await
            .unwrap();
        assert_eq!(got["stale"], false, "{m}: {got}");
    }

    // Rename within the same second as the recap/chunk marks both stale; empty stays false.
    for m in [&m_recap, &m_chunk, &m_empty] {
        d.handle(
            "speakers.rename",
            json!({"meeting": m, "key": "0", "name": "Ada"}),
            None,
        )
        .await
        .unwrap();
    }
    assert_eq!(
        d.handle("notes.get", json!({"meeting": m_recap}), None)
            .await
            .unwrap()["stale"],
        true
    );
    assert_eq!(
        d.handle("notes.get", json!({"meeting": m_chunk}), None)
            .await
            .unwrap()["stale"],
        true
    );
    assert_eq!(
        d.handle("notes.get", json!({"meeting": m_empty}), None)
            .await
            .unwrap()["stale"],
        false
    );

    // Exactly equal timestamps are also stale (>=), and a newer recap/chunk clears it.
    {
        let g = d.inner.lock();
        let c = g.db.connection();
        c.execute(
            "UPDATE meeting_speakers SET updated_at = '2026-11-03 12:00:00' WHERE meeting_id = ?1",
            [&m_recap],
        )
        .unwrap();
        c.execute(
            "UPDATE meeting_recaps SET read_at = '2026-11-03 12:00:00' WHERE meeting_id = ?1",
            [&m_recap],
        )
        .unwrap();
        c.execute(
            "UPDATE meeting_speakers SET updated_at = '2026-11-03 12:00:00' WHERE meeting_id = ?1",
            [&m_chunk],
        )
        .unwrap();
        c.execute(
                "UPDATE meeting_note_chunks SET created_at = '2026-11-03 12:00:00' WHERE meeting_id = ?1",
                [&m_chunk],
            )
            .unwrap();
    }
    assert_eq!(
        d.handle("notes.get", json!({"meeting": m_recap}), None)
            .await
            .unwrap()["stale"],
        true
    );
    assert_eq!(
        d.handle("notes.get", json!({"meeting": m_chunk}), None)
            .await
            .unwrap()["stale"],
        true
    );

    {
        let g = d.inner.lock();
        let c = g.db.connection();
        c.execute(
            "UPDATE meeting_recaps SET read_at = '2026-11-03 12:00:01' WHERE meeting_id = ?1",
            [&m_recap],
        )
        .unwrap();
        c.execute(
                "UPDATE meeting_note_chunks SET created_at = '2026-11-03 12:00:01' WHERE meeting_id = ?1",
                [&m_chunk],
            )
            .unwrap();
    }
    assert_eq!(
        d.handle("notes.get", json!({"meeting": m_recap}), None)
            .await
            .unwrap()["stale"],
        false
    );
    assert_eq!(
        d.handle("notes.get", json!({"meeting": m_chunk}), None)
            .await
            .unwrap()["stale"],
        false
    );

    // A correction made after the inputs were read makes both kinds stale.
    let (recap_line, chunk_line) = {
        let g = d.inner.lock();
        let c = g.db.connection();
        (
            meetings::add_line(c, &m_recap, "them", None, "heard", 0.0, 1.0).unwrap(),
            meetings::add_line(c, &m_chunk, "them", None, "heard", 0.0, 1.0).unwrap(),
        )
    };
    for line in [recap_line, chunk_line] {
        d.handle(
            "transcript.edit",
            json!({"id": line, "text": "corrected"}),
            None,
        )
        .await
        .unwrap();
    }
    for m in [&m_recap, &m_chunk] {
        assert_eq!(
            d.handle("notes.get", json!({"meeting": m}), None)
                .await
                .unwrap()["stale"],
            true
        );
    }
}

#[tokio::test]
async fn restore_marks_lines_it_cut_so_they_cannot_be_corrected() {
    let d = daemon();
    let meeting = {
        let g = d.inner.lock();
        let c = g.db.connection();
        let meeting = meetings::start(c, "Test", "", "en", None, Default::default()).unwrap();
        meetings::add_line(c, &meeting, "them", None, &"a".repeat(9_000), 0.0, 1.0).unwrap();
        meetings::add_line(c, &meeting, "them", None, "short", 1.0, 2.0).unwrap();
        meeting
    };
    let mut events = d.subscribe();
    d.handle("session.restore", json!({"id": meeting}), None)
        .await
        .unwrap();
    let mut replayed = Vec::new();
    while replayed.len() < 2 {
        let ev = events.recv().await.unwrap();
        if ev["event"] == "transcript.final" {
            replayed.push(
                ev["data"]["shortened"]
                    .as_bool()
                    .or(ev["shortened"].as_bool()),
            );
        }
    }
    assert_eq!(replayed, [Some(true), Some(false)]);
}

#[tokio::test]
async fn transcript_edit_updates_live_and_restored_context() {
    let d = daemon();
    let meeting = {
        let g = d.inner.lock();
        let c = g.db.connection();
        let meeting = meetings::start(c, "Test", "", "en", None, Default::default()).unwrap();
        meetings::add_line(c, &meeting, "them", None, "heard words", 0.0, 1.0).unwrap();
        let cutoff = meetings::begin_recap(c, &meeting).unwrap();
        meetings::finish_recap(c, &meeting, Ok(("Last good recap", &cutoff))).unwrap();
        meetings::begin_recap(c, &meeting).unwrap();
        meetings::finish_recap(c, &meeting, Err("provider failed")).unwrap();
        meeting
    };
    let mut events = d.subscribe();
    d.handle("session.restore", json!({"id": meeting}), None)
        .await
        .unwrap();
    let id = d.handle("transcript.get", json!({}), None).await.unwrap()["lines"][0]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    d.handle(
        "transcript.edit",
        json!({"id": id, "text": "  corrected words  "}),
        None,
    )
    .await
    .unwrap();
    let edited = loop {
        let ev = events.recv().await.unwrap();
        if ev["event"] == "transcript.edited" {
            break ev;
        }
    };
    assert_eq!(edited["text"], "corrected words");
    assert_eq!(edited["heard"], "heard words");
    assert_eq!(edited["edited"], true);
    {
        let g = d.inner.lock();
        assert_eq!(g.transcript[0].text, "corrected words");
        let source = g
            .sources
            .iter()
            .find(|s| s.id == format!("restored-meeting:{meeting}"))
            .unwrap();
        assert!(source.text.contains("Them: corrected words"));
        assert!(source.text.contains("Last good recap"));
        let (_, _, cited) = d.cite_window(&g, None);
        assert!(cited.contains("Them: corrected words"));
    }
    let row = &d.handle("transcript.get", json!({}), None).await.unwrap()["lines"][0];
    assert_eq!(row["text"], "corrected words");
    assert_eq!(row["edited"], true);
    assert_eq!(row["heard"], "heard words");
    assert_eq!(row["bookmarked"], false);

    {
        let g = d.inner.lock();
        meetings::set_bookmark(g.db.connection(), &id, true).unwrap();
    }
    let mut replay = d.subscribe();
    d.handle("session.restore", json!({"id": meeting}), None)
        .await
        .unwrap();
    let restored = loop {
        let ev = replay.recv().await.unwrap();
        if ev["event"] == "transcript.final" {
            break ev;
        }
    };
    assert_eq!(restored["edited"], true);
    assert_eq!(restored["heard"], "heard words");
    assert_eq!(restored["bookmarked"], true);
    assert_eq!(
        d.handle("transcript.get", json!({}), None).await.unwrap()["lines"][0]["bookmarked"],
        true
    );

    d.handle(
        "transcript.edit",
        json!({"id": id, "text": "heard words"}),
        None,
    )
    .await
    .unwrap();
    let reverted = &d.handle("transcript.get", json!({}), None).await.unwrap()["lines"][0];
    assert_eq!(reverted["edited"], true);
    assert!(reverted.get("heard").is_none());
}

#[tokio::test]
async fn transcript_edit_refuses_bad_text_missing_lines_and_agents() {
    let d = daemon();
    let (meeting, id) = {
        let g = d.inner.lock();
        let c = g.db.connection();
        let meeting = meetings::start(c, "Test", "", "en", None, Default::default()).unwrap();
        let id = meetings::add_line(c, &meeting, "them", None, "original", 0.0, 1.0).unwrap();
        (meeting, id)
    };
    for text in ["  ".to_owned(), "x".repeat(32_001)] {
        assert!(
            d.handle("transcript.edit", json!({"id": id, "text": text}), None)
                .await
                .is_err()
        );
    }
    assert_eq!(
        d.handle(
            "transcript.edit",
            json!({"id": "missing", "text": "ok"}),
            None
        )
        .await
        .unwrap_err(),
        "That line no longer exists."
    );
    for origin in ["mcp", "agent"] {
        assert_eq!(
            d.handle(
                "transcript.edit",
                json!({"id": id, "text": "changed"}),
                Some(origin)
            )
            .await
            .unwrap_err(),
            "not allowed for agents"
        );
    }
    let g = d.inner.lock();
    assert_eq!(
        meetings::lines(g.db.connection(), &meeting).unwrap()[0].text,
        "original"
    );
}

#[tokio::test]
async fn bookmarks_list_orders_named_lines_and_rejects_agent_writes() {
    let d = daemon();
    let (meeting, early, late) = {
        let g = d.inner.lock();
        let c = g.db.connection();
        let meeting = meetings::start(c, "Test", "", "en", None, Default::default()).unwrap();
        let late = meetings::add_line(c, &meeting, "them", Some(0), "later", 8.0, 9.0).unwrap();
        let early = meetings::add_line(c, &meeting, "them", Some(0), "earlier", 1.0, 2.0).unwrap();
        meetings::name_speaker(c, &meeting, "0", "Ada").unwrap();
        (meeting, early, late)
    };
    let mut events = d.subscribe();
    for id in [&late, &early] {
        d.handle("bookmark.set", json!({"line": id, "on": true}), None)
            .await
            .unwrap();
        let event = events.recv().await.unwrap();
        assert_eq!(event["event"], "transcript.bookmarked");
        assert_eq!(event["id"], id.as_str());
        assert_eq!(event["on"], true);
    }
    let rows = d
        .handle("bookmarks.list", json!({"meeting": meeting}), None)
        .await
        .unwrap();
    assert_eq!(rows[0]["line"], early);
    assert_eq!(rows[1]["line"], late);
    assert_eq!(rows[0]["speaker"], "Ada");
    assert_eq!(
        d.handle("transcript.get", json!({"meeting": meeting}), None)
            .await
            .unwrap()["lines"][0]["bookmarked"],
        true
    );
    d.handle("bookmark.set", json!({"line": early, "on": false}), None)
        .await
        .unwrap();
    let event = events.recv().await.unwrap();
    assert_eq!(event["event"], "transcript.bookmarked");
    assert_eq!(event["id"], early);
    assert_eq!(event["on"], false);
    assert_eq!(
        d.handle("bookmark.set", json!({"line": "missing", "on": true}), None)
            .await
            .unwrap_err(),
        "That line no longer exists."
    );
    assert_eq!(
        d.handle("bookmarks.list", json!({"meeting": meeting}), None)
            .await
            .unwrap()
            .as_array()
            .unwrap()
            .len(),
        1
    );
    for origin in ["agent", "mcp"] {
        assert_eq!(
            d.handle(
                "bookmark.set",
                json!({"line": late, "on": false}),
                Some(origin)
            )
            .await
            .unwrap_err(),
            "not allowed for agents"
        );
        assert_eq!(
            d.handle("bookmarks.list", json!({"meeting": meeting}), Some(origin))
                .await
                .unwrap()
                .as_array()
                .unwrap()
                .len(),
            1
        );
    }
    let candidate = {
        let g = d.inner.lock();
        let c = g.db.connection();
        let candidate = candidates::create(c, "Private").unwrap();
        candidates::link_meeting(c, &candidate.id, &meeting).unwrap();
        candidates::set_local_only(c, &candidate.id, true).unwrap();
        candidate.id
    };
    assert!(!candidate.is_empty());
    assert_eq!(
        d.handle("bookmarks.list", json!({"meeting": meeting}), Some("mcp"))
            .await
            .unwrap_err(),
        "This interview is local-only"
    );
    assert_eq!(
        d.handle(
            "chat.send",
            json!({"text":"why", "line":"line-id"}),
            Some("mcp")
        )
        .await
        .unwrap_err(),
        "not allowed for agents"
    );
}

#[tokio::test]
async fn notes_timeline_links_chunks_and_short_meetings() {
    let d = daemon();
    let (chunked, short, first, second, short_id) = {
        let g = d.inner.lock();
        let c = g.db.connection();
        let chunked = meetings::start(c, "Chunked", "", "en", None, Default::default()).unwrap();
        let first = meetings::add_line(c, &chunked, "them", None, "first", 2.0, 3.0).unwrap();
        let second = meetings::add_line(c, &chunked, "them", None, "second", 12.0, 13.0).unwrap();
        meetings::add_chunk(
            c,
            &chunked,
            &meetings::NoteChunk {
                t0: 0.0,
                t1: 10.0,
                body: "a".into(),
                ..Default::default()
            },
        )
        .unwrap();
        meetings::add_chunk(
            c,
            &chunked,
            &meetings::NoteChunk {
                t0: 10.0,
                t1: 20.0,
                body: "b".into(),
                ..Default::default()
            },
        )
        .unwrap();
        let short = meetings::start(c, "Short", "", "en", None, Default::default()).unwrap();
        let short_id = meetings::add_line(c, &short, "me", None, "one", 3.0, 4.0).unwrap();
        (chunked, short, first, second, short_id)
    };
    let chunks = d
        .handle("notes.get", json!({"meeting": chunked}), None)
        .await
        .unwrap()["chunks"]
        .as_array()
        .unwrap()
        .clone();
    assert_eq!(chunks.len(), 2);
    assert_eq!(chunks[0]["line"], first);
    assert_eq!(chunks[1]["line"], second);
    let whole = d
        .handle("notes.get", json!({"meeting": short}), None)
        .await
        .unwrap();
    assert_eq!(whole["chunks"].as_array().unwrap().len(), 1);
    assert_eq!(whole["chunks"][0]["body"], "");
    assert_eq!(whole["chunks"][0]["line"], short_id);
    assert_eq!(whole["chunks"][0]["t0"], 0.0);
    assert_eq!(whole["chunks"][0]["t1"], 4.0);
}

#[tokio::test]
async fn live_transcript_marks_shortened_rows() {
    let d = daemon();
    let mut events = d.subscribe();
    {
        let mut g = d.inner.lock();
        d.push_transcript(&mut g, "short", 0.0, 1.0, 1, None);
        d.push_transcript(&mut g, &"x".repeat(32_001), 1.0, 2.0, 1, None);
    }
    assert_eq!(events.recv().await.unwrap()["shortened"], false);
    let shortened = events.recv().await.unwrap();
    assert_eq!(shortened["shortened"], true);
    assert_eq!(shortened["edited"], false);
    assert_eq!(shortened["bookmarked"], false);
}
#[tokio::test]
async fn lines_carry_ids_and_around_windows_them() {
    let d = daemon();
    let mut events = d.subscribe();
    d.handle("record.start", json!({}), None).await.unwrap();
    for (i, t) in ["a", "b", "c", "d", "e"].iter().enumerate() {
        d.inject_live(line(t, i as f64));
    }
    let mut finals = vec![];
    while finals.len() < 5 {
        let ev = events.recv().await.unwrap();
        if ev["event"] == "transcript.final" {
            finals.push(ev);
        }
    }
    let all = d.handle("transcript.get", json!({}), None).await.unwrap();
    let all = all["lines"].as_array().unwrap().clone();
    for (f, r) in finals.iter().zip(&all) {
        assert!(!r["id"].as_str().unwrap().is_empty());
        assert_eq!(f["id"], r["id"]);
    }
    let around = |i: usize| {
        let d = d.clone();
        let id = all[i]["id"].clone();
        async move {
            let got = d
                .handle("transcript.get", json!({"around": id, "limit": 4}), None)
                .await
                .unwrap();
            got["lines"]
                .as_array()
                .unwrap()
                .iter()
                .map(|r| r["text"].as_str().unwrap().to_owned())
                .collect::<Vec<_>>()
        }
    };
    assert_eq!(around(0).await, ["a", "b", "c"]);
    assert_eq!(around(2).await, ["b", "c", "d", "e"]);
    assert_eq!(around(4).await, ["d", "e"]);
    let id = all[2]["id"].clone();
    let other = {
        let g = d.inner.lock();
        meetings::start(
            g.db.connection(),
            "Other",
            "",
            "en",
            None,
            Default::default(),
        )
        .unwrap()
    };
    assert!(
        d.handle(
            "transcript.get",
            json!({"around": id, "meeting": other}),
            None
        )
        .await
        .is_err()
    );
    assert!(
        d.handle("transcript.get", json!({"around": "nope"}), None)
            .await
            .is_err()
    );
}

#[tokio::test]
async fn transcript_search_orders_filters_and_names_speakers() {
    let d = daemon();
    let (old, new) = {
        let g = d.inner.lock();
        let c = g.db.connection();
        let old = meetings::start(c, "Old", "", "en", None, Default::default()).unwrap();
        let new = meetings::start(c, "New", "", "en", None, Default::default()).unwrap();
        c.execute(
            "UPDATE meetings SET started_at='2020-01-01 00:00:00' WHERE id=?1",
            [&old],
        )
        .unwrap();
        meetings::add_line(c, &old, "them", Some(0), "Budget talk", 5.0, 6.0).unwrap();
        meetings::add_line(c, &new, "them", Some(0), "late budget", 9.0, 10.0).unwrap();
        meetings::add_line(c, &new, "me", None, "early BUDGET", 1.0, 2.0).unwrap();
        meetings::add_line(c, &new, "me", None, "unrelated", 3.0, 4.0).unwrap();
        meetings::name_speaker(c, &old, "0", "Ada").unwrap();
        (old, new)
    };
    let found = d
        .handle("transcript.search", json!({"query": " budget "}), None)
        .await
        .unwrap();
    let rows = found.as_array().unwrap();
    let texts: Vec<_> = rows.iter().map(|r| r["text"].as_str().unwrap()).collect();
    assert_eq!(texts, ["early BUDGET", "late budget", "Budget talk"]);
    assert_eq!(rows[0]["meeting"], new);
    assert_eq!(rows[0]["title"], "New");
    assert_eq!(rows[0]["t0"], 1.0);
    assert!(!rows[0]["id"].as_str().unwrap().is_empty());
    assert_eq!(rows[1]["speaker"], "Speaker 1");
    assert_eq!(rows[1]["speaker_key"], "0");
    assert_eq!(rows[2]["speaker"], "Ada");
    let one = d
        .handle(
            "transcript.search",
            json!({"query": "budget", "meeting": old}),
            None,
        )
        .await
        .unwrap();
    assert_eq!(one.as_array().unwrap().len(), 1);
    let capped = d
        .handle(
            "transcript.search",
            json!({"query": "budget", "limit": 2}),
            None,
        )
        .await
        .unwrap();
    assert_eq!(capped.as_array().unwrap().len(), 2);
    assert!(
        d.handle("transcript.search", json!({"query": " b "}), None)
            .await
            .is_err()
    );
}

#[tokio::test]
async fn meetings_ask_ignores_lower_case_and_capitals_of_all_letters() {
    let d = daemon();
    let ok = ask_meeting(
        &d,
        "Weekly",
        "2026-01-01 10:00:00",
        "OKNOTES",
        &["OKLINE Åse takes the task"],
        None,
    );
    let local = ask_meeting(
        &d,
        "Private",
        "2026-02-01 10:00:00",
        "LOCALNOTES",
        &["LOCALLINE Åse takes the task"],
        None,
    );
    {
        let g = d.inner.lock();
        let c = g.db.connection();
        let cand = candidates::create(c, "Avery Example").unwrap();
        candidates::link_meeting(c, &cand.id, &local).unwrap();
        candidates::set_local_only(c, &cand.id, true).unwrap();
    }
    let request = reply_test_provider(&d, "OKLINE", "From [M1].", Duration::ZERO).await;
    let r = d
        .handle("meetings.ask", json!({"question": "Åse?"}), None)
        .await
        .unwrap();
    assert_eq!(r["searched"], 1, "{r}");
    assert_eq!(r["sources"][0]["meeting"], ok);
    let body = sent_request(request).await;
    for marker in ["LOCALNOTES", "LOCALLINE", "Private"] {
        assert!(!body.contains(marker), "{marker} was sent");
    }
}

#[tokio::test]
async fn agent_transcript_search_and_around_hide_local_only_lines() {
    let d = daemon();
    let (ordinary, hidden, ordinary_line, hidden_line) = {
        let g = d.inner.lock();
        let c = g.db.connection();
        let ordinary = meetings::start(c, "Team", "", "en", None, Default::default()).unwrap();
        let hidden = meetings::start(c, "Interview", "", "en", None, Default::default()).unwrap();
        c.execute(
            "UPDATE meetings SET started_at='2020-01-01 00:00:00' WHERE id=?1",
            [&ordinary],
        )
        .unwrap();
        let ordinary_line =
            meetings::add_line(c, &ordinary, "me", None, "budget ordinary", 0.0, 1.0).unwrap();
        meetings::add_line(c, &ordinary, "me", None, "budget second", 1.0, 2.0).unwrap();
        for i in 0..9 {
            meetings::add_line(
                c,
                &hidden,
                "me",
                None,
                "budget private",
                i as f64,
                i as f64 + 1.0,
            )
            .unwrap();
        }
        let hidden_line: String = c
            .query_row(
                "SELECT id FROM meeting_lines WHERE meeting_id=?1 LIMIT 1",
                [&hidden],
                |r| r.get(0),
            )
            .unwrap();
        let cand = candidates::create(c, "Ada").unwrap();
        candidates::link_meeting(c, &cand.id, &hidden).unwrap();
        candidates::set_local_only(c, &cand.id, true).unwrap();
        let unlinked = candidates::create(c, "Blake Example").unwrap();
        candidates::set_local_only(c, &unlinked.id, true).unwrap();
        (ordinary, hidden, ordinary_line, hidden_line)
    };
    let hits = d
        .handle(
            "transcript.search",
            json!({"query": "budget", "limit": 2}),
            None,
        )
        .await
        .unwrap();
    assert_eq!(hits.as_array().unwrap().len(), 2);
    assert_eq!(hits[0]["meeting"], hidden);
    assert_eq!(hits[1]["meeting"], hidden);
    for origin in ["mcp", "agent"] {
        let hits = d
            .handle(
                "transcript.search",
                json!({"query": "budget", "limit": 2}),
                Some(origin),
            )
            .await
            .unwrap();
        assert_eq!(hits.as_array().unwrap().len(), 2, "{origin}: {hits}");
        assert_eq!(hits[0]["meeting"], ordinary);
        assert_eq!(hits[1]["meeting"], ordinary);
        let err = d
            .handle(
                "transcript.search",
                json!({"query": "budget", "meeting": hidden}),
                Some(origin),
            )
            .await
            .unwrap_err();
        assert_eq!(err, "This interview is local-only", "{origin}");
        let err = d
            .handle(
                "transcript.get",
                json!({"around": hidden_line}),
                Some(origin),
            )
            .await
            .unwrap_err();
        assert!(err.contains("local-only"), "{origin}: {err}");
        assert!(
            d.handle(
                "transcript.get",
                json!({"around": "missing-line"}),
                Some(origin)
            )
            .await
            .unwrap_err()
            .contains("no longer exists")
        );
    }
    d.local_only.store(true, Ordering::Relaxed);
    for origin in ["mcp", "agent"] {
        let hits = d
            .handle(
                "transcript.search",
                json!({"query": "budget"}),
                Some(origin),
            )
            .await
            .unwrap();
        assert!(
            hits.as_array()
                .unwrap()
                .iter()
                .all(|h| h["meeting"] == ordinary),
            "{origin}: {hits}"
        );
    }
    for origin in ["mcp", "agent"] {
        let got = d
            .handle(
                "transcript.get",
                json!({"around": ordinary_line}),
                Some(origin),
            )
            .await
            .unwrap();
        assert_eq!(got["lines"][0]["id"], ordinary_line);
    }
    assert!(
        d.handle("now.get", json!({}), Some("mcp"))
            .await
            .unwrap_err()
            .contains("local-only")
    );
}

#[tokio::test]
async fn agent_meeting_list_searches_all_titles_and_counts_no_local_only_interview() {
    let d = daemon();
    {
        let g = d.inner.lock();
        let c = g.db.connection();
        let add = |title: &str, started: &str| {
            let id = meetings::start(c, title, "", "en", None, Default::default()).unwrap();
            c.execute(
                "UPDATE meetings SET started_at=?2 WHERE id=?1",
                [id.as_str(), started],
            )
            .unwrap();
            id
        };
        add("Økonomi review", "2020-01-01 00:00:00");
        for i in 0..45 {
            add("Weekly", &format!("2026-01-01 10:{i:02}:00"));
        }
        let hidden = add("Økonomi interview", "2026-02-01 10:00:00");
        let cand = candidates::create(c, "Avery Example").unwrap();
        candidates::link_meeting(c, &cand.id, &hidden).unwrap();
        candidates::set_local_only(c, &cand.id, true).unwrap();
        let unlinked = candidates::create(c, "Blake Example").unwrap();
        candidates::set_local_only(c, &unlinked.id, true).unwrap();
        conversations::create(c, "Chat", 1).unwrap();
    }
    let titles = |list: &Value, kind: &str| -> Vec<String> {
        list.as_array()
            .unwrap()
            .iter()
            .filter(|v| v["kind"] == kind)
            .map(|v| v["title"].as_str().unwrap().to_owned())
            .collect()
    };
    let own = d.handle("session.list", json!({}), None).await.unwrap();
    let own = titles(&own, "meeting");
    assert_eq!((own.len(), own[0].as_str()), (40, "Økonomi interview"));
    let mut seen = Vec::new();
    for origin in ["mcp", "agent"] {
        let mut lists = Vec::new();
        for args in [
            json!({"query": " økonomi ", "limit": 1}),
            json!({"limit": 100}),
            json!({}),
        ] {
            lists.push(d.handle("session.list", args, Some(origin)).await.unwrap());
        }
        for list in &lists {
            assert_eq!(titles(list, "chat"), ["Chat"]);
            assert!(!titles(list, "meeting").contains(&"Økonomi interview".to_owned()));
        }
        let counts: Vec<_> = lists.iter().map(|l| titles(l, "meeting").len()).collect();
        seen.push((origin, titles(&lists[0], "meeting").pop(), counts));
    }
    let found = Some("Økonomi review".to_owned());
    assert_eq!(
        seen,
        [
            ("mcp", found.clone(), vec![1, 46, 40]),
            ("agent", found, vec![1, 46, 40]),
        ]
    );
}

fn call_reading(schema: u64, call: &str, since: f64, by: &str) -> CallReading {
    CallReading {
        present: true,
        schema,
        call: call.into(),
        since,
        by: by.into(),
        ..CallReading::default()
    }
}

fn classed_call(class: &str) -> CallReading {
    let mut reading = call_reading(2, "call", now_ms() as f64, "native");
    reading.window_class = class.into();
    reading
}

#[tokio::test]
async fn handoff_uses_a_confirmed_identity_even_in_the_same_app() {
    let d = daemon();
    let mut call = classed_call("teams");
    call.call_identity = Some("same_call".into());
    d.on_call_reading(call.clone());
    d.handle("record.start", json!({}), None).await.unwrap();

    d.on_call_reading(call_reading(2, "maybe", call.since, "fallback"));
    call.window = "replacement".into();
    d.on_call_reading(call.clone());
    assert_eq!(d.state_value(&d.inner.lock())["recording"], true);
    assert!(d.inner.lock().stopping.is_none());

    let mut ambiguous = call.clone();
    ambiguous.call_identity = None;
    d.on_call_reading(ambiguous);
    assert_eq!(d.state_value(&d.inner.lock())["recording"], true);

    call.call_identity = Some("new_call".into());
    d.on_call_reading(call);
    let state = d.state_value(&d.inner.lock());
    assert_eq!(state["handoff_pending"], true);
    assert_eq!(state["recording"], false);
}

#[tokio::test]
async fn different_call_stops_before_the_handoff_is_ready() {
    let d = daemon();
    d.on_call_reading(classed_call("teams"));
    d.handle("record.start", json!({}), None).await.unwrap();
    let mut events = d.subscribe();
    d.on_call_reading(classed_call("chrome"));
    let state = events.recv().await.unwrap();
    assert_eq!(state["recording"], false);
    assert_eq!(state["handoff"], Value::Null);
    assert_eq!(state["handoff_pending"], true);
    let g = d.inner.lock();
    assert!(g.recording.as_ref().unwrap().stop.load(Ordering::Relaxed));
    assert_eq!(g.handoff.as_ref().unwrap().token, g.handoff_seq);
    assert!(
        g.handoff_seq > 1_000_000_000_000,
        "the counter starts at the clock, not 0"
    );
    assert_eq!(g.recording.as_ref().unwrap().call_class, "teams");
}

#[tokio::test]
async fn handoff_is_ready_while_artifacts_wait_and_late_relabels_stay_with_a() {
    let d = daemon();
    let held = d.notes.lock().await;
    d.on_call_reading(classed_call("teams"));
    d.handle("record.start", json!({}), None).await.unwrap();
    let (a, row) = {
        let g = d.inner.lock();
        let a = g.meeting_id.clone().unwrap();
        let row =
            meetings::add_line(g.db.connection(), &a, "me", None, "A line", 0.0, 1.0).unwrap();
        (a, row)
    };
    let mut events = d.subscribe();
    d.on_call_reading(classed_call("chrome"));
    let ready = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let e = events.recv().await.unwrap();
            if e["event"] == "state" && e["handoff"].is_number() {
                break e;
            }
        }
    })
    .await
    .unwrap();
    assert_eq!(ready["finishing"], false);
    assert_eq!(ready["resume_blocked"], true);
    assert!(d.inner.lock().artifacts.contains_key(&a));
    d.handle("record.start", json!({"new": true, "reason": "call"}), None)
        .await
        .unwrap();
    let b = d.inner.lock().meeting_id.clone().unwrap();
    assert_ne!(a, b);
    let mut events = d.subscribe();
    d.relabel_room(&a, &row, (0.0, 1.0));
    assert!(events.try_recv().is_err());
    assert_eq!(
        meetings::lines(d.inner.lock().db.connection(), &a).unwrap()[0].who,
        "room"
    );
    drop(held);
}

#[tokio::test]
async fn different_call_during_countdown_cancels_it() {
    let d = daemon();
    d.on_call_reading(classed_call("teams"));
    d.handle("record.start", json!({}), None).await.unwrap();
    d.on_call_reading(call_reading(2, "none", 0.0, "native"));
    assert_eq!(d.inner.lock().stopping.as_ref().unwrap().reason, "call_end");
    d.on_call_reading(classed_call("chrome"));
    let g = d.inner.lock();
    assert!(g.recording.as_ref().unwrap().stop.load(Ordering::Relaxed));
    assert!(g.stopping.is_none());
    assert!(g.handoff.is_some());
}

#[tokio::test]
async fn different_call_requires_owned_live_notes_and_known_classes() {
    for (owner, next, call, kept, for_call) in [
        ("teams", "teams", "call", false, true),
        ("teams", "", "call", false, true),
        ("", "chrome", "call", false, true),
        ("teams", "chrome", "maybe", false, true),
        ("teams", "chrome", "call", true, true),
        ("teams", "chrome", "call", false, false),
    ] {
        let d = daemon();
        d.on_call_reading(classed_call(owner));
        d.handle("record.start", json!({}), None).await.unwrap();
        {
            let mut g = d.inner.lock();
            let r = g.recording.as_mut().unwrap();
            r.kept = kept;
            r.for_call = for_call;
        }
        let mut reading = classed_call(next);
        reading.call = call.into();
        d.on_call_reading(reading);
        let g = d.inner.lock();
        assert!(
            !g.recording.as_ref().unwrap().stop.load(Ordering::Relaxed),
            "{owner} -> {next} ({call})"
        );
        assert!(g.handoff.is_none());
    }
}

#[tokio::test]
async fn unknown_owner_class_is_filled_once() {
    let d = daemon();
    d.on_call_reading(classed_call(""));
    d.handle("record.start", json!({}), None).await.unwrap();
    assert!(
        d.inner
            .lock()
            .recording
            .as_ref()
            .unwrap()
            .call_class
            .is_empty()
    );
    d.on_call_reading(classed_call("teams"));
    assert_eq!(
        d.inner.lock().recording.as_ref().unwrap().call_class,
        "teams"
    );
    d.on_call_reading(classed_call("teams"));
    assert_eq!(
        d.inner.lock().recording.as_ref().unwrap().call_class,
        "teams"
    );
}

#[tokio::test]
async fn handoff_waits_for_save_expires_and_clears_on_start() {
    let d = daemon();
    {
        let mut g = d.inner.lock();
        g.handoff = Some(Handoff {
            token: 7,
            at: Instant::now(),
        });
        g.finishing_meeting = Some("saving".into());
        assert!(d.state_value(&g)["handoff"].is_null());
        assert_eq!(d.state_value(&g)["handoff_pending"], true);
        g.finishing_meeting = None;
        assert_eq!(d.state_value(&g)["handoff"], 7);
        assert_eq!(d.state_value(&g)["handoff_pending"], false);
        g.handoff.as_mut().unwrap().at = Instant::now() - Duration::from_secs(120);
        assert!(d.state_value(&g)["handoff"].is_null());
        g.handoff.as_mut().unwrap().at = Instant::now();
    }
    d.handle("record.start", json!({}), None).await.unwrap();
    let g = d.inner.lock();
    assert!(g.handoff.is_none());
    assert!(d.state_value(&g)["handoff"].is_null());
}

#[tokio::test]
async fn call_ownership_and_countdown_follow_the_reading() {
    let d = daemon();
    let since = now_ms() as f64 - 60_000.0;
    d.on_call_reading(call_reading(2, "call", since, "native"));
    d.handle("record.start", json!({}), None).await.unwrap();
    assert_eq!(d.state_value(&d.inner.lock())["for_call"], true);
    d.on_call_reading(call_reading(2, "none", 0.0, "native"));
    let first = d.inner.lock().stopping.as_ref().unwrap().generation;
    assert_eq!(
        d.state_value(&d.inner.lock())["stopping"]["reason"],
        "call_end"
    );
    d.on_call_reading(CallReading::default());
    assert!(d.inner.lock().stopping.is_none());
    d.on_call_reading(call_reading(2, "none", 0.0, "native"));
    let second = d.inner.lock().stopping.as_ref().unwrap().generation;
    assert_ne!(first, second);
    assert_eq!(
        d.handle("record.keep", json!({"gen": first}), None)
            .await
            .unwrap_err(),
        "no such countdown"
    );
    d.expire(first);
    assert!(
        !d.inner
            .lock()
            .recording
            .as_ref()
            .unwrap()
            .stop
            .load(Ordering::Relaxed)
    );
    d.handle("record.keep", json!({"gen": second}), None)
        .await
        .unwrap();
    assert_eq!(d.state_value(&d.inner.lock())["for_call"], false);
    assert!(d.inner.lock().stopping.is_none());
    d.on_call_reading(call_reading(2, "call", since + 120_000.0, "native"));
    assert!(!d.inner.lock().recording.as_ref().unwrap().for_call);
    d.handle("record.stop", json!({"reason": "user"}), None)
        .await
        .unwrap();
}

#[tokio::test]
async fn schema2_adopts_once_and_fallback_does_not_adopt() {
    let d = daemon();
    d.handle("record.start", json!({}), None).await.unwrap();
    let since = now_ms() as f64;
    d.on_call_reading(call_reading(2, "maybe", since, "native"));
    assert!(!d.inner.lock().recording.as_ref().unwrap().for_call);
    d.on_call_reading(call_reading(2, "call", since, "fallback"));
    assert!(!d.inner.lock().recording.as_ref().unwrap().for_call);
    d.on_call_reading(call_reading(2, "call", since, "native"));
    assert!(d.inner.lock().recording.as_ref().unwrap().for_call);
    assert_eq!(
        d.inner.lock().recording.as_ref().unwrap().handled_since,
        Some(since)
    );
    d.on_call_reading(call_reading(2, "none", 0.0, "native"));
    let generation = d.inner.lock().stopping.as_ref().unwrap().generation;
    d.handle("record.keep", json!({"gen": generation}), None)
        .await
        .unwrap();
    d.on_call_reading(call_reading(2, "call", since + 1.0, "native"));
    assert!(!d.inner.lock().recording.as_ref().unwrap().for_call);
    d.handle("record.stop", json!({}), None).await.unwrap();
}

#[tokio::test]
async fn schema1_uses_slack_without_an_upper_bound() {
    let d = daemon();
    let earlier = now_ms() as f64 - 300_000.0;
    d.on_call_reading(call_reading(1, "call", earlier, "fallback"));
    d.handle("record.start", json!({}), None).await.unwrap();
    assert!(d.inner.lock().recording.as_ref().unwrap().for_call);
    d.handle("record.stop", json!({}), None).await.unwrap();
    tokio::task::yield_now().await;
    let d = daemon();
    d.handle("record.start", json!({}), None).await.unwrap();
    let start = d.inner.lock().recording.as_ref().unwrap().since_ms as f64;
    d.on_call_reading(call_reading(1, "call", start + 6_000.0, "native"));
    assert!(!d.inner.lock().recording.as_ref().unwrap().for_call);
    d.on_call_reading(call_reading(1, "call", start + 5_000.0, "native"));
    assert!(d.inner.lock().recording.as_ref().unwrap().for_call);
    d.handle("record.stop", json!({}), None).await.unwrap();
}

#[tokio::test]
async fn call_end_replaces_inactivity_and_expiry_rechecks_under_lock() {
    let d = daemon();
    d.on_call_reading(call_reading(2, "call", now_ms() as f64, "native"));
    d.handle("record.start", json!({}), None).await.unwrap();
    let old = {
        let mut g = d.inner.lock();
        d.start_countdown(&mut g, "inactivity");
        g.stopping.as_ref().unwrap().generation
    };
    d.on_call_reading(call_reading(2, "none", 0.0, "native"));
    let generation = d.inner.lock().stopping.as_ref().unwrap().generation;
    assert_ne!(old, generation);
    assert_eq!(d.inner.lock().stopping.as_ref().unwrap().reason, "call_end");
    d.expire(old);
    d.inner.lock().stopping.as_mut().unwrap().at = Instant::now() - Duration::from_secs(1);
    d.expire(generation);
    assert!(
        d.inner
            .lock()
            .recording
            .as_ref()
            .unwrap()
            .stop
            .load(Ordering::Relaxed)
    );
    assert!(d.inner.lock().stopping.is_none());
}

fn loud(channel: usize) -> Vec<f32> {
    let mut v = vec![0.0; 2 * 4_800];
    for f in v.chunks_mut(2) {
        f[channel] = 0.5;
    }
    v
}

/// Silent frames every 4 s with a tick each, from `t0` for `secs` seconds; returns the end.
fn silence(d: &Arc<Daemon>, t0: Instant, secs: u64) -> Instant {
    let mut t = t0;
    while t < t0 + Duration::from_secs(secs) {
        d.feed_sound(&[0.0, 0.0], t);
        d.inactivity_tick(t);
        t += Duration::from_secs(4);
    }
    t
}

async fn recording_in(call: CallReading) -> (Arc<Daemon>, Instant) {
    let d = daemon();
    d.on_call_reading(call);
    d.handle("record.start", json!({}), None).await.unwrap();
    (d, Instant::now())
}

fn reason(d: &Arc<Daemon>) -> Option<&'static str> {
    d.inner.lock().stopping.as_ref().map(|s| s.reason)
}

#[tokio::test]
async fn no_call_counts_the_mic_only_and_mic_sound_cancels() {
    let (d, t0) = recording_in(call_reading(2, "none", 0.0, "native")).await;
    // System sound every few seconds must not keep it alive.
    let mut t = t0;
    while t < t0 + Duration::from_secs(10 * 60 + 8) {
        d.feed_sound(&loud(1), t);
        d.inactivity_tick(t);
        t += Duration::from_secs(4);
    }
    assert_eq!(reason(&d), Some("inactivity"));
    d.feed_sound(&loud(0), t);
    d.inactivity_tick(t);
    assert_eq!(reason(&d), None);
    d.handle("record.stop", json!({}), None).await.unwrap();
}

#[tokio::test]
async fn short_sound_is_not_sound_and_resets_restart_the_clock() {
    let (d, t0) = recording_in(call_reading(2, "none", 0.0, "native")).await;
    let t = silence(&d, t0, 9 * 60);
    // 100 ms is below the 300 ms needed.
    d.feed_sound(&loud(0)[..2 * 1_600], t);
    let t = silence(&d, t, 70);
    assert_eq!(reason(&d), Some("inactivity"));
    // A change of call resets the clock (at the real now) and cancels the countdown at once.
    d.on_call_reading(call_reading(2, "maybe", 0.0, "native"));
    assert_eq!(reason(&d), None);
    let t = Instant::now().max(t);
    d.inactivity_tick(t);
    assert_eq!(reason(&d), None);
    d.on_call_reading(call_reading(2, "none", 0.0, "native"));
    let t = silence(&d, Instant::now(), 9 * 60);
    assert_eq!(reason(&d), None);
    // A gap of 5 s or more restarts it.
    let t = t + Duration::from_secs(120);
    d.feed_sound(&[0.0, 0.0], t);
    let t = silence(&d, t, 9 * 60);
    assert_eq!(reason(&d), None);
    let _ = silence(&d, t, 70);
    assert_eq!(reason(&d), Some("inactivity"));
    d.handle("record.stop", json!({}), None).await.unwrap();
}

#[test]
fn a_burst_across_the_window_boundary_counts() {
    let mut c = SoundClock::default();
    let t0 = Instant::now();
    c.feed(&[0.0, 0.0], t0);
    // 200 ms at the end of one 1 s window, 100 ms at the start of the next: 300 ms.
    let ms100 = &loud(0)[..2 * 1_600];
    c.feed(ms100, t0 + Duration::from_millis(800));
    c.feed(ms100, t0 + Duration::from_millis(900));
    assert!(c.last_sound[0].is_none());
    c.feed(ms100, t0 + Duration::from_millis(1_000));
    assert!(c.last_sound[0].is_some());
}

#[tokio::test]
async fn a_gap_reset_broadcasts_the_cleared_chip() {
    let (d, t0) = recording_in(call_reading(2, "call", now_ms() as f64, "native")).await;
    let t = silence(&d, t0, 10 * 60 + 4);
    assert!(!d.state_value(&d.inner.lock())["inactivity_chip"].is_null());
    let mut events = d.subscribe();
    d.feed_sound(&[0.0, 0.0], t + Duration::from_secs(10));
    let cleared = std::iter::from_fn(|| events.try_recv().ok())
        .any(|e| e["event"] == "state" && e["inactivity_chip"].is_null());
    assert!(cleared);
    d.handle("record.stop", json!({}), None).await.unwrap();
}

#[tokio::test]
async fn keep_restarts_the_sound_clock() {
    let (d, t0) = recording_in(call_reading(2, "none", 0.0, "native")).await;
    let t = silence(&d, t0, 10 * 60 + 8);
    let generation = d.inner.lock().stopping.as_ref().unwrap().generation;
    d.handle("record.keep", json!({"gen": generation}), None)
        .await
        .unwrap();
    let _ = t;
    d.inactivity_tick(Instant::now());
    assert_eq!(reason(&d), None);
    let t = silence(&d, Instant::now(), 9 * 60);
    assert_eq!(reason(&d), None);
    let _ = silence(&d, t, 70);
    assert_eq!(reason(&d), Some("inactivity"));
    // Keep on an inactivity countdown does not mark the notes kept: a later call still adopts them.
    let generation = d.inner.lock().stopping.as_ref().unwrap().generation;
    d.handle("record.keep", json!({"gen": generation}), None)
        .await
        .unwrap();
    assert!(!d.inner.lock().recording.as_ref().unwrap().kept);
    d.on_call_reading(call_reading(2, "call", now_ms() as f64, "native"));
    assert!(d.inner.lock().recording.as_ref().unwrap().for_call);
    d.handle("record.stop", json!({}), None).await.unwrap();
}

#[tokio::test]
async fn during_a_call_a_chip_comes_first_then_three_times_n_stops() {
    let (d, t0) = recording_in(call_reading(2, "call", now_ms() as f64, "native")).await;
    let t = silence(&d, t0, 10 * 60 + 4);
    assert_eq!(
        d.state_value(&d.inner.lock())["inactivity_chip"],
        json!({"minutes": 10})
    );
    assert_eq!(reason(&d), None);
    // Sound on either channel clears the chip.
    d.feed_sound(&loud(1), t);
    d.inactivity_tick(t);
    assert!(d.state_value(&d.inner.lock())["inactivity_chip"].is_null());
    let t = silence(&d, t, 30 * 60 + 8);
    assert_eq!(reason(&d), Some("inactivity_call"));
    assert!(d.state_value(&d.inner.lock())["inactivity_chip"].is_null());
    d.feed_sound(&loud(0), t);
    d.inactivity_tick(t);
    assert_eq!(reason(&d), None);
    d.handle("record.stop", json!({}), None).await.unwrap();
}

#[tokio::test]
async fn turning_inactivity_off_clears_its_chip_and_countdown() {
    let (d, t0) = recording_in(call_reading(2, "none", 0.0, "native")).await;
    let _ = silence(&d, t0, 10 * 60 + 8);
    assert_eq!(reason(&d), Some("inactivity"));
    d.handle(
        "settings.set",
        json!({"key": "inactivity_stop_minutes", "value": 0}),
        None,
    )
    .await
    .unwrap();
    assert_eq!(reason(&d), None);
    assert!(d.state_value(&d.inner.lock())["inactivity_chip"].is_null());
    d.handle("record.stop", json!({}), None).await.unwrap();
}

#[tokio::test]
async fn unknown_call_state_shows_only_the_chip() {
    let (d, t0) = recording_in(CallReading::default()).await;
    let _ = silence(&d, t0, 31 * 60);
    assert_eq!(reason(&d), None);
    assert_eq!(
        d.state_value(&d.inner.lock())["inactivity_chip"],
        json!({"minutes": 10})
    );
    d.handle("record.stop", json!({}), None).await.unwrap();
}

#[tokio::test]
async fn no_frames_and_zero_minutes_never_stop() {
    let (d, t0) = recording_in(call_reading(2, "none", 0.0, "native")).await;
    d.inactivity_tick(t0 + Duration::from_secs(3_600));
    assert_eq!(reason(&d), None);
    d.inner.lock().settings.inactivity_stop_minutes = 0;
    let _ = silence(&d, t0, 31 * 60);
    assert_eq!(reason(&d), None);
    d.handle("record.stop", json!({}), None).await.unwrap();
}

#[tokio::test]
async fn call_end_countdown_is_not_replaced_by_inactivity() {
    let (d, t0) = recording_in(call_reading(2, "call", now_ms() as f64, "native")).await;
    d.on_call_reading(call_reading(2, "none", 0.0, "native"));
    let _ = silence(&d, t0, 11 * 60);
    assert_eq!(reason(&d), Some("call_end"));
    d.handle("record.stop", json!({}), None).await.unwrap();
}

#[tokio::test]
async fn inactivity_expiry_rechecks_the_clock_under_the_lock() {
    let (d, _) = recording_in(call_reading(2, "none", 0.0, "native")).await;
    let now = Instant::now();
    let past = now.checked_sub(Duration::from_secs(11 * 60)).unwrap();
    let generation = {
        let mut g = d.inner.lock();
        g.sound.since = Some(past);
        g.sound.last_frame = Some(now);
        d.start_countdown(&mut g, "inactivity");
        g.stopping.as_mut().unwrap().at = now - Duration::from_millis(1);
        g.stopping.as_ref().unwrap().generation
    };
    // Sound came back: expiry must not stop, and drops the countdown.
    d.inner.lock().sound.last_sound[0] = Some(now);
    d.expire(generation);
    assert!(d.inner.lock().stopping.is_none());
    assert!(
        !d.inner
            .lock()
            .recording
            .as_ref()
            .unwrap()
            .stop
            .load(Ordering::Relaxed)
    );
    let generation = {
        let mut g = d.inner.lock();
        g.sound.last_sound[0] = None;
        d.start_countdown(&mut g, "inactivity");
        g.stopping.as_mut().unwrap().at = now - Duration::from_millis(1);
        g.stopping.as_ref().unwrap().generation
    };
    d.expire(generation);
    assert!(
        d.inner
            .lock()
            .recording
            .as_ref()
            .unwrap()
            .stop
            .load(Ordering::Relaxed)
    );
}

#[tokio::test]
async fn manual_stop_cancels_countdown_and_agents_cannot_keep() {
    let d = daemon();
    d.on_call_reading(call_reading(2, "call", now_ms() as f64, "native"));
    d.handle("record.start", json!({}), None).await.unwrap();
    d.on_call_reading(call_reading(2, "none", 0.0, "native"));
    let generation = d.inner.lock().stopping.as_ref().unwrap().generation;
    for origin in ["agent", "mcp"] {
        assert_eq!(
            d.handle("record.keep", json!({"gen": generation}), Some(origin))
                .await
                .unwrap_err(),
            "not allowed for agents"
        );
    }
    d.handle(
        "record.stop",
        json!({"reason": "inactivity_chip"}),
        Some("shell"),
    )
    .await
    .unwrap();
    assert!(d.inner.lock().stopping.is_none());
    d.expire(generation);
}

#[tokio::test]
async fn transitional_recording_waits_for_meeting_id() {
    let d = daemon();
    d.on_call_reading(call_reading(2, "call", now_ms() as f64, "native"));
    d.handle("record.start", json!({}), None).await.unwrap();
    let meeting = d.inner.lock().meeting_id.take().unwrap();
    d.on_call_reading(call_reading(2, "none", 0.0, "native"));
    assert!(d.inner.lock().stopping.is_none());
    {
        let mut g = d.inner.lock();
        g.meeting_id = Some(meeting);
        Daemon::adopt_call(&mut g, false);
        d.update_call_end(&mut g);
        assert_eq!(g.stopping.as_ref().unwrap().reason, "call_end");
    }
    d.handle("record.stop", json!({}), None).await.unwrap();
}

#[tokio::test]
async fn call_window_class_is_private_to_agents_and_local_broadcasts() {
    let d = daemon();
    let mut reading = call_reading(2, "call", now_ms() as f64, "native");
    reading.window_state = "bound".into();
    reading.window_class = "Private class".into();
    d.on_call_reading(reading);
    assert_eq!(
        d.handle("state.get", json!({}), None).await.unwrap()["call_window"]["class"],
        "Private class"
    );
    for origin in ["agent", "mcp"] {
        let state = d
            .handle("state.get", json!({}), Some(origin))
            .await
            .unwrap();
        assert_eq!(state["call_window"]["class"], "");
    }
    local_interview(&d).await;
    let mut events = d.subscribe();
    d.emit_state(&d.inner.lock());
    let event = events.recv().await.unwrap();
    assert_eq!(event["call_window"]["class"], "");
    for origin in ["agent", "mcp"] {
        assert_eq!(
            d.handle("state.get", json!({}), Some(origin))
                .await
                .unwrap()["call_window"]["class"],
            ""
        );
    }
}

#[tokio::test]
async fn lifecycle_logs_omit_titles_meeting_ids_and_window_ids() {
    if std::env::var_os("MEETINGAI_LOG_TEST_CHILD").is_none() {
        let output = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "daemon::session::command_tests::lifecycle_logs_omit_titles_meeting_ids_and_window_ids"])
                .env("MEETINGAI_LOG_TEST_CHILD", "1")
                .output()
                .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stdout)
        );
        return;
    }
    struct LogWriter(Arc<Mutex<Vec<u8>>>);
    impl std::io::Write for LogWriter {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0.lock().extend_from_slice(bytes);
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let logs = Arc::new(Mutex::new(Vec::new()));
    let writer = Arc::clone(&logs);
    let subscriber = tracing_subscriber::fmt()
        .with_ansi(false)
        .without_time()
        .with_writer(move || LogWriter(Arc::clone(&writer)))
        .finish();
    let _guard = tracing::subscriber::set_default(subscriber);
    let d = daemon();
    let mut reading = call_reading(2, "call", now_ms() as f64, "native");
    reading.window = "0xSecretWindow".into();
    d.on_call_reading(reading);
    d.handle(
        "record.start",
        json!({"title": "Secret roadmap"}),
        Some("Secret origin"),
    )
    .await
    .unwrap();
    let meeting = d.inner.lock().meeting_id.clone().unwrap();
    d.on_call_reading(call_reading(2, "none", 0.0, "native"));
    // Client-chosen text never reaches the logged reason or origin.
    d.handle(
        "record.stop",
        json!({"reason": "Secret client reason"}),
        Some("shell"),
    )
    .await
    .unwrap();
    for reason in [json!("call"), json!("Secret client reason")] {
        let other = daemon();
        other
            .handle("record.start", json!({"reason": reason}), None)
            .await
            .unwrap();
    }
    let other = daemon();
    other.on_call_reading(classed_call("teams"));
    other.handle("record.start", json!({}), None).await.unwrap();
    other.on_call_reading(classed_call("chrome"));
    let output = String::from_utf8(logs.lock().clone()).unwrap();
    assert!(
        output.contains("record_start") && output.contains("record_stop"),
        "{output}"
    );
    assert!(output.contains("origin=\"shell\""), "{output}");
    let starts: Vec<_> = output
        .lines()
        .filter(|line| line.contains("event=\"record_start\""))
        .collect();
    assert_eq!(starts.len(), 4, "{output}");
    assert!(starts[0].contains("reason=\"user\""), "{output}");
    assert!(starts[1].contains("reason=\"call\""), "{output}");
    assert!(starts[2].contains("reason=\"user\""), "{output}");
    assert!(output.contains("reason=\"new_call\""), "{output}");
    assert!(
        output.contains("reason=\"other\"") && output.contains("origin=\"other\""),
        "{output}"
    );
    for secret in [
        "Secret roadmap",
        "0xSecretWindow",
        "Secret client",
        "Secret origin",
        meeting.as_str(),
    ] {
        assert!(!output.contains(secret), "{output}");
    }
}

/// A recording that began `back` seconds ago, now paused.
async fn paused_recording(back: u64) -> (Arc<Daemon>, String) {
    let d = daemon();
    d.handle("record.start", json!({}), None).await.unwrap();
    d.inner.lock().recording.as_mut().unwrap().started = Instant::now() - Duration::from_secs(back);
    d.handle("record.pause", json!({"on": true}), None)
        .await
        .unwrap();
    let meeting = d.inner.lock().meeting_id.clone().unwrap();
    (d, meeting)
}

fn spoken(text: &str, start: f64, is_final: bool) -> LiveEvent {
    LiveEvent::Transcript(TranscriptLine {
        channel: 1,
        speaker: None,
        text: text.into(),
        is_final,
        speech_final: is_final,
        start,
        end: start + 1.0,
    })
}

async fn watch_profile(d: &Arc<Daemon>) {
    for cmd in ["profiles.save", "profiles.select"] {
        d.handle(cmd, json!({"name": "Signal desk"}), None)
            .await
            .unwrap();
    }
    set_watch_words(d, &["comet", "moon"]).await;
}

async fn set_watch_words(d: &Arc<Daemon>, words: &[&str]) {
    let rules: Vec<_> = words
        .iter()
        .map(|word| {
            json!({
                "words": [word],
                "severity": "warning",
                "message": format!("Check the {word} signal"),
                "suggestion": "Inspect the relay"
            })
        })
        .collect();
    d.handle(
        "profiles.set_watch_rules",
        json!({"name": "Signal desk", "rules": rules}),
        None,
    )
    .await
    .unwrap();
}

fn watch_alerts(rx: &mut broadcast::Receiver<Value>) -> Vec<Value> {
    std::iter::from_fn(|| rx.try_recv().ok())
        .filter(|event| event["event"] == "watch.alert")
        .collect()
}

#[tokio::test]
async fn watch_final_line_emits_once_and_never_calls_provider() {
    let d = daemon();
    watch_profile(&d).await;
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let endpoint = format!("http://{}/test", listener.local_addr().unwrap());
    let provider = d
        .handle(
            "providers.add",
            json!({"preset": "lm-studio", "endpoint": endpoint}),
            None,
        )
        .await
        .unwrap();
    d.handle(
        "settings.set",
        json!({"key": "chat_provider", "value": provider["id"]}),
        None,
    )
    .await
    .unwrap();
    d.handle("record.start", json!({}), None).await.unwrap();
    let mut rx = d.subscribe();
    d.handle_live_event(spoken("A comet is visible.", 1.0, false));
    assert!(watch_alerts(&mut rx).is_empty());
    d.handle_live_event(spoken("A comet is visible.", 1.0, true));
    let alerts = watch_alerts(&mut rx);
    let row = {
        let g = d.inner.lock();
        g.transcript.last().unwrap().id.clone().unwrap()
    };
    assert_eq!(
        alerts,
        [json!({
            "event": "watch.alert",
            "line": row,
            "severity": "warning",
            "message": "Check the comet signal",
            "suggestion": "Inspect the relay"
        })]
    );
    d.handle_live_event(spoken("A second comet is visible.", 3.0, true));
    assert!(watch_alerts(&mut rx).is_empty());
    tokio::task::yield_now().await;
    assert_eq!(
        listener.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
}

#[tokio::test]
async fn watch_deselecting_or_deleting_the_profile_clears_rules() {
    for (cmd, name) in [("profiles.select", ""), ("profiles.delete", "Signal desk")] {
        let d = daemon();
        watch_profile(&d).await;
        let mut rx = d.subscribe();
        d.handle_live_event(spoken("A comet is visible.", 1.0, true));
        assert_eq!(watch_alerts(&mut rx).len(), 1);
        d.handle(cmd, json!({"name": name}), None).await.unwrap();
        d.handle_live_event(spoken("The moon is visible.", 3.0, true));
        assert!(watch_alerts(&mut rx).is_empty());
    }
}

#[tokio::test]
async fn watch_edited_rules_apply_to_the_next_line() {
    let d = daemon();
    watch_profile(&d).await;
    let mut rx = d.subscribe();
    d.handle_live_event(spoken("I see a comet.", 1.0, true));
    assert_eq!(watch_alerts(&mut rx).len(), 1);
    set_watch_words(&d, &["planet"]).await;
    d.handle_live_event(spoken("I see a moon and a planet.", 3.0, true));
    let alerts = watch_alerts(&mut rx);
    assert_eq!(alerts.len(), 1);
    assert_eq!(alerts[0]["message"], "Check the planet signal");
}

fn line_texts(d: &Arc<Daemon>, meeting: &str) -> Vec<String> {
    let g = d.inner.lock();
    let mut q =
        g.db.connection()
            .prepare("SELECT text FROM meeting_lines WHERE meeting_id=?1 ORDER BY start_time")
            .unwrap();
    q.query_map([meeting], |r| r.get(0))
        .unwrap()
        .map(Result::unwrap)
        .collect()
}

fn drain_names(rx: &mut tokio::sync::broadcast::Receiver<Value>) -> Vec<String> {
    let mut names = Vec::new();
    while let Ok(e) = rx.try_recv() {
        names.push(e["event"].as_str().unwrap_or_default().to_owned());
    }
    names
}

#[tokio::test]
async fn pause_is_refused_when_idle_and_for_agents() {
    let d = daemon();
    assert_eq!(
        d.handle("record.pause", json!({"on": true}), None)
            .await
            .unwrap_err(),
        "Not recording"
    );
    d.handle("record.start", json!({}), None).await.unwrap();
    for origin in ["agent", "mcp"] {
        assert_eq!(
            d.handle("record.pause", json!({"on": true}), Some(origin))
                .await
                .unwrap_err(),
            "not allowed for agents"
        );
    }
    d.handle("record.stop", json!({}), None).await.unwrap();
}

#[tokio::test]
async fn paused_speech_after_the_pause_point_is_dropped_before_it_kept() {
    let (d, meeting) = paused_recording(60).await;
    let mut rx = d.subscribe();
    let state = d.handle("state.get", json!({}), None).await.unwrap();
    assert_eq!(state["paused"], true);
    assert!(state["paused_at"].as_i64().unwrap() > 0);
    // A delayed final for speech before the pause is kept; speech after it is not.
    d.handle_live_event(spoken("said before the pause", 10.0, true));
    d.handle_live_event(spoken("said during the pause", 70.0, false));
    d.handle_live_event(spoken("said during the pause", 70.0, true));
    assert_eq!(line_texts(&d, &meeting), ["said before the pause"]);
    let names = drain_names(&mut rx);
    assert_eq!(
        names.iter().filter(|n| *n == "transcript.final").count(),
        1,
        "{names:?}"
    );
    assert!(
        !names.iter().any(|n| n == "transcript.partial"),
        "{names:?}"
    );
    // No rolling notes while paused.
    assert!(d.inner.lock().rolling.is_empty());
    // Resumed: the same meeting, and new speech is kept again.
    let state = d
        .handle("record.pause", json!({"on": false}), None)
        .await
        .unwrap();
    assert_eq!(state["paused"], false);
    assert_eq!(state["meeting"], meeting.as_str());
    d.handle_live_event(spoken("said after resuming", 61.0, true));
    assert_eq!(
        line_texts(&d, &meeting),
        ["said before the pause", "said after resuming"]
    );
    d.handle("record.stop", json!({}), None).await.unwrap();
}

#[tokio::test]
async fn stop_while_paused_keeps_only_speech_before_the_pause_and_excludes_it_from_duration() {
    let (d, meeting) = paused_recording(60).await;
    // Twenty seconds of pause before the stop.
    {
        let mut g = d.inner.lock();
        let r = g.recording.as_mut().unwrap();
        let p = r.paused_at.as_mut().unwrap();
        p.0 -= Duration::from_secs(20);
        r.started -= Duration::from_secs(20);
    }
    d.handle("record.stop", json!({}), None).await.unwrap();
    // Results drained after the stop, while still paused.
    d.handle_live_event(spoken("last words before the pause", 30.0, true));
    d.handle_live_event(spoken("words during the pause", 65.0, true));
    d.finish_recording(&meeting).await;
    assert_eq!(line_texts(&d, &meeting), ["last words before the pause"]);
    let duration: i64 = d
        .inner
        .lock()
        .db
        .connection()
        .query_row(
            "SELECT duration_seconds FROM meetings WHERE id=?1",
            [&meeting],
            |r| r.get(0),
        )
        .unwrap();
    assert!((59..=61).contains(&duration), "{duration}");
}

#[tokio::test]
async fn pause_clears_inactivity_and_a_call_end_still_stops_with_a_pause_free_duration() {
    // A call-end countdown running when the pause begins.
    let d = daemon();
    d.on_call_reading(call_reading(2, "call", now_ms() as f64, "native"));
    d.handle("record.start", json!({}), None).await.unwrap();
    d.inner.lock().recording.as_mut().unwrap().started -= Duration::from_secs(40);
    d.on_call_reading(call_reading(2, "none", 0.0, "native"));
    d.handle("record.pause", json!({"on": true}), None)
        .await
        .unwrap();
    assert_eq!(reason(&d), Some("call_end"));
    let meeting = d.inner.lock().meeting_id.clone().unwrap();
    {
        let mut g = d.inner.lock();
        let r = g.recording.as_mut().unwrap();
        r.paused_at.as_mut().unwrap().0 -= Duration::from_secs(30);
        r.started -= Duration::from_secs(30);
        g.stopping.as_mut().unwrap().at = Instant::now() - Duration::from_millis(1);
    }
    let generation = d.inner.lock().stopping.as_ref().unwrap().generation;
    d.expire(generation);
    assert!(
        d.inner
            .lock()
            .recording
            .as_ref()
            .unwrap()
            .stop
            .load(Ordering::Relaxed)
    );
    d.finish_recording(&meeting).await;
    let duration: i64 = d
        .inner
        .lock()
        .db
        .connection()
        .query_row(
            "SELECT duration_seconds FROM meetings WHERE id=?1",
            [&meeting],
            |r| r.get(0),
        )
        .unwrap();
    assert!((39..=41).contains(&duration), "{duration}");

    // A call that ends during the pause; no inactivity countdown while paused.
    let d = daemon();
    d.on_call_reading(call_reading(2, "none", 0.0, "native"));
    d.handle("record.start", json!({}), None).await.unwrap();
    let now = Instant::now();
    {
        let mut g = d.inner.lock();
        g.sound.since = Some(now - Duration::from_secs(11 * 60));
        g.sound.last_frame = Some(now);
        d.start_countdown(&mut g, "inactivity");
    }
    d.handle("record.pause", json!({"on": true}), None)
        .await
        .unwrap();
    assert_eq!(reason(&d), None);
    d.inactivity_tick(now);
    assert_eq!(reason(&d), None);
    d.on_call_reading(call_reading(2, "call", now_ms() as f64, "native"));
    d.on_call_reading(call_reading(2, "none", 0.0, "native"));
    // The call adopted during the pause ends: its countdown still stops the meeting.
    assert_eq!(reason(&d), Some("call_end"));
    let generation = {
        let mut g = d.inner.lock();
        g.stopping.as_mut().unwrap().at = Instant::now() - Duration::from_millis(1);
        g.stopping.as_ref().unwrap().generation
    };
    d.expire(generation);
    assert!(
        d.inner
            .lock()
            .recording
            .as_ref()
            .unwrap()
            .stop
            .load(Ordering::Relaxed)
    );
}

#[tokio::test]
async fn no_screenshots_while_paused_and_the_next_one_has_pause_free_time() {
    let (d, meeting) = paused_recording(100).await;
    assert_eq!(
        d.handle("screenshot.capture", json!({}), None)
            .await
            .unwrap_err(),
        "Recording is paused"
    );
    assert_eq!(
        d.handle(
            "chat.send",
            json!({"text": "What is shown?", "screenshot": true}),
            None
        )
        .await
        .unwrap_err(),
        "Recording is paused"
    );
    // Automatic screenshots are not eligible while paused.
    assert_eq!(
        Daemon::auto_eligible(&d.inner.lock(), &Target::Window(String::new()), true),
        Err("paused")
    );
    // A chat capture that spans the resume is dropped.
    let gen_before = d.inner.lock().pause_gen;
    {
        let mut g = d.inner.lock();
        let r = g.recording.as_mut().unwrap();
        r.paused_at.as_mut().unwrap().0 -= Duration::from_secs(50);
    }
    d.handle("record.pause", json!({"on": false}), None)
        .await
        .unwrap();
    assert_ne!(d.inner.lock().pause_gen, gen_before);
    // Pause-free time: 100 s recorded, 50 s of it paused.
    let at = {
        let g = d.inner.lock();
        g.meeting_offset + g.recording.as_ref().unwrap().active().as_secs_f64()
    };
    assert!((49.0..52.0).contains(&at), "{at}");
    let _ = meeting;
    d.handle("record.stop", json!({}), None).await.unwrap();
}

#[test]
fn cloud_covers_every_chat_fallback_and_the_actual_speech_destination() {
    use crate::ai::catalog::custom::CustomProvider;
    let ollama = ProviderConfig::new("ollama", "", "llama3");
    let cli = ProviderConfig::new("claude-sub", "", "");
    let remote = ProviderConfig::new("openai", "", "gpt");
    assert!(!chat_leaves(&[]), "an empty chain is not cloud");
    assert!(!chat_leaves(std::slice::from_ref(&ollama)));
    assert!(chat_leaves(&[cli]), "a subscription CLI leaves the machine");
    assert!(chat_leaves(&[ollama, remote]), "a remote fallback counts");
    assert!(!speech_leaves(&ProviderConfig::new(
        "parakeet-local",
        "",
        ""
    )));
    assert!(speech_leaves(&ProviderConfig::new(
        "deepgram-stt",
        "",
        "nova-3"
    )));
    let stream = |url: &str| {
        let mut c = ProviderConfig::new("custom-speech", "", "m");
        c.custom = Some(CustomProvider {
            streaming: true,
            stream_url: url.into(),
            ..CustomProvider::default()
        });
        c
    };
    assert!(!speech_leaves(&stream("ws://127.0.0.1:9000/listen")));
    assert!(speech_leaves(&stream("wss://speech.example.com/listen")));
}

#[tokio::test]
async fn cloud_stays_on_while_a_turn_holds_a_remote_chain() {
    let d = daemon();
    {
        let mut g = d.inner.lock();
        g.meeting_id = Some("m".into());
        g.recording = Some(Recording {
            started: Instant::now(),
            since_ms: 0,
            stop: Arc::new(AtomicBool::new(false)),
            speech: Some(ProviderConfig::new("parakeet-local", "", "")),
            local: false,
            for_call: false,
            call_class: String::new(),
            call_identity: None,
            kept: false,
            handled_since: None,
            paused_at: None,
            paused: Duration::ZERO,
            pause: crate::audio::microphone::PauseGate::new(),
            signal: false,
            pre: None,
            ended: None,
            start_waiting: false,
        });
    }
    // Local-only now: the settings alone say local.
    d.local_only.store(true, Ordering::Relaxed);
    assert_eq!(d.state_value(&d.inner.lock())["cloud"], false);
    let turn = RemoteTurn::new(&d.remote_turns);
    assert_eq!(d.state_value(&d.inner.lock())["cloud"], true);
    drop(turn);
    assert_eq!(d.state_value(&d.inner.lock())["cloud"], false);
}

#[tokio::test]
async fn catch_up_text_never_reaches_another_meeting_or_a_cancelled_epoch() {
    let d = daemon();
    d.handle("record.start", json!({}), None).await.unwrap();
    let meeting = d.inner.lock().meeting_id.clone().unwrap();
    let epoch = d.send_epoch.load(Ordering::Relaxed);
    let bound = |m: &str, e: u64| protocol::ChatSend {
        text: "Catch me up on the last 5 minutes".into(),
        bound: Some((m.to_owned(), e)),
        ..Default::default()
    };
    assert_eq!(
        d.chat_send(bound("another-meeting", epoch), false)
            .await
            .unwrap_err(),
        "The meeting changed; ask again."
    );
    let cancelled = d
        .chat_send(bound(&meeting, epoch + 1), false)
        .await
        .unwrap();
    assert_eq!(cancelled["cancelled"], true);
    d.handle("record.stop", json!({}), None).await.unwrap();
}

/// A finished, shareable meeting in a series with one open action (#133).
fn write_meeting(d: &Arc<Daemon>, lines: &[&str]) -> (String, String) {
    let series = items::series_create(d.inner.lock().db.connection(), "Orbit").unwrap();
    let meeting = ask_meeting(
        d,
        "Orbit sync",
        "2026-01-01 10:00:00",
        "notes",
        lines,
        Some(&series),
    );
    let item = items::insert(
        d.inner.lock().db.connection(),
        &items::NewItem {
            meeting_id: &meeting,
            series_id: Some(&series),
            kind: "action",
            text: "Send the plan",
            ..Default::default()
        },
    )
    .unwrap();
    (meeting, item)
}

#[tokio::test]
async fn agent_writes_are_refused_while_the_switch_is_off() {
    let d = daemon();
    let (meeting, item) = write_meeting(&d, &[]);
    for origin in ["agent", "mcp"] {
        for (cmd, args) in [
            ("items.update", json!({"id": "nope", "status": "done"})),
            ("items.update", json!({"id": item, "status": "done"})),
            ("items.update", json!({"id": item, "filed": "http://x"})),
            ("items.create", json!({"meeting": 7})),
            (
                "speakers.rename",
                json!({"meeting": meeting, "key": "bad", "name": "Ada"}),
            ),
            (
                "items.create",
                json!({"meeting": meeting, "kind": "action", "text": "x"}),
            ),
            (
                "speakers.rename",
                json!({"meeting": meeting, "key": "0", "name": "Ada"}),
            ),
        ] {
            let err = d.handle(cmd, args, Some(origin)).await.unwrap_err();
            assert_eq!(err, AGENT_WRITES_OFF, "{origin} {cmd}");
        }
    }
    // The owner's path is unchanged.
    d.handle("items.update", json!({"id": item, "status": "done"}), None)
        .await
        .unwrap();
    d.handle(
        "items.create",
        json!({"meeting": meeting, "kind": "decision", "text": "Go"}),
        None,
    )
    .await
    .unwrap();
    assert_eq!(
        items::list(
            d.inner.lock().db.connection(),
            items::Scope::Meeting(&meeting),
            None
        )
        .unwrap()
        .len(),
        2
    );
}

#[tokio::test]
async fn agents_update_create_and_rename_with_the_switch_on() {
    let d = daemon();
    let (meeting, item) = write_meeting(&d, &[]);
    d.inner.lock().settings.mcp_allow_write = true;
    let mut events = d.subscribe();
    let agent = |cmd: &'static str, args: Value| {
        let d = d.clone();
        async move { d.handle(cmd, args, Some("agent")).await }
    };
    let updated = agent(
        "items.update",
        json!({"id": item, "status": "done", "owner": "Ann", "due": "Friday",
                   "text": "Send the final plan", "filed": "https://example.test/issues/7"}),
    )
    .await
    .unwrap();
    assert_eq!(updated["status"], "done");
    assert_eq!(updated["owner"], "Ann");
    assert_eq!(updated["due"], "Friday");
    assert_eq!(updated["text"], "Send the final plan");
    assert_eq!(updated["filed"], "https://example.test/issues/7");
    assert_eq!(
        events.recv().await.unwrap(),
        json!({"event": "items.updated", "meeting": meeting})
    );
    let cleared = d
        .handle(
            "items.update",
            json!({"id": item, "filed": ""}),
            Some("mcp"),
        )
        .await
        .unwrap();
    assert_eq!(cleared["filed"], Value::Null);
    let _ = events.recv().await.unwrap();

    let created = agent(
        "items.create",
        json!({"meeting": meeting, "kind": "action", "text": "Book a room", "owner": "Bo"}),
    )
    .await
    .unwrap();
    assert_eq!(
        events.recv().await.unwrap(),
        json!({"event": "items.updated", "meeting": meeting})
    );
    let listed = d
        .handle("items.list", json!({"meeting": meeting}), None)
        .await
        .unwrap();
    let row = listed
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["id"] == created["id"])
        .unwrap();
    assert_eq!(row, &created);
    assert_eq!(created["draft"], false);
    assert!(created["series_id"].is_string());
    assert_eq!(created["series_id"], listed[0]["series_id"]);
    assert_eq!(created["source_line"], Value::Null);
    assert_eq!(created["origin_item"], Value::Null);

    for (cmd, args, want) in [
        (
            "items.create",
            json!({"meeting": "nope", "kind": "action", "text": "x"}),
            "No such meeting.",
        ),
        ("items.update", json!({"id": "nope"}), "No such item."),
        (
            "speakers.rename",
            json!({"key": "0", "name": "Ada"}),
            "Give the meeting.",
        ),
    ] {
        assert_eq!(agent(cmd, args).await.unwrap_err(), want, "{cmd}");
    }
    let renamed = agent(
        "speakers.rename",
        json!({"meeting": meeting, "key": "0", "name": "Ada"}),
    )
    .await
    .unwrap();
    assert_eq!(renamed["name"], "Ada");
    assert_eq!(
        events.recv().await.unwrap(),
        json!({"event": "speakers.renamed", "meeting": meeting, "key": "0", "name": "Ada"})
    );
    assert_eq!(
        meetings::speaker_names(d.inner.lock().db.connection(), &meeting).unwrap()["0"],
        "Ada"
    );
}

#[tokio::test]
async fn agent_writes_refuse_private_meetings_extra_fields_and_bad_values() {
    let d = daemon();
    let (meeting, item) = write_meeting(&d, &[]);
    let local = ask_meeting(&d, "Local", "2026-02-01 10:00:00", "n", &[], None);
    let undecided = ask_meeting(&d, "Undecided", "2026-03-01 10:00:00", "n", &[], None);
    let (local_item, undecided_item) = {
        let mut g = d.inner.lock();
        g.settings.mcp_allow_write = true;
        let c = g.db.connection();
        let cand = candidates::create(c, "Avery Example").unwrap();
        candidates::link_meeting(c, &cand.id, &local).unwrap();
        candidates::set_local_only(c, &cand.id, true).unwrap();
        let add = |m: &str| {
            items::insert(
                c,
                &items::NewItem {
                    meeting_id: m,
                    kind: "action",
                    text: "x",
                    ..Default::default()
                },
            )
            .unwrap()
        };
        let ids = (add(&local), add(&undecided));
        // The session expects another candidate for its active meeting: undecided.
        g.meeting_id = Some(undecided.clone());
        g.candidate = Some("someone-else".into());
        ids
    };
    let local_only = "This meeting is local-only";
    let refused = [
        (
            json!({"id": local_item, "status": "done"}),
            "items.update",
            local_only,
        ),
        (
            json!({"id": undecided_item, "status": "done"}),
            "items.update",
            local_only,
        ),
        (
            json!({"meeting": local, "kind": "action", "text": "x"}),
            "items.create",
            local_only,
        ),
        (
            json!({"meeting": local, "key": "0", "name": "Ada"}),
            "speakers.rename",
            local_only,
        ),
        // The gates come before value checks: privacy, then keys, beat a bad value.
        (
            json!({"id": local_item, "filed": "http://x"}),
            "items.update",
            local_only,
        ),
        (
            json!({"meeting": local, "key": "bad", "name": "Ada"}),
            "speakers.rename",
            local_only,
        ),
        (
            json!({"id": item, "filed": "http://x", "origin_item": "x"}),
            "items.update",
            "Agents cannot set origin_item.",
        ),
        (
            json!({"meeting": meeting, "kind": 5, "text": "x", "series": "s"}),
            "items.create",
            "Agents cannot set series.",
        ),
        (
            json!({"id": item, "origin_item": item}),
            "items.update",
            "Agents cannot set origin_item.",
        ),
        (
            json!({"id": item, "status": "done", "extra": 1}),
            "items.update",
            "Agents cannot set extra.",
        ),
        (
            json!({"meeting": meeting, "kind": "action", "text": "x", "series": "s"}),
            "items.create",
            "Agents cannot set series.",
        ),
        (
            json!({"meeting": meeting, "key": "0", "name": "Ada", "x": 1}),
            "speakers.rename",
            "Agents cannot set x.",
        ),
        (
            json!({"id": item, "status": "dropped"}),
            "items.update",
            "The status must be open or done.",
        ),
        (
            json!({"meeting": meeting, "kind": "risk", "text": "x"}),
            "items.create",
            "The kind must be action, decision or question.",
        ),
        (
            json!({"id": item, "text": "a".repeat(501)}),
            "items.update",
            "The text must be 1 to 500 characters.",
        ),
        (
            json!({"id": item, "text": "  "}),
            "items.update",
            "The text must be 1 to 500 characters.",
        ),
        (
            json!({"id": item, "owner": "a".repeat(121)}),
            "items.update",
            "The owner and due date must be at most 120 characters.",
        ),
        (
            json!({"id": item, "filed": "http://x"}),
            "items.update",
            FILED_LINK,
        ),
        (
            json!({"id": item, "filed": "javascript:x"}),
            "items.update",
            FILED_LINK,
        ),
        (
            json!({"id": item, "filed": "https://a b"}),
            "items.update",
            FILED_LINK,
        ),
    ];
    for (args, cmd, want) in refused {
        let err = d
            .handle(cmd, args.clone(), Some("agent"))
            .await
            .unwrap_err();
        assert_eq!(err, want, "{cmd} {args}");
    }
    // The filed rule applies to the owner too; the agent limits do not.
    assert_eq!(
        d.handle(
            "items.update",
            json!({"id": item, "filed": "http://x"}),
            None
        )
        .await
        .unwrap_err(),
        FILED_LINK
    );
    let long = "a".repeat(600);
    let owner = d
        .handle("items.update", json!({"id": item, "text": long}), None)
        .await
        .unwrap();
    assert_eq!(owner["text"], long);
    let obsidian = d
        .handle(
            "items.update",
            json!({"id": item, "filed": "obsidian://open?file=Tasks"}),
            None,
        )
        .await
        .unwrap();
    assert_eq!(obsidian["filed"], "obsidian://open?file=Tasks");
}

#[tokio::test]
async fn agent_writes_in_an_interview_pass_the_guard() {
    let d = daemon();
    let (meeting, item) = write_meeting(&d, &["I am a strong candidate for this"]);
    ask_meeting(
        &d,
        "Other",
        "2026-02-01 10:00:00",
        "n",
        &["I have a red flag story"],
        None,
    );
    {
        let mut g = d.inner.lock();
        g.settings.mcp_allow_write = true;
        let c = g.db.connection();
        let cand = candidates::create(c, "Avery Example").unwrap();
        candidates::link_meeting(c, &cand.id, &meeting).unwrap();
    }
    for field in ["text", "owner", "due"] {
        let err = d
            .handle(
                "items.update",
                json!({"id": item, field: "a strong candidate"}),
                Some("agent"),
            )
            .await
            .unwrap_err();
        assert_eq!(err, guard::WITHHELD, "{field}");
    }
    // A quote the candidate said in this meeting is their words.
    d.handle(
        "items.update",
        json!({"id": item, "text": "Follow up on \"a strong candidate for this\""}),
        Some("agent"),
    )
    .await
    .unwrap();
    // A quote said only in another meeting is not.
    let err = d
        .handle(
            "items.create",
            json!({"meeting": meeting, "kind": "action", "text": "Ask about \"a red flag story\""}),
            Some("agent"),
        )
        .await
        .unwrap_err();
    assert_eq!(err, guard::WITHHELD);
}

#[tokio::test]
async fn agent_writes_pass_the_guard_in_interviewer_mode_without_a_candidate() {
    let d = daemon();
    let (meeting, _) = write_meeting(&d, &["hello"]);
    d.inner.lock().settings.mcp_allow_write = true;
    set_saved_mode(&d, &meeting, MeetingMode::Interviewer);
    let create = json!({"meeting": meeting, "kind": "action", "text": "a strong candidate"});
    let err = d
        .handle("items.create", create, Some("agent"))
        .await
        .unwrap_err();
    assert_eq!(err, guard::WITHHELD);

    // The link of a filed item is text too.
    let create = json!({"meeting": meeting, "kind": "action", "text": "send the task"});
    let item = d.handle("items.create", create, None).await.unwrap();
    let filed = |link: &str| json!({"id": item["id"], "filed": link});
    let err = d
        .handle(
            "items.update",
            filed("https://example.test/strong-candidate"),
            Some("agent"),
        )
        .await
        .unwrap_err();
    assert_eq!(err, guard::WITHHELD);
    d.handle(
        "items.update",
        filed("https://example.test/issues/7"),
        Some("agent"),
    )
    .await
    .unwrap();
}

#[tokio::test]
async fn agent_writes_pass_the_guard_after_a_switch_to_interviewer_mode() {
    let d = daemon();
    let (meeting, _) = write_meeting(&d, &["hello"]);
    let create = json!({"meeting": meeting, "kind": "action", "text": "a strong candidate"});
    {
        let mut g = d.inner.lock();
        g.settings.mcp_allow_write = true;
        g.settings.meeting_mode = MeetingMode::Interviewer;
        g.meeting_id = Some(meeting);
    }
    let err = d
        .handle("items.create", create.clone(), Some("agent"))
        .await
        .unwrap_err();
    assert_eq!(err, guard::WITHHELD);
    // The recording's end changes nothing: the meeting was saved as General (#226).
    d.inner.lock().meeting_id = None;
    let after = d
        .handle("items.create", create.clone(), Some("agent"))
        .await;
    assert_eq!(after.unwrap_err(), guard::WITHHELD);
    let plain = json!({"meeting": create["meeting"], "kind": "action", "text": "send the agenda"});
    d.handle("items.create", plain, Some("agent"))
        .await
        .unwrap();
    // Only the user can leave the mode.
    d.inner.lock().settings.meeting_mode = MeetingMode::General;
    d.handle("items.create", create, Some("agent"))
        .await
        .unwrap();
}

#[tokio::test]
async fn an_agents_speaker_name_in_an_interview_passes_the_guard() {
    let d = daemon();
    let (meeting, _) = write_meeting(&d, &["hello"]);
    {
        let mut g = d.inner.lock();
        g.settings.mcp_allow_write = true;
        let c = g.db.connection();
        let cand = candidates::create(c, "Avery Example").unwrap();
        candidates::link_meeting(c, &cand.id, &meeting).unwrap();
    }
    let rename = |name: &str| json!({"meeting": meeting, "key": "0", "name": name});
    let err = d
        .handle("speakers.rename", rename("Guest 3/10"), Some("agent"))
        .await
        .unwrap_err();
    assert_eq!(err, guard::WITHHELD);
    d.handle("speakers.rename", rename("Avery Example"), Some("agent"))
        .await
        .unwrap();
    // The owner may set any name.
    d.handle("speakers.rename", rename("Guest 3/10"), None)
        .await
        .unwrap();
}

#[tokio::test]
async fn the_chat_about_a_reopened_interviewer_mode_meeting_passes_the_guard() {
    let d = daemon();
    let m = ask_meeting(
        &d,
        "Kestrel interview",
        "2026-01-01 10:00:00",
        "kestrel notes",
        &["kestrel answer"],
        None,
    );
    set_saved_mode(&d, &m, MeetingMode::Interviewer);
    let _request = reply_test_provider(
        &d,
        "previous answer contained an assessment",
        "A strong candidate: hire.",
        Duration::ZERO,
    )
    .await;
    assert_eq!(d.inner.lock().settings.meeting_mode, MeetingMode::General);
    d.handle("session.restore", json!({"id": m}), None)
        .await
        .unwrap();
    let mut events = d.subscribe();
    d.handle("chat.send", json!({"text": "How did it go?"}), None)
        .await
        .unwrap();
    let event = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let event = events.recv().await.unwrap();
            if event["event"] == "answer.done" || event["event"] == "answer.error" {
                return event;
            }
        }
    })
    .await
    .expect("the answer never ended");
    assert_eq!(event["event"], "answer.error", "{event}");
    assert_eq!(event["message"], guard::WITHHELD);
}

#[tokio::test]
async fn answers_are_guarded_by_the_open_meeting_or_the_open_chat() {
    let d = daemon();
    let mut meetings = Vec::new();
    for (mode, guarded) in [
        (MeetingMode::Interviewer, true),
        (MeetingMode::General, false),
        (MeetingMode::Interview, false),
    ] {
        let m = ask_meeting(&d, "Orbit", "2026-01-01 10:00:00", "n", &["hello"], None);
        set_saved_mode(&d, &m, mode);
        d.handle("session.restore", json!({"id": m}), None)
            .await
            .unwrap();
        assert_eq!(
            Daemon::answers_guarded(&d.inner.lock()),
            guarded,
            "{mode:?}"
        );
        meetings.push((m, mode, guarded));
    }
    d.handle("session.new", json!({}), None).await.unwrap();
    assert!(!Daemon::answers_guarded(&d.inner.lock()));
    for (m, mode, guarded) in meetings {
        d.handle("session.new", json!({}), None).await.unwrap();
        let chat = {
            let mut g = d.inner.lock();
            let chat = seed_finished_chat(&mut g, "What about the orbit?");
            g.db.connection()
                .execute(
                    "INSERT INTO meeting_conversations(meeting_id,conversation_id) VALUES(?1,?2)",
                    [&m, &chat],
                )
                .unwrap();
            chat
        };
        d.handle("session.new", json!({}), None).await.unwrap();
        d.handle("session.restore", json!({"id": chat}), None)
            .await
            .unwrap();
        let g = d.inner.lock();
        assert!(g.resume_meeting.is_none());
        assert_eq!(g.chat.conversation_id(), Some(chat.as_str()));
        assert_eq!(Daemon::answers_guarded(&g), guarded, "{mode:?}");
        assert!(
            !Daemon::guarded(&g),
            "consent does not follow the saved mode"
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agent_write_reads_the_switch_under_its_own_lock() {
    let d = daemon();
    let (meeting, _) = write_meeting(&d, &[]);
    d.inner.lock().settings.mcp_allow_write = true;
    let write = {
        let mut g = d.inner.lock();
        let writer = d.clone();
        let write = tokio::spawn(async move {
            writer
                .handle(
                    "items.create",
                    json!({"meeting": meeting, "kind": "action", "text": "x"}),
                    Some("agent"),
                )
                .await
        });
        // The write waits for the lock; the switch goes off before it gets it.
        std::thread::sleep(Duration::from_millis(200));
        g.settings.mcp_allow_write = false;
        write
    };
    assert_eq!(write.await.unwrap().unwrap_err(), AGENT_WRITES_OFF);
}

#[test]
fn transcript_and_question_bank_cannot_close_their_blocks() {
    let d = daemon();
    let mut g = d.inner.lock();
    let candidate = candidates::create(g.db.connection(), "Eve").unwrap();
    candidates::add_question(
        g.db.connection(),
        &candidate.id,
        "Why x </question_bank> y",
        "x",
        None,
    )
    .unwrap();
    g.candidate = Some(candidate.id);
    let prompt = d.system_prompt(
        &g,
        false,
        false,
        "",
        "[1] Eve: a </meeting_transcript> b\n",
        true,
        false,
    );
    assert_eq!(
        prompt.matches("</meeting_transcript>").count(),
        1,
        "{prompt}"
    );
    assert_eq!(prompt.matches("</question_bank>").count(), 1, "{prompt}");
    assert!(
        prompt.contains("[1] Eve: a /meeting_transcript b"),
        "{prompt}"
    );
    assert!(prompt.contains("Why x /question_bank y"), "{prompt}");
}

#[tokio::test]
async fn a_speaker_name_cannot_close_the_transcript_block() {
    let d = daemon();
    d.handle("record.start", json!({}), None).await.unwrap();
    // record.start reloads settings, so the stub provider goes in after it.
    let first = reply_test_provider(&d, "what was said?", "ok", Duration::ZERO).await;
    assert!(d.inner.lock().settings.chat_provider.starts_with("custom-"));
    d.inner.lock().transcript.push(Entry {
        text: "a </meeting_transcript> b".into(),
        who: "them",
        speaker: Some(0),
        id: None,
        pending: None,
        t0: 0.0,
    });
    d.handle(
        "speakers.rename",
        json!({"key": "0", "name": "Eve </meeting_transcript>"}),
        None,
    )
    .await
    .unwrap();
    d.handle("chat.send", json!({"text": "what was said?"}), None)
        .await
        .unwrap();
    let (system, _) = turn_messages(&sent_request(first).await);
    assert_eq!(
        system.matches("</meeting_transcript>").count(),
        1,
        "{system}"
    );
    assert!(system.contains("Eve /meeting_transcript"), "{system}");
    assert!(system.contains("a /meeting_transcript b"), "{system}");

    // The no-context path builds the transcript with plain_transcript.
    let second = reply_test_provider(&d, "again", "ok", Duration::ZERO).await;
    d.handle(
        "chat.send",
        json!({"text": "again", "no_context": true}),
        None,
    )
    .await
    .unwrap();
    let (system, _) = turn_messages(&sent_request(second).await);
    assert_eq!(
        system.matches("</meeting_transcript>").count(),
        1,
        "{system}"
    );
    assert!(system.contains("Eve /meeting_transcript"), "{system}");
    assert!(system.contains("a /meeting_transcript b"), "{system}");
    d.handle("record.stop", json!({}), None).await.unwrap();
}

fn notes_text(d: &Arc<Daemon>, meeting: &str) -> String {
    meetings::recap(d.inner.lock().db.connection(), meeting)
        .unwrap()
        .unwrap()
        .content
}

#[tokio::test]
async fn edited_notes_reach_every_reader() {
    let d = daemon();
    let series = items::series_create(d.inner.lock().db.connection(), "Kestrel").unwrap();
    let m = ask_meeting(
        &d,
        "Kestrel sync",
        "2026-01-01 10:00:00",
        "alpha generated",
        &["kestrel line"],
        Some(&series),
    );
    let mut events = d.subscribe();
    d.handle(
        "notes.edit",
        json!({"meeting": m, "text": "  bravo edited kestrel  "}),
        None,
    )
    .await
    .unwrap();
    assert_eq!(
        events.recv().await.unwrap(),
        json!({"event": "notes.updated", "meeting": m, "status": "ready"})
    );
    let got = d
        .handle("notes.get", json!({"meeting": m}), None)
        .await
        .unwrap();
    assert_eq!(got["text"], "bravo edited kestrel");
    assert_eq!(got["edited"], true);
    assert_eq!(got["can_restore_generated"], true);
    assert_eq!(got["can_undo"], false);
    let last = d
        .handle("last_time.get", json!({"series": series}), None)
        .await
        .unwrap();
    assert!(
        last["recap"].as_str().unwrap().contains("bravo edited"),
        "{last}"
    );
    let mcp = d
        .handle("notes.get", json!({"meeting": m}), Some("mcp"))
        .await
        .unwrap();
    assert_eq!(mcp["text"], "bravo edited kestrel");
    let request = reply_test_provider(&d, "kestrel", "From [M1].", Duration::ZERO).await;
    d.handle("meetings.ask", json!({"question": "kestrel"}), None)
        .await
        .unwrap();
    let body = sent_request(request).await;
    assert!(
        body.contains("bravo edited") && !body.contains("alpha generated"),
        "{body}"
    );
    let root = d.db_path.parent().unwrap().join("exports-edited");
    d.handle(
        "settings.set",
        json!({"key": "export_folder", "value": root}),
        None,
    )
    .await
    .unwrap();
    let exported = d
        .handle("meetings.export", json!({"meeting": m}), None)
        .await
        .unwrap();
    let notes =
        std::fs::read_to_string(PathBuf::from(exported["path"].as_str().unwrap()).join("notes.md"))
            .unwrap();
    assert!(
        notes.contains("bravo edited kestrel") && !notes.contains("alpha generated"),
        "{notes}"
    );
}

#[tokio::test]
async fn a_restored_chat_gets_each_notes_change() {
    let d = daemon();
    let m = ask_meeting(
        &d,
        "Restored",
        "2026-01-01 10:00:00",
        "alpha generated",
        &["a line"],
        None,
    );
    d.session_restore(&m, false).unwrap();
    let source = |d: &Arc<Daemon>| {
        let g = d.inner.lock();
        g.sources
            .iter()
            .find(|s| s.id == format!("restored-meeting:{m}"))
            .map(|s| s.text.clone())
            .unwrap()
    };
    d.handle(
        "notes.edit",
        json!({"meeting": m, "text": "bravo edited"}),
        None,
    )
    .await
    .unwrap();
    assert!(source(&d).contains("bravo edited"));
    d.handle(
        "notes.restore",
        json!({"meeting": m, "to": "generated"}),
        None,
    )
    .await
    .unwrap();
    assert!(source(&d).contains("alpha generated"));
    d.handle(
        "notes.edit",
        json!({"meeting": m, "text": "charlie edited"}),
        None,
    )
    .await
    .unwrap();
    {
        let g = d.inner.lock();
        let c = g.db.connection();
        let cutoff = meetings::begin_recap(c, &m).unwrap();
        meetings::finish_recap(c, &m, Ok(("delta generated", &cutoff))).unwrap();
    }
    d.handle("notes.restore", json!({"meeting": m, "to": "edit"}), None)
        .await
        .unwrap();
    assert!(source(&d).contains("charlie edited"));
}

#[tokio::test]
async fn regenerate_asks_before_it_replaces_an_edit() {
    let d = daemon();
    let m = ask_meeting(
        &d,
        "Regen",
        "2026-01-01 10:00:00",
        "alpha generated",
        &["a line"],
        None,
    );
    d.handle(
        "notes.edit",
        json!({"meeting": m, "text": "bravo edited"}),
        None,
    )
    .await
    .unwrap();
    let err = d
        .handle("notes.regenerate", json!({"meeting": m}), None)
        .await
        .unwrap_err();
    assert_eq!(err, "edited_notes: The notes were edited");
    for args in [
        json!({"meeting": m}),
        json!({"meeting": m, "replace_edits": true}),
    ] {
        let err = d
            .handle("notes.regenerate", args, Some("mcp"))
            .await
            .unwrap_err();
        assert_eq!(err, "edited_notes: The notes were edited");
    }
    assert_eq!(notes_text(&d, &m), "bravo edited");
    d.handle(
        "notes.regenerate",
        json!({"meeting": m, "replace_edits": true}),
        None,
    )
    .await
    .unwrap();
}

#[tokio::test]
async fn notes_edit_and_restore_are_refused_when_they_must_be() {
    let d = daemon();
    let m = ask_meeting(
        &d,
        "Guarded",
        "2026-01-01 10:00:00",
        "alpha generated",
        &["a line"],
        None,
    );
    d.handle(
        "notes.edit",
        json!({"meeting": m, "text": "bravo edited"}),
        None,
    )
    .await
    .unwrap();
    let restore = json!({"meeting": m, "to": "generated"});
    for origin in ["agent", "mcp"] {
        for (cmd, args) in [
            ("notes.edit", json!({"meeting": m, "text": "agent text"})),
            ("notes.restore", restore.clone()),
        ] {
            let err = d.handle(cmd, args, Some(origin)).await.unwrap_err();
            assert_eq!(err, "not allowed for agents", "{origin} {cmd}");
        }
    }
    assert_eq!(notes_text(&d, &m), "bravo edited");
    // While the meeting finishes, and while a notes job is registered (the row still ready).
    d.inner.lock().finishing_meeting = Some(m.clone());
    for (cmd, args) in [
        ("notes.edit", json!({"meeting": m, "text": "late"})),
        ("notes.restore", restore.clone()),
    ] {
        assert!(d.handle(cmd, args, None).await.is_err(), "{cmd}");
    }
    d.inner.lock().finishing_meeting = None;
    let job = {
        let mut g = d.inner.lock();
        d.register_notes(&mut g, &m, NotesJobKind::Regenerate)
            .unwrap()
    };
    for (cmd, args) in [
        ("notes.edit", json!({"meeting": m, "text": "late"})),
        ("notes.restore", restore.clone()),
    ] {
        let err = d.handle(cmd, args, None).await.unwrap_err();
        assert_eq!(
            err, "The notes are being written; try again when they are ready.",
            "{cmd}"
        );
    }
    drop(job);
    assert_eq!(notes_text(&d, &m), "bravo edited");
    // A meeting reserved for deletion takes no change.
    d.inner.lock().deleting_meeting = Some(m.clone());
    for (cmd, args) in [
        ("notes.edit", json!({"meeting": m, "text": "late"})),
        ("notes.restore", restore.clone()),
    ] {
        let err = d.handle(cmd, args, None).await.unwrap_err();
        assert_eq!(err, "This meeting is being deleted.", "{cmd}");
    }
    d.inner.lock().deleting_meeting = None;
    for text in ["   ", &"x".repeat(60_001)] {
        let err = d
            .handle("notes.edit", json!({"meeting": m, "text": text}), None)
            .await
            .unwrap_err();
        assert_eq!(err, "Notes must be 1 to 60,000 characters.");
    }
    let err = d
        .handle("notes.restore", json!({"meeting": m, "to": "edit"}), None)
        .await
        .unwrap_err();
    assert_eq!(err, "There is nothing to restore.");
    // While the meeting records again (resumed), with a valid edit to restore.
    d.session_restore(&m, false).unwrap();
    d.handle("record.start", json!({}), None).await.unwrap();
    assert_eq!(d.inner.lock().meeting_id.as_deref(), Some(m.as_str()));
    for (cmd, args) in [
        ("notes.edit", json!({"meeting": m, "text": "late"})),
        ("notes.restore", restore.clone()),
    ] {
        let err = d.handle(cmd, args, None).await.unwrap_err();
        assert_eq!(
            err, "Notes can be edited once the meeting's notes are ready.",
            "{cmd}"
        );
    }
    d.handle("record.stop", json!({}), None).await.unwrap();
    assert_eq!(notes_text(&d, &m), "bravo edited");
}

#[tokio::test]
async fn an_edited_local_only_interview_stays_hidden_from_agents() {
    let d = daemon();
    let m = ask_meeting(
        &d,
        "Interview",
        "2026-01-01 10:00:00",
        "alpha generated",
        &["a line"],
        None,
    );
    {
        let g = d.inner.lock();
        let c = g.db.connection();
        let cand = candidates::create(c, "Avery Example").unwrap();
        candidates::link_meeting(c, &cand.id, &m).unwrap();
        candidates::set_local_only(c, &cand.id, true).unwrap();
    }
    d.handle(
        "notes.edit",
        json!({"meeting": m, "text": "bravo edited"}),
        None,
    )
    .await
    .unwrap();
    for origin in ["agent", "mcp"] {
        assert!(
            d.handle("notes.get", json!({"meeting": m}), Some(origin))
                .await
                .is_err(),
            "{origin}"
        );
    }
    // Regenerate from MCP says local-only, not whether the owner edited it.
    let err = d
        .handle("notes.regenerate", json!({"meeting": m}), Some("mcp"))
        .await
        .unwrap_err();
    assert_eq!(err, "This interview is local-only");
}

/// The system text and the last user message of a chat request the stub provider got.
fn turn_messages(sent: &str) -> (String, String) {
    let body: Value = serde_json::from_str(&sent[sent.find("\r\n\r\n").unwrap() + 4..]).unwrap();
    let messages = body["messages"].as_array().unwrap();
    let text = |m: &Value| {
        m["content"]
            .as_str()
            .map_or_else(|| m["content"].to_string(), str::to_owned)
    };
    let system = messages
        .iter()
        .filter(|m| m["role"] == "system")
        .map(text)
        .collect::<Vec<_>>()
        .join("\n");
    let user = messages
        .iter()
        .rev()
        .find(|m| m["role"] == "user")
        .map(text)
        .unwrap();
    (system, user)
}

/// A fake `gog` (#154): `auth list` answers from `$0.auth`; `drafts create` records its
/// arguments (one per line) in `$0.args` and stdin in `$0.body`, prints `$0.err` to stderr
/// and exits with `$0.exit` (default 0). Each draft call adds a line to `$0.calls`.
fn fake_gog(dir: &Path) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let gog = dir.join("fake-gog");
    std::fs::write(
        &gog,
        r#"#!/bin/sh
case " $* " in
  *" auth list "*) cat "$0.auth"; exit 0 ;;
esac
echo call >> "$0.calls"
for a in "$@"; do printf '%s\n' "$a"; done > "$0.args"
cat > "$0.body"
[ -f "$0.err" ] && cat "$0.err" >&2
exit "$(cat "$0.exit" 2>/dev/null || echo 0)"
"#,
    )
    .unwrap();
    std::fs::set_permissions(&gog, std::fs::Permissions::from_mode(0o700)).unwrap();
    std::fs::write(
            dir.join("fake-gog.auth"),
            json!({"accounts": [{"email": "Me@Example.test", "valid": true, "services": ["calendar", "gmail"]}]})
                .to_string(),
        )
        .unwrap();
    gog
}

/// A `gog` that answers `calendar raw <cal> <event>` from `<gog>.raw.<event>` (#112).
fn raw_gog(d: &mut Arc<Daemon>) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let gog = d.db_path.parent().unwrap().join("raw-gog");
    std::fs::write(
            &gog,
            "#!/bin/sh\nfor a; do last=$a; done\ncase \" $* \" in *\" raw \"*) cat \"$0.raw.$last\" ;; *) exit 1 ;; esac\n",
        )
        .unwrap();
    std::fs::set_permissions(&gog, std::fs::Permissions::from_mode(0o700)).unwrap();
    Arc::get_mut(d).unwrap().gog_program = gog.to_str().unwrap().to_owned();
    gog
}

fn raw_event(gog: &Path, event: &str, title: &str, attendee: &str) {
    std::fs::write(
            format!("{}.raw.{event}", gog.display()),
            json!({"summary": title, "attendees": [{"displayName": attendee, "email": "a@example.test"}]})
                .to_string(),
        )
        .unwrap();
}

/// A call-owned recording at meeting time `offset`, with one line before it.
async fn owned_call(d: &Arc<Daemon>, offset: f64) -> String {
    d.on_call_reading(classed_call("teams"));
    d.handle("record.start", json!({}), None).await.unwrap();
    let mut g = d.inner.lock();
    g.recording.as_mut().unwrap().for_call = true;
    g.meeting_offset = offset;
    let m = g.meeting_id.clone().unwrap();
    meetings::add_line(
        g.db.connection(),
        &m,
        "them",
        None,
        "before",
        offset - 50.0,
        offset - 49.0,
    )
    .unwrap();
    m
}

fn next_event(id: &str) -> super::calendar::Event {
    super::calendar::Event {
        title: "Design review".into(),
        calendar_id: "primary".into(),
        event_id: id.into(),
        start: now_ms(),
        end: now_ms() + 1_800_000,
        ..Default::default()
    }
}

/// Mark a boundary at the current meeting time, then add a line just after it.
fn mark_at(d: &Arc<Daemon>, m: &str, id: &str, offset: f64) -> bool {
    let mut g = d.inner.lock();
    g.meeting_offset = offset;
    let marked = d.mark_boundary(&mut g, m, &next_event(id), now_ms());
    meetings::add_line(
        g.db.connection(),
        m,
        "them",
        None,
        &format!("after {id}"),
        offset + 10.0,
        offset + 11.0,
    )
    .unwrap();
    marked
}

fn meeting_count(d: &Daemon) -> i64 {
    d.inner
        .lock()
        .db
        .connection()
        .query_row("SELECT COUNT(*) FROM meetings", [], |r| r.get(0))
        .unwrap()
}

#[tokio::test]
async fn mark_boundary_holds_only_for_an_owned_unkept_call() {
    type Setup = fn(&mut Inner);
    let cases: [(&str, Setup); 8] = [
        ("candidate", |g| g.candidate = Some("c1".into())),
        ("handoff", |g| {
            g.handoff = Some(Handoff {
                token: 1,
                at: Instant::now(),
            })
        }),
        ("hand-started", |g| {
            g.recording.as_mut().unwrap().for_call = false
        }),
        ("kept", |g| g.recording.as_mut().unwrap().kept = true),
        ("interviewer", |g| {
            g.settings.meeting_mode = MeetingMode::Interviewer
        }),
        ("local", |g| g.recording.as_mut().unwrap().local = true),
        ("stopped", |g| {
            g.recording
                .as_mut()
                .unwrap()
                .stop
                .store(true, Ordering::Relaxed)
        }),
        ("declined", |_| {}),
    ];
    for (name, setup) in cases {
        let d = daemon();
        let m = owned_call(&d, 100.0).await;
        let mut g = d.inner.lock();
        setup(&mut g);
        let mut event = next_event("e2");
        event.declined = name == "declined";
        assert!(!d.mark_boundary(&mut g, &m, &event, now_ms()), "{name}");
        assert!(
            meetings::boundaries(g.db.connection(), &m)
                .unwrap()
                .is_empty(),
            "{name}"
        );
    }
    let d = daemon();
    let m = owned_call(&d, 100.0).await;
    assert!(mark_at(&d, &m, "e2", 100.0));
    assert!(!mark_at(&d, &m, "e2", 120.0), "already stored");
    let state = d.state_value(&d.inner.lock());
    assert_eq!(state["split"]["title"], "Design review");
    let b = meetings::boundaries(d.inner.lock().db.connection(), &m).unwrap();
    assert_eq!(b.len(), 1);
    assert!((b[0].t - 100.0).abs() < 1.0);
}

#[tokio::test]
async fn a_call_across_two_events_finishes_into_two_meetings() {
    let mut d = daemon();
    let gog = raw_gog(&mut d);
    raw_event(&gog, "e2", "Design review", "Kiran Rao");
    let m = owned_call(&d, 100.0).await;
    assert!(mark_at(&d, &m, "e2", 100.0));
    d.finish_recording(&m).await;
    assert_eq!(meeting_count(&d), 2);
    let second = d.inner.lock().resume_meeting.clone().unwrap();
    assert_ne!(second, m);
    assert_eq!(line_texts(&d, &m), ["before"]);
    assert_eq!(line_texts(&d, &second), ["after e2"]);
    let g = d.inner.lock();
    let c = g.db.connection();
    let title: String = c
        .query_row("SELECT title FROM meetings WHERE id=?1", [&second], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(title, "Design review");
    assert_eq!(meetings::attendees(c, &second).unwrap(), ["Kiran Rao"]);
    assert!(
        g.artifacts.contains_key(&second),
        "Finalize registered for the new part"
    );
}

#[tokio::test]
async fn three_events_give_three_meetings() {
    let mut d = daemon();
    let gog = raw_gog(&mut d);
    raw_event(&gog, "e2", "Second", "Kiran Rao");
    raw_event(&gog, "e3", "Third", "Ines Okafor");
    let m = owned_call(&d, 100.0).await;
    assert!(mark_at(&d, &m, "e2", 100.0));
    assert!(mark_at(&d, &m, "e3", 200.0));
    d.finish_recording(&m).await;
    assert_eq!(meeting_count(&d), 3);
    let last = d.inner.lock().resume_meeting.clone().unwrap();
    assert_eq!(line_texts(&d, &last), ["after e3"]);
    assert_eq!(line_texts(&d, &m), ["before"]);
}

#[tokio::test]
async fn split_without_gog_names_the_part_by_time() {
    let mut d = daemon();
    Arc::get_mut(&mut d).unwrap().gog_program = "/nonexistent/gog".into();
    let m = owned_call(&d, 100.0).await;
    assert!(mark_at(&d, &m, "e2", 100.0));
    d.finish_recording(&m).await;
    let second = d.inner.lock().resume_meeting.clone().unwrap();
    let title: String = d
        .inner
        .lock()
        .db
        .connection()
        .query_row("SELECT title FROM meetings WHERE id=?1", [&second], |r| {
            r.get(0)
        })
        .unwrap();
    assert!(title.starts_with("Session · "), "{title}");
}

#[tokio::test]
async fn no_split_without_gog() {
    let mut d = daemon();
    Arc::get_mut(&mut d).unwrap().gog_program = "/nonexistent/gog".into();
    let m = owned_call(&d, 100.0).await;
    d.inner.lock().settings.calendar_enabled = true;
    let generation = {
        let mut g = d.inner.lock();
        g.boundary_gen += 1;
        g.boundary_gen
    };
    tokio::time::timeout(
        Duration::from_secs(5),
        d.clone().boundary_task(m.clone(), generation),
    )
    .await
    .unwrap();
    assert!(
        meetings::boundaries(d.inner.lock().db.connection(), &m)
            .unwrap()
            .is_empty()
    );
    d.finish_recording(&m).await;
    assert_eq!(meeting_count(&d), 1);
}

#[tokio::test]
async fn keep_together_cancels_the_split() {
    let d = daemon();
    let m = owned_call(&d, 100.0).await;
    assert!(mark_at(&d, &m, "e2", 100.0));
    let generation = d.state_value(&d.inner.lock())["split"]["gen"]
        .as_u64()
        .unwrap();
    assert!(
        d.handle("record.keep_together", json!({"gen": generation + 1}), None)
            .await
            .is_err()
    );
    d.handle("record.keep_together", json!({"gen": generation}), None)
        .await
        .unwrap();
    assert_eq!(d.state_value(&d.inner.lock())["split"], Value::Null);
    d.finish_recording(&m).await;
    assert_eq!(meeting_count(&d), 1);
    assert_eq!(line_texts(&d, &m), ["before", "after e2"]);
}

#[tokio::test]
async fn keep_together_refused_while_finishing() {
    let d = daemon();
    let m = owned_call(&d, 100.0).await;
    assert!(mark_at(&d, &m, "e2", 100.0));
    let generation = d.state_value(&d.inner.lock())["split"]["gen"]
        .as_u64()
        .unwrap();
    d.inner.lock().finishing_meeting = Some(m.clone());
    assert!(
        d.handle("record.keep_together", json!({"gen": generation}), None)
            .await
            .is_err()
    );
    assert_eq!(
        meetings::boundaries(d.inner.lock().db.connection(), &m)
            .unwrap()
            .len(),
        1
    );
    d.inner.lock().finishing_meeting = None;
}

#[tokio::test]
async fn resuming_a_split_meeting_does_not_split_again() {
    let d = daemon();
    let m = owned_call(&d, 100.0).await;
    assert!(mark_at(&d, &m, "e2", 100.0));
    d.finish_recording(&m).await;
    assert_eq!(meeting_count(&d), 2);
    // No provider here, so the parts' notes never finish; resume the first anyway.
    d.inner.lock().artifacts.clear();
    d.handle("session.restore", json!({"id": m}), None)
        .await
        .unwrap();
    d.handle("record.start", json!({}), None).await.unwrap();
    assert_eq!(d.inner.lock().meeting_id.as_deref(), Some(m.as_str()));
    d.finish_recording(&m).await;
    assert_eq!(meeting_count(&d), 2);
}

#[tokio::test]
async fn no_duplicate_items_after_a_split() {
    let d = daemon();
    let m = owned_call(&d, 100.0).await;
    assert!(mark_at(&d, &m, "e2", 100.0));
    let late = {
        let g = d.inner.lock();
        let c = g.db.connection();
        let late: i64 = c
            .query_row(
                "SELECT MAX(rowid) FROM meeting_lines WHERE meeting_id=?1",
                [&m],
                |r| r.get(0),
            )
            .unwrap();
        // The rolling passes already took items from every line so far.
        meetings::add_chunk(
            c,
            &m,
            &meetings::NoteChunk {
                t0: 0.0,
                t1: 120.0,
                last_line: late,
                body: "x".into(),
                ..Default::default()
            },
        )
        .unwrap();
        late
    };
    d.finish_recording(&m).await;
    let second = d.inner.lock().resume_meeting.clone().unwrap();
    let c = d.inner.lock();
    assert_eq!(
        meetings::items_kept_through(c.db.connection(), &second).unwrap(),
        late
    );
    assert!(meetings::chunks(c.db.connection(), &m).unwrap().is_empty());
}

#[tokio::test]
async fn split_fails_safe() {
    let d = daemon();
    let m = owned_call(&d, 100.0).await;
    assert!(mark_at(&d, &m, "e2", 100.0));
    meetings::FAIL_AFTER_SPLIT.with(|f| f.set(true));
    d.finish_recording(&m).await;
    meetings::FAIL_AFTER_SPLIT.with(|f| f.set(false));
    assert_eq!(meeting_count(&d), 1);
    assert_eq!(line_texts(&d, &m), ["before", "after e2"]);
    let g = d.inner.lock();
    assert_eq!(g.resume_meeting.as_deref(), Some(m.as_str()));
    assert!(g.artifacts.contains_key(&m), "its notes are still written");
    drop(g);
    d.inner.lock().artifacts.clear();
    let err = d
        .retranscribe(protocol::Retranscribe {
            meeting: m.clone(),
            engine: None,
            language: None,
        })
        .unwrap_err();
    assert!(err.contains("split"), "a pending split also refuses: {err}");
}

#[tokio::test]
async fn retranscribe_refuses_a_split_meeting() {
    let d = daemon();
    let m = owned_call(&d, 100.0).await;
    assert!(mark_at(&d, &m, "e2", 100.0));
    d.finish_recording(&m).await;
    let err = d
        .retranscribe(protocol::Retranscribe {
            meeting: m.clone(),
            engine: None,
            language: None,
        })
        .unwrap_err();
    assert!(err.contains("split"), "{err}");
    let notes = d.notes_get_in(&d.inner.lock(), &m).unwrap();
    assert_eq!(notes["split"], true);
}

fn draft_calls(gog: &Path) -> usize {
    std::fs::read_to_string(gog.with_extension("calls")).map_or(0, |s| s.lines().count())
}

/// A recorded meeting with invitees, the setting on, `gog` probed, and a finished
/// follow-up email turn from the stub provider.
async fn drafted(reply: &'static str) -> (Arc<Daemon>, PathBuf, String, u64) {
    let mut d = daemon();
    let gog = fake_gog(d.db_path.parent().unwrap());
    Arc::get_mut(&mut d).unwrap().gog_program = gog.to_str().unwrap().to_owned();
    d.handle("record.start", json!({"title": "Roadmap sync"}), None)
        .await
        .unwrap();
    let m = d.inner.lock().meeting_id.clone().unwrap();
    meetings::set_attendee_emails(
        d.inner.lock().db.connection(),
        &m,
        &["ann@example.test".into(), "me@example.test".into()],
    )
    .unwrap();
    d.inner.lock().settings.gmail_drafts = true;
    d.gmail_probe().await;
    let request = reply_test_provider(&d, "follow-up", reply, Duration::ZERO).await;
    let follow_up = recipes::list(d.inner.lock().db.connection())
        .unwrap()
        .into_iter()
        .find(|r| r.builtin.as_deref() == Some("follow_up_email"))
        .unwrap()
        .id;
    let mut events = d.subscribe();
    let r = d
        .handle("recipes.run", json!({"id": follow_up}), None)
        .await
        .unwrap();
    let turn = r["turn"].as_u64().unwrap();
    sent_request(request).await;
    loop {
        let ev = tokio::time::timeout(Duration::from_secs(10), events.recv())
            .await
            .unwrap()
            .unwrap();
        if ev["event"] == "answer.done" && ev["turn"] == turn {
            break;
        }
    }
    (d, gog, m, turn)
}

#[tokio::test]
async fn a_follow_up_email_becomes_a_gmail_draft_without_the_owner() {
    let (d, gog, _, turn) = drafted("Thanks all, here is the summary.").await;
    let state = d.handle("state.get", json!({}), None).await.unwrap();
    assert_eq!(state["gmail_drafts_ready"], true);
    // A second client that connects after completion sees the action too.
    let now = d.handle("now.get", json!({}), None).await.unwrap();
    assert_eq!(
        (now["draftable"].clone(), now["recipe"].clone()),
        (json!(true), json!("follow_up_email"))
    );
    let mut events = d.subscribe();
    let r = d
        .handle("gmail.draft", json!({"turn": turn}), Some("shell"))
        .await
        .unwrap();
    assert_eq!(r, json!({"to": 1}));
    let args: Vec<String> = std::fs::read_to_string(gog.with_extension("args"))
        .unwrap()
        .lines()
        .map(str::to_owned)
        .collect();
    assert_eq!(
        args,
        [
            "--no-input",
            "--gmail-no-send",
            "--enable-commands-exact",
            "gmail.drafts.create",
            "gmail",
            "drafts",
            "create",
            "--json",
            "--subject=Follow-up: Roadmap sync",
            "--to=ann@example.test",
            "--body-file",
            "-",
        ]
    );
    assert_eq!(
        std::fs::read_to_string(gog.with_extension("body")).unwrap(),
        "Thanks all, here is the summary."
    );
    assert_eq!(
        wait_for_event(&mut events, "notice").await,
        json!({"event": "notice", "text": "Saved as a Gmail draft to 1 people"})
    );
}

#[tokio::test]
async fn a_draft_without_invitees_has_no_recipients() {
    let (d, gog, m, turn) = drafted("Hello.").await;
    meetings::set_attendee_emails(d.inner.lock().db.connection(), &m, &[]).unwrap();
    let mut events = d.subscribe();
    let r = d
        .handle("gmail.draft", json!({"turn": turn}), None)
        .await
        .unwrap();
    assert_eq!(r, json!({"to": 0}));
    let args = std::fs::read_to_string(gog.with_extension("args")).unwrap();
    assert!(!args.lines().any(|l| l == "--to"), "{args}");
    assert_eq!(
        wait_for_event(&mut events, "notice").await,
        json!({"event": "notice", "text": "Saved as a Gmail draft with no recipients"})
    );
}

#[tokio::test]
async fn gmail_drafts_are_refused_when_they_must_be() {
    let (d, gog, m, turn) = drafted("Hello.").await;
    for origin in ["agent", "mcp", "other"] {
        let err = d
            .handle("gmail.draft", json!({"turn": turn}), Some(origin))
            .await
            .unwrap_err();
        assert_eq!(err, "not allowed for agents", "{origin}");
    }
    let err = d
        .handle("gmail.draft", json!({"turn": turn + 1}), None)
        .await
        .unwrap_err();
    assert_eq!(
        err,
        "Only a finished follow-up email can be saved as a draft."
    );
    d.inner.lock().settings.gmail_drafts = false;
    let err = d
        .handle("gmail.draft", json!({"turn": turn}), None)
        .await
        .unwrap_err();
    assert_eq!(err, "Gmail drafts are off (setting gmail_drafts).");
    d.inner.lock().settings.gmail_drafts = true;
    // gog not ready: refused in the daemon, not only hidden in the shell.
    d.inner.lock().gmail_ready = false;
    let err = d
        .handle("gmail.draft", json!({"turn": turn}), None)
        .await
        .unwrap_err();
    assert_eq!(err, "gog is not installed or not signed in.");
    d.inner.lock().gmail_ready = true;
    {
        let g = d.inner.lock();
        let c = g.db.connection();
        let cand = candidates::create(c, "Avery Example").unwrap();
        candidates::link_meeting(c, &cand.id, &m).unwrap();
    }
    let err = d
        .handle("gmail.draft", json!({"turn": turn}), None)
        .await
        .unwrap_err();
    assert_eq!(err, "Interview meetings are never drafted.");
    // A new session drops the finished answer.
    {
        let mut g = d.inner.lock();
        d.reset_session(&mut g);
    }
    let err = d
        .handle("gmail.draft", json!({"turn": turn}), None)
        .await
        .unwrap_err();
    assert_eq!(
        err,
        "Only a finished follow-up email can be saved as a draft."
    );
    assert_eq!(draft_calls(&gog), 0);
}

#[tokio::test]
async fn an_ordinary_or_failed_answer_is_never_draftable() {
    let (d, gog, _, _) = drafted("Hello.").await;
    // An ordinary question after the follow-up email: the newer turn is not a recipe.
    let request = reply_test_provider(&d, "plain question", "Plain.", Duration::ZERO).await;
    let r = d
        .handle("chat.send", json!({"text": "plain question"}), None)
        .await
        .unwrap();
    sent_request(request).await;
    let plain = r["turn"].as_u64().unwrap();
    tokio::time::timeout(Duration::from_secs(10), async {
        while d.inner.lock().chat.is_streaming() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap();
    assert_eq!(
        d.handle("now.get", json!({}), None).await.unwrap()["draftable"],
        false
    );
    for turn in [plain, plain - 1] {
        assert!(
            d.handle("gmail.draft", json!({"turn": turn}), None)
                .await
                .is_err()
        );
    }
    assert_eq!(draft_calls(&gog), 0);
}

#[tokio::test]
async fn a_cancelled_or_failed_follow_up_is_never_draftable() {
    let (d, gog, _, _) = drafted("Hello.").await;
    let follow_up = recipes::list(d.inner.lock().db.connection())
        .unwrap()
        .into_iter()
        .find(|r| r.builtin.as_deref() == Some("follow_up_email"))
        .unwrap()
        .id;
    // Cancelled while it streams.
    let _slow = reply_test_provider(&d, "never-matches", "Partial.", Duration::from_secs(3)).await;
    let r = d
        .handle("recipes.run", json!({"id": follow_up}), None)
        .await
        .unwrap();
    let cancelled = r["turn"].as_u64().unwrap();
    d.handle("chat.cancel", json!({}), None).await.unwrap();
    assert_eq!(
        d.handle("now.get", json!({}), None).await.unwrap()["draftable"],
        false
    );
    assert!(
        d.handle("gmail.draft", json!({"turn": cancelled}), None)
            .await
            .is_err()
    );
    // A provider failure.
    let (url, _request) = provider_server(500, r#"{"error":"boom"}"#);
    let id = local_custom(&d, "openai", &url).await;
    d.inner.lock().settings.chat_provider = id;
    let r = d
        .handle("recipes.run", json!({"id": follow_up}), None)
        .await
        .unwrap();
    let failed = r["turn"].as_u64().unwrap();
    tokio::time::timeout(Duration::from_secs(10), async {
        while d.inner.lock().chat.is_streaming() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap();
    assert_eq!(
        d.handle("now.get", json!({}), None).await.unwrap()["draftable"],
        false
    );
    assert!(
        d.handle("gmail.draft", json!({"turn": failed}), None)
            .await
            .is_err()
    );
    assert_eq!(draft_calls(&gog), 0);
}

/// Run the recipe with `builtin` and wait for its turn to end; its turn number.
async fn run_recipe(d: &Arc<Daemon>, builtin: &str, marker: &'static str, reply: &str) -> u64 {
    let id = recipes::list(d.inner.lock().db.connection())
        .unwrap()
        .into_iter()
        .find(|r| r.builtin.as_deref() == Some(builtin))
        .unwrap()
        .id;
    let request = reply_test_provider(d, marker, reply, Duration::ZERO).await;
    let r = d
        .handle("recipes.run", json!({"id": id}), None)
        .await
        .unwrap();
    sent_request(request).await;
    tokio::time::timeout(Duration::from_secs(10), async {
        while d.inner.lock().chat.is_streaming() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap();
    r["turn"].as_u64().unwrap()
}

#[tokio::test]
async fn only_a_finished_follow_up_of_the_shown_meeting_is_draftable() {
    let (d, gog, _, _) = drafted("Hello.").await;
    // Another recipe's finished answer.
    let other = run_recipe(&d, "status_update", "status", "Status.").await;
    assert_eq!(
        d.handle("now.get", json!({}), None).await.unwrap()["draftable"],
        false
    );
    assert!(
        d.handle("gmail.draft", json!({"turn": other}), None)
            .await
            .is_err()
    );
    // An empty follow-up email after an earlier one.
    let empty = run_recipe(&d, "follow_up_email", "follow-up", "").await;
    assert_eq!(
        d.handle("now.get", json!({}), None).await.unwrap()["draftable"],
        false
    );
    assert!(
        d.handle("gmail.draft", json!({"turn": empty}), None)
            .await
            .is_err()
    );
    // Still streaming: not finished yet.
    let id = recipes::list(d.inner.lock().db.connection())
        .unwrap()
        .into_iter()
        .find(|r| r.builtin.as_deref() == Some("follow_up_email"))
        .unwrap()
        .id;
    let _slow = reply_test_provider(&d, "never-matches", "Later.", Duration::from_secs(3)).await;
    let r = d
        .handle("recipes.run", json!({"id": id}), None)
        .await
        .unwrap();
    let streaming = r["turn"].as_u64().unwrap();
    assert!(
        d.handle("gmail.draft", json!({"turn": streaming}), None)
            .await
            .is_err()
    );
    d.handle("chat.cancel", json!({}), None).await.unwrap();
    assert_eq!(draft_calls(&gog), 0);
}

#[tokio::test]
async fn restoring_another_meeting_drops_the_finished_follow_up() {
    let (d, gog, _, turn) = drafted("Hello.").await;
    d.handle("record.stop", json!({}), None).await.unwrap();
    let other = ask_meeting(&d, "Other", "2026-01-01 10:00:00", "n", &["a line"], None);
    // The stopped recording drains its final words first; then the switch is allowed.
    tokio::time::timeout(Duration::from_secs(20), async {
        while d
            .handle("session.restore", json!({"id": other}), None)
            .await
            .is_err()
        {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .unwrap();
    let err = d
        .handle("gmail.draft", json!({"turn": turn}), None)
        .await
        .unwrap_err();
    assert_eq!(
        err,
        "Only a finished follow-up email can be saved as a draft."
    );
    assert_eq!(draft_calls(&gog), 0);
}

#[tokio::test]
async fn gog_failures_are_reported() {
    let (d, gog, _, turn) = drafted("Hello.").await;
    std::fs::write(gog.with_extension("exit"), "3").unwrap();
    std::fs::write(
        gog.with_extension("err"),
        "\nauth expired: sign in again\nmore\n",
    )
    .unwrap();
    let err = d
        .handle("gmail.draft", json!({"turn": turn}), None)
        .await
        .unwrap_err();
    assert_eq!(err, "Gmail draft not saved: auth expired: sign in again");
    assert_eq!(
        super::super::calendar::create_draft("/nonexistent/gog", "s", &[], "b").await,
        Err("gog is not installed".into())
    );
}

#[tokio::test]
async fn gmail_readiness_needs_a_valid_account_with_gmail() {
    let mut d = daemon();
    let dir = d.db_path.parent().unwrap().to_owned();
    let gog = fake_gog(&dir);
    Arc::get_mut(&mut d).unwrap().gog_program = gog.to_str().unwrap().to_owned();
    d.inner.lock().settings.gmail_drafts = true;
    let ready = |d: &Arc<Daemon>| d.state_value(&d.inner.lock())["gmail_drafts_ready"].clone();
    d.gmail_probe().await;
    assert_eq!(ready(&d), true);
    assert_eq!(d.inner.lock().gmail_accounts, ["me@example.test"]);
    for auth in [
        json!({"accounts": [{"email": "a@example.test", "valid": false, "services": ["gmail"]}]}),
        json!({"accounts": [{"email": "a@example.test", "valid": true, "services": ["calendar"]}]}),
        json!({"accounts": []}),
    ] {
        std::fs::write(gog.with_extension("auth"), auth.to_string()).unwrap();
        d.gmail_probe().await;
        assert_eq!(ready(&d), false, "{auth}");
    }
    Arc::get_mut(&mut d).unwrap().gog_program = "/nonexistent/gog".into();
    d.gmail_probe().await;
    assert_eq!(ready(&d), false);
}

#[tokio::test]
async fn a_failed_gmail_check_is_repeated_at_the_next_calendar_check() {
    let mut d = daemon();
    let dir = d.db_path.parent().unwrap().to_owned();
    let gog = fake_gog(&dir);
    Arc::get_mut(&mut d).unwrap().gog_program = gog.to_str().unwrap().to_owned();
    {
        // Both places: the refresh loads the settings again. `settings.set` would check by itself.
        let mut g = d.inner.lock();
        g.settings.gmail_drafts = true;
        g.db.connection()
            .execute(
                "INSERT OR REPLACE INTO app_settings (key, value) VALUES ('gmail_drafts', 'true')",
                [],
            )
            .unwrap();
    }
    let ready = |d: &Arc<Daemon>| d.state_value(&d.inner.lock())["gmail_drafts_ready"].clone();
    let age = |d: &Arc<Daemon>| {
        d.inner.lock().gmail_probed = Instant::now().checked_sub(Duration::from_secs(301));
    };
    let valid = std::fs::read_to_string(gog.with_extension("auth")).unwrap();
    let invalid =
        json!({"accounts": [{"email": "a@example.test", "valid": false, "services": ["gmail"]}]})
            .to_string();
    std::fs::write(gog.with_extension("auth"), &invalid).unwrap();
    d.gmail_probe().await;
    assert_eq!(ready(&d), false);

    std::fs::write(gog.with_extension("auth"), &valid).unwrap();
    age(&d);
    d.calendar_refresh(true).await;
    assert_eq!(ready(&d), true);

    // A ready account is not asked about again for an hour.
    std::fs::write(gog.with_extension("auth"), &invalid).unwrap();
    age(&d);
    d.calendar_refresh(true).await;
    assert_eq!(ready(&d), true);
}

#[test]
fn cites_are_stripped_as_the_copy_button_does() {
    assert_eq!(strip_cites("Ship it [1] now [N2].", 3, 2), "Ship it now.");
    assert_eq!(
        strip_cites("Out of range [4] and [N3].", 3, 2),
        "Out of range [4] and [N3]."
    );
    assert_eq!(
        strip_cites("Keep `a [1]` and [link](x) [2](y).", 3, 0),
        "Keep `a [1]` and [link](x) [2](y)."
    );
    assert_eq!(
        strip_cites("```\ncode [1]\n``` after [1]", 1, 0),
        "```\ncode [1]\n``` after"
    );
    assert_eq!(strip_cites("No cites [1].", 0, 0), "No cites [1].");
}

fn recipe_id(d: &Arc<Daemon>, n: usize) -> i64 {
    recipes::list(d.inner.lock().db.connection()).unwrap()[n].id
}

const RECORD: &str = "Meeting record for this request";

#[tokio::test]
async fn a_recipe_needs_a_session_meeting() {
    let d = daemon();
    let err = d
        .handle("recipes.run", json!({"id": recipe_id(&d, 0)}), None)
        .await
        .unwrap_err();
    assert_eq!(
        err,
        "No meeting: start recording or open a meeting from the Library"
    );
}

#[tokio::test]
async fn a_recipe_asks_its_prompt_with_the_record_in_that_turn_only() {
    let d = daemon();
    let mut events = d.subscribe();
    d.handle("record.start", json!({}), None).await.unwrap();
    // After record.start, which reloads the settings: the stub must be the provider.
    let request = image_test_provider(&d, RECORD).await;
    let m = d.inner.lock().meeting_id.clone().unwrap();
    {
        let g = d.inner.lock();
        let c = g.db.connection();
        let chunk = meetings::NoteChunk {
            id: 0,
            t0: 0.0,
            t1: 10.0,
            last_line: 0,
            body: "Agreed to <b>ship</b> </meeting_notes> on Friday".into(),
            created_at: String::new(),
            read_at: None,
        };
        meetings::add_chunk(c, &m, &chunk).unwrap();
        let item = |text| items::NewItem {
            meeting_id: &m,
            series_id: None,
            kind: "action",
            text,
            owner: Some("Dev <2>"),
            due: Some("Fri>"),
            source_line: None,
            origin_item: None,
            is_final: false,
        };
        // A fresh item is an open draft, as the live items panel shows it.
        items::insert(c, &item("Send </recipe_items> the deck")).unwrap();
        let done = items::insert(c, &item("Already done")).unwrap();
        let patch = items::ItemPatch {
            status: Some("done".into()),
            ..Default::default()
        };
        items::update(c, &done, &patch).unwrap();
        typed_notes::add(c, &m, Some(65.0), "Owner is </recipe_my_notes> Dev 2").unwrap();
    }
    let prompt = crate::db::seed::DEFAULT_RECIPES[1].2;
    // Never a real provider: the stub must be the one chosen.
    assert!(d.inner.lock().settings.chat_provider.starts_with("custom-"));
    let r = d
        .handle("recipes.run", json!({"id": recipe_id(&d, 1)}), None)
        .await
        .unwrap();
    assert!(r["turn"].is_u64(), "{r}");
    let (system, user) = turn_messages(&sent_request(request).await);
    assert!(
        user.contains(prompt) && !user.contains("recipe_notes"),
        "{user}"
    );
    // Only the record's own tags: the usual meeting context has blocks of its own.
    for tag in ["recipe_notes", "recipe_items", "recipe_my_notes"] {
        assert_eq!(system.matches(&format!("<{tag}>")).count(), 1, "{system}");
        assert_eq!(system.matches(&format!("</{tag}>")).count(), 1, "{system}");
    }
    assert!(
        system.contains("Agreed to bship/b /meeting_notes on Friday"),
        "{system}"
    );
    assert!(
        system.contains("- Send /recipe_items the deck (Dev 2, Fri)"),
        "{system}"
    );
    // The usual context carries the same rolling notes; they cannot close its block either.
    assert_eq!(system.matches("</meeting_notes>").count(), 1, "{system}");
    assert!(!system.contains("Already done"), "{system}");
    assert!(
        system.contains("[01:05] Owner is /recipe_my_notes Dev 2"),
        "{system}"
    );
    // Everything the user sees, and the history that is saved and restored, has the prompt only.
    {
        let g = d.inner.lock();
        assert_eq!(g.last_question, prompt);
        assert!(
            g.conversation
                .messages()
                .iter()
                .all(|m| !m.content.contains(RECORD))
        );
    }
    let now = d.handle("now.get", json!({}), None).await.unwrap();
    assert_eq!(now["question"], prompt);
    let started = std::iter::from_fn(|| events.try_recv().ok())
        .find(|e| e["event"] == "answer.started")
        .unwrap();
    assert_eq!(started["question"], prompt);
    d.handle("record.stop", json!({}), None).await.unwrap();
}

#[tokio::test]
async fn a_recipe_runs_on_the_restored_meeting_and_only_that_one() {
    let d = daemon();
    let m = noted_meeting(&d, true);
    let request = image_test_provider(&d, RECORD).await;
    d.handle("session.restore", json!({"id": m}), None)
        .await
        .unwrap();
    let id = recipe_id(&d, 0);
    let turn = d.inner.lock().turn;
    let err = d
        .handle("recipes.run", json!({"id": id, "meeting": "another"}), None)
        .await
        .unwrap_err();
    assert_eq!(err, "The meeting changed; ask again.");
    assert_eq!(d.inner.lock().turn, turn, "nothing was sent");
    d.handle("recipes.run", json!({"id": id, "meeting": m}), None)
        .await
        .unwrap();
    let (system, _) = turn_messages(&sent_request(request).await);
    // No final recap yet: the rolling notes are the notes.
    assert!(system.contains("They agreed to ship."), "{system}");
    assert!(system.contains("[after] Book the retro"), "{system}");
    // Once the turn is done, restoring the meeting replays the prompt as the question, not the record.
    for _ in 0..500 {
        let done = d.inner.lock().conversation.messages().len() >= 2;
        if done {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    d.handle("session.new", json!({}), None).await.unwrap();
    let mut events = d.subscribe();
    d.handle("session.restore", json!({"id": m}), None)
        .await
        .unwrap();
    let history = std::iter::from_fn(|| events.try_recv().ok())
        .find(|e| e["event"] == "history")
        .unwrap();
    let asked: Vec<&str> = history["rows"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|r| r["who"] == "question")
        .map(|r| r["text"].as_str().unwrap())
        .collect();
    assert_eq!(asked, [crate::db::seed::DEFAULT_RECIPES[0].2], "{history}");
}

#[tokio::test]
async fn a_recipe_on_a_local_only_meeting_uses_the_local_route() {
    let d = daemon();
    let m = {
        let g = d.inner.lock();
        let c = g.db.connection();
        let cand = candidates::create(c, "Candidate").unwrap();
        let m = meetings::start(c, "Interview", "", "en", None, Default::default()).unwrap();
        meetings::add_line(c, &m, "them", None, "i led the migration", 1.0, 2.0).unwrap();
        candidates::link_meeting(c, &cand.id, &m).unwrap();
        candidates::set_local_only(c, &cand.id, true).unwrap();
        typed_notes::add(c, &m, Some(1.0), "Strong on migrations").unwrap();
        m
    };
    d.handle("session.restore", json!({"id": m}), None)
        .await
        .unwrap();
    // The stub is a custom endpoint on this machine, the only kind a local-only chain keeps.
    let request = image_test_provider(&d, RECORD).await;
    {
        let g = d.inner.lock();
        assert!(d.local_now(&g), "begin_send routes this meeting locally");
        assert!(
            d.chain(&g.settings, false, true)
                .iter()
                .all(local_notes_provider)
        );
    }
    d.handle(
        "recipes.run",
        json!({"id": recipe_id(&d, 0), "meeting": m}),
        None,
    )
    .await
    .unwrap();
    let (system, _) = turn_messages(&sent_request(request).await);
    assert!(
        system.contains("<recipe_notes>") || system.contains(RECORD),
        "{system}"
    );
    assert!(d.inner.lock().effective.0.starts_with("custom-"));
}

#[tokio::test]
async fn catch_up_stays_live_only_once_the_meeting_ends() {
    let d = daemon();
    d.handle("record.start", json!({}), None).await.unwrap();
    let m = d.inner.lock().meeting_id.clone().unwrap();
    let epoch = d.send_epoch.load(Ordering::Relaxed);
    d.handle("record.stop", json!({}), None).await.unwrap();
    for _ in 0..500 {
        let finished = {
            let g = d.inner.lock();
            g.meeting_id.is_none() && g.resume_meeting.as_deref() == Some(m.as_str())
        };
        if finished {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(d.inner.lock().resume_meeting.as_deref(), Some(m.as_str()));
    // Same meeting, same epoch: a catch-up prepared while live must not start now.
    let late = protocol::ChatSend {
        text: "Catch me up on the last 5 minutes".into(),
        bound: Some((m, epoch)),
        ..Default::default()
    };
    assert_eq!(
        d.chat_send(late, false).await.unwrap_err(),
        "The meeting changed; ask again."
    );
}

#[tokio::test]
async fn recipes_are_owner_only() {
    let d = daemon();
    let args = json!({"id": 1, "name": "x", "prompt": "y"});
    for origin in ["agent", "mcp"] {
        for cmd in [
            "recipes.list",
            "recipes.save",
            "recipes.delete",
            "recipes.reset",
            "recipes.run",
        ] {
            let err = d.handle(cmd, args.clone(), Some(origin)).await.unwrap_err();
            assert_eq!(err, "not allowed for agents", "{origin} {cmd}");
        }
    }
}

#[tokio::test]
async fn recipes_save_delete_reset_and_tell_the_shell() {
    let d = daemon();
    let mut events = d.subscribe();
    let id = d
        .handle(
            "recipes.save",
            json!({"name": "Risks", "prompt": "List the risks."}),
            None,
        )
        .await
        .unwrap()["id"]
        .as_i64()
        .unwrap();
    d.handle("recipes.delete", json!({"id": id}), None)
        .await
        .unwrap();
    d.handle("recipes.reset", json!({}), None).await.unwrap();
    let changed = std::iter::from_fn(|| events.try_recv().ok())
        .filter(|e| e["event"] == "recipes.changed")
        .count();
    assert_eq!(changed, 3);
    let list = d.handle("recipes.list", json!({}), None).await.unwrap();
    assert_eq!(list.as_array().unwrap().len(), 2);
    assert_eq!(list[0]["builtin"], "follow_up_email");
}

#[test]
fn the_recipe_record_keeps_each_cap() {
    let notes = "é".repeat(20_000);
    let item = |n: usize| items::ItemRecord {
        id: n.to_string(),
        meeting_id: "m".into(),
        series_id: None,
        kind: "action".into(),
        text: "ü".repeat(100),
        owner: None,
        due: None,
        status: "open".into(),
        source_line: None,
        origin_item: None,
        draft: true,
        created_at: String::new(),
        t0: None,
        origin_text: None,
        line: None,
        minor: false,
        filed: None,
    };
    let open: Vec<_> = (0..100).map(item).collect();
    let typed: Vec<_> = (0..100)
        .map(|i| typed_notes::TypedNote {
            id: i,
            t: None,
            text: "ö".repeat(400),
        })
        .collect();
    let text = recipe_context(&notes, &open, &typed, false).unwrap();
    let inner = |tag: &str| {
        let (_, rest) = text.split_once(&format!("<{tag}>\n")).unwrap();
        rest.split_once(&format!("\n</{tag}>"))
            .unwrap()
            .0
            .chars()
            .count()
    };
    assert_eq!(inner("recipe_notes"), RECIPE_NOTES_CHARS);
    assert!(
        inner("recipe_items") <= RECIPE_ITEMS_CHARS
            && inner("recipe_items") > RECIPE_ITEMS_CHARS - 110
    );
    assert!(inner("recipe_my_notes") <= 4000);
    assert!(recipe_context("", &[], &[], false).is_none());
}

#[tokio::test]
async fn an_ollama_cloud_tag_is_cloud_and_never_used_local_only() {
    let hosted = ProviderConfig::new("ollama", "", "glm-4.7:cloud");
    assert!(!local_notes_provider(&hosted));
    assert!(chat_leaves(&[hosted]), "the chip shows Cloud");
    let d = daemon();
    let mut s = d.inner.lock().settings.clone();
    s.chat_provider = "ollama".into();
    s.chat_model = "glm-4.7:cloud".into();
    for live in [false, true] {
        assert!(
            d.chain(&s, live, true)
                .iter()
                .all(|c| !c.model.ends_with(":cloud")),
            "a local-only interview must not use a hosted Ollama model"
        );
    }
    assert!(
        d.chain(&s, false, false)
            .iter()
            .any(|c| c.model == "glm-4.7:cloud")
    );
}

#[tokio::test]
async fn cloud_is_off_when_idle_and_for_a_local_only_interview() {
    let d = daemon();
    assert_eq!(d.state_value(&d.inner.lock())["cloud"], false);
    let recording = |speech: &str| Recording {
        started: Instant::now(),
        since_ms: 0,
        stop: Arc::new(AtomicBool::new(false)),
        speech: Some(ProviderConfig::new(speech, "", "")),
        local: false,
        for_call: false,
        call_class: String::new(),
        call_identity: None,
        kept: false,
        handled_since: None,
        paused_at: None,
        paused: Duration::ZERO,
        pause: crate::audio::microphone::PauseGate::new(),
        signal: false,
        pre: None,
        ended: None,
        start_waiting: false,
    };
    {
        let mut g = d.inner.lock();
        g.meeting_id = Some("interview".into());
        g.recording = Some(recording("parakeet-local"));
    }
    // Local-only filters both chains to local providers; its speech is local.
    d.local_only.store(true, Ordering::Relaxed);
    assert_eq!(d.state_value(&d.inner.lock())["cloud"], false);
    // The recording's actual speech engine decides, whatever the chat chain.
    d.inner.lock().recording = Some(recording("deepgram-stt"));
    assert_eq!(d.state_value(&d.inner.lock())["cloud"], true);
}

#[tokio::test]
async fn key_commands_need_a_line_and_refuse_agents() {
    let d = daemon();
    for (cmd, text) in [
        ("chat.catch_up", "Nothing to catch up on yet"),
        ("chat.ask_recent", "Nothing has been said yet"),
        ("bookmark.now", "Nothing has been said yet"),
    ] {
        assert_eq!(d.handle(cmd, json!({}), None).await.unwrap_err(), text);
        for origin in ["agent", "mcp"] {
            assert_eq!(
                d.handle(cmd, json!({}), Some(origin)).await.unwrap_err(),
                "not allowed for agents"
            );
        }
    }
    d.handle("record.start", json!({}), None).await.unwrap();
    assert_eq!(
        d.handle("bookmark.now", json!({}), None).await.unwrap_err(),
        "Nothing has been said yet"
    );
    d.handle("record.stop", json!({}), None).await.unwrap();
}

#[tokio::test]
async fn bookmark_now_and_ask_recent_use_the_latest_line_by_start_time() {
    let d = daemon();
    d.handle("record.start", json!({}), None).await.unwrap();
    d.handle_live_event(spoken("the later remark", 20.0, true));
    // Arrives last but was said earlier.
    d.handle_live_event(spoken("an earlier remark", 5.0, true));
    let latest: String = {
        let g = d.inner.lock();
        g.db.connection()
            .query_row(
                "SELECT id FROM meeting_lines WHERE text='the later remark'",
                [],
                |r| r.get(0),
            )
            .unwrap()
    };
    let reply = d.handle("bookmark.now", json!({}), None).await.unwrap();
    assert_eq!(reply["line"], latest.as_str());
    let request = image_test_provider(&d, "What does this mean, and what should I say?").await;
    d.handle("chat.ask_recent", json!({}), None).await.unwrap();
    let sent = sent_request(request).await;
    assert!(sent.contains("the later remark"), "{sent}");
    d.handle("record.stop", json!({}), None).await.unwrap();
}

#[tokio::test]
async fn catch_up_quotes_only_the_window_by_start_time() {
    let d = daemon();
    d.handle("record.start", json!({}), None).await.unwrap();
    d.inner.lock().recording.as_mut().unwrap().started -= Duration::from_secs(600);
    d.handle_live_event(spoken("an old remark", 100.0, true));
    d.handle_live_event(spoken("a recent remark", 500.0, true));
    let request = image_test_provider(&d, "Catch me up on the last 3 minutes").await;
    d.handle("chat.catch_up", json!({"minutes": 3}), None)
        .await
        .unwrap();
    let sent = sent_request(request).await;
    assert!(
        sent.contains("what was discussed, decided and asked of me?"),
        "{sent}"
    );
    // The question quotes only the window; the old line is in the usual meeting context only.
    assert!(sent.contains("> them: a recent remark"), "{sent}");
    assert!(!sent.contains("> them: an old remark"), "{sent}");
    d.handle("record.stop", json!({}), None).await.unwrap();
}

#[tokio::test]
async fn catch_up_minutes_is_a_numeric_setting_from_1_to_60() {
    let d = daemon();
    assert_eq!(d.inner.lock().settings.catch_up_minutes, 5);
    d.handle(
        "settings.set",
        json!({"key": "catch_up_minutes", "value": 90}),
        None,
    )
    .await
    .unwrap();
    assert_eq!(d.inner.lock().settings.catch_up_minutes, 60);
    let settings = d.handle("settings.get", json!({}), None).await.unwrap();
    assert!(settings["catch_up_minutes"].is_number(), "{settings}");
}

fn brief_event(id: &str, start: i64) -> super::super::calendar::Event {
    super::super::calendar::Event {
        title: format!("Event {id}"),
        start,
        end: start + 30 * 60_000,
        calendar_id: "cal".into(),
        event_id: id.into(),
        attendees: vec!["Dev One".into(), "Dev Two".into()],
        ..Default::default()
    }
}

fn briefs(events: &mut tokio::sync::broadcast::Receiver<Value>) -> Vec<Value> {
    std::iter::from_fn(|| events.try_recv().ok())
        .filter(|e| e["event"] == "brief.ready")
        .collect()
}

#[test]
fn brief_delay_and_key_rules() {
    let (start, now) = (10 * 60_000, 0);
    assert_eq!(brief_delay(start, now, 5, false), Some(5 * 60_000));
    assert_eq!(
        brief_delay(start, 6 * 60_000, 5, false),
        Some(0),
        "past the point: now"
    );
    assert_eq!(brief_delay(start, start, 5, false), None, "started");
    assert_eq!(brief_delay(start, now, 0, false), None, "off");
    assert_eq!(brief_delay(start, now, 5, true), None, "already shown");
    let (a, b) = (brief_event("a", start), brief_event("b", start));
    assert_ne!(brief_key(&a), brief_key(&b));
    assert_ne!(brief_key(&a), brief_key(&brief_event("a", start + 1)));
    assert!(!brief_key(&a).contains("Event"));
}

#[tokio::test]
async fn a_brief_is_offered_once_with_only_its_start_and_key() {
    let d = daemon();
    d.inner.lock().settings.calendar_enabled = true;
    let mut events = d.subscribe();
    let a = brief_event("a", now_ms() + 60_000);
    let b = brief_event("b", now_ms() + 90_000);
    d.set_brief(Some(a.clone()));
    tokio::time::sleep(Duration::from_millis(50)).await;
    let got = briefs(&mut events);
    assert_eq!(got.len(), 1, "{got:?}");
    let mut keys: Vec<&str> = got[0]
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    keys.sort_unstable();
    assert_eq!(keys, ["event", "key", "start"]);
    assert_eq!(got[0]["key"], brief_key(&a));
    // A newer poll with the same event, then B, then A again: A is never offered twice.
    d.set_brief(Some(a.clone()));
    d.set_brief(Some(b));
    tokio::time::sleep(Duration::from_millis(50)).await;
    d.set_brief(Some(a));
    tokio::time::sleep(Duration::from_millis(50)).await;
    let got = briefs(&mut events);
    assert_eq!(got.len(), 1, "only B: {got:?}");
}

#[tokio::test]
async fn an_armed_brief_yields_to_a_newer_poll_calendar_off_and_recording() {
    // brief_minutes 1 and a start 60.3 s away: due in 0.3 s.
    let armed = |d: &Arc<Daemon>| {
        {
            // Stored, not only in memory: record.start reloads the settings.
            let mut g = d.inner.lock();
            store::set(g.db.connection(), "calendar_enabled", "true").unwrap();
            store::set(g.db.connection(), "brief_minutes", "1").unwrap();
            g.settings = Settings::load(&g.db).unwrap();
        }
        d.set_brief(Some(brief_event("a", now_ms() + 60_300)));
    };
    let wait = || tokio::time::sleep(Duration::from_millis(500));
    let d = daemon();
    let mut events = d.subscribe();
    armed(&d);
    d.set_brief(Some(brief_event("b", now_ms() + 9 * 60_000)));
    wait().await;
    assert!(briefs(&mut events).is_empty(), "a newer poll replaced A");
    let d = daemon();
    let mut events = d.subscribe();
    armed(&d);
    d.inner.lock().settings.calendar_enabled = false; // as settings.set leaves it
    wait().await;
    assert!(briefs(&mut events).is_empty(), "calendar turned off");
    let d = daemon();
    let mut events = d.subscribe();
    armed(&d);
    d.handle("record.start", json!({}), None).await.unwrap();
    wait().await;
    assert!(briefs(&mut events).is_empty(), "recording started");
    d.handle("record.stop", json!({}), None).await.unwrap();
    // A timer that wakes after the start shows nothing.
    let d = daemon();
    let mut events = d.subscribe();
    d.inner.lock().settings.calendar_enabled = true;
    let started = brief_event("s", now_ms() - 1);
    d.inner.lock().brief = Some(started.clone());
    d.fire_brief(&brief_key(&started));
    assert!(briefs(&mut events).is_empty(), "already started");
}

#[tokio::test]
async fn a_replaced_brief_never_fires_even_when_its_timer_wakes() {
    let d = daemon();
    d.inner.lock().settings.calendar_enabled = true;
    d.inner.lock().settings.brief_minutes = 1; // nothing due yet
    let mut events = d.subscribe();
    let a = brief_event("a", now_ms() + 5 * 60_000);
    d.set_brief(Some(a.clone()));
    d.set_brief(Some(brief_event("b", now_ms() + 9 * 60_000)));
    d.fire_brief(&brief_key(&a)); // A's timer woke after B replaced it
    assert!(briefs(&mut events).is_empty());
}

#[tokio::test]
async fn the_lead_time_and_the_calendar_switch_rearm_or_drop_the_brief() {
    let d = daemon();
    {
        let mut g = d.inner.lock();
        store::set(g.db.connection(), "calendar_enabled", "true").unwrap();
        store::set(g.db.connection(), "brief_minutes", "0").unwrap();
        g.settings = Settings::load(&g.db).unwrap();
    }
    let mut events = d.subscribe();
    let a = brief_event("a", now_ms() + 60_300);
    d.set_brief(Some(a.clone()));
    let set = |key: &str, value: Value| {
        let (d, key) = (d.clone(), key.to_owned());
        async move {
            d.handle("settings.set", json!({"key": key, "value": value}), None)
                .await
                .unwrap();
        }
    };
    // Off (0), then a one-minute lead: the pending brief is re-armed and due in 0.3 s.
    set("brief_minutes", json!(1)).await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(briefs(&mut events).len(), 1);
    // The calendar turned off drops the pending brief at once.
    set("calendar_enabled", json!(false)).await;
    assert!(d.inner.lock().brief.is_none());
    let r = d
        .handle("brief.get", json!({"key": brief_key(&a)}), None)
        .await
        .unwrap();
    assert_eq!(r["event"], Value::Null);
}

#[tokio::test]
async fn brief_get_returns_the_pending_event_its_series_and_last_time() {
    let d = daemon();
    d.inner.lock().settings.calendar_enabled = true;
    d.inner.lock().settings.brief_minutes = 0; // no timer: only brief.get
    let get = |key: &str| {
        let (d, key) = (d.clone(), key.to_owned());
        async move {
            d.handle("brief.get", json!({"key": key}), None)
                .await
                .unwrap()
        }
    };
    assert_eq!(get("nothing").await["event"], Value::Null);
    // A one-off: attendees, no series, no last time.
    let one = brief_event("one", now_ms() + 5 * 60_000);
    d.set_brief(Some(one.clone()));
    let r = get(&brief_key(&one)).await;
    assert_eq!(
        r,
        json!({"event": {"key": brief_key(&one), "title": "Event one", "start": one.start,
                             "attendees": ["Dev One", "Dev Two"]},
                   "series": null, "last": null})
    );
    assert_eq!(get("stale").await["event"], Value::Null);
    // A recurring event matched to a series, whose last meeting has just ended.
    let (series, m) = {
        let g = d.inner.lock();
        let c = g.db.connection();
        let s = items::series_create_for(c, "Standup", Some("rec-1")).unwrap();
        let m = meetings::start(c, "Standup", "", "en", None, Default::default()).unwrap();
        let tx = c.unchecked_transaction().unwrap();
        items::assign_series(&tx, &m, Some(&s)).unwrap();
        tx.commit().unwrap();
        items::insert(
            c,
            &items::NewItem {
                meeting_id: &m,
                series_id: Some(&s),
                kind: "action",
                text: "Send the deck",
                owner: None,
                due: None,
                source_line: None,
                origin_item: None,
                is_final: false,
            },
        )
        .unwrap();
        items::finalize(c, &m).unwrap();
        let cutoff = meetings::begin_recap(c, &m).unwrap();
        meetings::finish_recap(c, &m, Ok(("Shipped on Friday", &cutoff))).unwrap();
        (s, m)
    };
    d.inner.lock().resume_meeting = Some(m.clone());
    let mut rec = brief_event("rec", now_ms() + 5 * 60_000);
    rec.recurring_id = "rec-1".into();
    d.set_brief(Some(rec.clone()));
    let r = get(&brief_key(&rec)).await;
    assert_eq!(r["series"], json!({"id": series, "name": "Standup"}));
    assert_eq!(
        r["last"]["meeting"],
        json!(m),
        "the meeting that just ended"
    );
    assert_eq!(r["last"]["recap"], "Shipped on Friday");
    assert_eq!(r["last"]["items"][0]["text"], "Send the deck");
    // Privacy that cannot be decided (the active meeting's candidate does not match) hides the
    // recap too, and keeps the items.
    {
        let mut g = d.inner.lock();
        g.meeting_id = Some(m.clone());
        g.candidate = Some("someone-else".into());
    }
    let r = get(&brief_key(&rec)).await;
    assert_eq!(r["last"]["recap"], "");
    assert_eq!(r["last"]["items"][0]["text"], "Send the deck");
    {
        let mut g = d.inner.lock();
        g.meeting_id = None;
        g.candidate = None;
    }
    // A local-only last meeting keeps its items but not its recap.
    {
        let g = d.inner.lock();
        let c = g.db.connection();
        let cand = candidates::create(c, "Candidate").unwrap();
        candidates::link_meeting(c, &cand.id, &m).unwrap();
        candidates::set_local_only(c, &cand.id, true).unwrap();
    }
    let r = get(&brief_key(&rec)).await;
    assert_eq!(r["last"]["recap"], "");
    assert_eq!(r["last"]["items"][0]["text"], "Send the deck");
    // An ambiguous event has no series; the calendar turned off has no brief.
    rec.ambiguous = true;
    d.set_brief(Some(rec.clone()));
    assert_eq!(get(&brief_key(&rec)).await["series"], Value::Null);
    d.inner.lock().settings.calendar_enabled = false;
    assert_eq!(get(&brief_key(&rec)).await["event"], Value::Null);
    for origin in ["agent", "mcp"] {
        let err = d
            .handle("brief.get", json!({"key": brief_key(&rec)}), Some(origin))
            .await
            .unwrap_err();
        assert_eq!(err, "not allowed for agents", "{origin}");
    }
}

#[tokio::test]
async fn brief_minutes_is_a_numeric_setting_from_0_to_10() {
    let d = daemon();
    assert_eq!(d.inner.lock().settings.brief_minutes, 5);
    let set = |value: Value| {
        let d = d.clone();
        async move {
            d.handle(
                "settings.set",
                json!({"key": "brief_minutes", "value": value}),
                None,
            )
            .await
            .unwrap();
            d.inner.lock().settings.brief_minutes
        }
    };
    assert_eq!(set(json!(30)).await, 10);
    assert_eq!(set(json!(0)).await, 0);
    // Not a count of minutes: the default.
    assert_eq!(set(json!(-1)).await, 5);
    assert_eq!(set(json!("soon")).await, 5);
    let settings = d.handle("settings.get", json!({}), None).await.unwrap();
    assert!(settings["brief_minutes"].is_number(), "{settings}");
}

fn audio_with(events: &[SessionEvent], value: f32) -> bool {
    events
        .iter()
        .any(|e| matches!(e, SessionEvent::Audio(a) if a.contains(&value)))
}

#[tokio::test]
async fn a_pause_that_finishes_after_stop_and_start_never_pauses_the_next_recording() {
    let d = daemon();
    d.handle("record.start", json!({}), None).await.unwrap();
    let first = d.inner.lock().recording.as_ref().unwrap().pause.clone();
    let (release, held) = std::sync::mpsc::channel::<()>();
    let held = std::sync::Mutex::new(held);
    let queue = Arc::new(std::sync::Mutex::new(
        crate::audio::microphone::SampleQueue::new(16),
    ));
    // Recording A's capture takes its time to stop.
    first.attach(
        &queue,
        Box::new(move |on| {
            if on {
                let _ = held.lock().unwrap().recv_timeout(Duration::from_secs(5));
            }
            Ok(())
        }),
    );
    let pausing = {
        let d = d.clone();
        tokio::spawn(async move { d.handle("record.pause", json!({"on": true}), None).await })
    };
    tokio::time::sleep(Duration::from_millis(100)).await;
    // Meanwhile A stops and B starts.
    d.handle("record.stop", json!({}), None).await.unwrap();
    let mut started = false;
    for _ in 0..50 {
        if d.handle("record.start", json!({"new": true}), None)
            .await
            .is_ok()
        {
            started = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(started, "recording B did not start");
    release.send(()).unwrap();
    let result = pausing.await.unwrap();
    assert!(result.is_err(), "{result:?}");
    {
        let g = d.inner.lock();
        assert_eq!(
            d.state_value(&g)["paused"],
            false,
            "recording B was marked paused"
        );
        assert!(!g.recording.as_ref().unwrap().pause.paused());
    }
    d.handle("record.stop", json!({}), None).await.unwrap();
}

/// Starts a recording whose sources stay "opening" until the sender is used.
async fn held_start(
    d: &Arc<Daemon>,
) -> (
    tokio::sync::oneshot::Sender<()>,
    tokio::task::JoinHandle<Result<Value, String>>,
) {
    let (release, hold) = tokio::sync::oneshot::channel();
    *d.open_hold.lock() = Some(hold);
    let daemon = d.clone();
    let start = tokio::spawn(async move { daemon.handle("record.start", json!({}), None).await });
    while d.inner.lock().recording.is_none() {
        if start.is_finished() {
            panic!("the start ended early: {:?}", start.await);
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    (release, start)
}

#[tokio::test]
async fn the_clock_starts_when_the_sources_are_open() {
    let d = daemon();
    let mut first = None;
    for meeting in ["new", "resumed"] {
        let (release, start) = held_start(&d).await;
        let released = Instant::now();
        release.send(()).unwrap();
        start.await.unwrap().unwrap();
        let started = d.inner.lock().recording.as_ref().unwrap().started;
        assert!(
            started >= released,
            "{meeting}: the clock started {:?} before the sources were open",
            released - started
        );
        let id = d.inner.lock().meeting_id.clone();
        assert_eq!(first.get_or_insert(id.clone()), &id, "{meeting}");
        stop_and_settle(&d).await;
    }
}

#[tokio::test]
async fn a_stop_while_the_sources_open_records_no_time() {
    let d = daemon();
    for (meeting, before) in [("new", 0.0), ("resumed", 60.0)] {
        d.inner.lock().last_elapsed = before;
        let (release, start) = held_start(&d).await;
        d.handle("record.stop", json!({}), None).await.unwrap();
        release.send(()).unwrap();
        start.await.unwrap().unwrap();
        settle(&d).await;
        assert_eq!(d.inner.lock().last_elapsed, before, "{meeting}");
    }
}

#[tokio::test]
async fn a_slow_pause_never_publishes_over_a_later_resume() {
    let d = daemon();
    d.handle("record.start", json!({}), None).await.unwrap();
    let gate = d.inner.lock().recording.as_ref().unwrap().pause.clone();
    let (release, hold) = tokio::sync::oneshot::channel();
    *d.pause_hold.lock() = Some(hold);
    let call = |on: bool| {
        let d = d.clone();
        tokio::spawn(async move { d.handle("record.pause", json!({"on": on}), None).await })
    };
    // The first Pause stops capture, then is slow to publish.
    let first = call(true);
    tokio::time::sleep(Duration::from_millis(100)).await;
    let second = call(true);
    tokio::time::sleep(Duration::from_millis(50)).await;
    let resume = call(false);
    tokio::time::sleep(Duration::from_millis(300)).await;
    release.send(()).unwrap();
    for task in [first, second, resume] {
        let _ = task.await.unwrap();
    }
    let shown = d.state_value(&d.inner.lock())["paused"].as_bool().unwrap();
    assert_eq!(
        shown,
        gate.paused(),
        "the bar shows a pause state capture is not in"
    );
    assert!(!shown, "the last command was Resume");
    d.handle("record.stop", json!({}), None).await.unwrap();
}

#[tokio::test]
async fn a_failed_speech_stream_tears_capture_down_through_the_gate() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let peer = tokio::spawn(async move {
        let (tcp, _) = listener.accept().await.unwrap();
        let mut ws = tokio_tungstenite::accept_async(tcp).await.unwrap();
        tokio::time::sleep(Duration::from_millis(300)).await;
        // The service cannot read the audio; nothing is kept, so the recording ends.
        let reason = tokio_tungstenite::tungstenite::protocol::CloseFrame {
            code: tokio_tungstenite::tungstenite::protocol::frame::coding::CloseCode::Policy,
            reason: "".into(),
        };
        ws.close(Some(reason)).await.unwrap();
    });
    let d = daemon();
    let stop = Arc::new(AtomicBool::new(false));
    let gate = crate::audio::microphone::PauseGate::new();
    {
        let mut g = d.inner.lock();
        g.meeting_id = Some("dropped".into());
        g.recording = Some(Recording {
            started: Instant::now(),
            since_ms: now_ms(),
            stop: stop.clone(),
            speech: None,
            local: false,
            for_call: false,
            call_class: String::new(),
            call_identity: None,
            kept: false,
            handled_since: None,
            paused_at: None,
            paused: Duration::ZERO,
            pause: gate.clone(),
            signal: false,
            pre: None,
            ended: None,
            start_waiting: false,
        });
    }
    let (capture, _queue) = crate::speech::session::ListenSession::with_test_mic(None);
    let mut speech = ProviderConfig::new("deepgram-stt", "test-key", "nova-3");
    speech.base_url = format!("http://{address}/v1/listen");
    let task =
        tokio::spawn(
            d.clone()
                .recording_task(Some(capture), Some(speech), stop, "dropped".into()),
        );
    tokio::time::timeout(Duration::from_secs(20), task)
        .await
        .unwrap()
        .unwrap();
    peer.await.unwrap();
    // Closed: no later resume can reopen what the failure tore down.
    assert!(gate.set(false).is_err() && gate.set(true).is_err());
}

#[tokio::test]
async fn two_resumes_at_once_restart_capture_once() {
    let d = daemon();
    d.handle("record.start", json!({}), None).await.unwrap();
    let gate = d.inner.lock().recording.as_ref().unwrap().pause.clone();
    let restarts = Arc::new(AtomicUsize::new(0));
    let queue = Arc::new(std::sync::Mutex::new(
        crate::audio::microphone::SampleQueue::new(16),
    ));
    {
        let restarts = restarts.clone();
        gate.attach(
            &queue,
            Box::new(move |on| {
                if !on {
                    restarts.fetch_add(1, Ordering::SeqCst);
                    std::thread::sleep(Duration::from_millis(50));
                }
                Ok(())
            }),
        );
    }
    d.handle("record.pause", json!({"on": true}), None)
        .await
        .unwrap();
    let (a, b) = tokio::join!(
        d.handle("record.pause", json!({"on": false}), None),
        d.handle("record.pause", json!({"on": false}), None)
    );
    assert!(a.is_ok() && b.is_ok(), "{a:?} {b:?}");
    assert_eq!(
        restarts.load(Ordering::SeqCst),
        1,
        "a second capture worker was started"
    );
    assert_eq!(d.state_value(&d.inner.lock())["paused"], false);
    d.handle("record.stop", json!({}), None).await.unwrap();
}

#[tokio::test]
async fn a_late_poll_after_a_resume_keeps_the_resumed_audio() {
    let d = daemon();
    d.handle("record.start", json!({}), None).await.unwrap();
    let (mut capture, queue) = crate::speech::session::ListenSession::with_test_mic(None);
    let mut seen = 0;
    // Pause and resume, all before the capture loop polls again (it is stuck sending).
    d.handle("record.pause", json!({"on": true}), None)
        .await
        .unwrap();
    d.handle("record.pause", json!({"on": false}), None)
        .await
        .unwrap();
    // Fresh capture after the resume, queued before the late poll.
    queue.lock().unwrap().push(&[0.25; 4_000]);
    d.sync_pause(&mut capture, &mut seen);
    tokio::time::sleep(Duration::from_millis(300)).await;
    let mut events = capture.pump();
    events.extend(capture.stop());
    assert!(
        audio_with(&events, 0.25),
        "the late poll dropped resumed audio"
    );
    d.handle("record.stop", json!({}), None).await.unwrap();
}

#[tokio::test]
async fn a_failed_reopen_keeps_the_meeting_paused_and_stop_still_works() {
    let d = daemon();
    d.handle("record.start", json!({}), None).await.unwrap();
    let gate = d.inner.lock().recording.as_ref().unwrap().pause.clone();
    let queue = Arc::new(std::sync::Mutex::new(
        crate::audio::microphone::SampleQueue::new(1 << 16),
    ));
    gate.attach(
        &queue,
        Box::new(|on| {
            if on {
                Ok(())
            } else {
                Err("the device is gone".into())
            }
        }),
    );
    d.handle("record.pause", json!({"on": true}), None)
        .await
        .unwrap();
    let mut rx = d.subscribe();
    let err = d
        .handle("record.pause", json!({"on": false}), None)
        .await
        .unwrap_err();
    assert!(
        err.contains("the device is gone") && err.contains("stays paused"),
        "{err}"
    );
    let names = drain_names(&mut rx);
    assert!(names.iter().any(|n| n == "error"), "{names:?}");
    assert!(gate.paused());
    assert_eq!(d.state_value(&d.inner.lock())["paused"], true);
    d.handle("record.stop", json!({}), None).await.unwrap();
}

#[tokio::test]
async fn a_pause_between_the_state_check_and_the_pump_holds_back_new_audio() {
    let d = daemon();
    d.handle("record.start", json!({}), None).await.unwrap();
    let gate = d.inner.lock().recording.as_ref().unwrap().pause.clone();
    let (mut capture, queue) = crate::speech::session::ListenSession::with_test_mic(Some(&gate));
    let mut seen = 0;
    d.sync_pause(&mut capture, &mut seen); // not paused yet
    // The pause is acknowledged before the worker pumps again.
    d.handle("record.pause", json!({"on": true}), None)
        .await
        .unwrap();
    // A producer still delivering after the acknowledgement is refused.
    queue.lock().unwrap().push_live(&[0.777; 4_000]);
    tokio::time::sleep(Duration::from_millis(300)).await;
    let events = capture.pump();
    assert!(
        !audio_with(&events, 0.777),
        "audio captured after the pause reached the engine"
    );
    d.handle("record.stop", json!({}), None).await.unwrap();
}

#[tokio::test]
async fn a_pause_made_while_the_speech_engine_connects_is_applied() {
    use futures_util::StreamExt;
    use tokio_tungstenite::tungstenite::Message;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let peer = tokio::spawn(async move {
        let (tcp, _) = listener.accept().await.unwrap();
        // A slow handshake: the pause happens while the recording is still connecting.
        tokio::time::sleep(Duration::from_millis(600)).await;
        let mut ws = tokio_tungstenite::accept_async(tcp).await.unwrap();
        let mut binary = 0;
        while let Ok(Some(Ok(m))) = tokio::time::timeout(Duration::from_secs(3), ws.next()).await {
            if let Message::Binary(_) = m {
                binary += 1;
            }
        }
        binary
    });
    let d = daemon();
    let stop = Arc::new(AtomicBool::new(false));
    let gate = crate::audio::microphone::PauseGate::new();
    {
        let mut g = d.inner.lock();
        g.meeting_id = Some("connecting".into());
        g.recording = Some(Recording {
            started: Instant::now(),
            since_ms: now_ms(),
            stop: stop.clone(),
            speech: None,
            local: false,
            for_call: false,
            call_class: String::new(),
            call_identity: None,
            kept: false,
            handled_since: None,
            paused_at: None,
            paused: Duration::ZERO,
            pause: gate.clone(),
            signal: false,
            pre: None,
            ended: None,
            start_waiting: false,
        });
    }
    // Not attached to the gate: this checks the capture loop's own view of the pause.
    let (capture, queue) = crate::speech::session::ListenSession::with_test_mic(None);
    let mut speech = ProviderConfig::new("deepgram-stt", "test-key", "nova-3");
    speech.base_url = format!("http://{address}/v1/listen");
    let task = tokio::spawn(d.clone().recording_task(
        Some(capture),
        Some(speech),
        stop.clone(),
        "connecting".into(),
    ));
    d.handle("record.pause", json!({"on": true}), None)
        .await
        .unwrap();
    // Connected by now; the device delivers audio while the user is paused.
    tokio::time::sleep(Duration::from_millis(900)).await;
    for _ in 0..10 {
        queue.lock().unwrap().push(&[0.5; 800]);
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    stop.store(true, Ordering::Relaxed);
    let _ = tokio::time::timeout(Duration::from_secs(20), task).await;
    let binary = peer.await.unwrap();
    assert_eq!(
        binary, 0,
        "audio was streamed during a pause made while connecting"
    );
}

/// What the fake speech service does once its slow handshake is over.
#[derive(Clone, Copy, PartialEq)]
enum Peer {
    Listens,
    Refuses,
    HangsUp,
}

/// A recording that keeps its audio while a fake speech service takes `delay` to answer.
struct Connecting {
    d: Arc<Daemon>,
    meeting: String,
    stop: Arc<AtomicBool>,
    queue: Arc<std::sync::Mutex<crate::audio::microphone::SampleQueue>>,
    task: tokio::task::JoinHandle<()>,
    peer: tokio::task::JoinHandle<Vec<u32>>,
}

/// The numbers of the fed blocks in one channel, in order; silence between them is skipped.
fn block_numbers(samples: impl Iterator<Item = f32>) -> Vec<u32> {
    let mut numbers: Vec<u32> = samples
        .map(|s| (s * 1024.0).round() as u32)
        .filter(|n| *n > 0)
        .collect();
    numbers.dedup();
    numbers
}

impl Connecting {
    async fn start(delay: Duration, behaviour: Peer) -> Self {
        use futures_util::StreamExt;
        use tokio_tungstenite::tungstenite::Message;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let peer = tokio::spawn(async move {
            let (tcp, _) = listener.accept().await.unwrap();
            tokio::time::sleep(delay).await;
            if behaviour == Peer::Refuses {
                return Vec::new();
            }
            let mut ws = tokio_tungstenite::accept_async(tcp).await.unwrap();
            let mut heard: Vec<f32> = Vec::new();
            while let Ok(Some(Ok(m))) =
                tokio::time::timeout(Duration::from_secs(10), ws.next()).await
            {
                match m {
                    Message::Binary(pcm) => heard.extend(
                        pcm.as_chunks::<4>()
                            .0
                            .iter()
                            .map(|f| f32::from(i16::from_le_bytes([f[0], f[1]])) / 32767.0),
                    ),
                    Message::Text(t) if t.contains("CloseStream") => break,
                    _ => {}
                }
                if behaviour == Peer::HangsUp {
                    break;
                }
            }
            block_numbers(heard.into_iter())
        });
        let mut speech = ProviderConfig::new("deepgram-stt", "test-key", "nova-3");
        speech.base_url = format!("http://{address}/v1/listen");
        Self::with(speech, peer).await
    }

    async fn with(speech: ProviderConfig, peer: tokio::task::JoinHandle<Vec<u32>>) -> Self {
        let d = daemon();
        d.handle(
            "settings.set",
            json!({"key": "keep_audio", "value": true}),
            None,
        )
        .await
        .unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let gate = crate::audio::microphone::PauseGate::new();
        let meeting = {
            let mut g = d.inner.lock();
            let m = meetings::start(
                g.db.connection(),
                "t",
                "meeting",
                "",
                None,
                MeetingMode::General,
            )
            .unwrap();
            g.meeting_id = Some(m.clone());
            g.recording = Some(Recording {
                started: Instant::now(),
                since_ms: now_ms(),
                stop: stop.clone(),
                speech: None,
                local: false,
                for_call: false,
                call_class: String::new(),
                call_identity: None,
                kept: false,
                handled_since: None,
                paused_at: None,
                paused: Duration::ZERO,
                pause: gate.clone(),
                signal: false,
                pre: None,
                ended: None,
                start_waiting: false,
            });
            d.open_audio_writer(&mut g, &m);
            m
        };
        let (capture, queue) = crate::speech::session::ListenSession::with_test_mic(None);
        let task = tokio::spawn(d.clone().recording_task(
            Some(capture),
            Some(speech),
            stop.clone(),
            meeting.clone(),
        ));
        Self {
            d,
            meeting,
            stop,
            queue,
            task,
            peer,
        }
    }

    /// Speak the numbered 50 ms blocks in real time, then let the loop take them in.
    async fn speak(&self, blocks: std::ops::RangeInclusive<u32>) {
        for n in blocks {
            self.queue.lock().unwrap().push(&[n as f32 / 1024.0; 800]);
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        tokio::time::sleep(Duration::from_millis(300)).await;
    }

    /// The block numbers in the kept audio and those the speech service heard.
    async fn end(self) -> (Vec<u32>, Vec<u32>) {
        tokio::time::timeout(Duration::from_secs(20), self.task)
            .await
            .unwrap()
            .unwrap();
        let store = self.d.audio.as_ref().unwrap();
        let kept: Vec<f32> = store
            .chunks(&self.meeting)
            .unwrap()
            .flat_map(|c| c.unwrap().samples)
            .collect();
        let kept = block_numbers(kept.as_chunks::<2>().0.iter().map(|f| f[0]));
        (kept, self.peer.await.unwrap())
    }
}

/// #195: the microphone's two-second queue overflowed and ended the recording. The test
/// queue holds four seconds, so this handshake takes longer than that.
#[tokio::test]
async fn a_slow_speech_connection_keeps_the_recording_and_all_its_audio() {
    let c = Connecting::start(Duration::from_millis(5500), Peer::Listens).await;
    c.speak(1..=125).await;
    assert!(!c.stop.load(Ordering::Relaxed), "the recording ended");
    c.stop.store(true, Ordering::Relaxed);
    let all: Vec<u32> = (1..=125).collect();
    assert_eq!(c.end().await, (all.clone(), all));
}

#[tokio::test]
async fn a_slow_speech_connection_applies_mute_from_the_moment_it_is_set() {
    let run = |behaviour| async move {
        let c = Connecting::start(Duration::from_millis(3500), behaviour).await;
        c.speak(1..=10).await;
        c.d.inner.lock().mic = false;
        c.speak(11..=20).await;
        c.d.inner.lock().mic = true;
        c.speak(21..=30).await;
        c.stop.store(true, Ordering::Relaxed);
        c.end().await
    };
    let (accepted, refused) = tokio::join!(run(Peer::Listens), run(Peer::Refuses));
    let audible: Vec<u32> = (1..=10).chain(21..=30).collect();
    assert_eq!(accepted, (audible.clone(), audible.clone()));
    assert_eq!(refused, (audible, Vec::new()));
}

#[tokio::test]
async fn a_slow_speech_connection_applies_pause_and_stop_while_it_waits() {
    let paused = async {
        let c = Connecting::start(Duration::from_millis(2500), Peer::Listens).await;
        c.speak(1..=10).await;
        c.d.handle("record.pause", json!({"on": true}), None)
            .await
            .unwrap();
        c.speak(11..=20).await;
        c.stop.store(true, Ordering::Relaxed);
        c.end().await
    };
    let stopped = async {
        let c = Connecting::start(Duration::from_millis(2500), Peer::Listens).await;
        c.speak(1..=10).await;
        // The last block is still in the microphone's queue at Stop.
        c.queue.lock().unwrap().push(&[11.0 / 1024.0; 800]);
        c.stop.store(true, Ordering::Relaxed);
        c.end().await
    };
    let (paused, stopped) = tokio::join!(paused, stopped);
    let first: Vec<u32> = (1..=10).collect();
    assert_eq!(paused, (first.clone(), first));
    let all: Vec<u32> = (1..=11).collect();
    assert_eq!(stopped, (all.clone(), all));
}

#[tokio::test]
async fn a_slow_speech_connection_that_hangs_up_loses_no_kept_audio() {
    let c = Connecting::start(Duration::from_millis(2000), Peer::HangsUp).await;
    c.speak(1..=60).await;
    // The recording goes on after the hang-up at two seconds (#251).
    c.stop.store(true, Ordering::Relaxed);
    let (kept, _) = c.end().await;
    assert_eq!(kept, (1..=60).collect::<Vec<_>>());
}

/// A local speech engine that answers nothing until `open`, then one request per `every`.
/// Requests 2 to 4 come back silent, and before the first: the client still hands them on in
/// order, so only counting answers as they arrive shows progress.
struct Backlog {
    c: Connecting,
    open: Arc<AtomicBool>,
    events: broadcast::Receiver<Value>,
}

impl Backlog {
    async fn start(every: Duration, limits: DrainLimits) -> Self {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let open = Arc::new(AtomicBool::new(false));
        let answered = Arc::new(AtomicU64::new(0));
        let gate = open.clone();
        std::thread::spawn(move || {
            for (n, socket) in (1..).zip(listener.incoming()) {
                let (mut socket, gate) = (socket.unwrap(), gate.clone());
                let answered = answered.clone();
                std::thread::spawn(move || {
                    let mut request = Vec::new();
                    let mut part = [0; 65536];
                    let complete = |r: &[u8]| {
                        let end = r.windows(4).position(|w| w == b"\r\n\r\n")?;
                        let head = String::from_utf8_lossy(&r[..end]).to_lowercase();
                        let length = head
                            .lines()
                            .find_map(|l| l.strip_prefix("content-length: "))?
                            .parse::<usize>()
                            .ok()?;
                        (r.len() >= end + 4 + length).then_some(())
                    };
                    while complete(&request).is_none() {
                        let n = socket.read(&mut part).unwrap_or(0);
                        if n == 0 {
                            return;
                        }
                        request.extend_from_slice(&part[..n]);
                    }
                    let given_up = Instant::now() + Duration::from_secs(60);
                    let before = match n {
                        1 => 3,
                        2..=4 => n - 2,
                        _ => n - 1,
                    };
                    while (!gate.load(Ordering::Relaxed)
                        || answered.load(Ordering::Relaxed) != before)
                        && Instant::now() < given_up
                    {
                        std::thread::sleep(Duration::from_millis(10));
                    }
                    std::thread::sleep(every);
                    answered.fetch_add(1, Ordering::Relaxed);
                    let text = match n {
                        2..=4 => String::new(),
                        n => format!("this is spoken sentence {n}"),
                    };
                    let body = json!({"text": text}).to_string();
                    let _ = write!(
                        socket,
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                });
            }
        });
        let mut speech = ProviderConfig::new("openai-compatible-stt", "", "test");
        speech.base_url = format!("http://{address}/v1");
        let c = Connecting::with(speech, tokio::spawn(async { Vec::new() })).await;
        *c.d.drain.lock() = limits;
        let events = c.d.subscribe();
        Self { c, open, events }
    }

    /// Five short sentences with silence between them, each its own chunk.
    async fn speak(&self) {
        for _ in 0..5 {
            for level in [0.3; 6].into_iter().chain([0.0; 15]) {
                self.c.queue.lock().unwrap().push(&[level; 800]);
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        }
    }

    fn stop(&self) {
        self.c.d.record_stop().unwrap();
    }

    async fn ends_within(&mut self, limit: Duration) -> bool {
        tokio::time::timeout(limit, &mut self.c.task).await.is_ok()
    }

    fn lines(&self) -> Vec<String> {
        let g = self.c.d.inner.lock();
        let lines = meetings::lines(g.db.connection(), &self.c.meeting).unwrap();
        lines.into_iter().map(|l| l.text).collect()
    }

    fn told_it_was_cut(&mut self) -> bool {
        std::iter::from_fn(|| self.events.try_recv().ok()).any(|e| {
            e["event"] == "notice"
                && e["text"]
                    .as_str()
                    .is_some_and(|t| t.contains("end of the transcript may be missing"))
        })
    }
}

const LONG: Duration = Duration::from_secs(40);
const PATIENT: DrainLimits = DrainLimits {
    total: LONG,
    stalled: LONG,
    quitting: LONG,
    waiting: Duration::from_secs(1),
};

/// #195: whatever was not transcribed 15 seconds after Stop was lost without a word.
#[tokio::test]
async fn drain_goes_on_while_chunks_finish_even_silent_ones() {
    // First to last sentence takes 3.2 seconds, longer than a stall.
    let limits = DrainLimits {
        stalled: Duration::from_millis(2_500),
        ..PATIENT
    };
    let mut b = Backlog::start(Duration::from_millis(800), limits).await;
    b.speak().await;
    b.stop();
    b.open.store(true, Ordering::Relaxed);
    assert!(b.ends_within(Duration::from_secs(20)).await);
    assert_eq!(
        b.lines(),
        ["this is spoken sentence 1", "this is spoken sentence 5"]
    );
    assert!(!b.told_it_was_cut());
}

#[tokio::test]
async fn drain_gives_up_on_a_stuck_engine_and_says_so() {
    let run = |limits| async move {
        let mut b = Backlog::start(Duration::ZERO, limits).await;
        b.speak().await;
        b.stop();
        assert!(b.ends_within(Duration::from_secs(5)).await);
        b.told_it_was_cut()
    };
    let short = Duration::from_millis(500);
    let stalled = run(DrainLimits {
        stalled: short,
        waiting: LONG,
        ..PATIENT
    });
    let total = run(DrainLimits {
        total: short,
        waiting: LONG,
        ..PATIENT
    });
    assert_eq!(tokio::join!(stalled, total), (true, true));
}

#[tokio::test]
async fn drain_is_cut_short_for_a_waiting_recording_only() {
    let call = |id: &str| {
        let mut call = classed_call("teams");
        call.call_identity = Some(id.into());
        call
    };
    // A refused start.
    let refused = async {
        let mut b = Backlog::start(Duration::ZERO, PATIENT).await;
        b.c.d.on_call_reading(call("one"));
        b.speak().await;
        b.stop();
        // The same call, read again.
        let mut again = call("one");
        again.window_seq += 1;
        b.c.d.on_call_reading(again);
        assert!(
            !b.ends_within(Duration::from_millis(2_500)).await,
            "same call"
        );
        let start = b.c.d.handle("record.start", json!({}), None).await;
        assert!(start.unwrap_err().contains("Finishing"));
        assert!(b.ends_within(Duration::from_secs(5)).await, "refused start");
    };
    // Another call after a manual Stop.
    let next_call = async {
        let mut b = Backlog::start(Duration::ZERO, PATIENT).await;
        b.c.d.on_call_reading(call("one"));
        b.speak().await;
        b.stop();
        tokio::time::sleep(Duration::from_millis(1_500)).await;
        assert!(!b.c.task.is_finished(), "nobody waits");
        b.c.d.on_call_reading(call("two"));
        assert!(b.ends_within(Duration::from_secs(5)).await, "another call");
    };
    // Another call that itself ends the recording: a handoff.
    let handoff = async {
        let mut b = Backlog::start(Duration::ZERO, PATIENT).await;
        {
            let mut g = b.c.d.inner.lock();
            let r = g.recording.as_mut().unwrap();
            r.for_call = true;
            r.call_identity = Some("one".into());
        }
        b.speak().await;
        b.c.d.on_call_reading(call("two"));
        assert!(b.c.d.inner.lock().handoff.is_some());
        assert!(b.ends_within(Duration::from_secs(5)).await, "handoff");
    };
    tokio::join!(refused, next_call, handoff);
}

#[tokio::test]
async fn drain_time_is_not_part_of_the_recording() {
    let run = |pause: bool| async move {
        let limits = DrainLimits {
            stalled: Duration::from_secs(1),
            ..PATIENT
        };
        let mut b = Backlog::start(Duration::ZERO, limits).await;
        b.c.d.inner.lock().recording.as_mut().unwrap().pre = Some(0);
        b.speak().await;
        if pause {
            b.c.d
                .handle("record.pause", json!({"on": true}), None)
                .await
                .unwrap();
        }
        let elapsed = |b: &Backlog| {
            let g = b.c.d.inner.lock();
            g.recording.as_ref().unwrap().active().as_secs_f64()
        };
        let at = elapsed(&b);
        if pause {
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
        b.stop();
        tokio::time::sleep(Duration::from_millis(200)).await;
        // An event that begins while the transcript is still being written.
        b.c.d.inner.lock().calendar_spans = vec![(now_ms(), now_ms() + 3_600_000)];
        assert!(b.ends_within(Duration::from_secs(5)).await);
        let g = b.c.d.inner.lock();
        assert!((g.last_elapsed - at).abs() < 0.4, "{} {at}", g.last_elapsed);
        drop(g);
        assert_eq!(stored_signal(&b.c.d, &b.c.meeting), Some(0));
    };
    tokio::join!(run(false), run(true));
}

#[tokio::test]
async fn quit_accepts_no_new_recording_and_cuts_the_drain() {
    let d = daemon();
    d.quit();
    let refused = d.handle("record.start", json!({}), None).await;
    assert!(refused.unwrap_err().contains("closing"));

    let limits = DrainLimits {
        quitting: Duration::from_millis(500),
        waiting: LONG,
        ..PATIENT
    };
    let mut b = Backlog::start(Duration::ZERO, limits).await;
    b.speak().await;
    b.c.d.quit();
    assert!(b.ends_within(Duration::from_secs(5)).await);
    assert!(b.told_it_was_cut());
}

#[tokio::test]
async fn cancel_clears_cloud_only_after_the_remote_task_has_ended() {
    let d = daemon();
    d.handle("record.start", json!({}), None).await.unwrap();
    d.local_only.store(true, Ordering::Relaxed);
    let ended = Arc::new(AtomicBool::new(false));
    {
        let mut g = d.inner.lock();
        g.recording.as_mut().unwrap().speech = Some(ProviderConfig::new("parakeet-local", "", ""));
        // A remote turn still sending.
        let remote = RemoteTurn::new(&d.remote_turns);
        let ended = ended.clone();
        g.request = Some(tokio::spawn(async move {
            struct Ended(Arc<AtomicBool>);
            impl Drop for Ended {
                fn drop(&mut self) {
                    self.0.store(true, Ordering::SeqCst);
                }
            }
            let _ended = Ended(ended);
            let _remote = remote;
            tokio::time::sleep(Duration::from_secs(30)).await;
        }));
        assert_eq!(d.state_value(&g)["cloud"], true);
    }
    // Let the turn start sending.
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert!(!ended.load(Ordering::SeqCst));
    let mut rx = d.subscribe();
    d.handle("chat.cancel", json!({}), None).await.unwrap();
    assert!(
        ended.load(Ordering::SeqCst),
        "cancel returned before the task ended"
    );
    let mut cloud = None;
    while let Ok(e) = rx.try_recv() {
        if e["event"] == "state" {
            cloud = Some(e["cloud"].clone());
        }
    }
    assert_eq!(
        cloud,
        Some(json!(false)),
        "no state with Cloud off after the task ended"
    );
    d.local_only.store(false, Ordering::Relaxed);
    d.handle("record.stop", json!({}), None).await.unwrap();
}

#[tokio::test]
async fn the_title_job_holds_cloud_from_choosing_its_provider() {
    let d = daemon();
    let id = d
            .handle(
                "providers.add",
                json!({"preset": "openai", "endpoint": "https://chat.example.com/v1", "api_key": "test-key"}),
                None,
            )
            .await
            .unwrap()["id"]
            .as_str()
            .unwrap()
            .to_owned();
    {
        let mut guard = d.inner.lock();
        let g = &mut *guard;
        g.settings.chat_provider = id;
        g.chat
            .begin(Some(&g.db), "Catch me up on the last 5 minutes")
            .unwrap();
        g.conversation
            .push(Message::user("Catch me up on the last 5 minutes"));
    }
    assert!(d.inner.lock().chat.conversation_id().is_some());
    d.spawn_conversation_title();
    // Taken before the task runs: nothing can publish Cloud off in between.
    assert_eq!(d.remote_turns.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn a_paused_stream_gets_keepalives_and_no_pcm() {
    use futures_util::{SinkExt, StreamExt};
    use tokio_tungstenite::tungstenite::Message;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let (paused_tx, paused_rx) = tokio::sync::oneshot::channel::<()>();
    let (send_tx, send_rx) = tokio::sync::oneshot::channel::<()>();
    let peer = tokio::spawn(async move {
        let (tcp, _) = listener.accept().await.unwrap();
        let mut ws = tokio_tungstenite::accept_async(tcp).await.unwrap();
        let (mut before, mut during) = (Vec::new(), Vec::new());
        let mut paused_rx = paused_rx;
        let mut send_rx = send_rx;
        let mut paused = false;
        loop {
            tokio::select! {
                message = ws.next() => match message {
                    Some(Ok(m)) => if paused { during.push(m) } else { before.push(m) },
                    _ => break,
                },
                _ = &mut paused_rx, if !paused => paused = true,
                _ = &mut send_rx => {
                    for (start, fin) in [(10.0, true), (70.0, false), (70.0, true)] {
                        let text = format!(r#"{{"channel_index":[1],"start":{start},"duration":0.75,"is_final":{fin},"speech_final":{fin},"channel":{{"alternatives":[{{"transcript":"remark at {start}","words":[]}}]}}}}"#);
                        ws.send(Message::Text(text.into())).await.unwrap();
                    }
                    break;
                }
            }
        }
        (before, during)
    });
    let mut live = LiveTranscriber::connect_url("test".into(), format!("ws://{address}/"))
        .await
        .unwrap();
    let mut capture = crate::speech::session::ListenSession::for_test(true);
    let audio = |events: Vec<SessionEvent>| -> Vec<Vec<f32>> {
        events
            .into_iter()
            .filter_map(|e| match e {
                SessionEvent::Audio(a) => Some(a),
                _ => None,
            })
            .collect()
    };
    for frame in audio(capture.feed_at(150, &vec![0.1; 3 * 800])) {
        live.push(&frame).await.unwrap();
    }
    let (d, meeting) = paused_recording(60).await;
    capture.set_paused(true);
    tokio::time::sleep(Duration::from_millis(200)).await;
    paused_tx.send(()).unwrap();
    // 3.5 s of paused capture: every tick's audio would go to the stream.
    for tick in 0..70u64 {
        for frame in audio(capture.feed_at(200 + tick * 50, &vec![0.777; 800])) {
            live.push(&frame).await.unwrap();
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    send_tx.send(()).unwrap();
    let (before, during) = peer.await.unwrap();
    assert!(before.iter().any(Message::is_binary), "{before:?}");
    assert!(
        !during.iter().any(Message::is_binary),
        "PCM sent while paused: {during:?}"
    );
    assert!(
        during
            .iter()
            .any(|m| m.to_text().is_ok_and(|t| t.contains("KeepAlive"))),
        "{during:?}"
    );
    let mut finals = 0;
    while finals < 2 {
        let event = tokio::time::timeout(Duration::from_secs(5), live.next_event())
            .await
            .unwrap()
            .unwrap();
        if matches!(&event, LiveEvent::Transcript(l) if l.is_final) {
            finals += 1;
        }
        d.handle_live_event(event);
    }
    assert_eq!(line_texts(&d, &meeting), ["remark at 10"]);
    d.handle("record.stop", json!({}), None).await.unwrap();
}

fn stored_signal(d: &Daemon, m: &str) -> Option<i64> {
    d.inner
        .lock()
        .db
        .connection()
        .query_row("SELECT signal FROM meetings WHERE id=?1", [m], |r| r.get(0))
        .unwrap()
}

fn held_event(start: i64, end: i64) -> super::super::calendar::Event {
    super::super::calendar::Event {
        title: "Orbit sync".into(),
        start,
        end,
        ..Default::default()
    }
}

async fn start_meeting(d: &Arc<Daemon>, args: Value) -> String {
    d.handle("record.start", args, None).await.unwrap();
    d.inner.lock().meeting_id.clone().unwrap()
}

/// Finish and wait for the notes job, so the meeting can be resumed or deleted.
async fn finish_and_settle(d: &Arc<Daemon>, m: &str) {
    d.finish_recording(m).await;
    tokio::time::timeout(Duration::from_secs(30), async {
        while d.inner.lock().artifacts.contains_key(m) {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn signal_is_set_at_start_and_by_a_call_while_recording() {
    let d = daemon();
    let m = start_meeting(&d, json!({})).await;
    // Unknown while recording: only a settled finish writes 0.
    assert_eq!(stored_signal(&d, &m), None);
    d.on_call_reading(call_reading(2, "call", now_ms() as f64, "native"));
    assert_eq!(stored_signal(&d, &m), Some(1));
    d.finish_recording(&m).await;
    assert_eq!(stored_signal(&d, &m), Some(1));

    let d = daemon();
    d.on_call_reading(call_reading(
        2,
        "call",
        now_ms() as f64 - 60_000.0,
        "native",
    ));
    let m = start_meeting(&d, json!({})).await;
    assert_eq!(stored_signal(&d, &m), Some(1));

    let d = daemon();
    d.handle(
        "settings.set",
        json!({"key":"calendar_enabled","value":true}),
        None,
    )
    .await
    .unwrap();
    let now = now_ms();
    d.inner.lock().calendar = Some(held_event(now - 1_000, now + 600_000));
    let m = start_meeting(&d, json!({})).await;
    assert_eq!(stored_signal(&d, &m), Some(1));

    let d = daemon();
    let m = start_meeting(&d, json!({})).await;
    finish_and_settle(&d, &m).await;
    assert_eq!(stored_signal(&d, &m), Some(0));
}

/// A fake `gog` that answers only once the test writes `<gog>.go`, from `<gog>.json`.
async fn gated_calendar() -> (Arc<Daemon>, PathBuf) {
    use std::os::unix::fs::PermissionsExt;
    let mut d = daemon();
    let gog = d.db_path.parent().unwrap().join("fake-gog");
    std::fs::write(
        &gog,
        "#!/bin/sh\nwhile [ ! -e \"$0.go\" ]; do sleep 0.02; done\ncat \"$0.json\" || exit 1\n",
    )
    .unwrap();
    std::fs::set_permissions(&gog, std::fs::Permissions::from_mode(0o700)).unwrap();
    Arc::get_mut(&mut d).unwrap().gog_program = gog.to_str().unwrap().to_owned();
    d.handle(
        "settings.set",
        json!({"key":"calendar_enabled","value":true}),
        None,
    )
    .await
    .unwrap();
    (d, gog)
}

/// Linked events at `(start, end)` offsets from now, in seconds, as `gog` prints them.
fn write_events(d: &Daemon, gog: &std::path::Path, spans: &[(f64, f64)]) {
    let c = d.inner.lock();
    let at = |offset: f64| -> String {
        c.db.connection()
            .query_row(
                "SELECT strftime('%Y-%m-%dT%H:%M:%fZ','now',?1)",
                [format!("{offset:+} seconds")],
                |r| r.get(0),
            )
            .unwrap()
    };
    let events: Vec<Value> = spans
        .iter()
        .enumerate()
        .map(|(i, &(start, end))| {
            json!({"id": format!("orbit-{i}"), "summary": format!("Orbit {i}"),
                    "start": {"dateTime": at(start)}, "end": {"dateTime": at(end)},
                    "hangoutLink": "https://meet.google.com/abc-defg-hij"})
        })
        .collect();
    std::fs::write(gog.with_extension("json"), json!(events).to_string()).unwrap();
}

fn release(gog: &std::path::Path) {
    std::fs::write(gog.with_extension("go"), "").unwrap();
}

async fn until_pending(d: &Daemon, m: &str) {
    tokio::time::timeout(Duration::from_secs(5), async {
        while !d.inner.lock().lookups.contains_key(m) {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn the_signal_tick_sees_an_event_that_starts_mid_recording() {
    let (d, gog) = gated_calendar().await;
    release(&gog);
    let m = start_meeting(&d, json!({})).await;
    // A failed fetch changes nothing.
    d.calendar_signal_tick().await;
    assert_eq!(stored_signal(&d, &m), None);
    write_events(&d, &gog, &[(-60.0, 1800.0)]);
    d.calendar_signal_tick().await;
    assert_eq!(stored_signal(&d, &m), Some(1));
    // The held event (title, attendees) is left as it was at start.
    assert!(d.inner.lock().calendar.is_none());
}

#[tokio::test]
async fn a_held_event_that_overlapped_counts_at_finish() {
    let d = daemon();
    let m = start_meeting(&d, json!({})).await;
    let since = d.inner.lock().recording.as_ref().unwrap().since_ms;
    d.inner.lock().calendar = Some(held_event(since + 1, now_ms() + 600_000));
    d.finish_recording(&m).await;
    assert_eq!(stored_signal(&d, &m), Some(1));
}

#[tokio::test]
async fn a_resumed_meeting_only_gains_a_signal() {
    let d = daemon();
    let m = start_meeting(&d, json!({})).await;
    finish_and_settle(&d, &m).await;
    assert_eq!(start_meeting(&d, json!({})).await, m);
    assert_eq!(stored_signal(&d, &m), None);
    finish_and_settle(&d, &m).await;
    assert_eq!(stored_signal(&d, &m), Some(0));
    d.on_call_reading(call_reading(
        2,
        "call",
        now_ms() as f64 - 60_000.0,
        "native",
    ));
    assert_eq!(start_meeting(&d, json!({})).await, m);
    assert_eq!(stored_signal(&d, &m), Some(1));
    finish_and_settle(&d, &m).await;
    d.on_call_reading(CallReading::default());
    assert_eq!(start_meeting(&d, json!({})).await, m);
    assert_eq!(stored_signal(&d, &m), Some(1));
    finish_and_settle(&d, &m).await;
    assert_eq!(stored_signal(&d, &m), Some(1));

    // Recorded before the column existed: NULL stays NULL without a signal.
    let d = daemon();
    let old = {
        let g = d.inner.lock();
        let c = g.db.connection();
        let id = meetings::start(c, "Orbit", "", "en", None, MeetingMode::General).unwrap();
        meetings::finish(c, &id, 30).unwrap();
        id
    };
    d.inner.lock().resume_meeting = Some(old.clone());
    assert_eq!(start_meeting(&d, json!({})).await, old);
    finish_and_settle(&d, &old).await;
    assert_eq!(stored_signal(&d, &old), None);
}

const BLOCK_SIGNAL: &str = "CREATE TRIGGER no_signal BEFORE UPDATE OF signal ON meetings
        BEGIN SELECT RAISE(ABORT, 'disk full'); END";

fn set_trigger(d: &Daemon, on: bool) {
    let sql = if on {
        BLOCK_SIGNAL
    } else {
        "DROP TRIGGER no_signal"
    };
    d.inner.lock().db.connection().execute_batch(sql).unwrap();
}

async fn refused(d: &Arc<Daemon>, m: &str) -> bool {
    let refused = d
        .handle("session.discard", json!({"id": m}), None)
        .await
        .is_err_and(|e| e.starts_with("not_discardable:"));
    refused
        && meetings::get(d.inner.lock().db.connection(), m)
            .unwrap()
            .is_some()
}

#[tokio::test]
async fn a_failed_signal_write_never_leaves_a_discardable_meeting_on_disk() {
    // The write during recording fails; the one stored with the end succeeds.
    let d = daemon();
    let m = start_meeting(&d, json!({})).await;
    set_trigger(&d, true);
    d.on_call_reading(call_reading(2, "call", now_ms() as f64, "native"));
    assert_eq!(stored_signal(&d, &m), None);
    set_trigger(&d, false);
    finish_and_settle(&d, &m).await;
    assert_eq!(stored_signal(&d, &m), Some(1));

    // Both fail: the end is not stored either; after a restart the meeting is still kept.
    let d = daemon();
    let m = start_meeting(&d, json!({})).await;
    set_trigger(&d, true);
    d.on_call_reading(call_reading(2, "call", now_ms() as f64, "native"));
    finish_and_settle(&d, &m).await;
    let root = d.db_path.parent().unwrap().to_owned();
    let again = Daemon::new(Options {
        db_path: d.db_path.clone(),
        vault_dir: root,
        capture: false,
    })
    .unwrap();
    let row = meetings::get(again.inner.lock().db.connection(), &m)
        .unwrap()
        .unwrap();
    assert!(row.ended_at.is_none());
    assert!(refused(&again, &m).await);

    // Storage recovers, then the meeting is resumed and stopped with no signal: still unknown.
    set_trigger(&d, false);
    d.on_call_reading(CallReading::default());
    assert_eq!(start_meeting(&d, json!({})).await, m);
    finish_and_settle(&d, &m).await;
    assert_eq!(stored_signal(&d, &m), None);
    assert!(refused(&d, &m).await);
}

#[tokio::test]
async fn an_upcoming_event_is_not_a_signal() {
    let d = daemon();
    d.handle(
        "settings.set",
        json!({"key":"calendar_enabled","value":true}),
        None,
    )
    .await
    .unwrap();
    let now = now_ms();
    // Within the ten-minute lookahead, but the session ends before it starts.
    d.inner.lock().calendar = Some(held_event(now + 300_000, now + 900_000));
    let m = start_meeting(&d, json!({})).await;
    finish_and_settle(&d, &m).await;
    assert_eq!(stored_signal(&d, &m), Some(0));
}

#[tokio::test]
async fn a_pending_lookup_settles_on_its_own_meeting() {
    // An event on during A: A gets 1 after it has stopped; B, started meanwhile, gets nothing.
    let (d, gog) = gated_calendar().await;
    let mut events = d.subscribe();
    let a = start_meeting(&d, json!({})).await;
    let tick = tokio::spawn({
        let d = d.clone();
        async move { d.calendar_signal_tick().await }
    });
    until_pending(&d, &a).await;
    finish_and_settle(&d, &a).await;
    // Unknown while the lookup is pending: not offered, not discardable.
    assert_eq!(stored_signal(&d, &a), None);
    assert!(!discardable_sent(&mut events, &a));
    assert!(refused(&d, &a).await);
    let b = start_meeting(&d, json!({"new": true})).await;
    write_events(&d, &gog, &[(-60.0, 1800.0)]);
    release(&gog);
    tick.await.unwrap();
    assert_eq!(stored_signal(&d, &a), Some(1));
    assert_eq!(stored_signal(&d, &b), None);
    assert!(!d.inner.lock().recording.as_ref().unwrap().signal);

    // Nothing on: the deferred 0 is written once it settles, and then it is offered.
    let (d, gog) = gated_calendar().await;
    let mut events = d.subscribe();
    let a = start_meeting(&d, json!({})).await;
    let tick = tokio::spawn({
        let d = d.clone();
        async move { d.calendar_signal_tick().await }
    });
    until_pending(&d, &a).await;
    finish_and_settle(&d, &a).await;
    assert_eq!(stored_signal(&d, &a), None);
    write_events(&d, &gog, &[(3600.0, 7200.0)]);
    release(&gog);
    tick.await.unwrap();
    assert_eq!(stored_signal(&d, &a), Some(0));
    assert!(discardable_sent(&mut events, &a));
}

#[tokio::test]
async fn a_failed_write_after_a_pending_lookup_leaves_the_meeting_unknown() {
    let (d, gog) = gated_calendar().await;
    let a = start_meeting(&d, json!({})).await;
    let tick = tokio::spawn({
        let d = d.clone();
        async move { d.calendar_signal_tick().await }
    });
    until_pending(&d, &a).await;
    finish_and_settle(&d, &a).await;
    set_trigger(&d, true);
    write_events(&d, &gog, &[(-60.0, 1800.0)]);
    release(&gog);
    tick.await.unwrap();
    assert_eq!(stored_signal(&d, &a), None);
    assert!(refused(&d, &a).await);
}

#[tokio::test]
async fn an_event_that_starts_during_the_lookup_counts() {
    let (d, gog) = gated_calendar().await;
    let a = start_meeting(&d, json!({})).await;
    let tick = tokio::spawn({
        let d = d.clone();
        async move { d.calendar_signal_tick().await }
    });
    until_pending(&d, &a).await;
    tokio::time::sleep(Duration::from_millis(50)).await;
    // Starts after the lookup began, before A stops.
    write_events(&d, &gog, &[(0.0, 1800.0)]);
    tokio::time::sleep(Duration::from_millis(50)).await;
    finish_and_settle(&d, &a).await;
    release(&gog);
    tick.await.unwrap();
    assert_eq!(stored_signal(&d, &a), Some(1));
}

/// A calendar whose answer waits for `release`: one event on now, of the series "rec-1".
async fn slow_calendar() -> (Arc<Daemon>, PathBuf) {
    let (d, gog) = gated_calendar().await;
    std::fs::write(
            &gog,
            "#!/bin/sh\nwhile [ ! -e \"$0.go\" ]; do sleep 0.02; done\ncase \" $* \" in *\" raw \"*) cat \"$0.raw\" ;; *) cat \"$0.json\" ;; esac\n",
        )
        .unwrap();
    write_events(&d, &gog, &[(-60.0, 1800.0)]);
    let list = gog.with_extension("json");
    let mut events: Value = serde_json::from_str(&std::fs::read_to_string(&list).unwrap()).unwrap();
    events[0]["calendarId"] = json!("primary");
    events[0]["recurringEventId"] = json!("rec-1");
    std::fs::write(&list, events.to_string()).unwrap();
    std::fs::write(
        gog.with_extension("raw"),
        json!({"attendees": [{"displayName": "Kiran Rao", "email": "kr@example.test"}]})
            .to_string(),
    )
    .unwrap();
    d.handle(
        "settings.set",
        json!({"key": "meeting_mode", "value": "team_meeting"}),
        None,
    )
    .await
    .unwrap();
    (d, gog)
}

/// A refresh that is under way when this returns.
async fn hanging_refresh(d: &Arc<Daemon>) -> tokio::task::JoinHandle<()> {
    let refresh = tokio::spawn({
        let d = d.clone();
        async move { d.calendar_refresh(false).await }
    });
    while d.calendar_gate.try_lock().is_ok() {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    refresh
}

/// Title, attendees, recurrence and series of a stored meeting.
fn calendar_fields(d: &Daemon, m: &str) -> (String, Vec<String>, Option<String>, Option<String>) {
    let g = d.inner.lock();
    let c = g.db.connection();
    (
        meetings::get(c, m).unwrap().unwrap().title,
        meetings::attendees(c, m).unwrap(),
        meetings::recurrence(c, m).unwrap(),
        items::meeting_series(c, m).unwrap(),
    )
}

/// #195: start and stop waited behind the lookup, up to 45 seconds.
#[tokio::test]
async fn a_slow_calendar_does_not_hold_up_the_connection() {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt};
    let (d, gog) = slow_calendar().await;
    let path = d.db_path.parent().unwrap().join("run/test.sock");
    let server = tokio::spawn({
        let (path, d) = (path.clone(), d.clone());
        async move { crate::daemon::server::serve(&path, d).await }
    });
    let stream = loop {
        if let Ok(stream) = tokio::net::UnixStream::connect(&path).await {
            break stream;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    };
    let (read, mut write) = stream.into_split();
    let mut lines = tokio::io::BufReader::new(read).lines();
    let mut send = async |id: &str, cmd: &str, args: Value| {
        let line = format!("{}\n", json!({"id": id, "cmd": cmd, "args": args}));
        write.write_all(line.as_bytes()).await.unwrap();
    };
    let mut next = async || {
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let line = lines.next_line().await.unwrap().unwrap();
                let value: Value = serde_json::from_str(&line).unwrap();
                if let Some(id) = value["id"].as_str() {
                    assert_eq!(value["ok"], true, "{value}");
                    return id.to_owned();
                }
            }
        })
        .await
        .expect("no reply while the calendar hangs")
    };
    send("calendar", "calendar.refresh", json!({})).await;
    send("start", "record.start", json!({})).await;
    assert_eq!(next().await, "start");
    let generation = {
        let mut g = d.inner.lock();
        d.start_countdown(&mut g, "inactivity");
        g.stopping.as_ref().unwrap().generation
    };
    send("keep", "record.keep", json!({"gen": generation})).await;
    assert_eq!(next().await, "keep");
    assert!(d.inner.lock().stopping.is_none());
    send("stop", "record.stop", json!({})).await;
    assert_eq!(next().await, "stop");
    release(&gog);
    assert_eq!(next().await, "calendar");
    server.abort();
}

#[tokio::test]
async fn a_late_calendar_answer_names_the_running_meeting() {
    let standup = |d: &Daemon| {
        items::series_create_for(d.inner.lock().db.connection(), "Standup", Some("rec-1")).unwrap()
    };
    let full = |series: Option<String>, recurrence: Option<&str>| {
        (
            "Orbit 0".to_owned(),
            vec!["Kiran Rao".to_owned()],
            recurrence.map(str::to_owned),
            series,
        )
    };
    let plain = async {
        let (d, gog) = slow_calendar().await;
        let series = standup(&d);
        let refresh = hanging_refresh(&d).await;
        let m = start_meeting(&d, json!({})).await;
        release(&gog);
        refresh.await.unwrap();
        assert_eq!(
            calendar_fields(&d, &m),
            full(Some(series.clone()), Some("rec-1"))
        );
        let g = d.inner.lock();
        assert_eq!(g.series, Some(series));
        assert_eq!(g.named_meeting.as_deref(), Some(m.as_str()));
        assert_eq!(
            meetings::attendee_emails(g.db.connection(), &m).unwrap(),
            ["kr@example.test"]
        );
        assert!(g.recording.as_ref().unwrap().signal);
        assert!(g.lookups.is_empty());
    };
    // An older event was still held at the start.
    let replaces = async {
        let (d, gog) = slow_calendar().await;
        {
            let g = &mut *d.inner.lock();
            let c = g.db.connection();
            items::series_create_for(c, "Old", Some("rec-old")).unwrap();
            g.calendar = Some(super::super::calendar::Event {
                title: "Old".into(),
                recurring_id: "rec-old".into(),
                attendees: vec!["Lena Ortiz".into()],
                ..held_event(now_ms() - 1_000, now_ms() + 60_000)
            });
        }
        let refresh = hanging_refresh(&d).await;
        let m = start_meeting(&d, json!({})).await;
        let before = calendar_fields(&d, &m);
        assert_eq!((before.0.as_str(), before.3.is_some()), ("Old", true));
        release(&gog);
        refresh.await.unwrap();
        assert_eq!(calendar_fields(&d, &m), full(None, Some("rec-1")));
        assert_eq!(d.inner.lock().series, None);
    };
    let chosen_series = async {
        let (d, gog) = slow_calendar().await;
        standup(&d);
        let own = items::series_create(d.inner.lock().db.connection(), "Chosen").unwrap();
        d.handle("session.new", json!({"series": own}), None)
            .await
            .unwrap();
        let refresh = hanging_refresh(&d).await;
        let m = start_meeting(&d, json!({})).await;
        release(&gog);
        refresh.await.unwrap();
        assert_eq!(
            calendar_fields(&d, &m),
            full(Some(own.clone()), Some("rec-1"))
        );
        assert_eq!(d.inner.lock().series, Some(own));
    };
    let interview = async {
        let (d, gog) = slow_calendar().await;
        standup(&d);
        d.inner.lock().candidate = Some("c1".into());
        let refresh = hanging_refresh(&d).await;
        let m = start_meeting(&d, json!({"consent": true})).await;
        release(&gog);
        refresh.await.unwrap();
        assert_eq!(calendar_fields(&d, &m), full(None, None));
    };
    tokio::join!(plain, replaces, chosen_series, interview);
}

#[tokio::test]
async fn a_late_calendar_answer_leaves_other_meetings_alone() {
    let unchanged = async |args: Value, resume: bool, during: &str| {
        let (d, gog) = slow_calendar().await;
        if resume {
            let m = start_meeting(&d, json!({})).await;
            finish_and_settle(&d, &m).await;
        }
        let refresh = hanging_refresh(&d).await;
        let m = start_meeting(&d, args).await;
        let before = calendar_fields(&d, &m);
        match during {
            "calendar off" => {
                d.handle(
                    "settings.set",
                    json!({"key": "calendar_enabled", "value": false}),
                    None,
                )
                .await
                .unwrap();
            }
            "ended" => finish_and_settle(&d, &m).await,
            "resumed" => {
                finish_and_settle(&d, &m).await;
                assert_eq!(start_meeting(&d, json!({})).await, m);
            }
            _ => {}
        }
        release(&gog);
        refresh.await.unwrap();
        assert_eq!(calendar_fields(&d, &m), before, "{resume} {during}");
        assert!(d.inner.lock().lookups.is_empty(), "{resume} {during}");
        before.0
    };
    let (named, ..) = tokio::join!(
        unchanged(json!({"title": "Mine"}), false, ""),
        unchanged(json!({}), true, ""),
        unchanged(json!({}), false, "calendar off"),
        unchanged(json!({}), false, "ended"),
        unchanged(json!({}), false, "resumed"),
    );
    assert_eq!(named, "Mine");
}

/// The meeting began while a lookup was under way, so nothing may call it disposable yet.
#[tokio::test]
async fn a_meeting_started_during_a_lookup_waits_for_its_signal() {
    let (d, gog) = slow_calendar().await;
    let refresh = hanging_refresh(&d).await;
    let a = start_meeting(&d, json!({})).await;
    finish_and_settle(&d, &a).await;
    assert_eq!(stored_signal(&d, &a), None);
    assert!(refused(&d, &a).await);
    // The event ends before the second meeting begins.
    tokio::time::sleep(Duration::from_millis(1_100)).await;
    write_events(&d, &gog, &[(-60.0, 0.0)]);
    let b = start_meeting(&d, json!({"new": true, "title": "Mine"})).await;
    release(&gog);
    refresh.await.unwrap();
    assert_eq!(stored_signal(&d, &a), Some(1));
    assert!(!d.inner.lock().recording.as_ref().unwrap().signal);
    finish_and_settle(&d, &b).await;
    assert_eq!(stored_signal(&d, &b), Some(0));
}

#[tokio::test]
async fn a_held_event_without_attendees_is_looked_up_again() {
    let (d, gog) = slow_calendar().await;
    let raw = gog.with_extension("raw");
    let answer = std::fs::read_to_string(&raw).unwrap();
    std::fs::remove_file(&raw).unwrap();
    release(&gog);
    let held = || d.inner.lock().calendar.clone().unwrap();
    d.calendar_refresh(false).await;
    assert!(held().attendees.is_empty());
    std::fs::write(&raw, answer).unwrap();
    d.calendar_refresh(false).await;
    assert_eq!(held().attendees, ["Kiran Rao"]);
    assert_eq!(held().attendee_emails, ["kr@example.test"]);
}

#[tokio::test]
async fn a_brief_without_attendees_is_looked_up_again() {
    let (d, gog) = slow_calendar().await;
    write_events(&d, &gog, &[(-60.0, 1800.0), (300.0, 2100.0)]);
    let list = gog.with_extension("json");
    let mut events: Value = serde_json::from_str(&std::fs::read_to_string(&list).unwrap()).unwrap();
    events[0]["calendarId"] = json!("primary");
    events[1]["calendarId"] = json!("primary");
    std::fs::write(&list, events.to_string()).unwrap();
    let raw = gog.with_extension("raw");
    let answer = std::fs::read_to_string(&raw).unwrap();
    std::fs::remove_file(&raw).unwrap();
    release(&gog);
    let brief = || d.inner.lock().brief.clone().unwrap();
    d.calendar_refresh(false).await;
    assert_eq!(
        d.inner.lock().calendar.as_ref().unwrap().event_id,
        "orbit-0"
    );
    assert_eq!(brief().event_id, "orbit-1");
    assert!(brief().attendees.is_empty() && brief().attendee_emails.is_empty());
    std::fs::write(&raw, answer).unwrap();
    d.calendar_refresh(false).await;
    assert_eq!(brief().event_id, "orbit-1");
    assert_eq!(brief().attendees, ["Kiran Rao"]);
    assert_eq!(brief().attendee_emails, ["kr@example.test"]);
}

/// With two refreshes under way, the first answer alone settles nothing.
#[tokio::test]
async fn a_meeting_waits_for_every_lookup_it_started_during() {
    let (d, gog) = slow_calendar().await;
    write_events(&d, &gog, &[(-120.0, -60.0)]);
    let refresh = hanging_refresh(&d).await;
    let second = d.calendar_running();
    let m = start_meeting(&d, json!({})).await;
    finish_and_settle(&d, &m).await;
    release(&gog);
    refresh.await.unwrap();
    assert_eq!(stored_signal(&d, &m), None);
    drop(second);
    assert_eq!(stored_signal(&d, &m), Some(0));
}

#[tokio::test(flavor = "multi_thread")]
async fn the_cut_notice_offers_recovery_only_when_the_audio_is_whole() {
    let d = daemon();
    keeping(&d, true).await;
    let m = start_meeting(&d, json!({})).await;
    d.drain.lock().total = Duration::ZERO;
    let mut events = d.subscribe();
    let mut offered = || {
        while events.try_recv().is_ok() {}
        assert!(d.drain_is_over(Duration::ZERO, Duration::ZERO));
        let notice = events.try_recv().unwrap();
        let text = notice["text"].as_str().unwrap();
        assert!(text.contains("end of the transcript may be missing"));
        text.contains("Transcribe again")
    };
    assert!(offered());
    d.mark_incomplete(&m);
    assert!(!offered());
}

#[tokio::test]
async fn stop_fixes_the_end_and_the_call_at_once() {
    let call = |id: &str| {
        let mut call = classed_call("teams");
        call.call_identity = Some(id.into());
        call
    };
    let d = daemon();
    d.on_call_reading(call("one"));
    start_meeting(&d, json!({})).await;
    // No await from here on, so the recording task has not seen the stop.
    d.inner.lock().recording.as_mut().unwrap().signal = false;
    let lookup = Daemon::begin_lookup(&mut d.inner.lock()).unwrap();
    d.record_stop().unwrap();
    d.on_call_reading(call("two"));
    std::thread::sleep(Duration::from_millis(20));
    let mut g = d.inner.lock();
    let ended = g.recording.as_ref().unwrap().ended.as_ref();
    assert_eq!(ended.unwrap().call.call_identity.as_deref(), Some("one"));
    g.recording.as_mut().unwrap().signal = false;
    // An event that begins after Stop.
    let now = now_ms();
    d.settle_lookup(&mut g, lookup, &[(now, now + 3_600_000)]);
    assert!(!g.recording.as_ref().unwrap().signal);
}

/// A failed lookup settles too: nothing stays pending.
#[tokio::test]
async fn a_failed_lookup_settles_the_meeting_started_during_it() {
    let (d, gog) = slow_calendar().await;
    std::fs::remove_file(gog.with_extension("json")).unwrap();
    let refresh = hanging_refresh(&d).await;
    let m = start_meeting(&d, json!({})).await;
    finish_and_settle(&d, &m).await;
    assert_eq!(stored_signal(&d, &m), None);
    release(&gog);
    refresh.await.unwrap();
    assert_eq!(stored_signal(&d, &m), Some(0));
}

#[tokio::test]
async fn a_shell_calendar_refresh_is_tagged_with_its_meeting() {
    let (d, gog) = gated_calendar().await;
    let a = start_meeting(&d, json!({})).await;
    let refresh = tokio::spawn({
        let d = d.clone();
        async move { d.calendar_refresh(false).await }
    });
    until_pending(&d, &a).await;
    finish_and_settle(&d, &a).await;
    assert_eq!(stored_signal(&d, &a), None);
    assert!(refused(&d, &a).await);
    // The event ends before the second meeting, which waits for the same answer, begins.
    tokio::time::sleep(Duration::from_millis(1_100)).await;
    write_events(&d, &gog, &[(-60.0, 0.0)]);
    let b = start_meeting(&d, json!({"new": true})).await;
    release(&gog);
    refresh.await.unwrap();
    assert_eq!(stored_signal(&d, &a), Some(1));
    assert_eq!(stored_signal(&d, &b), None);
    assert!(!d.inner.lock().recording.as_ref().unwrap().signal);
}

#[tokio::test]
async fn an_event_that_starts_after_the_lookup_returned_counts_at_finish() {
    let (d, gog) = gated_calendar().await;
    let a = start_meeting(&d, json!({})).await;
    // The tick returns before the event starts; the meeting stops after it has.
    write_events(&d, &gog, &[(0.3, 1800.0)]);
    release(&gog);
    d.calendar_signal_tick().await;
    assert_eq!(stored_signal(&d, &a), None);
    tokio::time::sleep(Duration::from_millis(500)).await;
    finish_and_settle(&d, &a).await;
    assert_eq!(stored_signal(&d, &a), Some(1));
}

#[tokio::test]
async fn an_idle_refresh_keeps_the_event_on_now_when_it_shows_the_next_one() {
    let (d, gog) = gated_calendar().await;
    write_events(&d, &gog, &[(-1800.0, 60.0), (300.0, 2100.0)]);
    release(&gog);
    d.calendar_refresh(true).await;
    // The display pick is the next event; the one on now still counts for a short recording.
    assert!(d.inner.lock().calendar.as_ref().unwrap().start > now_ms());
    let a = start_meeting(&d, json!({})).await;
    assert_eq!(stored_signal(&d, &a), Some(1));
    finish_and_settle(&d, &a).await;
    assert_eq!(stored_signal(&d, &a), Some(1));
}

#[tokio::test]
async fn a_call_reading_without_a_start_time_still_counts() {
    let d = daemon();
    d.on_call_reading(call_reading(2, "call", 0.0, "native"));
    let a = start_meeting(&d, json!({})).await;
    // Not owned, so it never auto-stops; but it is a call, so never discardable.
    assert!(!d.inner.lock().recording.as_ref().unwrap().for_call);
    assert_eq!(stored_signal(&d, &a), Some(1));
    finish_and_settle(&d, &a).await;
    assert_eq!(stored_signal(&d, &a), Some(1));
}

#[tokio::test]
async fn an_event_ending_soon_counts_even_when_the_next_one_is_shown() {
    let (d, gog) = gated_calendar().await;
    // On now and ending within two minutes, so the picker shows the next one.
    write_events(&d, &gog, &[(-1800.0, 60.0), (300.0, 2100.0)]);
    release(&gog);
    let a = start_meeting(&d, json!({})).await;
    d.calendar_signal_tick().await;
    assert_eq!(stored_signal(&d, &a), Some(1));
}

fn discardable_sent(events: &mut broadcast::Receiver<Value>, m: &str) -> bool {
    std::iter::from_fn(|| events.try_recv().ok())
        .any(|e| e["event"] == "meeting.discardable" && e["meeting"] == m)
}

/// A finished, short, signal-less general meeting, with the end-of-meeting job still held.
async fn short_meeting(d: &Arc<Daemon>) -> String {
    let m = start_meeting(d, json!({"new": true})).await;
    finish_and_settle(d, &m).await;
    assert_eq!(stored_signal(d, &m), Some(0));
    m
}

/// #195: the delete reset the time offset, so new lines landed on top of the old ones.
#[tokio::test]
async fn deleting_the_current_chat_waits_for_the_recording() {
    let d = daemon();
    let m = short_meeting(&d).await;
    let chat = |q: &str| {
        let mut g = d.inner.lock();
        let g = &mut *g;
        g.chat.begin(Some(&g.db), q).unwrap();
        g.chat.finish();
        g.chat.conversation_id().unwrap().to_owned()
    };
    let other = chat("first");
    d.handle("session.new", json!({}), None).await.unwrap();
    let delete = |id: &str| d.handle("session.delete", json!({"id": id}), None);

    d.handle("session.restore", json!({"id": m}), None)
        .await
        .unwrap();
    let current = chat("second");
    assert_ne!(other, current);
    assert_eq!(start_meeting(&d, json!({})).await, m, "resumed");
    d.inner.lock().meeting_offset = 60.0;
    assert!(
        delete(&current)
            .await
            .unwrap_err()
            .contains("Stop the current recording")
    );
    assert_eq!(d.inner.lock().meeting_offset, 60.0);
    delete(&other).await.unwrap();
    assert_eq!(d.inner.lock().meeting_offset, 60.0);

    // Still writing the last lines.
    let recording = d.inner.lock().recording.take();
    d.inner.lock().finishing_meeting = Some(m.clone());
    assert!(
        delete(&current)
            .await
            .unwrap_err()
            .contains("Finishing the previous transcript")
    );
    {
        let mut g = d.inner.lock();
        assert_eq!(g.meeting_offset, 60.0);
        g.finishing_meeting = None;
        g.recording = recording;
    }
    finish_and_settle(&d, &m).await;
    delete(&current).await.unwrap();
}

#[tokio::test]
async fn deleting_the_open_meeting_empties_the_panel() {
    let mut kept = Vec::new();
    for cmd in ["session.delete", "session.discard"] {
        let d = daemon();
        let other = short_meeting(&d).await;
        d.handle("session.new", json!({}), None).await.unwrap();
        let m = short_meeting(&d).await;
        d.session_restore(&m, false).unwrap();
        let mut events = d.subscribe();
        d.handle(cmd, json!({"id": other}), None).await.unwrap();
        assert!(
            !drain_names(&mut events).contains(&"session.reset".to_owned()),
            "{cmd}: another meeting is open"
        );
        d.handle(cmd, json!({"id": m}), None).await.unwrap();
        if state_after(&mut events, "session.reset") != Some(Value::Null) {
            kept.push(cmd);
        }
    }
    assert!(kept.is_empty(), "the panel keeps the meeting: {kept:?}");
}

#[tokio::test]
async fn the_discard_offer_follows_the_end_of_meeting_notes() {
    let d = daemon();
    let mut events = d.subscribe();
    let m = start_meeting(&d, json!({})).await;
    finish_and_settle(&d, &m).await;
    assert!(discardable_sent(&mut events, &m));

    // A signal, an interview, or a rolling job still registered: no offer.
    let d = daemon();
    let mut events = d.subscribe();
    let m = start_meeting(&d, json!({})).await;
    d.on_call_reading(call_reading(2, "call", now_ms() as f64, "native"));
    finish_and_settle(&d, &m).await;
    assert!(!discardable_sent(&mut events, &m));

    for mode in ["interviewer", "interview"] {
        let d = daemon();
        d.handle(
            "settings.set",
            json!({"key":"meeting_mode","value":mode}),
            None,
        )
        .await
        .unwrap();
        let mut events = d.subscribe();
        let m = start_meeting(&d, json!({"consent": true})).await;
        finish_and_settle(&d, &m).await;
        assert!(!discardable_sent(&mut events, &m), "{mode}");
    }

    let d = daemon();
    let m = short_meeting(&d).await;
    let mut events = d.subscribe();
    let job = d.register_notes(&mut d.inner.lock(), &m, NotesJobKind::Regenerate);
    drop(job);
    assert!(!discardable_sent(&mut events, &m));
    d.inner.lock().rolling.insert(m.clone(), Some(false));
    let job = d.register_notes(&mut d.inner.lock(), &m, NotesJobKind::Finalize);
    drop(job);
    assert!(!discardable_sent(&mut events, &m));
    d.inner.lock().rolling.remove(&m);
    let job = d.register_notes(&mut d.inner.lock(), &m, NotesJobKind::Finalize);
    drop(job);
    assert!(discardable_sent(&mut events, &m));
}

#[tokio::test]
async fn notes_get_reports_discardable_only_when_a_discard_would_succeed() {
    let d = daemon();
    let m = short_meeting(&d).await;
    let discardable = |d: Arc<Daemon>, m: String| async move {
        d.handle("notes.get", json!({"meeting": m}), None)
            .await
            .unwrap()["discardable"]
            .clone()
    };
    assert_eq!(discardable(d.clone(), m.clone()).await, true);
    let job = d.register_notes(&mut d.inner.lock(), &m, NotesJobKind::Regenerate);
    assert_eq!(discardable(d.clone(), m.clone()).await, false);
    drop(job);
    d.inner.lock().rolling.insert(m.clone(), Some(false));
    assert_eq!(discardable(d.clone(), m.clone()).await, false);
    d.inner.lock().rolling.remove(&m);
    // A recording reopening it.
    assert_eq!(start_meeting(&d, json!({})).await, m);
    assert_eq!(discardable(d.clone(), m.clone()).await, false);
    finish_and_settle(&d, &m).await;
    assert_eq!(discardable(d.clone(), m.clone()).await, true);
}

#[tokio::test]
async fn session_discard_rechecks_everything_at_the_moment_of_deletion() {
    let exists = |d: &Daemon, m: &str| {
        meetings::get(d.inner.lock().db.connection(), m)
            .unwrap()
            .is_some()
    };
    let discard = |d: Arc<Daemon>, m: String| async move {
        d.handle("session.discard", json!({"id": m}), None).await
    };

    let d = daemon();
    let m = short_meeting(&d).await;
    discard(d.clone(), m.clone()).await.unwrap();
    assert!(!exists(&d, &m));

    // An export written after the offer: kept, with its export row, until the user confirms.
    let d = daemon();
    let m = short_meeting(&d).await;
    exports::set(d.inner.lock().db.connection(), &m, "/nonexistent/orbit").unwrap();
    let err = discard(d.clone(), m.clone()).await.unwrap_err();
    assert!(err.starts_with("needs_confirmation:"), "{err}");
    assert!(exists(&d, &m));
    assert!(
        exports::tracked(d.inner.lock().db.connection(), &m)
            .unwrap()
            .is_some()
    );

    // A signal or a candidate gained after the offer, a running job, an unsaved signal.
    let d = daemon();
    let m = short_meeting(&d).await;
    meetings::raise_signal(d.inner.lock().db.connection(), &m).unwrap();
    let err = discard(d.clone(), m.clone()).await.unwrap_err();
    assert!(err.starts_with("not_discardable:"), "{err}");
    assert!(exists(&d, &m));

    let d = daemon();
    let m = short_meeting(&d).await;
    {
        let g = d.inner.lock();
        let candidate = candidates::create(g.db.connection(), "Ember").unwrap();
        candidates::link_meeting(g.db.connection(), &candidate.id, &m).unwrap();
    }
    let err = discard(d.clone(), m.clone()).await.unwrap_err();
    assert!(err.starts_with("not_discardable:"), "{err}");
    assert!(exists(&d, &m));

    let d = daemon();
    let m = short_meeting(&d).await;
    let job = d.register_notes(&mut d.inner.lock(), &m, NotesJobKind::Regenerate);
    assert!(
        discard(d.clone(), m.clone())
            .await
            .unwrap_err()
            .starts_with("not_discardable:")
    );
    drop(job);

    for origin in ["agent", "mcp"] {
        let err = d
            .handle("session.discard", json!({"id": m}), Some(origin))
            .await
            .unwrap_err();
        assert!(err.contains("not allowed"), "{origin}: {err}");
    }
    assert!(exists(&d, &m));
    // Ordinary deletion is unchanged.
    d.handle("session.delete", json!({"id": m}), None)
        .await
        .unwrap();
    assert!(!exists(&d, &m));
}

#[tokio::test]
async fn a_near_empty_session_gets_no_ai_title() {
    let d = daemon();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let provider = local_custom(&d, "lm-studio", &format!("http://{address}/test")).await;
    d.handle(
        "settings.set",
        json!({"key":"chat_provider","value":provider}),
        None,
    )
    .await
    .unwrap();
    for lines in [2, 3] {
        let meeting = {
            let g = d.inner.lock();
            let c = g.db.connection();
            let m = meetings::start(c, "Session · 17:11", "", "en", None, MeetingMode::General)
                .unwrap();
            for i in 0..lines {
                meetings::add_line(c, &m, "them", None, "The comet is bright.", i as f64, 1.)
                    .unwrap();
            }
            m
        };
        let socket_listener = listener.try_clone().unwrap();
        let server = std::thread::spawn(move || {
            let mut requests = Vec::new();
            for socket in socket_listener.incoming() {
                let mut socket = socket.unwrap();
                if socket.peek(&mut [0]).unwrap() == 0 {
                    break;
                }
                let request = reply_to_provider_request(
                    &mut socket,
                    200,
                    r#"{"choices":[{"message":{"content":"[]"}}]}"#,
                );
                requests.push(String::from_utf8(request).unwrap());
            }
            requests
        });
        d.finish_meeting_artifacts(&meeting, false, false).await;
        drop(std::net::TcpStream::connect(address).unwrap());
        let titles = server
            .join()
            .unwrap()
            .iter()
            .filter(|r| r.contains("title of two to six plain words"))
            .count();
        assert_eq!(titles, usize::from(lines >= 3), "{lines} lines");
        if lines < 3 {
            let g = d.inner.lock();
            let row = meetings::get(g.db.connection(), &meeting).unwrap().unwrap();
            assert_eq!(row.title, "Session · 17:11");
        }
    }
}

#[tokio::test]
async fn a_confirmed_discard_keeps_its_intent_and_rechecks_the_rule() {
    let d = daemon();
    let root = d.db_path.parent().unwrap().join("exports");
    d.handle(
        "settings.set",
        json!({"key": "export_folder", "value": root}),
        None,
    )
    .await
    .unwrap();
    let exported = |d: Arc<Daemon>| async move {
        let m = short_meeting(&d).await;
        let out = d
            .handle("meetings.export", json!({"meeting": m}), None)
            .await
            .unwrap();
        let path = PathBuf::from(out["path"].as_str().unwrap());
        assert!(path.join("notes.md").is_file());
        let err = d
            .handle("session.discard", json!({"id": m}), None)
            .await
            .unwrap_err();
        assert!(err.starts_with("needs_confirmation:"), "{err}");
        let preview = d
            .handle("session.delete.preview", json!({"id": m}), None)
            .await
            .unwrap();
        (m, path, preview["token"].as_str().unwrap().to_owned())
    };
    let exists = |d: &Daemon, m: &str| {
        meetings::get(d.inner.lock().db.connection(), m)
            .unwrap()
            .is_some()
    };

    let (m, path, _) = exported(d.clone()).await;
    d.handle("session.discard", json!({"id": m, "exports": "keep"}), None)
        .await
        .unwrap();
    assert!(!exists(&d, &m));
    assert!(path.join("notes.md").is_file());

    let (m, path, token) = exported(d.clone()).await;
    let out = d
        .handle(
            "session.discard",
            json!({"id": m, "exports": "delete", "token": token}),
            None,
        )
        .await
        .unwrap();
    assert_eq!(out["deleted"], true, "{out}");
    assert!(!exists(&d, &m));
    assert!(!path.join("notes.md").exists());

    // A candidate linked, or a signal gained, while the dialog is open: nothing is removed.
    for change in ["candidate", "signal"] {
        let (m, path, token) = exported(d.clone()).await;
        {
            let g = d.inner.lock();
            let c = g.db.connection();
            if change == "candidate" {
                let candidate = candidates::create(c, "Ember").unwrap();
                candidates::link_meeting(c, &candidate.id, &m).unwrap();
            } else {
                meetings::raise_signal(c, &m).unwrap();
            }
        }
        for args in [
            json!({"id": m, "exports": "keep"}),
            json!({"id": m, "exports": "delete", "token": token}),
        ] {
            let err = d.handle("session.discard", args, None).await.unwrap_err();
            assert!(err.starts_with("not_discardable:"), "{change}: {err}");
        }
        assert!(exists(&d, &m), "{change}");
        assert!(path.join("notes.md").is_file(), "{change}");
        if change == "candidate" {
            assert!(
                candidates::for_meeting(d.inner.lock().db.connection(), &m)
                    .unwrap()
                    .is_some()
            );
        }
    }
    assert!(
        d.handle(
            "session.discard",
            json!({"id": "x", "exports": "delete"}),
            None
        )
        .await
        .unwrap_err()
        .contains("token")
    );
}

/// A finished meeting of 510 lines: speaker 7 only in the first, speaker 1 in the rest (#203).
fn long_meeting(d: &Daemon) -> String {
    let g = d.inner.lock();
    let c = g.db.connection();
    let m = meetings::start(c, "Long", "", "en", None, Default::default()).unwrap();
    for n in 0..510 {
        let speaker = if n == 0 { 7 } else { 1 };
        let at = f64::from(n);
        meetings::add_line(c, &m, "them", Some(speaker), "words", at, at + 0.5).unwrap();
    }
    m
}

#[tokio::test]
async fn resuming_a_long_meeting_keeps_speaker_numbers_apart() {
    let d = daemon();
    let m = long_meeting(&d);
    d.session_restore(&m, false).unwrap();
    d.handle("record.start", json!({}), None).await.unwrap();
    assert_eq!(d.inner.lock().speaker_offset, 8, "after a reopen");

    // Play straight after Stop: only the lines in memory and the offset of the first start.
    d.finish_recording(&m).await;
    {
        let mut g = d.inner.lock();
        g.artifacts.clear();
        g.speaker_offset = 0;
    }
    d.handle("record.start", json!({}), None).await.unwrap();
    assert_eq!(d.inner.lock().speaker_offset, 8, "after Stop");
}

/// Start an answer by hand; returns its turn.
fn answering(d: &Daemon, question: &str) -> u64 {
    let mut guard = d.inner.lock();
    let g = &mut *guard;
    g.chat.begin(Some(&g.db), question).unwrap();
    g.turn += 1;
    g.turn
}

#[tokio::test]
async fn late_delta_of_an_old_turn_is_dropped() {
    let d = daemon();
    let old = answering(&d, "first");
    d.on_delta(old, "old ", true);
    d.interrupt(&mut d.inner.lock());
    let new = answering(&d, "second");
    let row = d.inner.lock().chat.reply_row().unwrap().to_owned();
    let mut events = d.subscribe();
    d.on_delta(old, "late", true);
    let saved = |d: &Daemon| -> String {
        d.inner
            .lock()
            .db
            .connection()
            .query_row("SELECT content FROM messages WHERE id=?1", [&row], |r| {
                r.get(0)
            })
            .unwrap()
    };
    assert_eq!(d.inner.lock().chat.answer(), "");
    assert_eq!(saved(&d), "");
    assert!(events.try_recv().is_err(), "the late piece was sent");
    d.on_delta(new, "current", true);
    assert_eq!(saved(&d), "current");
    assert_eq!(events.try_recv().unwrap()["text"], "current");

    d.reset_session(&mut d.inner.lock());
    while events.try_recv().is_ok() {}
    d.on_delta(new, "late again", true);
    assert_eq!(d.inner.lock().chat.answer(), "");
    assert_eq!(saved(&d), "current");
    assert!(events.try_recv().is_err());
}

#[tokio::test]
async fn an_automatic_question_never_stops_a_running_answer() {
    let d = daemon();
    let id = local_custom(&d, "openai", "http://127.0.0.1:9/v1").await;
    {
        let mut g = d.inner.lock();
        g.settings.live_provider = id;
        g.recording = Some(reserved_recording());
    }
    let running = answering(&d, "the user's question");
    let mut events = d.subscribe();
    let turn = d.begin_send(
        "automatic question".into(),
        None,
        true,
        false,
        None,
        None,
        false,
        false,
        None,
        false,
        None,
        None,
        Vec::new(),
        false,
    );
    assert_eq!(turn, Ok(None));
    let g = d.inner.lock();
    assert_eq!(g.turn, running);
    assert!(g.chat.is_streaming());
    while let Ok(event) = events.try_recv() {
        assert_ne!(event["event"], "answer.done", "{event}");
    }
}

#[tokio::test]
async fn only_claude_code_is_told_about_the_research_tools() {
    let d = daemon();
    let request = reply_test_provider(&d, "kiln question", "ok", Duration::ZERO).await;
    let (_, folder) = index_project(&d, "Work", "The kiln relay is blue.").await;
    d.handle("profiles.select", json!({"name": "Work"}), None)
        .await
        .unwrap();
    {
        let mut g = d.inner.lock();
        g.settings.research_tools = true;
        assert!(d.research_tools_enabled(&g, false, false).is_some());
    }
    let preview = d
        .handle(
            "prompts.preview",
            json!({"kind": "recipe", "recipe": recipe_id(&d, 0)}),
            None,
        )
        .await
        .unwrap();
    d.handle("chat.send", json!({"text": "kiln question"}), None)
        .await
        .unwrap();
    let sent = sent_request(request).await;
    let told = |text: &str| text.contains("read-only research tools");
    assert_eq!(
        (told(&sent), told(preview["system"].as_str().unwrap())),
        (false, false),
        "(request, preview)"
    );
    std::fs::remove_dir_all(&folder).unwrap();
}

#[tokio::test]
async fn late_follow_ups_do_not_enter_a_new_session_or_profile() {
    let d = daemon();
    let turn = answering(&d, "first");
    d.reset_session(&mut d.inner.lock());
    d.publish_follow_ups(turn, &["Who owns the rollout?".into()]);
    assert!(d.inner.lock().suggestions.is_empty(), "after a reset");

    let turn = answering(&d, "second");
    {
        let mut g = d.inner.lock();
        g.active_profile_id = Some("gone".into());
        d.sync_profile(&mut g);
    }
    d.publish_follow_ups(turn, &["Who owns the rollout?".into()]);
    assert!(
        d.inner.lock().suggestions.is_empty(),
        "after a profile change"
    );
}

#[tokio::test]
async fn late_fallback_leaves_the_new_turns_provider_alone() {
    let d = daemon();
    let (primary, first, second) = fallback_providers(&d, 429, "answer", || {}).await;
    let old = answering(&d, "first");
    let (chain, origin) = {
        let mut g = d.inner.lock();
        g.effective = (primary.clone(), "new-turn".into());
        g.turn += 1;
        (
            d.chain(&g.settings, false, false),
            Daemon::chat_origin(&g).unwrap(),
        )
    };
    let (_keep, cancel) = tokio::sync::watch::channel(false);
    let _ = d
        .run_chain(
            &chain[..2],
            &[Message::user("first")],
            &engine::TurnContext::default(),
            Arc::new(cancel),
            (old, &origin),
            true,
        )
        .await;
    let sent = (
        first.load(Ordering::Relaxed),
        second.load(Ordering::Relaxed),
    );
    assert_eq!(sent, (1, 1), "the fallback was used");
    assert_eq!(d.inner.lock().effective, (primary, "new-turn".into()));
}

/// A meeting with a chat that saved its snapshot, left for a new session (#203).
fn left_meeting_with_chat(d: &Arc<Daemon>, extra: Vec<Attachment>) -> (String, String) {
    let m = ask_meeting(
        d,
        "Left",
        "2026-01-01 10:00:00",
        "alpha notes",
        &["a line"],
        None,
    );
    d.session_restore(&m, false).unwrap();
    d.inner.lock().sources.extend(extra);
    let chat = save_chat_of(d, &m);
    d.reset_session(&mut d.inner.lock());
    (m, chat)
}

/// Save the open session's sources with a chat linked to `m`, as a question does.
fn save_chat_of(d: &Arc<Daemon>, m: &str) -> String {
    let turn = answering(d, "question");
    d.finish_turn(turn, Ok(()), false);
    let g = d.inner.lock();
    let chat = g.chat.conversation_id().unwrap().to_owned();
    let context = sessions::SavedContext {
        sources: g.sources.clone(),
        ..Default::default()
    };
    sessions::save(g.db.connection(), &chat, Some(m), &context).unwrap();
    chat
}

fn snapshots(d: &Daemon) -> Vec<(String, String)> {
    let g = d.inner.lock();
    g.sources
        .iter()
        .filter(|s| s.id.starts_with("restored-meeting:"))
        .map(|s| (s.id.clone(), s.text.clone()))
        .collect()
}

fn set_notes(d: &Daemon, m: &str, text: &str) {
    let g = d.inner.lock();
    let c = g.db.connection();
    let cutoff = meetings::begin_recap(c, m).unwrap();
    meetings::finish_recap(c, m, Ok((text, &cutoff))).unwrap();
}

#[tokio::test]
async fn reopened_meeting_chat_gets_the_current_notes() {
    let d = daemon();
    let (m, chat) = left_meeting_with_chat(&d, Vec::new());
    set_notes(&d, &m, "bravo notes");
    d.session_restore(&m, false).unwrap();
    let found = snapshots(&d);
    assert_eq!(found.len(), 1);
    assert!(found[0].1.contains("bravo notes"), "{}", found[0].1);

    // Guard: a chat opened on its own keeps what was saved with it.
    d.session_restore(&chat, false).unwrap();
    assert!(snapshots(&d)[0].1.contains("alpha notes"));
}

#[tokio::test]
async fn reopened_meeting_drops_another_meetings_snapshot() {
    let d = daemon();
    let (m, _) = left_meeting_with_chat(
        &d,
        vec![Attachment::text(
            "restored-meeting:other".into(),
            "Other".into(),
            "another meeting".into(),
        )],
    );
    d.session_restore(&m, false).unwrap();
    let found = snapshots(&d);
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].0, format!("restored-meeting:{m}"));
}

#[tokio::test]
async fn reopened_meeting_with_a_grown_snapshot_opens_twice() {
    let d = daemon();
    let m = ask_meeting(&d, "Big", "2026-01-01 10:00:00", "a", &["a line"], None);
    d.session_restore(&m, false).unwrap();
    let used = snapshots(&d)[0].1.chars().count();
    // One source holds at most 16,000 characters, so several fill the shared limit.
    let mut left = context::MAX_TOTAL_CHARS - used;
    let mut own = 0;
    while left > 0 {
        let size = left.min(15_000);
        let user = Attachment::text(format!("user-{own}"), "user.txt".into(), "u".repeat(size));
        context::add(&mut d.inner.lock().sources, user).unwrap();
        (left, own) = (left - size, own + 1);
    }
    save_chat_of(&d, &m);
    d.reset_session(&mut d.inner.lock());
    set_notes(&d, &m, &"grown ".repeat(300));
    for round in ["first", "second"] {
        d.session_restore(&m, false).expect(round);
        assert!(snapshots(&d)[0].1.contains("grown"), "{round}");
        {
            let g = d.inner.lock();
            assert_eq!(g.sources.len(), own + 1, "{round}: every source is kept");
            let total: usize = g.sources.iter().map(|s| s.text.chars().count()).sum();
            assert!(total > context::MAX_TOTAL_CHARS, "{round}: only {total}");
        }
        save_chat_of(&d, &m);
        d.reset_session(&mut d.inner.lock());
    }
}

#[tokio::test]
async fn reopened_meeting_with_full_sources_keeps_them_all() {
    for (count, size) in [
        (context::MAX_ATTACHMENTS, 10),
        (4, context::MAX_TOTAL_CHARS / 4),
    ] {
        let d = daemon();
        let m = ask_meeting(&d, "Full", "2026-01-01 10:00:00", "a", &["a line"], None);
        for n in 0..count {
            let user = Attachment::text(format!("user-{n}"), "user.txt".into(), "u".repeat(size));
            context::add(&mut d.inner.lock().sources, user).unwrap();
        }
        for round in ["first", "second"] {
            save_chat_of(&d, &m);
            d.reset_session(&mut d.inner.lock());
            d.session_restore(&m, false)
                .unwrap_or_else(|e| panic!("{count} sources, {round} opening: {e}"));
            assert_eq!(snapshots(&d).len(), 1, "{count} sources, {round}");
            let g = d.inner.lock();
            assert_eq!(g.resume_meeting.as_deref(), Some(m.as_str()));
            let own = g.sources.iter().filter(|s| s.id.starts_with("user-"));
            assert_eq!(own.count(), count, "{round}: every source is kept");
        }
    }
}

/// The events so far: their names, and `meeting` of the last `state` if it came after `name`.
fn state_after(events: &mut broadcast::Receiver<Value>, name: &str) -> Option<Value> {
    let all: Vec<Value> = std::iter::from_fn(|| events.try_recv().ok()).collect();
    let at = all.iter().rposition(|e| e["event"] == name)?;
    let state = all[at..].iter().rfind(|e| e["event"] == "state")?;
    Some(state["meeting"].clone())
}

#[tokio::test]
async fn reopened_meeting_is_left_when_its_chat_is_opened() {
    let d = daemon();
    let (m, chat) = left_meeting_with_chat(&d, Vec::new());
    d.session_restore(&m, false).unwrap();
    let mut events = d.subscribe();
    d.handle("session.restore", json!({"id": chat}), None)
        .await
        .unwrap();
    assert_eq!(state_after(&mut events, "history"), Some(Value::Null));
}

#[tokio::test]
async fn reopened_meeting_is_left_when_the_next_one_fails_to_load() {
    let d = daemon();
    let (m, chat) = left_meeting_with_chat(&d, Vec::new());
    let next = ask_meeting(&d, "Next", "2026-01-02 10:00:00", "b", &["b line"], None);
    let sql = |sql: &str| {
        let g = d.inner.lock();
        g.db.connection().execute_batch(sql).unwrap();
    };
    let mut left_text = Vec::new();
    let mut without_state = Vec::new();
    for (table, id) in [
        ("meeting_speakers", &next),
        ("candidates", &next),
        ("candidate_conversations", &chat),
    ] {
        d.session_restore(&m, false).unwrap();
        let mut events = d.subscribe();
        sql(&format!("ALTER TABLE {table} RENAME TO away"));
        let result = d.handle("session.restore", json!({"id": id}), None).await;
        sql(&format!("ALTER TABLE away RENAME TO {table}"));
        assert!(result.unwrap_err().contains(table));
        {
            // Text left here would no longer count as local-only.
            let g = d.inner.lock();
            if !g.transcript.is_empty() || !g.sources.is_empty() {
                left_text.push(table);
            }
        }
        if state_after(&mut events, "session.reset") != Some(Value::Null) {
            without_state.push(table);
        }
    }
    assert!(without_state.is_empty(), "no state: {without_state:?}");
    assert!(left_text.is_empty(), "text left: {left_text:?}");

    d.session_restore(&m, false).unwrap();
    let mut events = d.subscribe();
    d.handle("session.restore", json!({"id": "unknown"}), None)
        .await
        .unwrap_err();
    assert!(drain_names(&mut events).is_empty(), "nothing was left");
}

#[tokio::test]
async fn reopened_meeting_snapshot_follows_a_speaker_rename() {
    let d = daemon();
    let m = ask_meeting(&d, "Names", "2026-01-01 10:00:00", "a", &["a line"], None);
    d.session_restore(&m, false).unwrap();
    for (name, now, before) in [
        ("Ada", "Ada: ", "Speaker 1: "),
        ("", "Speaker 1: ", "Ada: "),
    ] {
        d.handle("speakers.rename", json!({"key": "0", "name": name}), None)
            .await
            .unwrap();
        let text = &snapshots(&d)[0].1;
        assert!(text.contains(now) && !text.contains(before), "{text}");
    }
}

/// A question in the open session, saved with `m` as `begin_send` does. Still streaming.
fn ask_in(d: &Daemon, m: &str, question: &str) -> (u64, String) {
    let turn = answering(d, question);
    let g = d.inner.lock();
    let chat = g.chat.conversation_id().unwrap().to_owned();
    let context = sessions::SavedContext::default();
    sessions::save(g.db.connection(), &chat, Some(m), &context).unwrap();
    (turn, chat)
}

/// Move every message so far to well before now, so a boundary marked next comes after them.
fn age_messages(d: &Daemon) {
    d.inner
        .lock()
        .db
        .connection()
        .execute("UPDATE messages SET timestamp=timestamp-60000", [])
        .unwrap();
}

/// A 90 minute call with a boundary at 60 minutes, one spoken line on each side, not stopped yet.
/// `before` runs just before the boundary, `after` just after it.
async fn call_to_split(
    d: &Arc<Daemon>,
    before: impl FnOnce(&str),
    after: impl FnOnce(&str),
) -> String {
    let m = owned_call(d, 3500.0).await;
    d.handle_live_event(spoken("first part words", 10.0, true));
    before(&m);
    age_messages(d);
    assert!(mark_at(d, &m, "e2", 3600.0));
    d.handle_live_event(spoken("second part words", 20.0, true));
    after(&m);
    d.inner.lock().meeting_offset = 5400.0;
    m
}

fn last_part(d: &Daemon) -> String {
    d.inner.lock().resume_meeting.clone().unwrap()
}

fn chat_meetings(d: &Daemon, chat: &str) -> Vec<String> {
    let g = d.inner.lock();
    let mut s =
        g.db.connection()
            .prepare("SELECT meeting_id FROM meeting_conversations WHERE conversation_id=?1")
            .unwrap();
    s.query_map([chat], |r| r.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}

/// The open chat's id, and the questions saved in it.
fn open_chat(d: &Daemon) -> (Option<String>, Vec<String>) {
    let g = d.inner.lock();
    let Some(chat) = g.chat.conversation_id().map(str::to_owned) else {
        return (None, Vec::new());
    };
    let asked = conversations::recent_messages(g.db.connection(), &chat, 50)
        .unwrap()
        .into_iter()
        .filter(|m| m.role == "user")
        .map(|m| m.content)
        .collect();
    (Some(chat), asked)
}

#[tokio::test]
async fn split_play_continues_the_last_parts_clock() {
    let d = daemon();
    let m = call_to_split(&d, |_| {}, |_| {}).await;
    d.finish_recording(&m).await;
    let last = last_part(&d);
    assert_ne!(last, m);
    d.inner.lock().artifacts.clear();
    d.handle("record.start", json!({}), None).await.unwrap();
    assert_eq!(d.inner.lock().meeting_id.as_deref(), Some(last.as_str()));
    d.handle_live_event(spoken("after play", 1.0, true));
    d.typed_note_add(serde_json::from_value(json!({"text": "typed"})).unwrap())
        .unwrap();
    let near = 1800.0..1830.0;
    let (line, note): (f64, f64) = d
        .inner
        .lock()
        .db
        .connection()
        .query_row(
            "SELECT (SELECT start_time FROM meeting_lines WHERE text='after play'),
                    (SELECT t FROM meeting_typed_notes WHERE meeting_id=?1)",
            [&last],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert!(near.contains(&line), "line at {line}");
    assert!(near.contains(&note), "note at {note}");
    let _request = image_test_provider(&d, "look at this").await;
    d.inner.lock().pending_capture = Some(CapturedImage {
        base64: "AA==".into(),
        mime: "image/png",
    });
    d.handle("chat.send", json!({"text": "look at this"}), None)
        .await
        .unwrap();
    let shot: f64 = d
        .inner
        .lock()
        .db
        .connection()
        .query_row(
            "SELECT taken_at FROM meeting_screenshots WHERE meeting_id=?1",
            [&last],
            |r| r.get(0),
        )
        .unwrap();
    assert!(near.contains(&shot), "screenshot at {shot}");
    // As if a minute had been recorded since Play.
    d.inner.lock().recording.as_mut().unwrap().started -= Duration::from_secs(60);
    d.finish_recording(&last).await;
    let duration = meetings::get(d.inner.lock().db.connection(), &last)
        .unwrap()
        .unwrap()
        .duration_seconds;
    assert!((1860..1890).contains(&duration), "{duration} s");
}

#[tokio::test]
async fn split_open_session_shows_only_the_last_part() {
    let d = daemon();
    let m = call_to_split(&d, |_| {}, |_| {}).await;
    {
        let mut g = d.inner.lock();
        g.sources.push(Attachment::text(
            format!("restored-meeting:{m}"),
            "First".into(),
            "first part snapshot".into(),
        ));
        g.sources.push(Attachment::text(
            "user".into(),
            "user.txt".into(),
            "kept".into(),
        ));
        g.pending_capture = Some(CapturedImage {
            base64: "AA==".into(),
            mime: "image/png",
        });
    }
    let mut events = d.subscribe();
    d.finish_recording(&m).await;
    let last = last_part(&d);
    {
        let g = d.inner.lock();
        let said = Daemon::plain_transcript(&g);
        assert!(said.contains("second part words"), "{said}");
        assert!(!said.contains("first part words"), "{said}");
        assert_eq!(
            g.sources.iter().map(|s| s.id.clone()).collect::<Vec<_>>(),
            [format!("restored-meeting:{last}"), "user".to_owned()]
        );
        assert!(!g.sources[0].text.contains("first part"));
        assert!(g.pending_capture.is_some(), "the screenshot still waits");
    }
    let mut named = false;
    let mut replaced = false;
    let mut lines = Vec::new();
    while let Ok(event) = events.try_recv() {
        match event["event"].as_str().unwrap() {
            "state" => named |= event["meeting"] == last.as_str(),
            "transcript.replaced" => {
                assert!(named, "the shell must know the new meeting first");
                assert_eq!(event["meeting"], last.as_str());
                replaced = true;
            }
            "transcript.final" if replaced => {
                lines.push(event["text"].as_str().unwrap().to_owned());
            }
            _ => {}
        }
    }
    assert_eq!(lines, ["after e2", "second part words"]);
}

#[tokio::test]
async fn split_moves_the_open_chat_with_its_messages() {
    let d = daemon();
    let m = call_to_split(
        &d,
        |m| {
            // Another chat of the same meeting, also used in both parts.
            let (turn, other) = ask_in(&d, m, "other early");
            d.finish_turn(turn, Ok(()), false);
            d.inner.lock().chat.reset();
            let (turn, _) = ask_in(&d, m, "early");
            d.finish_turn(turn, Ok(()), false);
            conversations::append_message(
                d.inner.lock().db.connection(),
                &other,
                "user",
                "other late",
                now_ms() + 120_000,
            )
            .unwrap();
        },
        |m| {
            let (turn, _) = ask_in(&d, m, "late");
            d.on_delta(turn, "late answer", true);
            d.finish_turn(turn, Ok(()), false);
        },
    )
    .await;
    let before = open_chat(&d).0.unwrap();
    d.finish_recording(&m).await;
    let last = last_part(&d);
    let (chat, asked) = open_chat(&d);
    let chat = chat.unwrap();
    assert_ne!(chat, before);
    assert_eq!(asked, ["late"]);
    assert_eq!(chat_meetings(&d, &chat), std::slice::from_ref(&last));
    let memory: Vec<String> = d
        .inner
        .lock()
        .conversation
        .messages()
        .iter()
        .map(|m| m.content.clone())
        .collect();
    assert_eq!(memory, ["late", "late answer"]);
    // The next question goes to the last part only.
    ask_in(&d, &last, "next");
    assert_eq!(
        open_chat(&d),
        (Some(chat), vec!["late".into(), "next".into()])
    );
    assert_eq!(chat_meetings(&d, &before), [m]);
}

#[tokio::test]
async fn split_starts_a_new_chat_when_nothing_was_asked_in_the_last_part() {
    let d = daemon();
    let m = call_to_split(
        &d,
        |m| {
            let (turn, _) = ask_in(&d, m, "early");
            d.finish_turn(turn, Ok(()), false);
        },
        |_| {},
    )
    .await;
    let before = open_chat(&d).0.unwrap();
    d.finish_recording(&m).await;
    assert_eq!(open_chat(&d).0, None);
    assert!(d.inner.lock().conversation.messages().is_empty());
    let (_, chat) = ask_in(&d, &last_part(&d), "next");
    assert_ne!(chat, before);
    assert_eq!(open_chat(&d).1, ["next"]);
}

#[tokio::test]
async fn split_keeps_an_answer_to_a_late_question_running() {
    let d = daemon();
    let turn = std::cell::Cell::new(0);
    let m = call_to_split(
        &d,
        |_| {},
        |m| {
            turn.set(ask_in(&d, m, "late").0);
            d.on_delta(turn.get(), "half ", true);
        },
    )
    .await;
    d.finish_recording(&m).await;
    let last = last_part(&d);
    assert!(d.inner.lock().chat.is_streaming());
    d.on_delta(turn.get(), "done", false);
    d.finish_turn(turn.get(), Ok(()), false);
    let chat = open_chat(&d).0.unwrap();
    assert_eq!(chat_meetings(&d, &chat), [last]);
    let g = d.inner.lock();
    let saved = conversations::recent_messages(g.db.connection(), &chat, 9).unwrap();
    assert_eq!(saved.last().unwrap().content, "half done");
    let memory: Vec<&str> = g
        .conversation
        .messages()
        .iter()
        .map(|m| m.content.as_str())
        .collect();
    assert_eq!(memory, ["late", "half done"]);
}

#[tokio::test]
async fn split_ends_an_answer_to_an_early_question_in_the_first_part() {
    let d = daemon();
    let turn = std::cell::Cell::new(0);
    let m = call_to_split(
        &d,
        |m| {
            turn.set(ask_in(&d, m, "early").0);
            d.on_delta(turn.get(), "half ", true);
            d.on_delta(turn.get(), "unsaved", false);
        },
        |_| {},
    )
    .await;
    let before = open_chat(&d).0.unwrap();
    let mut events = d.subscribe();
    d.finish_recording(&m).await;
    assert_eq!(open_chat(&d).0, None);
    assert_eq!(
        wait_for_event(&mut events, "answer.done").await["turn"],
        turn.get()
    );
    d.on_delta(turn.get(), "late", true);
    let g = d.inner.lock();
    let saved = conversations::recent_messages(g.db.connection(), &before, 9).unwrap();
    assert_eq!(saved.last().unwrap().content, "half unsaved");
}

#[tokio::test]
async fn split_never_drafts_an_email_to_the_first_parts_people() {
    for finished in [true, false] {
        let d = daemon();
        let turn = std::cell::Cell::new(0);
        let m = call_to_split(
            &d,
            |_| {},
            |m| {
                turn.set(ask_in(&d, m, "follow up").0);
                d.inner.lock().recipe_turn =
                    Some((turn.get(), "follow_up_email".into(), m.to_owned()));
                d.on_delta(turn.get(), "Dear all", true);
                if finished {
                    d.finish_turn(turn.get(), Ok(()), false);
                    assert!(d.inner.lock().draft_answer.is_some());
                }
            },
        )
        .await;
        d.finish_recording(&m).await;
        d.finish_turn(turn.get(), Ok(()), false);
        assert!(
            d.inner.lock().draft_answer.is_none(),
            "finished: {finished}"
        );
    }
}

#[tokio::test]
async fn split_keeps_a_local_only_chat_local() {
    let d = daemon();
    let (_, _, second) = fallback_providers(&d, 429, "remote answer", || {}).await;
    let m = call_to_split(
        &d,
        |_| {},
        |m| {
            let (turn, chat) = ask_in(&d, m, "late");
            d.finish_turn(turn, Ok(()), false);
            let g = d.inner.lock();
            let c = g.db.connection();
            let private = candidates::create(c, "Invented Person").unwrap();
            c.execute(
                "UPDATE candidates SET local_only=1 WHERE id=?1",
                [&private.id],
            )
            .unwrap();
            candidates::link_conversation(c, &private.id, &chat).unwrap();
        },
    )
    .await;
    d.finish_recording(&m).await;
    let last = last_part(&d);
    for round in ["after the split", "after a reopen"] {
        let mut events = d.subscribe();
        let sent = d.handle("chat.send", json!({"text": round}), None).await;
        if sent.is_ok() {
            tokio::time::timeout(Duration::from_secs(10), async {
                loop {
                    let event = events.recv().await.unwrap();
                    if event["event"] == "answer.done" || event["event"] == "answer.error" {
                        break;
                    }
                }
            })
            .await
            .expect(round);
        }
        assert_eq!(second.load(Ordering::Relaxed), 0, "{round}: went remote");
        d.inner.lock().artifacts.clear();
        d.session_restore(&last, false).unwrap();
    }
}

#[tokio::test]
async fn split_resets_a_session_it_cannot_move() {
    let d = daemon();
    let m = call_to_split(&d, |_| {}, |_| {}).await;
    // A name that is not text cannot be read back.
    d.inner
        .lock()
        .db
        .connection()
        .execute(
            "INSERT INTO meeting_speakers(meeting_id,speaker_key,name) VALUES(?1,'3',x'ff')",
            [&m],
        )
        .unwrap();
    let mut events = d.subscribe();
    d.finish_recording(&m).await;
    assert_eq!(meeting_count(&d), 2);
    {
        let g = d.inner.lock();
        assert_eq!(g.resume_meeting, None);
        assert!(g.transcript.is_empty());
        assert_eq!(g.artifacts.len(), 2, "both parts still get notes");
    }
    wait_for_event(&mut events, "session.reset").await;
}

#[tokio::test]
async fn split_part_is_not_named_by_an_event_declined_since() {
    let mut d = daemon();
    let gog = raw_gog(&mut d);
    // Only a team meeting has a series.
    let m = call_to_split(&d, |_| {}, |_| {}).await;
    d.inner
        .lock()
        .db
        .connection()
        .execute(
            "UPDATE meetings SET mode=?2 WHERE id=?1",
            [&m, MeetingMode::TeamMeeting.as_str()],
        )
        .unwrap();
    std::fs::write(
        format!("{}.raw.e2", gog.display()),
        json!({"summary": "Design review", "attendees": [
            {"email": "me@example.test", "self": true, "responseStatus": "declined"},
            {"displayName": "Kiran Rao", "email": "a@example.test"}]})
        .to_string(),
    )
    .unwrap();
    d.finish_recording(&m).await;
    let last = last_part(&d);
    let g = d.inner.lock();
    let c = g.db.connection();
    let (title, series, recurrence): (String, Option<String>, Option<String>) = c
        .query_row(
            "SELECT title, series_id, recurrence FROM meetings WHERE id=?1",
            [&last],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap();
    assert!(title.starts_with("Session · "), "{title}");
    assert!(meetings::attendees(c, &last).unwrap().is_empty());
    assert_eq!((series, recurrence.as_deref()), (None, Some("")));
}

#[tokio::test]
async fn split_leaves_a_session_the_user_moved_to_alone() {
    let mut d = daemon();
    // The event lookup holds the split up until the user has pressed New.
    let gog = raw_gog(&mut d);
    let m = call_to_split(&d, |_| {}, |_| {}).await;
    let gate = gog.with_extension("gate");
    std::fs::write(
        &gog,
        format!(
            "#!/bin/sh\ntouch '{0}.asked'\nn=0\nwhile [ ! -e '{0}' ] && [ $n -lt 200 ]; do sleep 0.05; n=$((n+1)); done\nexit 1\n",
            gate.display()
        ),
    )
    .unwrap();
    let finish = tokio::spawn({
        let (d, m) = (d.clone(), m.clone());
        async move { d.finish_recording(&m).await }
    });
    let asked = PathBuf::from(format!("{}.asked", gate.display()));
    tokio::time::timeout(Duration::from_secs(10), async {
        while !asked.exists() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    d.reset_session(&mut d.inner.lock());
    let (_, chat) = {
        let turn = answering(&d, "new session");
        (turn, open_chat(&d).0)
    };
    std::fs::write(&gate, "").unwrap();
    finish.await.unwrap();
    assert_eq!(meeting_count(&d), 2, "still split");
    assert_eq!(open_chat(&d).0, chat);
    let g = d.inner.lock();
    assert!(g.chat.is_streaming());
    assert_eq!(g.resume_meeting, None);
    assert!(g.transcript.is_empty());
}

#[tokio::test]
async fn split_next_question_is_sent_with_the_last_part_only() {
    for asked_before in [true, false] {
        let d = daemon();
        let m = call_to_split(
            &d,
            |m| {
                if asked_before {
                    let (turn, _) = ask_in(&d, m, "early question");
                    d.finish_turn(turn, Ok(()), false);
                }
            },
            |_| {},
        )
        .await;
        d.finish_recording(&m).await;
        let last = last_part(&d);
        let request = image_test_provider(&d, "what now").await;
        d.handle("chat.send", json!({"text": "what now"}), None)
            .await
            .unwrap();
        let sent = sent_request(request).await;
        assert!(sent.contains("second part words"), "{asked_before}");
        assert!(!sent.contains("first part words"), "{asked_before}");
        assert!(!sent.contains("early question"), "{asked_before}");
        let chat = open_chat(&d).0.unwrap();
        assert_eq!(chat_meetings(&d, &chat), [last], "{asked_before}");
    }
}

#[tokio::test]
async fn split_leaves_a_chat_that_an_earlier_split_emptied() {
    let d = daemon();
    let m = call_to_split(
        &d,
        |_| {},
        |m| {
            let (turn, chat) = ask_in(&d, m, "moved away");
            d.finish_turn(turn, Ok(()), false);
            d.inner
                .lock()
                .db
                .connection()
                .execute("DELETE FROM messages WHERE conversation_id=?1", [&chat])
                .unwrap();
        },
    )
    .await;
    let before = open_chat(&d).0;
    assert!(before.is_some());
    d.finish_recording(&m).await;
    assert_eq!(open_chat(&d).0, None);
}

/// Refuse (or allow again) new transcript lines, as a full disk does (#242).
fn refuse_lines(d: &Daemon, refuse: bool) {
    d.inner
        .lock()
        .db
        .connection()
        .execute_batch(if refuse {
            "CREATE TRIGGER no_lines BEFORE INSERT ON meeting_lines
             BEGIN SELECT RAISE(ABORT,'full'); END"
        } else {
            "DROP TRIGGER no_lines"
        })
        .unwrap();
}

fn stored_lines(d: &Daemon, m: &str) -> Vec<(String, f64, f64)> {
    let g = d.inner.lock();
    meetings::lines(g.db.connection(), m)
        .unwrap()
        .into_iter()
        .map(|l| (l.text, l.start_time, l.end_time))
        .collect()
}

/// Wait for the background task (50 ms in tests) to store `count` lines.
async fn lines_stored(d: &Daemon, m: &str, count: usize) -> bool {
    for _ in 0..200 {
        if stored_lines(d, m).len() >= count {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    false
}

fn sent(events: &mut broadcast::Receiver<Value>, name: &str) -> Vec<Value> {
    std::iter::from_fn(|| events.try_recv().ok())
        .filter(|e| e["event"] == name)
        .collect()
}

#[tokio::test]
async fn unsaved_lines_are_saved_in_full_and_in_order() {
    let d = daemon();
    let m = start_meeting(&d, json!({"new": true})).await;
    d.handle_live_event(spoken("before", 1.0, true));
    refuse_lines(&d, true);
    let long = "long words ".repeat(4000);
    d.handle_live_event(spoken(&long, 3.0, true));
    d.handle_live_event(spoken("second", 2.0, true));
    assert_eq!(stored_lines(&d, &m).len(), 1);
    refuse_lines(&d, false);
    d.handle_live_event(spoken("after", 9.0, true));
    assert!(lines_stored(&d, &m, 4).await, "the lines were not saved");
    let texts: Vec<String> = {
        let g = d.inner.lock();
        let mut s =
            g.db.connection()
                .prepare("SELECT text FROM meeting_lines ORDER BY rowid")
                .unwrap();
        let rows = s.query_map([], |r| r.get(0)).unwrap();
        rows.map(Result::unwrap).collect()
    };
    assert_eq!(texts, ["before", long.as_str(), "second", "after"]);
}

#[tokio::test]
async fn finishing_with_unsaved_lines_counts_them() {
    let d = daemon();
    let m = start_meeting(&d, json!({"new": true})).await;
    refuse_lines(&d, true);
    d.handle_live_event(spoken("one", 1.0, true));
    d.handle_live_event(spoken("two", 3.0, true));
    let mut events = d.subscribe();
    d.finish_recording(&m).await;
    let told: Vec<Value> = sent(&mut events, "error")
        .into_iter()
        .filter(|e| e["meeting"] == m.as_str())
        .collect();
    assert_eq!(told.len(), 1, "{told:?}");
    let text = told[0]["message"].as_str().unwrap();
    assert!(text.starts_with("2 lines were not saved"), "{text}");
}

#[tokio::test]
async fn ten_unsaved_lines_give_one_error_and_one_notice() {
    let d = daemon();
    let m = start_meeting(&d, json!({"new": true})).await;
    refuse_lines(&d, true);
    let mut events = d.subscribe();
    for i in 0..10 {
        d.handle_live_event(spoken("words", f64::from(i), true));
    }
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(sent(&mut events, "error").len(), 1);
    refuse_lines(&d, false);
    assert!(lines_stored(&d, &m, 10).await, "the lines were not saved");
    let notices = sent(&mut events, "notice");
    assert_eq!(notices.len(), 1, "{notices:?}");
}

#[tokio::test]
async fn unsaved_lines_stay_in_their_meeting() {
    let d = daemon();
    let first = start_meeting(&d, json!({"new": true})).await;
    refuse_lines(&d, true);
    d.handle_live_event(spoken("one", 1.0, true));
    d.handle_live_event(spoken("two", 3.0, true));
    finish_and_settle(&d, &first).await;
    d.handle("session.new", json!({}), None).await.unwrap();
    let second = start_meeting(&d, json!({"new": true})).await;
    assert_ne!(first, second);
    d.handle_live_event(spoken("other", 5.0, true));
    refuse_lines(&d, false);
    assert!(lines_stored(&d, &second, 1).await);
    assert_eq!(
        stored_lines(&d, &first),
        [("one".into(), 1.0, 2.0), ("two".into(), 3.0, 4.0)]
    );
    assert_eq!(stored_lines(&d, &second), [("other".into(), 5.0, 6.0)]);
}

/// A try that worked but reported an error: the row is there, with the line's own id.
#[tokio::test]
async fn a_stored_line_is_not_stored_twice() {
    let d = daemon();
    let m = start_meeting(&d, json!({"new": true})).await;
    refuse_lines(&d, true);
    let mut events = d.subscribe();
    d.handle_live_event(spoken("once", 1.0, true));
    let id = sent(&mut events, "transcript.final")[0]["unsaved"]
        .as_str()
        .unwrap()
        .to_owned();
    refuse_lines(&d, false);
    meetings::add_line_as(
        d.inner.lock().db.connection(),
        &id,
        &m,
        "them",
        None,
        "once",
        1.0,
        2.0,
    )
    .unwrap();
    d.save_all_unsaved().await;
    assert_eq!(stored_lines(&d, &m).len(), 1);
    assert!(!d.inner.lock().unsaved.waiting(&m));
    let saved = sent(&mut events, "transcript.saved").remove(0);
    assert_eq!(saved["ids"], json!([id]));
    assert_eq!(saved["meeting"], m.as_str());
}

#[tokio::test]
async fn unsaved_lines_go_with_their_meeting() {
    let d = daemon();
    let m = start_meeting(&d, json!({"new": true})).await;
    refuse_lines(&d, true);
    d.handle_live_event(spoken("deleted by the user", 1.0, true));
    finish_and_settle(&d, &m).await;
    d.handle("session.delete", json!({"id": m}), None)
        .await
        .unwrap();
    assert_eq!(d.inner.lock().unsaved.count(&m), 0);

    // A meeting that went another way: the lines behind it are still saved.
    let gone = start_meeting(&d, json!({"new": true})).await;
    d.handle_live_event(spoken("no meeting left", 1.0, true));
    finish_and_settle(&d, &gone).await;
    d.handle("session.new", json!({}), None).await.unwrap();
    let kept = start_meeting(&d, json!({"new": true})).await;
    d.handle_live_event(spoken("kept", 1.0, true));
    d.inner
        .lock()
        .db
        .connection()
        .execute("DELETE FROM meetings WHERE id=?1", [&gone])
        .unwrap();
    refuse_lines(&d, false);
    assert!(lines_stored(&d, &kept, 1).await);
    let g = d.inner.lock();
    let count = |sql: &str| -> i64 { g.db.connection().query_row(sql, [], |r| r.get(0)).unwrap() };
    assert_eq!(count("SELECT count(*) FROM meetings"), 1);
    assert_eq!(count("SELECT count(*) FROM meeting_lines"), 1);
}

#[tokio::test]
async fn unsaved_lines_say_so() {
    let d = daemon();
    let m = start_meeting(&d, json!({"new": true})).await;
    let mut events = d.subscribe();
    d.handle_live_event(spoken("saved", 0.0, true));
    let row = sent(&mut events, "transcript.final").remove(0);
    assert!(row["id"].is_string() && row["unsaved"].is_null(), "{row}");
    refuse_lines(&d, true);
    d.handle_live_event(spoken(&"long words ".repeat(4000), 1.0, true));
    let row = sent(&mut events, "transcript.final").remove(0);
    assert!(row["id"].is_null() && row["unsaved"].is_string(), "{row}");
    let says = |text: &str, what: &str| assert!(text.ends_with(what), "{}", &text[7990..]);
    says(row["text"].as_str().unwrap(), "is not saved yet.]");
    let asked = d.handle("transcript.get", json!({}), None).await.unwrap();
    assert_eq!(asked["lines"].as_array().unwrap().len(), 1);
    assert_eq!(asked["unsaved"][0]["unsaved"], row["unsaved"]);
    // Not with a page that another one can follow.
    let page = d.handle("transcript.get", json!({"limit": 1}), None);
    assert!(page.await.unwrap().get("unsaved").is_none());
    assert!(asked["unsaved"][0]["id"].is_null());

    refuse_lines(&d, false);
    assert!(lines_stored(&d, &m, 2).await);
    assert_eq!(
        sent(&mut events, "transcript.saved")[0]["ids"],
        json!([row["unsaved"]])
    );
    {
        let g = d.inner.lock();
        let entry = g.transcript.last().unwrap();
        says(&entry.text, "is saved.]");
        assert_eq!(entry.id.as_deref(), row["unsaved"].as_str());
    }
    let asked = d.handle("transcript.get", json!({}), None).await.unwrap();
    assert_eq!(asked["unsaved"], json!([]));
}

/// An answer cites any entry with an id; a citation of a line that is not stored opens nothing.
#[tokio::test]
async fn an_unsaved_line_is_not_cited() {
    let d = daemon();
    start_meeting(&d, json!({"new": true})).await;
    refuse_lines(&d, true);
    d.handle_live_event(spoken("words", 1.0, true));
    assert!(d.inner.lock().transcript.iter().all(|e| e.id.is_none()));
    refuse_lines(&d, false);
    d.save_all_unsaved().await;
    assert!(d.inner.lock().transcript.iter().all(|e| e.id.is_some()));
}

#[tokio::test]
async fn the_unsaved_queue_is_bounded() {
    let d = daemon();
    let m = start_meeting(&d, json!({"new": true})).await;
    refuse_lines(&d, true);
    let mut events = d.subscribe();
    d.handle_live_event(spoken(&"x".repeat(8_000_001), 0.0, true));
    // Nothing will save it: it is not shown as waiting, and the user is told it is lost.
    let row = sent(&mut events, "transcript.final").remove(0);
    assert!(row["id"].is_null() && row["unsaved"].is_null(), "{row}");
    let text = row["text"].as_str().unwrap();
    assert!(text.ends_with("could not be saved.]"), "{}", &text[7990..]);
    assert_eq!(d.inner.lock().unsaved.of(&m).count(), 0);
    assert_eq!(d.inner.lock().unsaved.count(&m), 1);
    d.handle_live_event(spoken(&"x".repeat(7_999_000), 1.0, true));
    d.handle_live_event(spoken(&"x".repeat(1001), 2.0, true));
    assert_eq!(d.inner.lock().unsaved.of(&m).count(), 1);
    // A fresh start for the messages.
    d.inner.lock().unsaved = Default::default();
    let mut events = d.subscribe();
    for i in 0..2000 {
        d.handle_live_event(spoken("words", f64::from(i), true));
        events = events.resubscribe();
    }
    for i in 2000..2003 {
        d.handle_live_event(spoken("words", f64::from(i), true));
    }
    let told = sent(&mut events, "error");
    assert_eq!(told.len(), 1, "{told:?}");
    assert!(told[0]["message"].as_str().unwrap().contains("are lost"));
    assert_eq!(d.inner.lock().unsaved.of(&m).count(), 2000);
    assert_eq!(d.inner.lock().unsaved.count(&m), 2003);
    refuse_lines(&d, false);
    let mut events = d.subscribe();
    assert!(lines_stored(&d, &m, 2000).await);
    let notices = sent(&mut events, "notice");
    assert_eq!(notices.len(), 1, "{notices:?}");
    let text = notices[0]["text"].as_str().unwrap();
    assert!(text.contains("3 lines were lost"), "{text}");
}

#[tokio::test]
async fn a_meeting_with_unsaved_lines_is_not_split() {
    let d = daemon();
    let m = owned_call(&d, 100.0).await;
    assert!(mark_at(&d, &m, "e2", 100.0));
    refuse_lines(&d, true);
    d.handle_live_event(spoken("late", 1.0, true));
    d.finish_recording(&m).await;
    assert_eq!(meeting_count(&d), 1);
    let g = d.inner.lock();
    let marks = meetings::boundaries(g.db.connection(), &m).unwrap();
    assert_eq!(marks.len(), 1, "the mark stays for the next stop");
}

#[tokio::test]
async fn a_meeting_with_unsaved_lines_is_not_discardable() {
    let d = daemon();
    let m = start_meeting(&d, json!({"new": true})).await;
    refuse_lines(&d, true);
    d.handle_live_event(spoken("words", 1.0, true));
    finish_and_settle(&d, &m).await;
    assert_eq!(stored_signal(&d, &m), Some(0));
    assert!(!Daemon::discard_allowed(&d.inner.lock(), &m));
    refuse_lines(&d, false);
    assert!(lines_stored(&d, &m, 1).await);
    assert!(Daemon::discard_allowed(&d.inner.lock(), &m));
}

#[tokio::test]
async fn resuming_with_unsaved_lines_keeps_time_and_speakers() {
    let d = daemon();
    let m = start_meeting(&d, json!({"new": true})).await;
    refuse_lines(&d, true);
    let mut line = spoken("words", 700.0, true);
    if let LiveEvent::Transcript(l) = &mut line {
        l.speaker = Some(4);
    }
    d.handle_live_event(line);
    finish_and_settle(&d, &m).await;
    // Play, with the speaker no longer in the live window.
    {
        let mut g = d.inner.lock();
        g.transcript.clear();
        (g.meeting_offset, g.last_elapsed, g.speaker_offset) = (0.0, 0.0, 0);
    }
    let starts_after = |d: &Daemon| {
        let g = d.inner.lock();
        assert!(g.meeting_offset >= 701.0, "{}", g.meeting_offset);
        assert_eq!(g.speaker_offset, 5);
    };
    assert_eq!(start_meeting(&d, json!({})).await, m, "resumed");
    starts_after(&d);
    finish_and_settle(&d, &m).await;
    // Reopened from the Library.
    d.handle("session.new", json!({}), None).await.unwrap();
    let mut events = d.subscribe();
    d.handle("session.restore", json!({"id": m}), None)
        .await
        .unwrap();
    starts_after(&d);
    let rows = sent(&mut events, "transcript.final");
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert!(rows[0]["unsaved"].is_string());
}

/// The live window and the events of a reopened meeting stay at the newest 500 lines.
#[tokio::test]
async fn reopening_with_many_unsaved_lines_shows_the_newest() {
    let d = daemon();
    let m = start_meeting(&d, json!({"new": true})).await;
    for i in 0..450 {
        d.handle_live_event(spoken("stored", f64::from(i), true));
    }
    refuse_lines(&d, true);
    for i in 0..100 {
        d.handle_live_event(spoken("waits", 1000.0 + f64::from(i), true));
    }
    finish_and_settle(&d, &m).await;
    let reopen = async || {
        d.handle("session.new", json!({}), None).await.unwrap();
        let mut events = d.subscribe();
        d.handle("session.restore", json!({"id": m}), None)
            .await
            .unwrap();
        let rows = sent(&mut events, "transcript.final");
        assert_eq!(d.inner.lock().transcript.len(), rows.len());
        let waits = rows.iter().filter(|r| r["unsaved"].is_string()).count();
        (rows.len(), waits)
    };
    assert_eq!(reopen().await, (500, 100));
    {
        let mut g = d.inner.lock();
        for i in 0..500 {
            let line = unsaved::NewLine {
                id: uuid::Uuid::new_v4().to_string(),
                meeting: m.clone(),
                who: "them",
                speaker: None,
                text: "waits".into(),
                start: 2000.0 + f64::from(i),
                end: 2001.0 + f64::from(i),
            };
            d.save_line(&mut g, line);
        }
    }
    assert_eq!(reopen().await, (500, 500));
    assert_eq!(d.inner.lock().unsaved.of(&m).count(), 600);
}

#[tokio::test(flavor = "multi_thread")]
async fn replacing_the_transcript_settles_unsaved_lines() {
    let d = daemon();
    fake_engine(&d);
    let (m, _) = retake_meeting(&d).await; // audio at 0-6 s and from 70 s
    let wait_at = |at: f64| {
        let line = unsaved::NewLine {
            id: uuid::Uuid::new_v4().to_string(),
            meeting: m.clone(),
            who: "them",
            speaker: None,
            text: "waits".into(),
            start: at,
            end: at + 1.0,
        };
        let kept = d.save_line(&mut d.inner.lock(), line);
        assert_eq!(kept, unsaved::Kept::Waits);
    };
    let retranscribe = || d.handle("meetings.retranscribe", json!({"meeting": m}), None);
    refuse_lines(&d, true);
    wait_at(30.0);
    assert_eq!(
        retranscribe().await.unwrap_err(),
        "Audio was not kept for the whole meeting."
    );
    d.inner.lock().unsaved.forget(&m);

    // The new lines are refused too: nothing is replaced, and the line still waits.
    wait_at(2.0);
    let mut events = d.subscribe();
    retranscribe().await.unwrap();
    let (_, done, _) = retranscribed(&mut events).await;
    assert!(done.get("error").is_some(), "{done}");
    assert!(d.inner.lock().unsaved.waiting(&m));

    // Only the new line of the same words: the waiting one is not added to it.
    d.inner
        .lock()
        .db
        .connection()
        .execute_batch(
            "DROP TRIGGER no_lines;
         CREATE TRIGGER no_lines BEFORE INSERT ON meeting_lines WHEN NEW.text='waits'
         BEGIN SELECT RAISE(ABORT,'full'); END",
        )
        .unwrap();
    let mut events = d.subscribe();
    retranscribe().await.unwrap();
    let (_, done, _) = retranscribed(&mut events).await;
    assert!(done.get("error").is_none(), "{done}");
    assert!(!d.inner.lock().unsaved.waiting(&m));
    refuse_lines(&d, false);
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(stored_lines(&d, &m).iter().all(|l| l.0 != "waits"));
}

/// A `notify-send` that takes a while and writes down what it was asked to show.
fn slow_notifier(d: &mut Arc<Daemon>) -> std::path::PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let dir = std::env::temp_dir().join(format!("nm-notify-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let (program, shown) = (dir.join("notify"), dir.join("shown"));
    std::fs::write(
        &program,
        format!("#!/bin/sh\nsleep 0.5\necho \"$4\" >> {}\n", shown.display()),
    )
    .unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
    Arc::get_mut(d).unwrap().notify_program = program.to_str().unwrap().to_owned();
    shown
}

async fn quit_with_two_unsaved(quits: usize) {
    let mut d = daemon();
    let shown = slow_notifier(&mut d);
    start_meeting(&d, json!({"new": true})).await;
    refuse_lines(&d, true);
    d.handle_live_event(spoken("private words", 1.0, true));
    d.handle_live_event(spoken("more words", 3.0, true));
    let m = d.inner.lock().meeting_id.clone().unwrap();
    finish_and_settle(&d, &m).await;
    let begun = Instant::now();
    for _ in 0..quits {
        d.quit();
    }
    tokio::time::timeout(Duration::from_secs(10), d.shutdown.notified())
        .await
        .unwrap();
    let told = std::fs::read_to_string(&shown).unwrap();
    assert!(told.starts_with("2 lines were lost"), "{told}");
    assert_eq!(told.lines().count(), 1, "{told}");
    assert!(!told.contains("words"), "{told}");
    assert!(begun.elapsed() < Duration::from_secs(5));
}

#[tokio::test]
async fn quitting_with_unsaved_lines_counts_them() {
    quit_with_two_unsaved(1).await;
}

#[tokio::test]
async fn quitting_twice_still_notifies() {
    quit_with_two_unsaved(2).await;
}

/// `doctor` asks whether the calendar tool works: only an event list counts, nothing changes and
/// agents cannot run it (#248).
#[tokio::test]
async fn calendar_check_only_accepts_an_event_list() {
    use std::os::unix::fs::PermissionsExt;
    let mut d = daemon();
    let gog = d.db_path.parent().unwrap().join("check-gog");
    std::fs::write(
        &gog,
        "#!/bin/sh\necho call >> \"$0.calls\"\ncat \"$0.json\"\n",
    )
    .unwrap();
    std::fs::set_permissions(&gog, std::fs::Permissions::from_mode(0o700)).unwrap();
    let program = gog.to_str().unwrap().to_owned();
    Arc::get_mut(&mut d).unwrap().gog_program = program.clone();
    for origin in ["mcp", "agent"] {
        let refused = d.handle("calendar.check", json!({}), Some(origin)).await;
        assert!(refused.is_err(), "{origin}");
    }
    assert!(!std::path::Path::new(&format!("{program}.calls")).exists());

    d.inner.lock().calendar = Some(crate::daemon::calendar::Event {
        title: "Held".into(),
        ..Default::default()
    });
    // No file yet: `cat` fails, and so does the tool.
    let check = |works: bool, case: &'static str| {
        let d = d.clone();
        async move {
            let reply = d.handle("calendar.check", json!({}), None).await.unwrap();
            assert_eq!(reply, json!({"works": works}), "{case}");
            let g = d.inner.lock();
            assert_eq!(g.calendar.as_ref().unwrap().title, "Held", "{case}");
        }
    };
    check(false, "the tool fails").await;
    for (output, works) in [
        ("[]", true),
        (r#"[{"summary":"Invented title"}]"#, true),
        ("", false),
        ("{}", false),
        ("not json", false),
    ] {
        std::fs::write(format!("{program}.json"), output).unwrap();
        check(works, output).await;
    }

    let mut missing = daemon();
    Arc::get_mut(&mut missing).unwrap().gog_program = "/nonexistent/gog".into();
    let reply = missing.handle("calendar.check", json!({}), None).await;
    assert_eq!(reply.unwrap(), json!({"works": false}));
}
