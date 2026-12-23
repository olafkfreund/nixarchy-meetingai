//! Optional calendar lookup: the event happening now that has a Meet, Teams or Zoom link names the
//! session. Read-only through the user's own `gog` login; a missing or logged-out `gog` is a quiet no-op.
//! Event titles are never logged.

use serde_json::{Value, json};
use std::path::Path;
use std::time::Duration;

const LINKS: [&str; 4] = [
    "meet.google.com",
    "teams.microsoft.com",
    "teams.live.com",
    "zoom.us",
];
/// How far either side of now the lookup reaches.
const WINDOW_MS: i64 = 10 * 60_000;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Event {
    pub title: String,
    pub start: i64,
    pub end: i64,
    pub calendar_id: String,
    pub event_id: String,
    /// Names for the glossary; never logged and not written to `calendar.json`.
    pub attendees: Vec<String>,
    /// Addresses for a follow-up draft (#154); never logged and not written to `calendar.json`.
    pub attendee_emails: Vec<String>,
    /// `recurringEventId`: shared by every occurrence of a recurring invite; empty for one-offs.
    pub recurring_id: String,
    /// Another linked event with a different id overlaps this one, so its recurrence is not trusted.
    pub ambiguous: bool,
    /// You declined it (your own attendee entry says so); never a split boundary (#112).
    pub declined: bool,
}

impl Event {
    /// On now, or starting within the lookup window.
    pub fn current(&self, now: i64) -> bool {
        self.end > now && self.start <= now + WINDOW_MS
    }

    /// Two empty lists can mean a failed lookup, so they do not count as known.
    pub fn has_attendees(&self) -> bool {
        !self.attendees.is_empty() || !self.attendee_emails.is_empty()
    }
}

fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + d - 1;
    era * 146_097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719_468
}

/// RFC 3339 with an offset (or Z) to epoch milliseconds.
fn parse_time(s: &str) -> Option<i64> {
    let (date, rest) = s.split_once('T')?;
    let mut d = date.split('-').map(|p| p.parse::<i64>().ok());
    let (y, mo, da) = (d.next()??, d.next()??, d.next()??);
    let split = rest.find(['Z', '+', '-']).unwrap_or(rest.len());
    let (clock, zone) = rest.split_at(split);
    let mut t = clock.split(':');
    let h = t.next()?.parse::<i64>().ok()?;
    let mi = t.next()?.parse::<i64>().ok()?;
    let sec = t.next().map_or(Some(0.0), |p| p.parse::<f64>().ok())?;
    let offset = match zone.as_bytes().first() {
        Some(b'+') | Some(b'-') => {
            let (hh, mm) = zone[1..].split_once(':')?;
            let v = hh.parse::<i64>().ok()? * 60 + mm.parse::<i64>().ok()?;
            if zone.starts_with('-') { -v } else { v }
        }
        _ => 0,
    };
    let secs = days_from_civil(y, mo, da) * 86_400 + h * 3600 + mi * 60 - offset * 60;
    Some(secs * 1000 + (sec * 1000.0) as i64)
}

/// Epoch milliseconds as RFC 3339 UTC, for `gog --from/--to`.
fn format_time(ms: i64) -> String {
    let secs = ms.div_euclid(1000);
    let z = secs.div_euclid(86_400) + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    let s = secs.rem_euclid(86_400);
    format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z",
        s / 3600,
        s % 3600 / 60,
        s % 60
    )
}

fn moment(v: &Value) -> Option<i64> {
    parse_time(v.as_str().or_else(|| v["dateTime"].as_str())?)
}

/// Whether an event carries a call link; only such events name a meeting.
fn linked(e: &Value) -> bool {
    let text = [
        &e["hangoutLink"],
        &e["location"],
        &e["description"],
        &e["conferenceData"],
    ]
    .map(|v| v.to_string())
    .join(" ");
    LINKS.iter().any(|l| text.contains(l))
}

/// The user's own attendee entry says they declined the event.
pub fn declined(e: &Value) -> bool {
    e["attendees"].as_array().is_some_and(|a| {
        a.iter()
            .any(|p| p["self"] == true && p["responseStatus"] == "declined")
    })
}

/// Start time and recurrence of each linked event. A declined one has no recurrence: it names no
/// series, but still makes one that starts with it ambiguous (#203).
/// `None` when the output is not an event list, so a bad answer is never taken for "no events".
pub fn starts(json: &str) -> Option<Vec<(i64, String)>> {
    let root: Value = serde_json::from_str(json).ok()?;
    if !(root.is_array() || root["events"].is_array() || root["items"].is_array()) {
        return None;
    }
    let list = events(&root)
        .iter()
        .filter(|e| linked(e))
        .filter_map(|e| {
            Some((
                moment(&e["start"])?,
                e["recurringEventId"]
                    .as_str()
                    .filter(|_| !declined(e))
                    .unwrap_or_default()
                    .to_owned(),
            ))
        })
        .collect();
    Some(list)
}

fn events(root: &Value) -> &[Value] {
    root.as_array()
        .or_else(|| root["events"].as_array())
        .or_else(|| root["items"].as_array())
        .map(Vec::as_slice)
        .unwrap_or_default()
}

pub fn infer(starts: &[(i64, String)], started_at_ms: i64) -> Option<String> {
    let mut matches = starts
        .iter()
        .filter(|(t, _)| t.abs_diff(started_at_ms) <= WINDOW_MS as u64);
    let (_, id) = matches.next()?;
    (!id.is_empty() && matches.next().is_none()).then(|| id.clone())
}

pub fn meeting_start(time: &str) -> Option<i64> {
    parse_time(&time.replace(' ', "T"))
}

/// The timed event with a conference link that is on now, else the next one starting within the
/// window. Back to back, the next one wins once the current one ends within 2 minutes.
/// All-day events never count.
/// Every linked event's span, whatever `pick` shows: a signal is any of them overlapping a recording.
pub fn spans(json: &str) -> Vec<(i64, i64)> {
    let Ok(root) = serde_json::from_str::<Value>(json) else {
        return Vec::new();
    };
    events(&root)
        .iter()
        .filter(|e| linked(e))
        .filter_map(|e| Some((moment(&e["start"])?, moment(&e["end"])?)))
        .collect()
}

/// One event of the list, when it has times and a title (not checked for a call link).
fn event_of(e: &Value) -> Option<Event> {
    let (start, end) = (moment(&e["start"])?, moment(&e["end"])?);
    let title = e["summary"].as_str()?.trim();
    (!title.is_empty()).then(|| Event {
        title: title.chars().take(120).collect(),
        start,
        end,
        calendar_id: ["calendarId", "CalendarID"]
            .iter()
            .find_map(|k| e[*k].as_str())
            .unwrap_or_default()
            .to_string(),
        event_id: e["id"].as_str().unwrap_or_default().to_string(),
        recurring_id: e["recurringEventId"]
            .as_str()
            .unwrap_or_default()
            .to_string(),
        declined: declined(e),
        ..Default::default()
    })
}

/// How long after the current event's end a next event still counts as back to back (#112).
pub const BOUNDARY_SLACK_MS: i64 = 15 * 60_000;

/// The next meeting a call running through `current` is split into (#112): the earliest linked,
/// titled, not declined event with another id that starts after `current` starts and by its end
/// plus [`BOUNDARY_SLACK_MS`]. `ambiguous` as in `next_linked`.
pub fn next_boundary(json: &str, current: &Event) -> Option<Event> {
    let root: Value = serde_json::from_str(json).ok()?;
    let linked_all: Vec<&Value> = events(&root).iter().filter(|e| linked(e)).collect();
    let mut next = linked_all
        .iter()
        .filter_map(|e| event_of(e))
        .filter(|e| {
            !e.declined
                && e.event_id != current.event_id
                && e.start > current.start
                && e.start <= current.end + BOUNDARY_SLACK_MS
        })
        .min_by_key(|e| e.start)?;
    next.ambiguous = linked_all.iter().any(|e| {
        let (Some(start), Some(end)) = (moment(&e["start"]), moment(&e["end"])) else {
            return false;
        };
        start < next.end
            && next.start < end
            && (e["id"].as_str().unwrap_or_default() != next.event_id || start != next.start)
            && e["id"].as_str().unwrap_or_default() != current.event_id
    });
    Some(next)
}

/// The brief candidate (#130): the earliest linked, titled event within the window that has not
/// started. Separate from `pick`, which can still hold a meeting that is ending. The outer `None`
/// means the output was not an event list, so a bad answer never cancels a pending brief.
pub fn next_linked(json: &str, now: i64) -> Option<Option<Event>> {
    let root: Value = serde_json::from_str(json).ok()?;
    if !(root.is_array() || root["events"].is_array() || root["items"].is_array()) {
        return None;
    }
    let linked_all: Vec<&Value> = events(&root).iter().filter(|e| linked(e)).collect();
    let Some(mut next) = linked_all
        .iter()
        .filter_map(|e| event_of(e))
        .filter(|e| !e.declined && e.start > now && e.current(now))
        .min_by_key(|e| e.start)
    else {
        return Some(None);
    };
    // Another linked event overlapping it: its recurrence is not trusted (as in `pick`).
    next.ambiguous = linked_all.iter().any(|e| {
        let (Some(start), Some(end)) = (moment(&e["start"]), moment(&e["end"])) else {
            return false;
        };
        start < next.end
            && next.start < end
            && (e["id"].as_str().unwrap_or_default() != next.event_id || start != next.start)
    });
    Some(Some(next))
}

pub fn pick(json: &str, now: i64) -> Option<Event> {
    let root: Value = serde_json::from_str(json).ok()?;
    // Every linked event on now, titled or not: any of them overlapping the pick makes it ambiguous.
    let linked_now: Vec<(i64, i64, &str)> = events(&root)
        .iter()
        .filter(|e| linked(e))
        .filter_map(|e| {
            let (start, end) = (moment(&e["start"])?, moment(&e["end"])?);
            (end > now && start <= now + WINDOW_MS)
                .then(|| (start, end, e["id"].as_str().unwrap_or_default()))
        })
        .collect();
    let all: Vec<Event> = events(&root)
        .iter()
        .filter(|e| linked(e))
        .filter_map(event_of)
        .filter(|e| !e.declined && e.current(now))
        .collect();
    let next = all.iter().filter(|e| e.start > now).min_by_key(|e| e.start);
    let cur = all
        .iter()
        .filter(|e| e.start <= now)
        .max_by_key(|e| e.start);
    let mut picked = match (cur, next) {
        (Some(c), Some(n)) if c.end - now <= 2 * 60_000 => Some(n),
        (Some(c), _) => Some(c),
        (None, n) => n,
    }
    .cloned()?;
    picked.ambiguous = linked_now.iter().any(|&(start, end, id)| {
        start < picked.end && picked.start < end && (id != picked.event_id || start != picked.start)
    });
    Some(picked)
}

/// `gog calendar events` stdout for now ± 10 minutes, or None when `gog` is missing, logged out or slow.
pub async fn fetch(program: &str, now: i64) -> Option<String> {
    fetch_events(program, now - WINDOW_MS, now + WINDOW_MS, true).await
}

pub async fn fetch_range(program: &str, from_ms: i64, to_ms: i64) -> Option<String> {
    fetch_events(program, from_ms, to_ms, true).await
}

async fn fetch_events(program: &str, from: i64, to: i64, all_pages: bool) -> Option<String> {
    let mut command = tokio::process::Command::new(program);
    command.args(["--readonly", "--no-input", "calendar", "events", "--all"]);
    if all_pages {
        command.arg("--all-pages");
    }
    let out = tokio::time::timeout(
        Duration::from_secs(if all_pages { 30 } else { 15 }),
        command
            .args([
                "--json",
                "--results-only",
                "--from",
                &format_time(from),
                "--to",
                &format_time(to),
            ])
            .stdin(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .kill_on_drop(true)
            .output(),
    )
    .await
    .ok()?
    .ok()?;
    out.status
        .success()
        .then(|| String::from_utf8(out.stdout).ok())?
}

/// Copy the held attendees when `next` is the same event; true when a raw fetch is still needed.
pub fn carry(held: Option<&Event>, next: &mut Event) -> bool {
    match held {
        Some(h)
            if !next.event_id.is_empty()
                && h.event_id == next.event_id
                && h.calendar_id == next.calendar_id
                && h.has_attendees() =>
        {
            next.attendees.clone_from(&h.attendees);
            next.attendee_emails.clone_from(&h.attendee_emails);
            false
        }
        _ => !next.event_id.is_empty() && !next.calendar_id.is_empty(),
    }
}

/// `gog calendar raw` stdout for one event, or None on any failure.
pub async fn fetch_raw(program: &str, calendar_id: &str, event_id: &str) -> Option<String> {
    let out = tokio::time::timeout(
        Duration::from_secs(15),
        tokio::process::Command::new(program)
            .args(["--readonly", "--no-input", "calendar", "raw"])
            .args([calendar_id, event_id])
            .stdin(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .kill_on_drop(true)
            .output(),
    )
    .await
    .ok()?
    .ok()?;
    out.status
        .success()
        .then(|| String::from_utf8(out.stdout).ok())?
}

fn title_case(part: &str) -> String {
    let mut c = part.chars();
    c.next().map_or_else(String::new, |f| {
        f.to_uppercase()
            .chain(c.flat_map(char::to_lowercase))
            .collect()
    })
}

/// Glossary names from a raw event: display names, else a letters-only email local part. Skips
/// the user and rooms; at most 30 names of 60 characters, with `<`, `>` and line breaks removed.
pub fn attendees(raw_json: &str) -> Vec<String> {
    let Ok(root) = serde_json::from_str::<Value>(raw_json) else {
        return Vec::new();
    };
    let mut names = Vec::new();
    for a in root["attendees"].as_array().into_iter().flatten() {
        if a["self"].as_bool() == Some(true) || a["resource"].as_bool() == Some(true) {
            continue;
        }
        let shown = a["displayName"].as_str().unwrap_or_default();
        let name = if shown.trim().is_empty() {
            let local = a["email"].as_str().and_then(|m| m.split('@').next());
            let parts: Vec<&str> = local.unwrap_or_default().split(['.', '_']).collect();
            if parts
                .iter()
                .all(|p| !p.is_empty() && p.chars().all(char::is_alphabetic))
            {
                parts
                    .iter()
                    .map(|p| title_case(p))
                    .collect::<Vec<_>>()
                    .join(" ")
            } else {
                continue;
            }
        } else {
            shown.to_string()
        };
        let name: String = name
            .chars()
            .filter(|c| !matches!(c, '<' | '>' | '\r' | '\n'))
            .take(60)
            .collect();
        let name = name.trim().to_string();
        if !name.is_empty() {
            names.push(name);
        }
        if names.len() == 30 {
            break;
        }
    }
    names
}

/// Recipient addresses from a raw event (#154): the same people as `attendees` (the user and
/// rooms skipped), lower-cased, de-duplicated, at most 30, and only plain `local@domain` forms.
pub fn attendee_emails(raw_json: &str) -> Vec<String> {
    let Ok(root) = serde_json::from_str::<Value>(raw_json) else {
        return Vec::new();
    };
    let mut emails: Vec<String> = Vec::new();
    for a in root["attendees"].as_array().into_iter().flatten() {
        if a["self"].as_bool() == Some(true) || a["resource"].as_bool() == Some(true) {
            continue;
        }
        let Some(email) = a["email"].as_str().map(|e| e.trim().to_lowercase()) else {
            continue;
        };
        let plain = email.matches('@').count() == 1
            && !email.starts_with('@')
            && !email.ends_with('@')
            && email.len() <= 254
            && !email.chars().any(|c| {
                c.is_whitespace() || c.is_control() || matches!(c, ',' | ';' | '<' | '>' | '"')
            });
        if plain && !emails.contains(&email) {
            emails.push(email);
        }
        if emails.len() == 30 {
            break;
        }
    }
    emails
}

/// `gog auth list --check` (#154): whether an account with Gmail access is signed in, and every
/// stored account's address (the owner's own, left out of draft recipients). None when `gog`
/// cannot be run or answers nonsense.
pub async fn gmail_accounts(program: &str) -> Option<(bool, Vec<String>)> {
    let output = tokio::time::timeout(
        Duration::from_secs(30),
        tokio::process::Command::new(program)
            .args([
                "--no-input",
                "auth",
                "list",
                "--json",
                "--check",
                "--timeout",
                "10s",
            ])
            .stdin(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .kill_on_drop(true)
            .output(),
    )
    .await
    .ok()?
    .ok()?;
    if !output.status.success() {
        return Some((false, Vec::new()));
    }
    let root: Value = serde_json::from_slice(&output.stdout).ok()?;
    let accounts = root["accounts"].as_array()?;
    let ready = accounts.iter().any(|a| {
        a["valid"].as_bool() == Some(true)
            && a["services"]
                .as_array()
                .is_some_and(|s| s.iter().any(|v| v.as_str() == Some("gmail")))
    });
    let emails = accounts
        .iter()
        .filter_map(|a| a["email"].as_str().map(|e| e.trim().to_lowercase()))
        .filter(|e| !e.is_empty())
        .collect();
    Some((ready, emails))
}

/// Create a Gmail draft through `gog` (#154). Sending is blocked twice: `--gmail-no-send`, and
/// only `gmail.drafts.create` is enabled. The body goes on stdin.
pub async fn create_draft(
    program: &str,
    subject: &str,
    to: &[String],
    body: &str,
) -> Result<(), String> {
    use tokio::io::AsyncWriteExt;
    let mut args: Vec<String> = [
        "--no-input",
        "--gmail-no-send",
        "--enable-commands-exact",
        "gmail.drafts.create",
        "gmail",
        "drafts",
        "create",
        "--json",
    ]
    .iter()
    .map(|s| (*s).to_owned())
    .collect();
    // `--flag=value`: a value starting with '-' (an invite address) is never read as an option.
    args.push(format!("--subject={subject}"));
    if !to.is_empty() {
        args.push(format!("--to={}", to.join(",")));
    }
    args.extend(["--body-file".into(), "-".into()]);
    let mut child = tokio::process::Command::new(program)
        .args(&args)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(|_| "gog is not installed".to_owned())?;
    let mut stdin = child.stdin.take().ok_or("gog is not installed")?;
    let body = body.to_owned();
    let write = async move {
        let _ = stdin.write_all(body.as_bytes()).await;
    };
    let run = async {
        write.await;
        child.wait_with_output().await
    };
    let output = tokio::time::timeout(Duration::from_secs(30), run)
        .await
        .map_err(|_| "Gmail draft not saved: gog did not answer in time".to_owned())?
        .map_err(|_| "gog is not installed".to_owned())?;
    if output.status.success() {
        return Ok(());
    }
    let first = String::from_utf8_lossy(&output.stderr)
        .lines()
        .find(|l| !l.trim().is_empty())
        .unwrap_or("gog failed")
        .chars()
        .take(200)
        .collect::<String>();
    Err(format!("Gmail draft not saved: {first}"))
}

/// `calendar.json` (0600) in the daemon's runtime directory, for meeting-mode to use as a confirmer.
pub fn write(dir: &Path, event: Option<&Event>, now: i64) {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let body = json!({
        "event": event.map(|e| json!({"title": e.title, "start": e.start, "end": e.end})),
        "updated": now,
    });
    let tmp = dir.join("calendar.json.tmp");
    let done = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(&tmp)
        .and_then(|mut f| f.write_all(body.to_string().as_bytes()))
        .and_then(|()| std::fs::rename(&tmp, dir.join("calendar.json")));
    if done.is_err() {
        tracing::warn!("could not write calendar.json");
    }
}

#[cfg(test)]
mod tests {

    #[test]
    fn attendee_emails_skip_the_user_rooms_duplicates_and_odd_addresses() {
        let mut list: Vec<serde_json::Value> = vec![
            json!({"email": "Me@Example.test", "self": true}),
            json!({"email": "room@example.test", "resource": true}),
            json!({"email": "Ann.Lee@Example.test"}),
            json!({"email": "ann.lee@example.test"}),
            json!({"email": "two@@example.test"}),
            json!({"email": "a b@example.test"}),
            json!({"email": "x,y@example.test"}),
            json!({"displayName": "No address"}),
        ];
        for n in 0..40 {
            list.push(json!({"email": format!("p{n}@example.test")}));
        }
        let emails = attendee_emails(&json!({"attendees": list}).to_string());
        assert_eq!(emails[0], "ann.lee@example.test");
        assert_eq!(emails.len(), 30);
        assert!(
            !emails
                .iter()
                .any(|e| e.starts_with("me@") || e.starts_with("room@"))
        );
        assert!(attendee_emails("not json").is_empty());
    }

    #[test]
    fn carry_copies_the_addresses_with_the_names() {
        let held = Event {
            calendar_id: "c".into(),
            event_id: "e".into(),
            attendees: vec!["Ann Lee".into()],
            attendee_emails: vec!["ann@example.test".into()],
            ..Default::default()
        };
        let mut next = Event {
            calendar_id: "c".into(),
            event_id: "e".into(),
            ..Default::default()
        };
        assert!(!carry(Some(&held), &mut next));
        assert_eq!(next.attendee_emails, ["ann@example.test"]);

        // Two empty lists can be a failed lookup: ask again.
        let empty = Event {
            attendees: Vec::new(),
            attendee_emails: Vec::new(),
            ..held.clone()
        };
        assert!(carry(Some(&empty), &mut next.clone()));
        let addresses = Event {
            attendees: Vec::new(),
            ..held
        };
        assert!(!carry(Some(&addresses), &mut next));
    }

    use super::*;

    const FIXTURE: &str = include_str!("../../tests/fixtures/gog-events.json");

    #[test]
    fn an_untitled_overlapping_call_still_makes_the_pick_ambiguous() {
        let json = json!([
            {"id": "a", "summary": "Daily standup", "recurringEventId": "rec-a",
             "start": {"dateTime": "2026-10-27T16:00:00+01:00"}, "end": {"dateTime": "2026-10-27T16:15:00+01:00"},
             "hangoutLink": "https://meet.google.com/abc-defg-hij"},
            {"id": "b", "start": {"dateTime": "2026-10-27T16:05:00+01:00"}, "end": {"dateTime": "2026-10-27T16:30:00+01:00"},
             "hangoutLink": "https://meet.google.com/klm-nopq-rst"}
        ])
        .to_string();
        let e = pick(&json, parse_time("2026-10-27T16:06:00+01:00").unwrap()).unwrap();
        assert_eq!((e.recurring_id.as_str(), e.ambiguous), ("rec-a", true));
    }

    #[test]
    fn output_that_is_not_an_event_list_is_none() {
        assert_eq!(starts("not json"), None);
        assert_eq!(starts(r#"{"error":"auth"}"#), None);
        assert_eq!(starts("[]"), Some(Vec::new()));
    }

    #[test]
    fn inference_counts_only_linked_events() {
        // A recurring copy without a call link starts at the same time; only the linked one counts.
        let json = json!([
            {"start": {"dateTime": "2026-10-27T16:00:00+01:00"}, "recurringEventId": "rec-linked",
             "hangoutLink": "https://meet.google.com/abc-defg-hij"},
            {"start": {"dateTime": "2026-10-27T16:00:00+01:00"}, "recurringEventId": "rec-copy"}
        ])
        .to_string();
        let at = parse_time("2026-10-27T16:03:00+01:00").unwrap();
        assert_eq!(
            infer(&starts(&json).unwrap(), at).as_deref(),
            Some("rec-linked")
        );
    }

    #[test]
    fn inference_requires_one_recurring_start_in_either_order() {
        let r = (600_000, "orbit-r".to_string());
        let single = (0, String::new());
        assert_eq!(
            infer(std::slice::from_ref(&r), 0).as_deref(),
            Some("orbit-r")
        );
        assert_eq!(infer(std::slice::from_ref(&r), -1), None);
        assert_eq!(infer(std::slice::from_ref(&single), 0), None);
        assert_eq!(infer(&[single.clone(), r.clone()], 0), None);
        assert_eq!(infer(&[r, single], 0), None);
    }

    #[test]
    fn times_round_trip() {
        let t = parse_time("2026-10-27T10:00:00+01:00").unwrap();
        assert_eq!(format_time(t), "2026-10-27T09:00:00Z");
        assert_eq!(parse_time("1970-01-01T00:00:00Z"), Some(0));
    }

    #[test]
    fn picks_the_linked_timed_event_now() {
        let now = parse_time("2026-10-27T10:05:00+01:00").unwrap();
        let e = pick(FIXTURE, now).unwrap();
        assert_eq!(e.title, "Sprint planning");
        // Lunch has no link, the all-day Zoom event is not timed.
        assert!(pick(FIXTURE, parse_time("2026-10-27T11:45:00+01:00").unwrap()).is_none());
        assert!(pick("not json", now).is_none());
    }

    #[test]
    fn declined_events_are_not_picked_and_give_no_series() {
        let f = |m: i64| format_time(m * 60_000).replace('Z', "+00:00");
        let ev = |id: &str, a: i64, b: i64, answer: &str| {
            json!({"id": id, "summary": format!("Event {id}"), "hangoutLink": "https://meet.google.com/x",
                   "recurringEventId": format!("series-{id}"),
                   "attendees": [{"email": "a@example.org", "self": true, "responseStatus": answer}],
                   "start": {"dateTime": f(a)}, "end": {"dateTime": f(b)}})
        };
        let m = 60_000;
        let alone = json!([ev("no", 0, 30, "declined")]).to_string();
        assert_eq!(pick(&alone, 5 * m), None);
        assert_eq!(pick(&alone, -5 * m), None);
        assert_eq!(next_linked(&alone, -5 * m), Some(None));
        assert_eq!(infer(&starts(&alone).unwrap(), 0), None);

        // It starts later than the accepted one, so `pick` used to prefer it.
        let both = json!([ev("yes", 0, 30, "accepted"), ev("no", 2, 30, "declined")]).to_string();
        let picked = pick(&both, 5 * m).unwrap();
        assert_eq!((picked.event_id.as_str(), picked.ambiguous), ("yes", true));
        assert_eq!(infer(&starts(&both).unwrap(), 0), None, "still ambiguous");

        let next = json!([ev("no", 5, 30, "declined"), ev("yes", 6, 30, "accepted")]).to_string();
        let brief = next_linked(&next, 0).unwrap().unwrap();
        assert_eq!((brief.event_id.as_str(), brief.ambiguous), ("yes", true));
        let one = json!([ev("yes", 0, 30, "accepted")]).to_string();
        assert_eq!(
            infer(&starts(&one).unwrap(), 0).as_deref(),
            Some("series-yes")
        );
    }

    #[test]
    fn next_boundary_skips_declined_unlinked_same_and_late_events() {
        let f = |m: i64| format_time(m * 60_000).replace('Z', "+00:00");
        let ev = |id: &str, a: i64, b: i64| {
            json!({"id": id, "summary": format!("Event {id}"), "hangoutLink": "https://meet.google.com/x",
                   "start": {"dateTime": f(a)}, "end": {"dateTime": f(b)}})
        };
        let mut declined = ev("d", 25, 40);
        declined["attendees"] =
            json!([{"email": "a@example.org", "self": true, "responseStatus": "declined"}]);
        let mut unlinked = ev("u", 26, 40);
        unlinked.as_object_mut().unwrap().remove("hangoutLink");
        let list = json!([
            ev("cur", 0, 30),
            declined,
            unlinked,
            ev("late", 46, 60),
            ev("next", 30, 60),
            ev("later", 35, 60)
        ])
        .to_string();
        let current = pick(&list, 5 * 60_000).unwrap();
        assert_eq!(current.event_id, "cur");
        let next = next_boundary(&list, &current).unwrap();
        assert_eq!(next.event_id, "next");
        assert!(!next.declined);
        // Only declined, unlinked or too late after the end: none.
        let none = json!([ev("cur", 0, 30), ev("late", 46, 60)]).to_string();
        assert!(next_boundary(&none, &current).is_none());
        assert!(next_boundary("not json", &current).is_none());
        // Joining five minutes early still finds the event the call is for.
        assert_eq!(pick(&list, -5 * 60_000).unwrap().event_id, "cur");
    }

    #[test]
    fn back_to_back_events_hand_over_near_the_end() {
        let ev = |t: &str, a: i64, b: i64| {
            let f = |m: i64| format_time(m * 60_000).replace('Z', "+00:00");
            json!({"summary": t, "hangoutLink": "https://meet.google.com/x",
                   "start": {"dateTime": f(a)}, "end": {"dateTime": f(b)}})
        };
        let list = json!([ev("Second", 30, 60), ev("First", 0, 30)]).to_string();
        let m = 60_000;
        assert_eq!(pick(&list, 10 * m).unwrap().title, "First");
        assert_eq!(pick(&list, 29 * m).unwrap().title, "Second");
        assert_eq!(pick(&list, -5 * m).unwrap().title, "First");
    }

    #[test]
    fn pick_keeps_the_recurrence_and_flags_an_overlap() {
        let at = |t: &str| parse_time(&format!("2026-10-27T{t}:00+01:00")).unwrap();
        let standup = pick(FIXTURE, at("16:05")).unwrap();
        assert_eq!(
            (standup.recurring_id.as_str(), standup.ambiguous),
            ("rec-standup", false)
        );
        // Another linked call overlaps the review, so its recurrence is not trusted.
        let review = pick(FIXTURE, at("17:05")).unwrap();
        assert_eq!(
            (review.recurring_id.as_str(), review.ambiguous),
            ("rec-review", true)
        );
        let one_off = pick(FIXTURE, at("10:05")).unwrap();
        assert_eq!(
            (one_off.recurring_id.as_str(), one_off.ambiguous),
            ("", false)
        );
    }

    #[test]
    fn pick_keeps_the_ids_under_both_key_spellings() {
        let now = parse_time("2026-10-27T14:05:00+01:00").unwrap();
        let e = pick(FIXTURE, now).unwrap();
        assert_eq!(
            (e.calendar_id.as_str(), e.event_id.as_str()),
            ("team@example.com", "d4")
        );
        let lower = FIXTURE.replace("CalendarID", "calendarId");
        assert_eq!(pick(&lower, now).unwrap().calendar_id, "team@example.com");
        // no ids: the title is still picked
        let now = parse_time("2026-10-27T10:05:00+01:00").unwrap();
        let e = pick(FIXTURE, now).unwrap();
        assert_eq!(e.title, "Sprint planning");
        assert_eq!(e.calendar_id, "");
    }

    #[test]
    fn the_brief_candidate_is_the_next_meeting_even_while_one_is_ending() {
        let at = |h: u32, m: u32| format!("2026-12-08T{h:02}:{m:02}:00Z");
        let ev = |id: &str, from: String, to: String| {
            json!({"id": id, "summary": format!("Event {id}"), "hangoutLink": "https://meet.google.com/x",
                   "start": {"dateTime": from}, "end": {"dateTime": to}, "calendarId": "c"})
        };
        let list = json!([
            ev("a", at(9, 30), at(10, 0)),
            ev("b", at(10, 0), at(10, 30))
        ])
        .to_string();
        let now = parse_time(&at(9, 56)).unwrap();
        assert_eq!(
            pick(&list, now).unwrap().event_id,
            "a",
            "the held event is still A"
        );
        let next = next_linked(&list, now).unwrap().unwrap();
        assert_eq!((next.event_id.as_str(), next.ambiguous), ("b", false));
        // Once every linked event has started, there is no candidate; an unreadable answer is no list.
        assert_eq!(
            next_linked(&list, parse_time(&at(10, 1)).unwrap()),
            Some(None)
        );
        assert_eq!(next_linked("not json", now), None);
        assert_eq!(next_linked(r#"{"error":"x"}"#, now), None);
        // An overlapping linked event makes the candidate's recurrence untrusted.
        let overlap = json!([
            ev("b", at(10, 0), at(10, 30)),
            ev("c", at(10, 5), at(10, 20))
        ])
        .to_string();
        assert!(next_linked(&overlap, now).unwrap().unwrap().ambiguous);
    }

    #[test]
    fn attendee_names_follow_the_rules() {
        let long = "x".repeat(80);
        let raw = json!({"attendees": [
            {"email": "me@example.com", "displayName": "Me Myself", "self": true},
            {"email": "room@example.com", "displayName": "Room 4", "resource": true},
            {"email": "kiran.rao@example.com"},
            {"email": "ann_lee@example.com"},
            {"email": "dev42@example.com"},
            {"email": "a..b@example.com"},
            {"email": "x@example.com", "displayName": "Ann <Lee>\nJr"},
            {"email": "y@example.com", "displayName": long},
        ]})
        .to_string();
        let names = attendees(&raw);
        let capped = "x".repeat(60);
        assert_eq!(
            names,
            ["Kiran Rao", "Ann Lee", "Ann LeeJr", capped.as_str()]
        );
        let many = json!({"attendees": (0..40).map(|i| json!({"displayName": format!("P{i}")})).collect::<Vec<_>>()});
        assert_eq!(attendees(&many.to_string()).len(), 30);
        assert!(attendees("nope").is_empty());
    }

    #[test]
    fn carry_fetches_once_per_event() {
        let ev = |id: &str, who: &[&str]| Event {
            title: "t".into(),
            start: 0,
            end: 1,
            calendar_id: "c".into(),
            event_id: id.into(),
            attendees: who.iter().map(|s| s.to_string()).collect(),
            ..Default::default()
        };
        let held = ev("a", &["Kiran Rao"]);
        let mut same = ev("a", &[]);
        assert!(!carry(Some(&held), &mut same));
        assert_eq!(same.attendees, ["Kiran Rao"]);
        let mut other = ev("b", &[]);
        assert!(carry(Some(&held), &mut other));
        assert!(other.attendees.is_empty());
        assert!(carry(None, &mut other));
        // The same event id in another calendar is another event: its names are not copied.
        let mut elsewhere = Event {
            calendar_id: "d".into(),
            ..ev("a", &[])
        };
        assert!(carry(Some(&held), &mut elsewhere));
        assert!(elsewhere.attendees.is_empty());
    }

    #[tokio::test]
    async fn a_missing_gog_raw_is_none() {
        assert!(fetch_raw("/nonexistent/gog", "c", "e").await.is_none());
    }

    #[tokio::test]
    async fn a_missing_gog_is_a_quiet_none() {
        assert!(fetch("/nonexistent/gog", 0).await.is_none());
    }

    #[test]
    fn the_file_is_private() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("nm-cal-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        write(&dir, None, 1);
        let m = std::fs::metadata(dir.join("calendar.json")).unwrap();
        assert_eq!(m.permissions().mode() & 0o777, 0o600);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
