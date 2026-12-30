//! The real program's `doctor` command: its exit code and output with and without a daemon (#248).

use std::{
    io::{BufRead, BufReader, Write},
    os::unix::{fs::PermissionsExt, net::UnixListener},
    path::Path,
    process::Command,
};

use serde_json::{Value, json};

fn doctor(home: &Path) -> (String, Option<i32>) {
    let out = Command::new(env!("CARGO_BIN_EXE_nixarchy-meetingai"))
        .arg("doctor")
        .env("HOME", home)
        .env("XDG_RUNTIME_DIR", home)
        .env_remove("XDG_CONFIG_HOME")
        .env("PATH", home.join("bin"))
        .output()
        .unwrap();
    let stderr = String::from_utf8(out.stderr).unwrap();
    assert!(stderr.is_empty(), "{stderr}");
    (String::from_utf8(out.stdout).unwrap(), out.status.code())
}

#[test]
fn doctor_works_without_a_daemon_and_with_a_healthy_one() {
    let home = std::env::temp_dir().join(format!("nm-doctor-{}", uuid::Uuid::new_v4()));
    let hypr = home.join(".config/hypr");
    std::fs::create_dir_all(&hypr).unwrap();
    std::fs::write(hypr.join("meetingai-binds.lua"), "").unwrap();
    std::fs::write(
        hypr.join("bindings.lua"),
        "require(\"hypr.meetingai-binds\")",
    )
    .unwrap();

    let (text, code) = doctor(&home);
    assert_eq!(code, Some(1), "{text}");
    assert!(
        text.contains("systemctl --user start nixarchy-meetingai"),
        "{text}"
    );
    assert!(text.contains("skipped  Overlay plugin"), "{text}");
    assert!(text.contains("ok       Keys"), "{text}");

    std::fs::create_dir(home.join("nixarchy-meetingai")).unwrap();
    let listener = UnixListener::bind(home.join("nixarchy-meetingai/daemon.sock")).unwrap();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            let mut line = String::new();
            BufReader::new(stream.try_clone().unwrap())
                .read_line(&mut line)
                .unwrap();
            let request: Value = serde_json::from_str(&line).unwrap();
            let data = match request["cmd"].as_str().unwrap() {
                "state.get" => json!({"ready": {"chat": true, "speech": true}}),
                "settings.get" => json!({"chat_provider": "ollama", "live_provider": "ollama"}),
                _ => json!([{"id": "ollama", "name": "Ollama", "state": "ready"}]),
            };
            writeln!(
                stream,
                "{}",
                json!({"id": request["id"], "ok": true, "data": data})
            )
            .unwrap();
        }
    });
    // What `omarchy` writes to its error output is not passed on.
    let omarchy = home.join("bin/omarchy");
    std::fs::create_dir(home.join("bin")).unwrap();
    std::fs::write(
        &omarchy,
        "#!/bin/sh\necho private >&2\necho '[{\"id\":\"nixarchy.meetingai\",\"enabled\":true}]'\n",
    )
    .unwrap();
    std::fs::set_permissions(&omarchy, std::fs::Permissions::from_mode(0o700)).unwrap();
    let (text, code) = doctor(&home);
    assert_eq!(code, Some(0), "{text}");
    assert!(text.contains("ok       Overlay plugin"), "{text}");
    assert!(!text.contains("private"), "{text}");
    assert!(text.contains("No problems found."), "{text}");
}
