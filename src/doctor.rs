//! `nixarchy-meetingai doctor`: check the setup and say what to fix. Only reads.
//!
//! Replies can hold titles and addresses, so nothing from them is printed except the daemon's own
//! hints, provider names and sign-in commands. Errors of other programs are not shown either.

use std::{
    path::{Path, PathBuf},
    sync::mpsc,
    time::Duration,
};

use serde_json::{Value, json};

use crate::cli::{NO_DAEMON, exchange_on, request_line, socket_path};

const LOG: &str = "journalctl --user -u nixarchy-meetingai -e";
const PLUGIN: &str = "nixarchy.meetingai";

#[derive(Debug, PartialEq)]
enum State {
    Ok,
    Problem,
    /// Not checked, and why; never shown as working.
    Skipped,
}

type Row = (State, &'static str, String);

struct Doctor {
    socket: Option<PathBuf>,
    home: Option<PathBuf>,
    /// `$XDG_CONFIG_HOME`, or `~/.config`.
    config: Option<PathBuf>,
    omarchy: String,
    /// For one whole request; the calendar tool alone may take 30 seconds.
    limit: Duration,
    calendar_limit: Duration,
}

/// The report and the exit code: 1 when something needs fixing.
pub fn run() -> (String, i32) {
    let folder = |name| {
        std::env::var_os(name)
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
    };
    let home = folder("HOME");
    let rows = Doctor {
        socket: socket_path(),
        config: folder("XDG_CONFIG_HOME").or_else(|| Some(home.as_ref()?.join(".config"))),
        home,
        omarchy: "omarchy".into(),
        limit: Duration::from_secs(20),
        calendar_limit: Duration::from_secs(40),
    }
    .check();
    report(&rows)
}

fn report(rows: &[Row]) -> (String, i32) {
    let mut text = String::new();
    for (state, name, what) in rows {
        let state = match state {
            State::Ok => "ok",
            State::Problem => "PROBLEM",
            State::Skipped => "skipped",
        };
        text += &format!("{state:<8} {name}: {what}\n");
    }
    let problems = rows.iter().filter(|r| r.0 == State::Problem).count();
    text += &match problems {
        0 => "\nNo problems found.".to_owned(),
        1 => "\n1 problem found.".to_owned(),
        n => format!("\n{n} problems found."),
    };
    text += " This looks at settings, files and sign-ins; it does not record or ask a question.";
    (text, i32::from(problems > 0))
}

impl Doctor {
    fn check(&self) -> Vec<Row> {
        let mut rows = self.daemon();
        rows.push(self.plugin());
        rows.push(self.keys());
        rows
    }

    /// The `data` of the reply to `cmd`, or why there is none.
    fn ask(&self, cmd: &str, limit: Duration) -> Result<Value, String> {
        let socket = self.socket.clone().ok_or(NO_DAEMON)?;
        let request = request_line(cmd, json!({}), None);
        // In a thread, so the limit covers the whole exchange: the daemon also sends events, and a
        // read would start its time again with each. A thread left waiting ends with the program.
        let (done, answer) = mpsc::channel();
        std::thread::spawn(move || done.send(exchange_on(&socket, &request)));
        let mut reply = answer
            .recv_timeout(limit)
            .map_err(|_| "no answer in time")??;
        if reply["ok"] != true {
            return Err(reply["error"].as_str().unwrap_or_default().to_owned());
        }
        Ok(reply["data"].take())
    }

    fn daemon(&self) -> Vec<Row> {
        let state = match self.ask("state.get", self.limit) {
            Ok(state) => state,
            Err(error) => {
                let what = if error == NO_DAEMON {
                    format!(
                        "not running. Start it: systemctl --user start nixarchy-meetingai. If it stops again, see its log: {LOG}"
                    )
                } else {
                    format!("runs, but gives no proper answer. See its log: {LOG}")
                };
                return vec![
                    (State::Problem, "Daemon", what),
                    (
                        State::Skipped,
                        "Speech, chat, providers and calendar",
                        "these need the daemon".into(),
                    ),
                ];
            }
        };
        let mut rows = vec![(State::Ok, "Daemon", "running".into())];
        for (name, key) in [("Speech", "speech"), ("Chat", "chat")] {
            rows.push(if state["ready"][key] == true {
                (State::Ok, name, "set up".into())
            } else {
                let hint = state["hints"][key].as_str().unwrap_or("not ready");
                (State::Problem, name, self.clean(hint))
            });
        }
        let Ok(settings) = self.ask("settings.get", self.limit) else {
            rows.push((
                State::Skipped,
                "Providers and calendar",
                "the daemon did not return the settings".into(),
            ));
            return rows;
        };
        let providers = self.ask("providers.status", self.limit).ok();
        for (name, key) in [
            ("Chat provider", "chat_provider"),
            ("Live answer provider", "live_provider"),
        ] {
            let chosen = settings[key].as_str().unwrap_or_default();
            let (state, what) = provider(providers.as_ref(), chosen, key == "live_provider");
            rows.push((state, name, what));
        }
        let (state, what) = if settings["calendar_enabled"] == true {
            calendar(self.ask("calendar.check", self.calendar_limit))
        } else {
            (State::Skipped, "turned off in the settings")
        };
        rows.push((state, "Calendar", what.into()));
        rows
    }

    /// A daemon hint for the terminal: one line, with the home folder as `~`.
    fn clean(&self, hint: &str) -> String {
        let hint: String = hint.chars().filter(|c| !c.is_control()).collect();
        match self.home.as_deref().and_then(Path::to_str) {
            Some(home) if home.len() > 1 => hint.replace(home, "~"),
            _ => hint,
        }
    }

    fn plugin(&self) -> Row {
        let (state, what) = match self.plugins() {
            None => (
                State::Skipped,
                "`omarchy plugin list` gave no answer".to_owned(),
            ),
            Some(list) => match list.iter().find(|p| p["id"] == PLUGIN) {
                None => (State::Skipped, "not installed".into()),
                Some(p) if p["enabled"] == true => (State::Ok, "turned on".into()),
                Some(_) => (
                    State::Problem,
                    format!(
                        "turned off. Turn it on: omarchy plugin enable {PLUGIN} --section right"
                    ),
                ),
            },
        };
        (state, "Overlay plugin", what)
    }

    fn plugins(&self) -> Option<Vec<Value>> {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .ok()?;
        let output = runtime.block_on(async {
            let list = tokio::process::Command::new(&self.omarchy)
                .args(["plugin", "list", "--json"])
                .stdin(std::process::Stdio::null())
                .kill_on_drop(true)
                .output();
            tokio::time::timeout(self.limit.min(Duration::from_secs(10)), list).await
        });
        let output = output.ok()?.ok()?;
        output
            .status
            .success()
            .then(|| serde_json::from_slice(&output.stdout).ok())?
    }

    fn keys(&self) -> Row {
        let name = "Keys";
        let Some(hypr) = self.config.as_ref().map(|c| c.join("hypr")) else {
            return (State::Skipped, name, "HOME is not set".into());
        };
        let installed = hypr.join("meetingai-binds.lua").is_file();
        let loaded = std::fs::read_to_string(hypr.join("bindings.lua")).is_ok_and(|text| {
            // shortcut: Lua block comments are not recognised, parse Lua if someone hits that.
            text.lines()
                .filter_map(|l| l.split("--").next())
                .any(|code| code.contains("meetingai-binds"))
        });
        let (state, what) = match (installed, loaded) {
            (true, true) => (State::Ok, "loaded from bindings.lua"),
            (true, false) => (
                State::Problem,
                "not loaded. Add this line to hypr/bindings.lua in your config folder: pcall(require, \"hypr.meetingai-binds\")",
            ),
            (false, true) => (
                State::Problem,
                "bindings.lua loads hypr/meetingai-binds.lua, but that file is missing. Rebuild your Home Manager configuration",
            ),
            (false, false) => (State::Skipped, "not installed"),
        };
        (state, name, what.into())
    }
}

/// The chosen provider's row in `providers.status`.
fn provider(rows: Option<&Value>, id: &str, live: bool) -> (State, String) {
    if id.starts_with("custom-") {
        let what = "your own provider. Test it with its Test button under Providers";
        return (State::Skipped, what.into());
    }
    let Some(row) = rows
        .and_then(Value::as_array)
        .and_then(|rows| rows.iter().find(|r| r["id"] == id))
    else {
        return (State::Skipped, "the daemon did not return its state".into());
    };
    let text = |key: &str| row[key].as_str().unwrap_or_default();
    let (name, login) = (text("name"), text("login"));
    if live && matches!(id, "codex-sub" | "agy-sub") {
        let what = format!(
            "{name} is never used for live answers, so another provider answers. Choose one in the settings"
        );
        return (State::Problem, what);
    }
    match (text("state"), row["cli"].as_str()) {
        ("ready", _) => (State::Ok, format!("{name} is ready")),
        ("not_installed", Some(cli)) => (
            State::Problem,
            format!("{name}: the daemon cannot find the program {cli}. Install it"),
        ),
        ("not_installed", None) => (
            State::Problem,
            format!("{name} does not answer. Start it: {login}"),
        ),
        ("no_key", _) => (State::Problem, format!("{name} has no key: {login}")),
        _ => (
            State::Problem,
            format!("{name} is not signed in. Sign in: {login}"),
        ),
    }
}

fn calendar(answer: Result<Value, String>) -> (State, &'static str) {
    match answer {
        Ok(data) if data["works"] == true => (State::Ok, "gog returns events"),
        Err(error) if error.starts_with("unknown command") => (
            State::Skipped,
            "the running daemon is older than this program. Restart it when no meeting is being recorded: systemctl --user restart nixarchy-meetingai",
        ),
        _ => (
            State::Problem,
            "the daemon gets no events from gog. Check its sign-in: gog auth list --check",
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        io::{BufRead, BufReader, Write},
        os::unix::{fs::PermissionsExt, net::UnixListener},
    };

    const MARK: &str = "private@example.invalid";

    /// A doctor for an empty home folder, and a fake `omarchy` that prints `plugins`.
    fn doctor(plugins: &str) -> Doctor {
        let home = std::env::temp_dir().join(format!("nm-doctor-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(home.join(".config/hypr")).unwrap();
        let omarchy = home.join("omarchy");
        std::fs::write(home.join("omarchy.json"), plugins).unwrap();
        std::fs::write(
            &omarchy,
            format!("#!/bin/sh\necho {MARK} >&2\ncat \"$0.json\"\n"),
        )
        .unwrap();
        std::fs::set_permissions(&omarchy, std::fs::Permissions::from_mode(0o700)).unwrap();
        Doctor {
            socket: Some(home.join("daemon.sock")),
            config: Some(home.join(".config")),
            omarchy: omarchy.to_str().unwrap().into(),
            home: Some(home),
            limit: Duration::from_secs(5),
            calendar_limit: Duration::from_secs(5),
        }
    }

    /// Answer each request with what `reply` makes of its command.
    fn serve(d: &Doctor, reply: impl Fn(&str) -> Value + Send + 'static) {
        let listener = UnixListener::bind(d.socket.as_ref().unwrap()).unwrap();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                let mut line = String::new();
                BufReader::new(stream.try_clone().unwrap())
                    .read_line(&mut line)
                    .unwrap();
                let request: Value = serde_json::from_str(&line).unwrap();
                let event = json!({"event": "error", "data": {"message": MARK}});
                let answer = reply(request["cmd"].as_str().unwrap());
                writeln!(stream, "{event}\n{answer}").unwrap();
            }
        });
    }

    fn healthy(cmd: &str) -> Value {
        let data = match cmd {
            "state.get" => json!({"ready": {"chat": true, "speech": true},
                "hints": {"chat": null, "speech": null}, "calendar_title": MARK}),
            "settings.get" => json!({"chat_provider": "codex-sub", "live_provider": "claude-sub",
                "calendar_enabled": true, "personal_context": MARK}),
            "providers.status" => json!([
                {"id": "codex-sub", "name": "Codex", "state": "ready", "login": "codex login", "cli": "codex"},
                {"id": "claude-sub", "name": "Claude", "state": "ready", "login": "claude", "cli": "claude"},
                {"id": "opencode", "name": "OpenCode", "state": "not_installed", "login": "", "cli": "opencode"},
            ]),
            "calendar.check" => json!({"works": true}),
            _ => panic!("{cmd}"),
        };
        json!({"id": 1, "ok": true, "data": data})
    }

    fn state<'a>(rows: &'a [Row], name: &str) -> (&'a State, &'a str) {
        let row = rows.iter().find(|r| r.1 == name);
        let row = row.unwrap_or_else(|| panic!("no {name}: {rows:?}"));
        (&row.0, &row.2)
    }

    #[test]
    fn a_working_setup_has_no_problems_and_shows_nothing_private() {
        let d = doctor(r#"[{"id":"nixarchy.meetingai","enabled":true}]"#);
        let hypr = d.config.as_ref().unwrap().join("hypr");
        std::fs::write(hypr.join("meetingai-binds.lua"), "").unwrap();
        std::fs::write(
            hypr.join("bindings.lua"),
            "require('hypr.meetingai-binds')\n",
        )
        .unwrap();
        serve(&d, healthy);
        let rows = d.check();
        assert!(rows.iter().all(|r| r.0 == State::Ok), "{rows:?}");
        let (text, code) = report(&rows);
        assert_eq!(code, 0);
        assert_eq!(rows.len(), 8);
        assert!(!text.contains(MARK), "{text}");
    }

    #[test]
    fn each_broken_part_is_named_with_its_fix() {
        let d = doctor(r#"[{"id":"nixarchy.meetingai","enabled":false}]"#);
        let model = d.home.as_ref().unwrap().join("model");
        serve(&d, move |cmd| {
            let mut reply = healthy(cmd);
            match cmd {
                "state.get" => {
                    reply["data"]["ready"]["speech"] = false.into();
                    reply["data"]["hints"]["speech"] =
                        format!("files are missing in {}\n\u{1b}[2J.", model.display()).into();
                }
                "settings.get" => reply["data"]["live_provider"] = "codex-sub".into(),
                "providers.status" => reply["data"][0]["state"] = "not_logged_in".into(),
                "calendar.check" => reply["data"]["works"] = false.into(),
                _ => {}
            }
            reply
        });
        let rows = d.check();
        let problem = |name, fix: &str| {
            let (s, text) = state(&rows, name);
            assert_eq!(s, &State::Problem, "{name}");
            assert!(text.contains(fix), "{name}: {text}");
        };
        problem("Speech", "missing in ~/model[2J.");
        problem("Chat provider", "Sign in: codex login");
        problem("Live answer provider", "never used for live answers");
        problem("Calendar", "gog auth list --check");
        problem("Overlay plugin", "omarchy plugin enable nixarchy.meetingai");
        let (text, code) = report(&rows);
        assert_eq!(code, 1);
        assert!(text.contains("\n5 problems found."), "{text}");
        assert!(!text.contains(MARK), "{text}");
    }

    #[test]
    fn a_daemon_error_or_an_older_daemon_is_not_ok() {
        let d = doctor("[]");
        serve(&d, |cmd| match cmd {
            "calendar.check" => {
                json!({"id": 1, "ok": false, "error": "unknown command 'calendar.check'"})
            }
            "providers.status" => json!({"id": 1, "ok": false, "error": MARK}),
            _ => healthy(cmd),
        });
        let rows = d.check();
        for name in [
            "Chat provider",
            "Live answer provider",
            "Calendar",
            "Overlay plugin",
            "Keys",
        ] {
            assert_eq!(state(&rows, name).0, &State::Skipped, "{name}");
        }
        assert!(state(&rows, "Calendar").1.contains("restart"));
        assert!(!report(&rows).0.contains(MARK));
    }

    /// A daemon that hangs, also one that still sends events, does not stop the other checks.
    #[test]
    fn a_daemon_that_never_answers_runs_into_the_limit() {
        // Silent, whole events, and a line that never ends.
        for sent in ["", "{\"event\":\"level\"}\n", " "] {
            let mut d = doctor(r#"[{"id":"nixarchy.meetingai","enabled":true}]"#);
            d.limit = Duration::from_millis(400);
            let listener = UnixListener::bind(d.socket.as_ref().unwrap()).unwrap();
            std::thread::spawn(move || {
                let (mut stream, _) = listener.accept().unwrap();
                loop {
                    if stream.write_all(sent.as_bytes()).is_err() {
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(20));
                }
            });
            let (done, wait) = std::sync::mpsc::channel();
            std::thread::spawn(move || {
                // The limit is for the daemon here; the fake omarchy may be slower on a busy computer.
                let daemon = d.daemon();
                d.limit = Duration::from_secs(10);
                done.send((daemon, d.plugin())).unwrap();
            });
            let (rows, plugin) = wait.recv_timeout(Duration::from_secs(20)).unwrap();
            let (s, text) = state(&rows, "Daemon");
            assert_eq!(s, &State::Problem);
            assert!(text.contains("no proper answer"), "{text}");
            assert_eq!(plugin.0, State::Ok);
        }
    }

    #[test]
    fn keys_need_the_file_and_an_active_line() {
        let d = doctor("[]");
        let hypr = d.config.as_ref().unwrap().join("hypr");
        let line = "pcall(require, \"hypr.meetingai-binds\")\n";
        std::fs::write(hypr.join("bindings.lua"), line).unwrap();
        // A dead link, as after a removed Home Manager generation.
        std::os::unix::fs::symlink("/nonexistent/binds", hypr.join("meetingai-binds.lua")).unwrap();
        let (s, _, text) = d.keys();
        assert_eq!(s, State::Problem);
        assert!(text.contains("missing"), "{text}");
        std::fs::remove_file(hypr.join("meetingai-binds.lua")).unwrap();
        std::fs::write(hypr.join("meetingai-binds.lua"), "").unwrap();
        assert_eq!(d.keys().0, State::Ok);
        for off in ["  -- ", "require('hypr.other') -- was: "] {
            std::fs::write(hypr.join("bindings.lua"), format!("{off}{line}")).unwrap();
            let (s, _, text) = d.keys();
            assert_eq!(s, State::Problem, "{off}");
            assert!(text.contains("Add this line"), "{text}");
        }
    }

    #[test]
    fn a_provider_problem_names_the_right_fix() {
        let row = |state: &str, cli: Value| json!([{"id": "x", "name": "X", "state": state, "login": "the login", "cli": cli}]);
        let check = |rows: Value| provider(Some(&rows), "x", false).1;
        assert!(check(row("not_installed", json!("xcli"))).contains("program xcli. Install"));
        assert!(check(row("not_installed", Value::Null)).contains("Start it: the login"));
        assert!(check(row("no_key", Value::Null)).contains("no key: the login"));
        assert_eq!(provider(None, "x", false).0, State::Skipped);
        assert_eq!(provider(None, "custom-1", true).0, State::Skipped);
    }
}
