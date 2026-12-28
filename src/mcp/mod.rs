//! `nixarchy-meetingai mcp`: an MCP server over stdio, a thin client of the
//! daemon socket. Each call opens its own connection, so a restarted daemon is
//! picked up without any state to repair.

use std::time::Duration;

use rmcp::{
    ErrorData as McpError, RoleServer, ServerHandler, ServiceExt,
    handler::server::{router::tool::ToolRouter, wrapper::Parameters},
    model::{
        CallToolResult, ContentBlock, Implementation, ListResourceTemplatesResult,
        ListResourcesResult, PaginatedRequestParams, ReadResourceRequestParams,
        ReadResourceResponse, ReadResourceResult, Resource, ResourceContents, ResourceTemplate,
        ServerCapabilities, ServerConfig,
    },
    schemars::JsonSchema,
    service::RequestContext,
    tool, tool_handler, tool_router,
};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    net::{
        UnixStream,
        unix::{OwnedReadHalf, OwnedWriteHalf},
    },
    time::{Instant, timeout, timeout_at},
};

const DOWN: &str = "The nixarchy-meetingai daemon is not running; start nixarchy-meetingai.service";
const MAX_QUESTION: usize = 8_000;
const MAX_LIMIT: usize = 500;
const ASK_TIMEOUT: Duration = Duration::from_secs(120);
/// Settings an agent may change. `api_key` and `mcp_allow_record` are deliberately absent.
pub const MCP_SETTINGS: [&str; 7] = [
    "meeting_mode",
    "response_pace",
    "chat_provider",
    "chat_model",
    "live_provider",
    "live_model",
    "text_scale",
];

/// Run the MCP server on stdin/stdout until the client disconnects.
pub fn run() -> Result<(), String> {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .map_err(|e| e.to_string())?;
    runtime.block_on(async {
        let service = Server::new()
            .serve(rmcp::transport::stdio())
            .await
            .map_err(|e| e.to_string())?;
        service
            .waiting()
            .await
            .map(|_| ())
            .map_err(|e| e.to_string())
    })
}

// ----- daemon socket client ------------------------------------------------

struct Conn {
    reader: BufReader<OwnedReadHalf>,
    writer: OwnedWriteHalf,
}

impl Conn {
    async fn open() -> Result<Self, String> {
        let path = crate::cli::socket_path().ok_or(DOWN)?;
        let (reader, writer) = UnixStream::connect(path)
            .await
            .map_err(|_| DOWN.to_owned())?
            .into_split();
        Ok(Self {
            reader: BufReader::new(reader),
            writer,
        })
    }

    /// Request id is always 1: a connection carries one request.
    async fn send(&mut self, cmd: &str, args: Value) -> Result<(), String> {
        let line = format!(
            "{}\n",
            json!({"id": 1, "cmd": cmd, "args": args, "origin": "mcp"})
        );
        self.writer
            .write_all(line.as_bytes())
            .await
            .map_err(|_| DOWN.to_owned())
    }

    async fn next(&mut self) -> Result<Value, String> {
        let mut text = String::new();
        match self.reader.read_line(&mut text).await {
            Ok(n) if n > 0 => serde_json::from_str(&text).map_err(|e| e.to_string()),
            _ => Err("The daemon closed the connection.".into()),
        }
    }
}

fn is_reply(v: &Value) -> bool {
    v["id"] == 1 && v.get("ok").is_some()
}

fn reply_result(v: &Value) -> Result<Value, String> {
    if v["ok"] == true {
        Ok(v["data"].clone())
    } else {
        Err(v["error"]
            .as_str()
            .unwrap_or("The daemon refused.")
            .to_owned())
    }
}

/// One command, one reply (events on the connection are ignored).
async fn request(cmd: &str, args: Value) -> Result<Value, String> {
    let mut conn = Conn::open().await?;
    conn.send(cmd, args).await?;
    timeout(Duration::from_secs(30), async {
        loop {
            let v = conn.next().await?;
            if is_reply(&v) {
                return reply_result(&v);
            }
        }
    })
    .await
    .map_err(|_| "The daemon did not answer in time.".to_owned())?
}

fn matching_suggestion(event: &Value, turn: Option<u64>, finished: bool) -> bool {
    finished && event["turn"].as_u64() == turn
}

/// Send `chat.send` and follow its turn until `answer.done` or `answer.error`.
async fn ask_daemon(question: String) -> Result<Value, String> {
    let want_suggestions = request("settings.get", json!({})).await?["smart_follow_ups"] != false;
    let mut conn = Conn::open().await?;
    conn.send("chat.send", json!({"text": question})).await?;
    let mut turn: Option<u64> = None;
    let mut early: Vec<Value> = Vec::new();
    let (mut answer, mut provider, mut model) = (String::new(), String::new(), String::new());
    let mut suggestions: Vec<String> = Vec::new();
    let mut finished = false;
    let mut partial = false;
    let mut deadline = Instant::now() + ASK_TIMEOUT;
    loop {
        let v = match timeout_at(deadline, conn.next()).await {
            Ok(v) => v?,
            Err(_) => {
                partial = !finished;
                break;
            }
        };
        let mut events = Vec::new();
        if is_reply(&v) {
            turn = Some(
                reply_result(&v)?["turn"]
                    .as_u64()
                    .ok_or("no turn in the reply")?,
            );
            events.append(&mut early);
        } else if turn.is_none() && v.get("turn").is_some() {
            early.push(v);
            continue;
        } else {
            events.push(v);
        }
        for e in events {
            match e["event"].as_str() {
                Some("answer.delta") if e["turn"].as_u64() == turn => {
                    answer.push_str(e["text"].as_str().unwrap_or_default());
                }
                Some("answer.done") if e["turn"].as_u64() == turn => {
                    provider = e["provider"].as_str().unwrap_or_default().to_owned();
                    model = e["model"].as_str().unwrap_or_default().to_owned();
                    finished = true;
                    // shortcut: follow-ups arrive on their own clock; wait 8 s, or 0.5 s once they start.
                    deadline = Instant::now() + Duration::from_secs(8);
                }
                Some("answer.error") if e["turn"].as_u64() == turn => {
                    return Err(e["message"]
                        .as_str()
                        .unwrap_or("The answer failed.")
                        .to_owned());
                }
                Some("suggestion") if matching_suggestion(&e, turn, finished) => {
                    if suggestions.is_empty() {
                        deadline = deadline.min(Instant::now() + Duration::from_millis(500));
                    }
                    suggestions.extend(e["text"].as_str().map(str::to_owned));
                }
                _ => {}
            }
        }
        if finished && (!want_suggestions || suggestions.len() >= 3) {
            break;
        }
    }
    Ok(
        json!({"answer": answer, "provider": provider, "model": model,
              "suggestions": suggestions, "partial": partial}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn line_text_shows_the_rowid_agents_poll_with() {
        // A transcript page: `line` is the rowid agents pass back as after_line.
        let page = json!({"line": 42, "id": "uuid-a", "who": "them", "t0": 1.0, "text": "hi"});
        assert!(line_text(&page).starts_with("[42] "));
        // A bookmark: `line` is the UUID. A search hit: only `id`.
        let mark = json!({"line": "uuid-b", "who": "me", "t0": 2.0, "text": "x"});
        assert!(line_text(&mark).starts_with("[uuid-b] "));
        let hit = json!({"line": null, "id": "uuid-c", "who": "me", "t0": 3.0, "text": "y"});
        assert!(line_text(&hit).starts_with("[uuid-c] "));
    }

    #[test]
    fn item_text_shows_the_id_and_the_filed_link() {
        let filed = json!({"id": "i1", "status": "open", "kind": "action", "text": "Ship",
                           "filed": "https://example.test/1"});
        assert_eq!(
            item_text(&filed),
            "[open] action (id i1): Ship — filed: https://example.test/1"
        );
        let plain =
            json!({"id": "i2", "status": "done", "kind": "decision", "text": "Go", "filed": null});
        assert_eq!(item_text(&plain), "[done] decision (id i2): Go");
        assert_eq!(given(json!({"a": 1, "b": null})), json!({"a": 1}));
    }

    #[test]
    fn suggestions_from_another_turn_are_ignored() {
        assert!(!matching_suggestion(&json!({"turn": 1}), Some(2), true));
        assert!(!matching_suggestion(&json!({}), Some(2), true));
        assert!(matching_suggestion(&json!({"turn": 2}), Some(2), true));
        assert!(!matching_suggestion(&json!({"turn": 2}), Some(2), false));
    }
}

// ----- formatting ------------------------------------------------------------

fn ok(text: impl Into<String>, data: Value) -> CallToolResult {
    let mut result = CallToolResult::success(vec![ContentBlock::text(text.into())]);
    result.structured_content = Some(data);
    result
}

fn fail(text: impl Into<String>) -> CallToolResult {
    CallToolResult::error(vec![ContentBlock::text(text.into())])
}

fn done(result: Result<(String, Value), String>) -> CallToolResult {
    match result {
        Ok((text, data)) => ok(text, data),
        Err(error) => fail(error),
    }
}

fn line_text(l: &Value) -> String {
    let who = l["who"].as_str().unwrap_or("?");
    let name = l["speaker"].as_str().filter(|s| !s.is_empty());
    let who = name.map_or_else(|| who.to_owned(), |n| format!("{who} ({n})"));
    format!(
        "[{}] {} {:.0}s: {}",
        // Transcript pages carry a rowid in `line` (agents poll with it as after_line);
        // bookmarks carry a UUID there, and search hits only an `id`.
        match &l["line"] {
            Value::Number(n) => n.to_string(),
            Value::String(s) => s.clone(),
            _ => l["id"].as_str().unwrap_or_default().to_owned(),
        },
        who,
        l["t0"].as_f64().unwrap_or(0.0),
        l["text"].as_str().unwrap_or_default()
    )
}

fn lines_text(lines: &[Value]) -> String {
    if lines.is_empty() {
        return "No transcript lines.".into();
    }
    lines.iter().map(line_text).collect::<Vec<_>>().join("\n")
}

/// Page through `transcript.get`, keeping the last `tail` lines when given.
async fn all_lines(
    meeting: Option<&str>,
    tail: Option<usize>,
) -> Result<(Value, Vec<Value>), String> {
    let (mut after, mut lines, mut id) = (0i64, Vec::<Value>::new(), Value::Null);
    // shortcut: 400 pages (200k lines) at most, then the rest is dropped.
    for _ in 0..400 {
        let mut args = json!({"after_line": after, "limit": MAX_LIMIT});
        if let Some(m) = meeting {
            args["meeting"] = m.into();
        }
        let page = request("transcript.get", args).await?;
        id = page["meeting"].clone();
        let rows = page["lines"].as_array().cloned().unwrap_or_default();
        let Some(last) = rows.last().and_then(|r| r["line"].as_i64()) else {
            break;
        };
        let full = rows.len() == MAX_LIMIT;
        after = last;
        lines.extend(rows);
        if let Some(n) = tail
            && lines.len() > n
        {
            lines.drain(..lines.len() - n);
        }
        if !full {
            break;
        }
    }
    Ok((id, lines))
}

// ----- tools -------------------------------------------------------------------

#[derive(Deserialize, JsonSchema)]
#[schemars(crate = "rmcp::schemars")]
struct TranscriptArgs {
    /// Meeting id from meetings_list; omit for the current session.
    meeting: Option<String>,
    /// Only lines after this line number (the `line` of the last one you saw).
    after_line: Option<i64>,
    /// Window around this transcript line id.
    around: Option<String>,
    /// Maximum lines to return (default 200, at most 500).
    limit: Option<usize>,
}

#[derive(Deserialize, JsonSchema)]
#[schemars(crate = "rmcp::schemars")]
struct ProjectSearchArgs {
    /// Words to look for in the selected profile's project folder (names, errors, topics).
    query: String,
    /// Maximum excerpts to return (default 10, at most 10).
    limit: Option<usize>,
}

#[derive(Deserialize, JsonSchema)]
#[schemars(crate = "rmcp::schemars")]
struct ProjectReadArgs {
    /// A file's path inside the project folder, exactly as project_search lists it.
    path: String,
    /// First line to return (default 1); pass next_line from the last result to go on.
    from_line: Option<usize>,
    /// Pieces at from_line to leave out; pass next_skip from the last result.
    skip: Option<usize>,
}

#[derive(Deserialize, JsonSchema)]
#[schemars(crate = "rmcp::schemars")]
struct TranscriptSearchArgs {
    /// Text to find in transcript lines (at least 2 characters).
    query: String,
    /// Restrict results to this meeting id.
    meeting: Option<String>,
    /// Maximum matches to return (default 20, at most 50).
    limit: Option<usize>,
}

#[derive(Deserialize, JsonSchema)]
#[schemars(crate = "rmcp::schemars")]
struct AskArgs {
    /// The question to ask the meeting copilot (at most 8000 characters).
    question: String,
}

#[derive(Deserialize, JsonSchema)]
#[schemars(crate = "rmcp::schemars")]
struct ListArgs {
    /// Only meetings whose title contains this text.
    query: Option<String>,
    /// Maximum meetings to return (default 20, at most 100).
    limit: Option<usize>,
}

#[derive(Deserialize, JsonSchema)]
#[schemars(crate = "rmcp::schemars")]
struct MeetingArgs {
    /// Meeting id from meetings_list.
    meeting: String,
}

#[derive(Deserialize, JsonSchema)]
#[schemars(crate = "rmcp::schemars")]
struct ItemsArgs {
    /// Meeting id from meetings_list. Give this or `series`.
    meeting: Option<String>,
    /// Series id from series_list.
    series: Option<String>,
    /// Only items with this status (open, done or dropped).
    status: Option<String>,
}

#[derive(Deserialize, JsonSchema)]
#[schemars(crate = "rmcp::schemars")]
#[serde(deny_unknown_fields)]
struct ItemUpdateArgs {
    /// Item id, as meeting_items shows it.
    id: String,
    /// open or done.
    status: Option<String>,
    /// 1 to 500 characters.
    text: Option<String>,
    /// Up to 120 characters; empty clears it.
    owner: Option<String>,
    /// Up to 120 characters; empty clears it.
    due: Option<String>,
    /// Where you filed the item: an https:// or obsidian:// link; empty clears it.
    filed: Option<String>,
}

#[derive(Deserialize, JsonSchema)]
#[schemars(crate = "rmcp::schemars")]
#[serde(deny_unknown_fields)]
struct ItemCreateArgs {
    /// Meeting id from meetings_list.
    meeting: String,
    /// action, decision or question.
    kind: String,
    /// 1 to 500 characters.
    text: String,
    /// Up to 120 characters.
    owner: Option<String>,
    /// Up to 120 characters.
    due: Option<String>,
}

#[derive(Deserialize, JsonSchema)]
#[schemars(crate = "rmcp::schemars")]
#[serde(deny_unknown_fields)]
struct RenameArgs {
    /// Meeting id from meetings_list.
    meeting: String,
    /// Speaker key: a number from the transcript (0, 1, ...) or "them".
    key: String,
    /// The speaker's name, up to 60 characters; empty removes it.
    name: String,
}

/// Arguments without the fields left out, so the daemon sees only what the agent gave.
fn given(args: Value) -> Value {
    let mut args = args;
    if let Some(map) = args.as_object_mut() {
        map.retain(|_, v| !v.is_null());
    }
    args
}

/// One item as meeting_items shows it: the id agents update it by, and its filed link (#133).
fn item_text(i: &Value) -> String {
    let mut text = format!(
        "[{}] {} (id {}): {}",
        i["status"].as_str().unwrap_or_default(),
        i["kind"].as_str().unwrap_or_default(),
        i["id"].as_str().unwrap_or_default(),
        i["text"].as_str().unwrap_or_default()
    );
    if let Some(link) = i["filed"].as_str() {
        text += &format!(" — filed: {link}");
    }
    text
}

#[derive(Deserialize, JsonSchema)]
#[schemars(crate = "rmcp::schemars")]
struct SettingArgs {
    /// One of meeting_mode, response_pace, chat_provider, chat_model, live_provider, live_model, text_scale.
    key: String,
    /// The new value (text_scale is a number from 80 to 160).
    value: Value,
}

#[derive(Clone)]
pub struct Server {
    tool_router: ToolRouter<Self>,
}

impl Server {
    pub fn new() -> Self {
        Self {
            tool_router: Self::tool_router(),
        }
    }
}

impl Default for Server {
    fn default() -> Self {
        Self::new()
    }
}

#[tool_router]
impl Server {
    #[tool(
        description = "Say whether a meeting is being recorded and what the copilot is doing now.",
        annotations(read_only_hint = true)
    )]
    async fn meeting_status(&self) -> CallToolResult {
        done(
            async {
                let state = request("state.get", json!({})).await?;
                // Refused during a local-only interview: then tell only whether it records.
                let (state, now) = match request("now.get", json!({})).await {
                    Ok(now) => (state, now),
                    Err(_) => (
                        json!({"recording": state["recording"]}),
                        json!({"status": "unavailable"}),
                    ),
                };
                let text = format!(
                    "Recording: {}. Copilot status: {}.",
                    state["recording"],
                    now["status"].as_str().unwrap_or("idle")
                );
                Ok((text, json!({"state": state, "now": now})))
            }
            .await,
        )
    }

    #[tool(
        description = "Read transcript lines of the current or a saved meeting; poll with after_line for live updates.",
        annotations(read_only_hint = true)
    )]
    async fn transcript_get(&self, Parameters(a): Parameters<TranscriptArgs>) -> CallToolResult {
        if a.limit.is_some_and(|l| l > MAX_LIMIT) {
            return fail(format!("limit must be at most {MAX_LIMIT}."));
        }
        let mut args = json!({});
        if let Some(m) = a.meeting {
            args["meeting"] = m.into();
        }
        if let Some(n) = a.after_line {
            args["after_line"] = n.into();
        }
        if let Some(id) = a.around {
            args["around"] = id.into();
        }
        if let Some(n) = a.limit {
            args["limit"] = n.into();
        }
        done(request("transcript.get", args).await.map(|mut data| {
            // For the overlay: lines that wait to be saved, all of them on each call (#242).
            if let Some(reply) = data.as_object_mut() {
                reply.remove("unsaved");
            }
            let lines = data["lines"].as_array().cloned().unwrap_or_default();
            (lines_text(&lines), data)
        }))
    }

    #[tool(
        description = "Search transcript lines across saved meetings, or within one meeting.",
        annotations(read_only_hint = true)
    )]
    async fn transcript_search(
        &self,
        Parameters(a): Parameters<TranscriptSearchArgs>,
    ) -> CallToolResult {
        let mut args = json!({"query": a.query});
        if let Some(m) = a.meeting {
            args["meeting"] = m.into();
        }
        if let Some(n) = a.limit {
            args["limit"] = n.into();
        }
        done(request("transcript.search", args).await.map(|data| {
            let lines = data.as_array().cloned().unwrap_or_default();
            (lines_text(&lines), data)
        }))
    }

    #[tool(
        description = "Search the selected profile's project folder (docs, code, runbooks) and return the best matching excerpts with their file paths and lines. Secrets and ignored files are never indexed.",
        annotations(read_only_hint = true)
    )]
    async fn project_search(&self, Parameters(a): Parameters<ProjectSearchArgs>) -> CallToolResult {
        let mut args = json!({"query": a.query});
        if let Some(n) = a.limit {
            args["limit"] = n.into();
        }
        done(request("project.search", args).await.map(|data| {
            let text = data
                .as_array()
                .into_iter()
                .flatten()
                .map(|c| {
                    format!(
                        "[{}:{}-{}]\n{}",
                        c["path"].as_str().unwrap_or_default(),
                        c["lines"][0],
                        c["lines"][1],
                        c["text"].as_str().unwrap_or_default()
                    )
                })
                .collect::<Vec<_>>()
                .join("\n\n");
            (
                if text.is_empty() {
                    "No matches in the project folder.".into()
                } else {
                    text
                },
                data,
            )
        }))
    }

    #[tool(
        description = "Read one file of the selected profile's project folder by the path project_search gave, up to 20000 characters from from_line; next_line and next_skip say where to continue: pass both, as from_line and skip. from_line in the result is the line the text really starts at.",
        annotations(read_only_hint = true)
    )]
    async fn project_read(&self, Parameters(a): Parameters<ProjectReadArgs>) -> CallToolResult {
        let mut args = json!({"path": a.path});
        if let Some(n) = a.from_line {
            args["from_line"] = n.into();
        }
        if let Some(n) = a.skip {
            args["skip"] = n.into();
        }
        done(request("project.read", args).await.map(|data| {
            let text = data["text"].as_str().unwrap_or_default().to_owned();
            (text, data)
        }))
    }

    #[tool(
        description = "Get the copilot's latest question, answer and suggested follow-ups.",
        annotations(read_only_hint = true)
    )]
    async fn current_answer(&self) -> CallToolResult {
        done(request("now.get", json!({})).await.map(|now| {
            let answer = now["answer"].as_str().unwrap_or_default();
            let text = if answer.is_empty() {
                "No answer yet."
            } else {
                answer
            };
            (text.to_owned(), now)
        }))
    }

    #[tool(
        description = "Ask the meeting copilot a question and wait for its answer (up to 2 minutes).",
        annotations(read_only_hint = false)
    )]
    async fn ask(&self, Parameters(a): Parameters<AskArgs>) -> CallToolResult {
        let question = a.question.trim().to_owned();
        if question.is_empty() || question.chars().count() > MAX_QUESTION {
            return fail(format!("question must be 1 to {MAX_QUESTION} characters."));
        }
        done(ask_daemon(question).await.map(|data| {
            let mut text = data["answer"].as_str().unwrap_or_default().to_owned();
            if data["partial"] == true {
                text.push_str("\n[Partial: the answer was still streaming.]");
            }
            (text, data)
        }))
    }

    #[tool(
        description = "List saved meetings, newest first, optionally filtered by title.",
        annotations(read_only_hint = true)
    )]
    async fn meetings_list(&self, Parameters(a): Parameters<ListArgs>) -> CallToolResult {
        let query = a.query.unwrap_or_default().trim().to_owned();
        let limit = a.limit.unwrap_or(20).clamp(1, 100);
        let args = json!({"query": query, "limit": limit});
        done(request("session.list", args).await.map(|all| {
            // An older daemon that still runs ignores the fields.
            let query = crate::db::lower(&query);
            let meetings: Vec<Value> = all
                .as_array()
                .into_iter()
                .flatten()
                .filter(|m| m["kind"] == "meeting")
                .filter(|m| {
                    crate::db::lower(m["title"].as_str().unwrap_or_default()).contains(&query)
                })
                .take(limit)
                .cloned()
                .collect();
            let text = meetings
                .iter()
                .map(|m| {
                    format!(
                        "{}  {}",
                        m["id"].as_str().unwrap_or_default(),
                        m["title"].as_str().unwrap_or_default()
                    )
                })
                .collect::<Vec<_>>()
                .join("\n");
            (text, json!({"meetings": meetings}))
        }))
    }

    #[tool(
        description = "Get the notes (recap, or rolling notes so far) of a meeting.",
        annotations(read_only_hint = true)
    )]
    async fn meeting_notes(&self, Parameters(a): Parameters<MeetingArgs>) -> CallToolResult {
        done(
            request("notes.get", json!({"meeting": a.meeting}))
                .await
                .map(|d| (d["text"].as_str().unwrap_or_default().to_owned(), d)),
        )
    }

    #[tool(
        description = "List the actions, decisions and questions of a meeting or a series of team meetings.",
        annotations(read_only_hint = true)
    )]
    async fn meeting_items(&self, Parameters(a): Parameters<ItemsArgs>) -> CallToolResult {
        done(
            request(
                "items.list",
                json!({"meeting": a.meeting, "series": a.series, "status": a.status}),
            )
            .await
            .map(|items| {
                let text = items
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(item_text)
                    .collect::<Vec<_>>()
                    .join("\n");
                (text, json!({"items": items}))
            }),
        )
    }

    #[tool(
        description = "List bookmarked transcript lines of a meeting in time order.",
        annotations(read_only_hint = true)
    )]
    async fn meeting_bookmarks(&self, Parameters(a): Parameters<MeetingArgs>) -> CallToolResult {
        done(
            request("bookmarks.list", json!({"meeting": a.meeting}))
                .await
                .map(|data| {
                    let lines = data.as_array().cloned().unwrap_or_default();
                    (lines_text(&lines), data)
                }),
        )
    }

    #[tool(
        description = "List the series of team meetings.",
        annotations(read_only_hint = true)
    )]
    async fn series_list(&self) -> CallToolResult {
        done(request("series.list", json!({})).await.map(|series| {
            let text = series
                .as_array()
                .into_iter()
                .flatten()
                .map(|s| {
                    format!(
                        "{}  {}",
                        s["id"].as_str().unwrap_or_default(),
                        s["name"].as_str().unwrap_or_default()
                    )
                })
                .collect::<Vec<_>>()
                .join("\n");
            (text, json!({"series": series}))
        }))
    }

    #[tool(
        description = "Regenerate the notes of a meeting in the background.",
        annotations(read_only_hint = false)
    )]
    async fn notes_regenerate(&self, Parameters(a): Parameters<MeetingArgs>) -> CallToolResult {
        done(
            request("notes.regenerate", json!({"meeting": a.meeting}))
                .await
                .map(|d| ("Regenerating the notes.".into(), d)),
        )
    }

    #[tool(
        description = "Start a fresh, empty session (not while recording).",
        annotations(read_only_hint = false)
    )]
    async fn session_new(&self) -> CallToolResult {
        done(
            request("session.new", json!({}))
                .await
                .map(|d| ("Started a new session.".into(), d)),
        )
    }

    #[tool(
        description = "Reopen a saved meeting as the current session (not while recording).",
        annotations(read_only_hint = false)
    )]
    async fn session_restore(&self, Parameters(a): Parameters<MeetingArgs>) -> CallToolResult {
        done(
            request("session.restore", json!({"id": a.meeting}))
                .await
                .map(|d| ("Restored the session.".into(), d)),
        )
    }

    #[tool(
        description = "Start recording a meeting; refused unless the user enabled agent recording.",
        annotations(read_only_hint = false)
    )]
    async fn record_start(&self) -> CallToolResult {
        done(
            request("record.start", json!({}))
                .await
                .map(|d| ("Recording started.".into(), d)),
        )
    }

    #[tool(
        description = "Stop the current recording and finish its notes.",
        annotations(read_only_hint = false)
    )]
    async fn record_stop(&self) -> CallToolResult {
        done(
            request("record.stop", json!({}))
                .await
                .map(|d| ("Recording stopped.".into(), d)),
        )
    }

    #[tool(
        description = "Update an action, decision or question: status, text, owner, due date, or the link where you filed it. Needs the user's switch (state.get agent_writes).",
        annotations(read_only_hint = false, destructive_hint = false)
    )]
    async fn items_update(&self, Parameters(a): Parameters<ItemUpdateArgs>) -> CallToolResult {
        let args = given(json!({"id": a.id, "status": a.status, "text": a.text,
                                "owner": a.owner, "due": a.due, "filed": a.filed}));
        done(
            request("items.update", args)
                .await
                .map(|d| (item_text(&d), d)),
        )
    }

    #[tool(
        description = "Add an action, decision or question to a meeting. Needs the user's switch (state.get agent_writes).",
        annotations(read_only_hint = false, destructive_hint = false)
    )]
    async fn items_create(&self, Parameters(a): Parameters<ItemCreateArgs>) -> CallToolResult {
        let args = given(json!({"meeting": a.meeting, "kind": a.kind, "text": a.text,
                                "owner": a.owner, "due": a.due}));
        done(
            request("items.create", args)
                .await
                .map(|d| (item_text(&d), d)),
        )
    }

    #[tool(
        description = "Name a speaker in a meeting's transcript. Needs the user's switch (state.get agent_writes).",
        annotations(read_only_hint = false, destructive_hint = false)
    )]
    async fn speakers_rename(&self, Parameters(a): Parameters<RenameArgs>) -> CallToolResult {
        done(
            request(
                "speakers.rename",
                json!({"meeting": a.meeting, "key": a.key, "name": a.name}),
            )
            .await
            .map(|d| ("Renamed the speaker.".into(), d)),
        )
    }

    #[tool(
        description = "Change one safe setting: meeting_mode, response_pace, chat_provider, chat_model, live_provider, live_model or text_scale. Only the user can switch meeting_mode away from interviewer.",
        annotations(read_only_hint = false)
    )]
    async fn settings_set(&self, Parameters(a): Parameters<SettingArgs>) -> CallToolResult {
        if !MCP_SETTINGS.contains(&a.key.as_str()) {
            return fail(format!(
                "Agents may not change '{}'. Allowed: {}.",
                a.key,
                MCP_SETTINGS.join(", ")
            ));
        }
        done(
            request("settings.set", json!({"key": a.key, "value": a.value}))
                .await
                .map(|d| (format!("Set {}.", a.key), d)),
        )
    }
}

// ----- resources -----------------------------------------------------------------

fn internal(message: String) -> McpError {
    McpError::internal_error(message, None)
}

fn markdown(lines: &[Value]) -> String {
    lines
        .iter()
        .map(|l| format!("- {}", line_text(l)))
        .collect::<Vec<_>>()
        .join("\n")
}

#[tool_handler(router = self.tool_router)]
impl ServerHandler for Server {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(
            ServerCapabilities::builder()
                .enable_tools()
                .enable_resources()
                .build(),
        )
        .with_server_info(Implementation::new(
            "nixarchy-meetingai",
            env!("CARGO_PKG_VERSION"),
        ))
        .with_instructions(
            "Live meeting copilot. Use meeting_status first; poll transcript_get with after_line during a meeting, or use transcript_search to find saved lines. project_search and project_read look things up in the selected profile's project folder.",
        )
    }

    async fn list_resources(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> Result<ListResourcesResult, McpError> {
        let mut resources = Vec::new();
        // A refused probe (local-only interview) just leaves "current" out.
        let current = request("transcript.get", json!({"limit": 1}))
            .await
            .unwrap_or(json!({"meeting": null}));
        if !current["meeting"].is_null() {
            resources.push(
                Resource::new("meeting://current/transcript", "Current meeting transcript")
                    .with_mime_type("text/markdown"),
            );
        }
        let all = request("session.list", json!({})).await.map_err(internal)?;
        for m in all
            .as_array()
            .into_iter()
            .flatten()
            .filter(|m| m["kind"] == "meeting")
            .take(20)
        {
            let (id, title) = (
                m["id"].as_str().unwrap_or_default(),
                m["title"].as_str().unwrap_or_default(),
            );
            resources.push(
                Resource::new(
                    format!("meeting://{id}/transcript"),
                    format!("{title} (transcript)"),
                )
                .with_mime_type("text/markdown"),
            );
            resources.push(
                Resource::new(format!("meeting://{id}/notes"), format!("{title} (notes)"))
                    .with_mime_type("text/markdown"),
            );
        }
        Ok(ListResourcesResult::with_all_items(resources))
    }

    async fn list_resource_templates(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> Result<ListResourceTemplatesResult, McpError> {
        let template = |uri: &str, name: &str| {
            ResourceTemplate::new(uri, name).with_mime_type("text/markdown")
        };
        Ok(ListResourceTemplatesResult::with_all_items(vec![
            template(
                "meeting://current/transcript",
                "Current meeting transcript (last 200 lines)",
            ),
            template("meeting://{id}/transcript", "Transcript of a saved meeting"),
            template("meeting://{id}/notes", "Notes of a saved meeting"),
        ]))
    }

    async fn read_resource(
        &self,
        params: ReadResourceRequestParams,
        _context: RequestContext<RoleServer>,
    ) -> Result<ReadResourceResponse, McpError> {
        let uri = params.uri;
        let parts = uri
            .strip_prefix("meeting://")
            .and_then(|r| r.split_once('/'));
        let text = match parts {
            Some(("current", "transcript")) => {
                markdown(&all_lines(None, Some(200)).await.map_err(internal)?.1)
            }
            Some((id, "transcript")) if id != "current" => {
                markdown(&all_lines(Some(id), None).await.map_err(internal)?.1)
            }
            Some((id, "notes")) => {
                let d = request("notes.get", json!({"meeting": id}))
                    .await
                    .map_err(internal)?;
                d["text"].as_str().unwrap_or_default().to_owned()
            }
            _ => {
                return Err(McpError::resource_not_found(
                    format!("Unknown resource {uri}"),
                    None,
                ));
            }
        };
        Ok(ReadResourceResult::new(vec![
            ResourceContents::text(text, uri).with_mime_type("text/markdown"),
        ])
        .into())
    }
}
