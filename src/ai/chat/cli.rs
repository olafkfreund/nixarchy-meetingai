//! Subscription providers that drive the `claude` and `codex` CLIs.
//!
//! The CLI runs in an empty temp dir and its own process group, without any
//! API-key variable, so it always uses the user's subscription login. Cancel
//! kills the whole group.

use std::future::Future;
use std::path::Path;
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::process::Command;
use tokio::sync::watch;

use super::engine::{ChatError, TurnContext, wait_for_cancellation};
use crate::ai::providers::ProviderConfig;
use crate::core::domain::{Message, Role};

const MAX_ANSWER_BYTES: usize = 2 * 1024 * 1024;
const STDERR_TAIL: usize = 2048;
const LIST_LIMIT: std::time::Duration = std::time::Duration::from_secs(20);
/// Catalog model id meaning "let the CLI pick".
pub const CLI_DEFAULT_MODEL: &str = "default";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Claude,
    Codex,
    Agy,
}

/// One parsed stdout line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CliEvent {
    Delta(String),
    /// End of the answer; claude carries the full text as a fallback.
    Done(Option<String>),
    Failed(String),
}

/// Parse one stdout line; unknown or non-JSON lines are ignored.
pub fn parse_line(kind: Kind, line: &str) -> Option<CliEvent> {
    let value: Value = serde_json::from_str(line).ok()?;
    let text = |pointer: &str| value.pointer(pointer).and_then(Value::as_str);
    if kind == Kind::Agy {
        // text_delta is incremental, including the last DONE step.
        return match value.get("event")?.as_str()? {
            "step_update" if text("/step_update/step_type") == Some("agent_response") => {
                text("/step_update/text_delta")
                    .filter(|t| !t.is_empty())
                    .map(|t| CliEvent::Delta(t.to_owned()))
            }
            "result" if text("/result/status") == Some("SUCCESS") => {
                Some(CliEvent::Done(text("/result/response").map(str::to_owned)))
            }
            "result" => Some(CliEvent::Failed(
                text("/result/error")
                    .or(text("/result/response"))
                    .unwrap_or("agy did not finish the turn")
                    .to_owned(),
            )),
            _ => None,
        };
    }
    match (kind, value.get("type")?.as_str()?) {
        (Kind::Claude, "stream_event") => {
            if text("/event/type") == Some("content_block_delta") {
                text("/event/delta/text").map(|t| CliEvent::Delta(t.to_owned()))
            } else {
                None
            }
        }
        (Kind::Claude, "result") => {
            if value.get("is_error").and_then(Value::as_bool) == Some(true) {
                Some(CliEvent::Failed(
                    text("/result")
                        .unwrap_or("claude reported an error")
                        .to_owned(),
                ))
            } else {
                Some(CliEvent::Done(text("/result").map(str::to_owned)))
            }
        }
        (Kind::Codex, "item.completed") if text("/item/type") == Some("agent_message") => {
            text("/item/text").map(|t| CliEvent::Delta(t.to_owned()))
        }
        (Kind::Codex, "turn.completed") => Some(CliEvent::Done(None)),
        (Kind::Codex, "turn.failed") => Some(CliEvent::Failed(
            text("/error/message")
                .unwrap_or("codex turn failed")
                .to_owned(),
        )),
        _ => None,
    }
}

pub(super) fn quoted_transcript(history: &[Message]) -> String {
    history
        .iter()
        .map(|m| {
            let who = match m.role {
                Role::User => "User",
                Role::Assistant => "Assistant",
                Role::System => "System",
            };
            let body = m.content.lines().collect::<Vec<_>>().join("\n> ");
            format!("{who}:\n> {body}")
        })
        .collect::<Vec<_>>()
        .join("\n\n")
}

/// MCP server name of this app's own project folder tools in a research turn (#180).
pub const PROJECT_SERVER: &str = "nixarchy_project";
/// A research turn ends after this long.
pub const RESEARCH_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(90);

/// Claude argv. The system prompt lives in `system_file`, never in argv (E2BIG, `/proc`).
/// `research` (#180) is the allowed MCP tools and the MCP config naming this app's server:
/// Claude then gets Skill and those tools only, never Read, Grep, Glob, Bash or edits,
/// because path rules do not confine Read in Claude Code 2.1.341.
pub fn claude_args(
    model: &str,
    system_file: &Path,
    research: Option<(&[(String, String)], &Path)>,
) -> Vec<String> {
    let mut args: Vec<String> = [
        "-p",
        "--input-format",
        "stream-json",
        "--output-format",
        "stream-json",
        "--include-partial-messages",
        "--verbose",
        "--tools",
        "",
        "--no-session-persistence",
        "--settings",
        r#"{"disableAllHooks":true}"#,
        "--system-prompt-file",
    ]
    .map(String::from)
    .to_vec();
    args.push(system_file.display().to_string());
    match research {
        None => {
            // The tools stay off and no MCP server loads, not even the user's own.
            args.push("--strict-mcp-config".into());
        }
        Some((allowed, mcp_config)) => {
            let tools = args.iter().position(|a| a == "--tools").expect("--tools") + 1;
            args[tools] = "Skill".into();
            args.extend(["--mcp-config".into(), mcp_config.display().to_string()]);
            args.push("--allowedTools".into());
            args.push("Skill".into());
            for tool in ["project_search", "project_read"] {
                args.push(format!("mcp__{PROJECT_SERVER}__{tool}"));
            }
            for (server, tool) in allowed {
                args.push(format!("mcp__{server}__{tool}"));
            }
        }
    }
    if model != CLI_DEFAULT_MODEL && !model.is_empty() {
        args.extend(["--model".into(), model.to_owned()]);
    }
    args
}

/// Antigravity argv. The prompt is sent on stdin, never in argv.
pub fn agy_args(model: &str) -> Vec<String> {
    let mut args: Vec<String> = [
        "--mode",
        "plan",
        "--output-format",
        "stream-json",
        "--input-format",
        "stream-json",
        "--print-timeout",
        "120s",
    ]
    .map(String::from)
    .to_vec();
    if model != CLI_DEFAULT_MODEL && !model.is_empty() {
        args.extend(["--model".into(), model.to_owned()]);
    }
    args
}

/// Private HOME for agy, built from an allowlist: only the login files of `~/.gemini` are linked
/// and the settings are rewritten, so no MCP server, hook, skill, plugin or user config reaches
/// the call (agy starts every MCP server on each call, ~40 s). Tools are denied by the settings.
fn agy_home(dir: &Path) -> Result<std::path::PathBuf, ChatError> {
    let io = |e: std::io::Error| ChatError::Cli(format!("could not prepare agy: {e}"));
    let real = std::env::var_os("HOME")
        .map(std::path::PathBuf::from)
        .ok_or_else(|| ChatError::Cli("HOME is not set".into()))?;
    let home = dir.join("home");
    let cli = home.join(".gemini/antigravity-cli");
    std::fs::create_dir_all(&cli).map_err(io)?;
    for name in [
        "oauth_creds.json",
        "google_accounts.json",
        "installation_id",
        "user_id",
    ] {
        let from = real.join(".gemini").join(name);
        if from.exists() {
            std::os::unix::fs::symlink(from, home.join(".gemini").join(name)).map_err(io)?;
        }
    }
    std::fs::write(
        cli.join("settings.json"),
        r#"{"permissions":{"allow":[]},"allowNonWorkspaceAccess":false}"#,
    )
    .map_err(io)?;
    Ok(home)
}

/// Run a short listing command in its own session with a time limit; the group dies on timeout.
async fn list_output(
    program: &str,
    args: &[&str],
    agy: bool,
    limit: std::time::Duration,
) -> Result<Vec<u8>, String> {
    let shown = format!("{program} {}", args.join(" "));
    let dir = TempDir::new().map_err(|e| e.to_string())?;
    let mut command = Command::new(program);
    command
        .args(args)
        .current_dir(&dir.0)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    scrub_env(&mut command);
    if agy {
        command.env("HOME", agy_home(&dir.0).map_err(|e| e.to_string())?);
    }
    // SAFETY: setsid is async-signal-safe; pgid == pid, so killpg reaches grandchildren.
    unsafe {
        command.pre_exec(|| {
            libc::setsid();
            Ok(())
        });
    }
    let child = spawn(&mut command)
        .await
        .map_err(|e| format!("could not run `{shown}`: {e}"))?;
    let pid = child.id();
    match tokio::time::timeout(limit, child.wait_with_output()).await {
        Err(_) => {
            if let Some(pid) = pid {
                kill_group(pid);
            }
            Err(format!("`{shown}` timed out"))
        }
        Ok(Err(e)) => Err(format!("could not run `{shown}`: {e}")),
        Ok(Ok(output)) => {
            if let Some(pid) = pid {
                kill_group(pid);
            }
            Ok(output.stdout)
        }
    }
}

/// Spawn, retrying ETXTBSY: a script just written can stay "busy" while another thread forks.
pub(crate) async fn spawn(command: &mut Command) -> std::io::Result<tokio::process::Child> {
    // Tests write their scripts just before they run them; a full test run needs far longer.
    let tries = if cfg!(test) { 100 } else { 5 };
    for _ in 0..tries {
        match command.spawn() {
            Err(e) if e.raw_os_error() == Some(libc::ETXTBSY) => {
                tokio::time::sleep(std::time::Duration::from_millis(20)).await;
            }
            other => return other,
        }
    }
    command.spawn()
}

/// Provider credentials the CLIs must never inherit: they would bypass the subscription login.
pub(super) fn scrub_env(command: &mut Command) {
    for key in [
        "ANTHROPIC_API_KEY",
        "OPENAI_API_KEY",
        "OPENAI_API_KEY_FILE",
        "GEMINI_API_KEY",
        "GEMINI_API_KEY_FILE",
        "GOOGLE_API_KEY",
        "OLLAMA_API_KEY",
        "OPENROUTER_API_KEY",
        "MISTRAL_API_KEY",
        "GROQ_API_KEY",
        "DEEPSEEK_API_KEY",
        "TOGETHER_API_KEY",
    ] {
        command.env_remove(key);
    }
}

/// The last `agy models` list, so synchronous checks can validate a stored model.
static AGY_KNOWN: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());

pub fn agy_known() -> Vec<String> {
    AGY_KNOWN.lock().expect("agy models").clone()
}

/// Models agy offers: the first column of `agy models`.
pub async fn agy_models() -> Result<Vec<String>, String> {
    let stdout = list_output("agy", &["models"], true, LIST_LIMIT).await?;
    let models: Vec<String> = String::from_utf8_lossy(&stdout)
        .lines()
        .filter_map(|l| l.split_once('\t').map(|(id, _)| id.trim().to_owned()))
        .filter(|id| !id.is_empty() && !id.starts_with('-'))
        .collect();
    if models.is_empty() {
        return Err("`agy models` listed nothing; sign in with `agy`".into());
    }
    *AGY_KNOWN.lock().expect("agy models") = models.clone();
    Ok(models)
}

/// Models codex offers: the listed entries of `codex debug models`, `default` first.
pub async fn codex_models() -> Result<Vec<String>, String> {
    parse_codex_models(&list_output("codex", &["debug", "models"], false, LIST_LIMIT).await?)
}

fn parse_codex_models(json: &[u8]) -> Result<Vec<String>, String> {
    let value: Value = serde_json::from_slice(json).map_err(|e| e.to_string())?;
    let mut models = vec![CLI_DEFAULT_MODEL.to_owned()];
    for row in value["models"].as_array().into_iter().flatten() {
        if let Some(slug) = row["slug"].as_str().filter(|s| {
            row["visibility"] == "list" && !s.starts_with('-') && !models.iter().any(|m| m == s)
        }) {
            models.push(slug.to_owned());
        }
    }
    if models.len() == 1 {
        return Err("`codex debug models` listed no models".into());
    }
    Ok(models)
}

/// Codex argv; the prompt arrives on stdin (`-`).
pub fn codex_args(model: &str, dir: &Path, images: &[std::path::PathBuf]) -> Vec<String> {
    let mut args: Vec<String> = [
        "exec",
        "--json",
        "-c",
        "forced_login_method=chatgpt",
        "-s",
        "read-only",
        "--ephemeral",
        "--skip-git-repo-check",
        "-C",
    ]
    .map(String::from)
    .to_vec();
    args.push(dir.display().to_string());
    if model != CLI_DEFAULT_MODEL && !model.is_empty() {
        args.extend(["-m".into(), model.to_owned()]);
    }
    for image in images {
        args.extend(["-i".into(), image.display().to_string()]);
    }
    args.push("-".into());
    args
}

fn claude_message(text: &str, images: &[String]) -> String {
    let mut content = vec![json!({"type":"text","text":text})];
    content.extend(images.iter().map(|image| {
        json!({
            "type":"image","source":{"type":"base64","media_type":"image/png","data":image}
        })
    }));
    format!(
        "{}\n",
        json!({"type":"user","message":{"role":"user","content":content}})
    )
}

fn agy_message(text: &str) -> String {
    format!("{}\n", json!({"event":"user","message":{"content":text}}))
}

pub(super) fn kill_group(pid: u32) {
    // SAFETY: killpg only signals the process group (= session) we created with setsid.
    unsafe { libc::killpg(pid as i32, libc::SIGKILL) };
}

/// Kills the child's process group when dropped, so a cancelled future leaves nothing running.
struct GroupGuard(Option<u32>);

impl GroupGuard {
    fn kill(&mut self) {
        if let Some(pid) = self.0.take() {
            kill_group(pid);
        }
    }
}

impl Drop for GroupGuard {
    fn drop(&mut self) {
        self.kill();
    }
}

/// Private (0700) temp dir removed when dropped, also when the future is dropped.
pub(super) struct TempDir(pub(super) std::path::PathBuf);

impl TempDir {
    pub(super) fn new() -> Result<Self, ChatError> {
        use std::os::unix::fs::DirBuilderExt;
        let path =
            std::env::temp_dir().join(format!("nixarchy-meetingai-cli-{}", uuid::Uuid::new_v4()));
        std::fs::DirBuilder::new()
            .mode(0o700)
            .create(&path)
            .map_err(|e| ChatError::Cli(e.to_string()))?;
        Ok(Self(path))
    }

    /// Write a 0600 file into the dir.
    fn write(&self, name: &str, bytes: &[u8]) -> Result<std::path::PathBuf, ChatError> {
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        let path = self.0.join(name);
        std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path)
            .and_then(|mut f| f.write_all(bytes))
            .map_err(|e| ChatError::Cli(e.to_string()))?;
        Ok(path)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A model id is passed to the CLI as a value; one that looks like a flag is refused.
fn check_model(model: &str) -> Result<(), ChatError> {
    if model.starts_with('-') {
        return Err(ChatError::Protocol(format!("invalid model id `{model}`")));
    }
    Ok(())
}

/// Whether `program` is an executable file on `PATH`.
pub fn on_path(program: &str) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::env::var_os("PATH").is_some_and(|paths| {
        std::env::split_paths(&paths).any(|dir| {
            std::fs::metadata(dir.join(program))
                .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
        })
    })
}

/// Stream one turn through the subscription CLI named by `config.id`. A research turn
/// (#180) is cut off after `RESEARCH_TIMEOUT`; dropping it ends the CLI's process group.
pub async fn stream<F: Future<Output = ()>>(
    config: &ProviderConfig,
    history: &[Message],
    context: &TurnContext,
    cancel: Arc<watch::Receiver<bool>>,
    on_text: impl FnMut(String) -> F,
) -> Result<String, ChatError> {
    // Only the Claude Code CLI gets research tools; the others keep their own limits.
    if context.research.is_none()
        || matches!(config.id.as_str(), "codex-sub" | "agy-sub" | "opencode")
    {
        return stream_turn(config, history, context, cancel, on_text).await;
    }
    tokio::time::timeout(
        RESEARCH_TIMEOUT,
        stream_turn(config, history, context, cancel, on_text),
    )
    .await
    .map_err(|_| {
        ChatError::Cli(format!(
            "The provider did not answer in time (research tools stop after {} seconds)",
            RESEARCH_TIMEOUT.as_secs()
        ))
    })?
}

/// The prompt text about the research tools (#180), empty for a provider that does not get them.
pub fn research_text(provider: &str, research: bool) -> &'static str {
    if research && provider == "claude-sub" {
        "\n\nYou have read-only research tools. Look things up in the user's project folder with project_search and project_read first; use other tools only when the folder does not answer. Name the tool or file behind each fact you got from a tool."
    } else {
        ""
    }
}

async fn stream_turn<F: Future<Output = ()>>(
    config: &ProviderConfig,
    history: &[Message],
    context: &TurnContext,
    cancel: Arc<watch::Receiver<bool>>,
    on_text: impl FnMut(String) -> F,
) -> Result<String, ChatError> {
    if config.id == "opencode" {
        return super::opencode::stream(config, history, context, cancel, on_text).await;
    }
    let kind = match config.id.as_str() {
        "codex-sub" => Kind::Codex,
        "agy-sub" => Kind::Agy,
        _ => Kind::Claude,
    };
    let (last, earlier) = history
        .split_last()
        .ok_or_else(|| ChatError::Protocol("there is nothing to send".into()))?;
    check_model(&config.model)?;
    let system = context.system.clone().unwrap_or_default();
    // Earlier turns ride in the stdin user message, not in argv.
    let mut text = String::new();
    if !earlier.is_empty() {
        text.push_str("Conversation so far (quoted):\n");
        text.push_str(&quoted_transcript(earlier));
        text.push_str("\n\n");
    }
    text.push_str(&last.content);
    let dir = TempDir::new()?;
    let (program, args, payload) = match kind {
        Kind::Claude => {
            let system = system + research_text(&config.id, context.research.is_some());
            let file = dir.write("system.md", system.as_bytes())?;
            let mcp = match &context.research {
                Some(_) => {
                    let exe = std::env::current_exe()
                        .map_err(|e| ChatError::Cli(format!("research tools: {e}")))?;
                    let config = serde_json::json!({"mcpServers": {PROJECT_SERVER: {
                        "type": "stdio", "command": exe, "args": ["mcp"]}}});
                    Some(dir.write("mcp.json", config.to_string().as_bytes())?)
                }
                None => None,
            };
            (
                "claude",
                claude_args(
                    &config.model,
                    &file,
                    context.research.as_deref().zip(mcp.as_deref()),
                ),
                claude_message(&text, &context.images),
            )
        }
        Kind::Codex => {
            let mut files = Vec::new();
            for (i, image) in context.images.iter().enumerate() {
                let bytes = STANDARD
                    .decode(image)
                    .map_err(|_| ChatError::Protocol("attachment is not valid base64".into()))?;
                files.push(dir.write(&format!("image-{i}.png"), &bytes)?);
            }
            let prompt = format!("{system}\n\n{text}");
            ("codex", codex_args(&config.model, &dir.0, &files), prompt)
        }
        Kind::Agy => {
            let prompt = format!("{system}\n\n{text}");
            // Keep a bounded prompt; a Cli error lets the chain try the next provider.
            if prompt.len() > 100_000 {
                return Err(ChatError::Cli(
                    "the conversation is too long for the Antigravity CLI".into(),
                ));
            }
            agy_home(&dir.0)?;
            ("agy", agy_args(&config.model), agy_message(&prompt))
        }
    };
    let limit = silence_limit(kind);
    run(program, kind, args, payload, &dir.0, limit, cancel, on_text).await
}

/// How long a command may send nothing before its turn ends.
fn silence_limit(kind: Kind) -> Duration {
    match kind {
        Kind::Claude => Duration::from_secs(120),
        // `agy` stops itself after 120 s, and its own message should come first.
        Kind::Codex | Kind::Agy => Duration::from_secs(300),
    }
}

/// Spawn `program`, feed `payload`, and turn stdout into deltas.
#[allow(clippy::too_many_arguments)]
pub(super) async fn run<F: Future<Output = ()>>(
    program: &str,
    kind: Kind,
    args: Vec<String>,
    payload: String,
    dir: &Path,
    limit: Duration,
    cancel: Arc<watch::Receiver<bool>>,
    mut on_text: impl FnMut(String) -> F,
) -> Result<String, ChatError> {
    if *cancel.borrow() {
        return Ok(String::new());
    }
    let mut cancellation = (*cancel).clone();
    let mut command = Command::new(program);
    command.args(args).current_dir(dir);
    scrub_env(&mut command);
    if kind == Kind::Agy {
        command.env("HOME", dir.join("home"));
    }
    // SAFETY: setsid is async-signal-safe and runs between fork and exec; it drops the
    // controlling terminal, so a wrapper (mise) that opens /dev/tty cannot stall. pgid == pid.
    unsafe {
        command.pre_exec(|| {
            libc::setsid();
            Ok(())
        });
    }
    command
        .kill_on_drop(true)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = spawn(&mut command)
        .await
        .map_err(|error| match error.kind() {
            std::io::ErrorKind::NotFound => ChatError::Cli(format!(
                "`{program}` was not found in PATH; install it and sign in with your subscription"
            )),
            _ => ChatError::Cli(format!("could not start `{program}`: {error}")),
        })?;
    let mut group = GroupGuard(child.id());
    let mut stdin = child.stdin.take().expect("stdin piped");
    // Written off-task so a full pipe cannot block cancellation; dropping closes stdin.
    tokio::spawn(async move {
        let _ = stdin.write_all(payload.as_bytes()).await;
    });
    let mut stderr = child.stderr.take().expect("stderr piped");
    // agy prints this when it drops `--mode plan`; it could then use tools, so the turn fails.
    let plan_dropped = Arc::new(tokio::sync::Notify::new());
    let flag = plan_dropped.clone();
    let mut stderr_task = tokio::spawn(async move {
        let mut tail = Vec::new();
        let mut keep_tail = |chunk: &[u8]| {
            tail.extend_from_slice(chunk);
            let excess = tail.len().saturating_sub(STDERR_TAIL);
            tail.drain(..excess);
        };
        {
            let mut lines = BufReader::new((&mut stderr).take(1 << 20));
            let mut line = Vec::new();
            while let Ok(n) = lines.read_until(b'\n', &mut line).await {
                if n == 0 {
                    break;
                }
                let text = String::from_utf8_lossy(&line);
                if kind == Kind::Agy
                    && (text.contains("is unavailable") || text.contains("has no effect"))
                {
                    flag.notify_one();
                }
                keep_tail(&line);
                line.clear();
            }
        }
        let mut chunk = [0; 8192];
        while let Ok(n) = stderr.read(&mut chunk).await {
            if n == 0 {
                break;
            }
            keep_tail(&chunk[..n]);
        }
        String::from_utf8_lossy(&tail).trim().to_owned()
    });
    let mut lines = BufReader::new(child.stdout.take().expect("stdout piped")).lines();
    let mut answer = String::new();
    let mut done = false;
    let outcome: Result<(), ChatError> = loop {
        let line = tokio::select! {
            line = tokio::time::timeout(limit, lines.next_line()) => line,
            _ = wait_for_cancellation(&mut cancellation) => break Ok(()),
            () = plan_dropped.notified() => break Err(ChatError::Cli(
                "agy did not apply plan mode (tools would be allowed); refusing the turn".into(),
            )),
        };
        let Ok(line) = line else {
            break Err(ChatError::Cli(format!(
                "`{program}` sent nothing for {} s",
                limit.as_secs()
            )));
        };
        let line = match line {
            Ok(Some(line)) => line,
            Ok(None) => break Ok(()),
            Err(error) => break Err(ChatError::Protocol(error.to_string())),
        };
        match parse_line(kind, &line) {
            Some(CliEvent::Delta(text)) => {
                if text.len() > MAX_ANSWER_BYTES.saturating_sub(answer.len()) {
                    break Err(ChatError::Protocol("answer exceeded the size limit".into()));
                }
                answer.push_str(&text);
                tokio::select! {
                    _ = on_text(text) => {},
                    _ = wait_for_cancellation(&mut cancellation) => break Ok(()),
                }
            }
            Some(CliEvent::Done(full)) => {
                if answer.is_empty()
                    && let Some(full) = full.filter(|t| !t.is_empty())
                {
                    answer = full.clone();
                    on_text(full).await;
                }
                done = true;
                break Ok(());
            }
            Some(CliEvent::Failed(message)) => break Err(ChatError::Cli(message)),
            None => {}
        }
    };
    // Done, cancelled, failed or EOF: never leave the group running.
    group.kill();
    let status = child.wait().await;
    // A helper that left the group can hold stderr open; do not wait for it.
    let tail = match tokio::time::timeout(Duration::from_secs(1), &mut stderr_task).await {
        Ok(tail) => tail.unwrap_or_default(),
        Err(_) => {
            stderr_task.abort();
            String::new()
        }
    };
    outcome?;
    if *cancel.borrow() || (done && !answer.trim().is_empty()) {
        return Ok(answer);
    }
    let status = status.map(|s| s.to_string()).unwrap_or_default();
    Err(ChatError::Cli(format!(
        "`{program}` ended ({status}) without an answer: {tail}"
    )))
}

#[cfg(test)]
mod tests {
    use super::*;

    const LONG: Duration = Duration::from_secs(60);

    fn fixture(name: &str) -> String {
        std::fs::read_to_string(format!(
            "{}/tests/fixtures/{name}",
            env!("CARGO_MANIFEST_DIR")
        ))
        .unwrap()
    }

    fn events(kind: Kind, name: &str) -> Vec<CliEvent> {
        fixture(name)
            .lines()
            .filter_map(|l| parse_line(kind, l))
            .collect()
    }

    #[test]
    fn claude_fixture_yields_delta_then_result() {
        assert_eq!(
            events(Kind::Claude, "claude-stream.ndjson"),
            [
                CliEvent::Delta("hi there".into()),
                CliEvent::Done(Some("hi there".into()))
            ]
        );
    }

    #[test]
    fn agy_fixture_yields_incremental_deltas_then_result() {
        let events = events(Kind::Agy, "agy-stream.ndjson");
        let deltas: String = events
            .iter()
            .filter_map(|e| match e {
                CliEvent::Delta(t) => Some(t.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(events.len(), 5);
        assert!(deltas.starts_with("Kubernetes is an open-source"));
        // The result carries the same text the deltas add up to.
        assert_eq!(events.last(), Some(&CliEvent::Done(Some(deltas))));
    }

    #[test]
    fn codex_catalog_lists_visible_models_after_default() {
        let json = br#"{"models":[{"slug":"a","visibility":"list"},{"slug":"hidden","visibility":"hide"},{"slug":"b","visibility":"list"},{"slug":"a","visibility":"list"}]}"#;
        assert_eq!(parse_codex_models(json).unwrap(), ["default", "a", "b"]);
        assert!(parse_codex_models(br#"{"models":[]}"#).is_err());
        assert!(parse_codex_models(b"nope").is_err());
    }

    #[test]
    fn agy_failure_status_is_an_error() {
        let line = r#"{"event":"result","result":{"status":"ERROR","error":"not signed in"}}"#;
        assert_eq!(
            parse_line(Kind::Agy, line),
            Some(CliEvent::Failed("not signed in".into()))
        );
        assert_eq!(
            parse_line(
                Kind::Agy,
                r#"{"event":"result","result":{"status":"TIMEOUT"}}"#
            ),
            Some(CliEvent::Failed("agy did not finish the turn".into()))
        );
    }

    #[test]
    fn agy_home_links_only_the_login_allowlist() {
        let real = std::env::temp_dir().join(format!("agy-real-{}", uuid::Uuid::new_v4()));
        let g = real.join(".gemini");
        std::fs::create_dir_all(g.join("config")).unwrap();
        std::fs::create_dir_all(g.join("antigravity-cli")).unwrap();
        for f in [
            "oauth_creds.json",
            "installation_id",
            "settings.json",
            "GEMINI.md",
            "config/config.json",
            "config/mcp_config.json",
            "antigravity-cli/settings.json",
            "antigravity-cli/hooks.json",
        ] {
            std::fs::write(g.join(f), "real").unwrap();
        }
        let dir = real.join("run");
        std::fs::create_dir_all(&dir).unwrap();
        // SAFETY: only this test touches HOME, and it restores it before returning.
        let old = std::env::var_os("HOME");
        unsafe { std::env::set_var("HOME", &real) };
        let home = agy_home(&dir).unwrap();
        unsafe { std::env::set_var("HOME", old.unwrap_or_default()) };
        let names = |d: std::path::PathBuf| {
            let mut n: Vec<String> = std::fs::read_dir(d)
                .unwrap()
                .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
                .collect();
            n.sort();
            n
        };
        assert_eq!(names(home.clone()), [".gemini"]);
        // user_id and google_accounts.json do not exist, so they are not linked.
        assert_eq!(
            names(home.join(".gemini")),
            ["antigravity-cli", "installation_id", "oauth_creds.json"]
        );
        assert_eq!(
            names(home.join(".gemini/antigravity-cli")),
            ["settings.json"]
        );
        let settings: Value = serde_json::from_str(
            &std::fs::read_to_string(home.join(".gemini/antigravity-cli/settings.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(settings["permissions"]["allow"], json!([]));
        assert_eq!(settings["allowNonWorkspaceAccess"], json!(false));
        // Nothing under the overlay may resolve into the real antigravity-cli or config dirs.
        fn walk(d: &Path, out: &mut Vec<std::path::PathBuf>) {
            for e in std::fs::read_dir(d).unwrap().flatten() {
                let p = e.path();
                out.push(std::fs::canonicalize(&p).unwrap());
                if p.is_dir() && !p.is_symlink() {
                    walk(&p, out);
                }
            }
        }
        let mut all = Vec::new();
        walk(&home, &mut all);
        let real_g = std::fs::canonicalize(&g).unwrap();
        assert!(!all.iter().any(|p| {
            p.starts_with(real_g.join("antigravity-cli")) || p.starts_with(real_g.join("config"))
        }));
        let _ = std::fs::remove_dir_all(&real);
    }

    #[tokio::test]
    async fn agy_stderr_saying_plan_mode_is_dropped_fails_the_turn() {
        let dir = std::env::temp_dir();
        let (_tx, rx) = watch::channel(false);
        let error = run(
            "sh",
            Kind::Agy,
            vec![
                "-c".into(),
                "echo 'plan mode is unavailable' >&2; sleep 5".into(),
            ],
            String::new(),
            &dir,
            LONG,
            Arc::new(rx),
            |_| std::future::ready(()),
        )
        .await
        .unwrap_err();
        assert!(matches!(error, ChatError::Cli(_)), "{error}");
        assert!(error.to_string().contains("plan mode"), "{error}");
    }

    #[tokio::test]
    async fn a_listing_that_hangs_is_killed_with_its_group() {
        let pid_file = std::env::temp_dir().join(format!("list-pid-{}", uuid::Uuid::new_v4()));
        let script = format!("sleep 60 & echo $! > {}; wait", pid_file.display());
        let started = std::time::Instant::now();
        let error = list_output(
            "sh",
            &["-c", &script],
            false,
            std::time::Duration::from_millis(500),
        )
        .await
        .unwrap_err();
        assert!(error.contains("timed out"), "{error}");
        assert!(started.elapsed() < std::time::Duration::from_secs(5));
        let pid: i32 = std::fs::read_to_string(&pid_file)
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        // SAFETY: signal 0 only probes for existence.
        assert_eq!(unsafe { libc::kill(pid, 0) }, -1, "grandchild survived");
        let _ = std::fs::remove_file(&pid_file);
    }

    #[test]
    fn provider_keys_are_removed_from_child_environments() {
        let mut command = Command::new("true");
        scrub_env(&mut command);
        let removed: Vec<_> = command
            .as_std()
            .get_envs()
            .filter(|(_, v)| v.is_none())
            .map(|(k, _)| k.to_string_lossy().into_owned())
            .collect();
        for key in ["OLLAMA_API_KEY", "OPENROUTER_API_KEY", "ANTHROPIC_API_KEY"] {
            assert!(removed.iter().any(|k| k == key), "{key}");
        }
    }

    #[test]
    fn codex_fixture_yields_one_delta_then_done() {
        assert_eq!(
            events(Kind::Codex, "codex-exec.ndjson"),
            [CliEvent::Delta("hi there".into()), CliEvent::Done(None)]
        );
    }

    #[test]
    fn errors_and_noise_are_classified() {
        assert_eq!(
            parse_line(
                Kind::Claude,
                r#"{"type":"result","is_error":true,"result":"not logged in"}"#
            ),
            Some(CliEvent::Failed("not logged in".into()))
        );
        assert_eq!(
            parse_line(
                Kind::Codex,
                r#"{"type":"turn.failed","error":{"message":"nope"}}"#
            ),
            Some(CliEvent::Failed("nope".into()))
        );
        assert_eq!(parse_line(Kind::Codex, "not json"), None);
    }

    #[test]
    fn only_claude_code_gets_the_research_text() {
        let text = research_text("claude-sub", true);
        assert!(text.starts_with("\n\nYou have read-only research tools."));
        assert_eq!(research_text("claude-sub", false), "");
        for other in ["codex-sub", "custom-1"] {
            assert_eq!(research_text(other, true), "", "{other}");
        }
    }

    #[test]
    fn argv_follows_the_plan_and_never_passes_dangerous_flags() {
        let claude = claude_args("haiku", Path::new("/t/system.md"), None);
        assert!(claude.contains(&"/t/system.md".to_owned()));
        assert!(!claude.contains(&"--system-prompt".to_owned()));
        assert!(claude.windows(2).any(|w| w == ["--tools", ""]));
        assert!(claude.contains(&"--strict-mcp-config".to_owned()));
        assert!(
            !claude
                .iter()
                .any(|a| a == "--allowedTools" || a == "--mcp-config")
        );
        assert!(claude.windows(2).any(|w| w == ["--model", "haiku"]));
        // Research (#180): Skill and the listed MCP tools only, never a built-in file tool.
        let allowed = [("llm-index".to_owned(), "search".to_owned())];
        let research = claude_args(
            "haiku",
            Path::new("/t/system.md"),
            Some((&allowed, Path::new("/t/mcp.json"))),
        );
        assert!(research.windows(2).any(|w| w == ["--tools", "Skill"]));
        assert!(
            research
                .windows(2)
                .any(|w| w == ["--mcp-config", "/t/mcp.json"])
        );
        assert!(!research.contains(&"--strict-mcp-config".to_owned()));
        let at = research.iter().position(|a| a == "--allowedTools").unwrap();
        assert_eq!(
            research[at + 1..at + 5],
            [
                "Skill",
                "mcp__nixarchy_project__project_search",
                "mcp__nixarchy_project__project_read",
                "mcp__llm-index__search"
            ]
        );
        for tool in [
            "Read",
            "Grep",
            "Glob",
            "Bash",
            "Edit",
            "Write",
            "WebFetch",
            "--add-dir",
        ] {
            assert!(
                !research
                    .iter()
                    .any(|a| a == tool || a.starts_with(&format!("{tool}("))),
                "{tool}"
            );
        }
        let codex = codex_args("default", Path::new("/t"), &["/t/a.png".into()]);
        assert!(codex.windows(2).any(|w| w == ["-s", "read-only"]));
        assert!(!codex.contains(&"-m".to_owned()));
        assert_eq!(codex.last().unwrap(), "-");
        assert!(
            ![&claude, &codex]
                .iter()
                .any(|a| a.iter().any(|s| s.contains("dangerously")))
        );
    }

    #[tokio::test]
    async fn cancel_kills_the_whole_group() {
        let dir = std::env::temp_dir().join(format!("cli-cancel-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let script = dir.join("fake.sh");
        // The sleep is a grandchild: only a group kill ends it.
        std::fs::write(&script, "#!/bin/sh\nsleep 60 &\necho $! > pid\nwait\n").unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        let (tx, rx) = watch::channel(false);
        let pid_file = dir.join("pid");
        let read_pid = || {
            std::fs::read_to_string(&pid_file)
                .ok()
                .and_then(|s| s.trim().parse::<i32>().ok())
        };
        // Cancel only once the grandchild exists; a fixed delay raced the script under load.
        let cancel = async {
            for _ in 0..1000 {
                if let Some(pid) = read_pid() {
                    tx.send(true).unwrap();
                    return (pid, std::time::Instant::now());
                }
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
            panic!("the script never wrote the grandchild pid");
        };
        let run = run(
            script.to_str().unwrap(),
            Kind::Claude,
            vec![],
            String::new(),
            &dir,
            LONG,
            Arc::new(rx),
            |_| std::future::ready(()),
        );
        let ((pid, cancelled), answer) = tokio::join!(cancel, run);
        assert_eq!(answer.unwrap(), "");
        assert!(cancelled.elapsed() < std::time::Duration::from_secs(5));
        // SAFETY: signal 0 only probes for existence. A killed orphan lingers until init reaps it.
        let alive = || unsafe { libc::kill(pid, 0) } == 0;
        for _ in 0..200 {
            if !alive() {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        assert!(!alive(), "grandchild survived");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn child_touching_the_terminal_cannot_stall() {
        let dir = std::env::temp_dir().join(format!("cli-tty-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let script = dir.join("fake.sh");
        std::fs::write(
            &script,
            "#!/bin/sh\nstty -a </dev/tty >/dev/null 2>&1\necho '{\"type\":\"result\",\"result\":\"ok\"}'\n",
        )
        .unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        let (_tx, rx) = watch::channel(false);
        let answer = tokio::time::timeout(
            std::time::Duration::from_secs(5),
            run(
                script.to_str().unwrap(),
                Kind::Claude,
                vec![],
                String::new(),
                &dir,
                LONG,
                Arc::new(rx),
                |_| std::future::ready(()),
            ),
        )
        .await
        .expect("child stalled on the terminal")
        .unwrap();
        assert_eq!(answer, "ok");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn exit_without_answer_reports_stderr() {
        let dir = std::env::temp_dir();
        let (_tx, rx) = watch::channel(false);
        let error = run(
            "sh",
            Kind::Codex,
            vec!["-c".into(), "echo boom >&2; exit 3".into()],
            String::new(),
            &dir,
            LONG,
            Arc::new(rx),
            |_| std::future::ready(()),
        )
        .await
        .unwrap_err();
        assert!(error.to_string().contains("boom"), "{error}");
    }

    #[test]
    fn temp_dir_is_private_and_removed_on_drop() {
        use std::os::unix::fs::PermissionsExt;
        let dir = TempDir::new().unwrap();
        let path = dir.0.clone();
        assert_eq!(path.metadata().unwrap().permissions().mode() & 0o777, 0o700);
        let file = dir.write("system.md", b"secret").unwrap();
        assert_eq!(file.metadata().unwrap().permissions().mode() & 0o777, 0o600);
        drop(dir);
        assert!(!path.exists());
    }

    #[test]
    fn on_path_finds_real_binaries_only() {
        assert!(on_path("sh"));
        assert!(!on_path("definitely-not-a-real-binary-xyz"));
    }

    #[test]
    fn flag_like_model_ids_are_rejected() {
        assert!(check_model("-x").is_err());
        assert!(check_model("haiku").is_ok());
    }

    #[tokio::test]
    async fn dropping_the_future_kills_the_group() {
        let dir = TempDir::new().unwrap();
        let script = dir
            .write(
                "fake.sh",
                b"#!/bin/sh\nsleep 60 &\necho $! > pid\necho $$ > self\nwait\n",
            )
            .unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        let (_tx, rx) = watch::channel(false);
        let run = run(
            script.to_str().unwrap(),
            Kind::Claude,
            vec![],
            String::new(),
            &dir.0,
            LONG,
            Arc::new(rx),
            |_| std::future::ready(()),
        );
        let read_pid = |name: &str| {
            std::fs::read_to_string(dir.0.join(name))
                .ok()
                .and_then(|s| s.trim().parse::<i32>().ok())
        };
        let both_started = async {
            for _ in 0..1000 {
                if let (Some(child), Some(script)) = (read_pid("pid"), read_pid("self")) {
                    return [("pid", child), ("self", script)];
                }
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
            panic!("the script never wrote its pids");
        };
        // The select drops the run once both processes exist.
        let pids = tokio::select! {
            ended = run => panic!("the run ended by itself: {ended:?}"),
            pids = both_started => pids,
        };
        // SAFETY: signal 0 only probes for existence. A killed orphan lingers until init reaps it.
        let alive = |pid: i32| unsafe { libc::kill(pid, 0) } == 0;
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        while pids.iter().any(|(_, pid)| alive(*pid)) && std::time::Instant::now() < deadline {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        for (name, pid) in pids {
            assert!(!alive(pid), "{name} survived");
        }
    }

    #[test]
    fn agy_argv_never_carries_the_prompt() {
        let prompt = "profile secret: the candidate CV text";
        let args = agy_args("gemini-x");
        assert!(args.iter().all(|a| !a.contains(prompt)), "{args:?}");
        assert!(!args.contains(&"-p".to_owned()));
        assert!(
            args.windows(2)
                .any(|w| w == ["--input-format", "stream-json"])
        );
        assert!(args.windows(2).any(|w| w == ["--mode", "plan"]));
        assert!(args.iter().all(|a| !a.contains("dangerously")));
        let message = agy_message(prompt);
        assert!(message.ends_with('\n') && message.trim_end().lines().count() == 1);
        let value: Value = serde_json::from_str(message.trim_end()).unwrap();
        assert_eq!(value["event"], "user");
        assert_eq!(value["message"]["content"], prompt);
    }

    #[tokio::test]
    async fn stderr_past_one_mib_keeps_draining_and_keeps_its_tail() {
        let dir = std::env::temp_dir();
        let (_tx, rx) = watch::channel(false);
        let error = tokio::time::timeout(
            std::time::Duration::from_secs(20),
            run(
                "sh",
                Kind::Codex,
                vec![
                    "-c".into(),
                    "yes noise | head -c 3000000 >&2; echo tailmark >&2; exit 3".into(),
                ],
                String::new(),
                &dir,
                LONG,
                Arc::new(rx),
                |_| std::future::ready(()),
            ),
        )
        .await
        .expect("child blocked on a full stderr pipe")
        .unwrap_err();
        let message = error.to_string();
        assert!(message.contains("tailmark"), "{message}");
        assert!(message.len() < STDERR_TAIL + 200, "{}", message.len());
    }

    async fn run_sh(script: &str, limit: Duration) -> Result<String, ChatError> {
        let (_tx, rx) = watch::channel(false);
        // The outer limit keeps a missing silence limit from hanging the test.
        tokio::time::timeout(
            Duration::from_secs(20),
            run(
                "sh",
                Kind::Claude,
                vec!["-c".into(), script.into()],
                String::new(),
                &std::env::temp_dir(),
                limit,
                Arc::new(rx),
                |_| std::future::ready(()),
            ),
        )
        .await
        .expect("the turn did not end")
    }

    #[tokio::test]
    async fn a_silent_command_ends_and_the_next_provider_may_answer() {
        let started = std::time::Instant::now();
        let outcome = run_sh("sleep 8", Duration::from_millis(300)).await;
        assert!(started.elapsed() < Duration::from_secs(4), "{outcome:?}");
        let error = outcome.unwrap_err();
        assert!(error.to_string().contains("sent nothing"), "{error}");
        assert!(crate::ai::chat::engine::moves_on(&error), "{error}");
    }

    #[tokio::test]
    async fn an_escaped_helper_does_not_delay_the_end() {
        // `set -m` puts the helper in its own group, so the kill misses it.
        let script = "set -m; sleep 8 >/dev/null & echo '{\"type\":\"result\",\"result\":\"ok\"}'";
        let started = std::time::Instant::now();
        assert_eq!(run_sh(script, LONG).await.unwrap(), "ok");
        assert!(
            started.elapsed() < Duration::from_secs(4),
            "{:?}",
            started.elapsed()
        );
    }

    #[tokio::test]
    async fn every_line_restarts_the_silence_limit() {
        let script = "i=0; while [ $i -lt 15 ]; do echo noise; sleep 0.2; i=$((i+1)); done; \
                      echo '{\"type\":\"result\",\"result\":\"ok\"}'";
        assert_eq!(run_sh(script, Duration::from_secs(2)).await.unwrap(), "ok");
    }

    #[test]
    fn silence_limits_per_command() {
        for (kind, seconds) in [(Kind::Claude, 120), (Kind::Codex, 300), (Kind::Agy, 300)] {
            assert_eq!(silence_limit(kind), Duration::from_secs(seconds));
        }
    }
}
