use crate::{
    core::settings::MeetingMode,
    db::{DbError, Result},
};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet};

#[derive(Debug, PartialEq)]
pub struct Recap {
    pub content: String,
    pub status: String,
    pub error: String,
    pub updated_at: String,
    /// Input cutoff for the saved content, or None when coverage is unknown.
    pub read_at: Option<String>,
    /// The last generated text while the owner's edit replaces it (#151).
    pub generated: Option<String>,
    /// When the owner last saved an edit; None while `content` is generated.
    pub edited_at: Option<String>,
    /// The edit a later generation replaced, kept for Undo.
    pub replaced_edit: Option<String>,
}
impl Recap {
    pub fn has_content(&self) -> bool {
        !self.content.trim().is_empty()
    }
}
pub fn recap(c: &Connection, id: &str) -> Result<Option<Recap>> {
    Ok(c.query_row(
        "SELECT content,status,error,updated_at,read_at,generated,edited_at,replaced_edit
         FROM meeting_recaps WHERE meeting_id=?1",
        [id],
        |r| {
            Ok(Recap {
                content: r.get(0)?,
                status: r.get(1)?,
                error: r.get(2)?,
                updated_at: r.get(3)?,
                read_at: r.get(4)?,
                generated: r.get(5)?,
                edited_at: r.get(6)?,
                replaced_edit: r.get(7)?,
            })
        },
    )
    .optional()?)
}

pub fn interrupt_pending_recaps(c: &Connection) -> Result<()> {
    c.execute(
        "UPDATE meeting_recaps SET status='interrupted',error='' WHERE status='pending'",
        [],
    )?;
    Ok(())
}
pub fn begin_recap(c: &Connection, id: &str) -> Result<String> {
    let cutoff = c.query_row("SELECT strftime('%Y-%m-%d %H:%M:%f','now')", [], |r| {
        r.get(0)
    })?;
    c.execute(
        "INSERT INTO meeting_recaps(meeting_id) VALUES(?1)
         ON CONFLICT(meeting_id) DO UPDATE SET status='pending',error=''",
        [id],
    )?;
    Ok(cutoff)
}
pub fn finish_recap(
    c: &Connection,
    id: &str,
    result: std::result::Result<(&str, &str), &str>,
) -> Result<bool> {
    let (body, read_at) = match result {
        Ok(saved) => saved,
        Err(error) => {
            return Ok(c.execute(
                "UPDATE meeting_recaps SET status='failed',error=?2 WHERE meeting_id=?1",
                params![id, error],
            )? != 0);
        }
    };
    let tx = c.unchecked_transaction()?;
    // An owner's edit is never lost to generated notes: it moves aside for Undo (#151).
    let changed = tx.execute(
        "UPDATE meeting_recaps SET
           replaced_edit = CASE WHEN edited_at IS NOT NULL THEN content ELSE replaced_edit END,
           generated = NULL, edited_at = NULL,
           content=?2,read_at=?3,status='ready',error='',updated_at=datetime('now')
         WHERE meeting_id=?1",
        params![id, body, read_at],
    )?;
    if changed != 0 {
        reindex_notes(&tx, id, body)?;
    }
    tx.commit()?;
    Ok(changed != 0)
}

fn reindex_notes(c: &Connection, id: &str, body: &str) -> Result<()> {
    c.execute("DELETE FROM notes_fts WHERE meeting_id=?1", [id])?;
    c.execute(
        "INSERT INTO notes_fts(meeting_id,body) VALUES(?1,?2)",
        params![id, body],
    )?;
    Ok(())
}

/// The owner's edit of final notes (#151): the first edit keeps the generated text in
/// `generated`; a fresh edit also drops an older Undo. False when there are no ready notes.
pub fn edit_recap(c: &Connection, id: &str, text: &str) -> Result<bool> {
    let tx = c.unchecked_transaction()?;
    // Saving the stored text unchanged changes nothing, so it never drops an Undo.
    let same: Option<bool> = tx
        .query_row(
            "SELECT content=?2 FROM meeting_recaps
             WHERE meeting_id=?1 AND status='ready' AND trim(content) != ''",
            params![id, text],
            |r| r.get(0),
        )
        .optional()?;
    if same == Some(true) {
        return Ok(true);
    }
    let changed = tx.execute(
        "UPDATE meeting_recaps SET
           generated = CASE WHEN edited_at IS NULL THEN content ELSE generated END,
           content=?2, edited_at=datetime('now'), replaced_edit=NULL
         WHERE meeting_id=?1 AND status='ready' AND trim(content) != ''",
        params![id, text],
    )?;
    if changed != 0 {
        reindex_notes(&tx, id, text)?;
    }
    tx.commit()?;
    Ok(changed != 0)
}

/// What `restore_recap` brings back.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum RestoreTo {
    /// The generated text an edit replaced.
    Generated,
    /// The edit a later generation replaced (Undo).
    Edit,
}

/// Revert to generated, or Undo a generation over an edit (#151). Undo keeps the newest
/// generated text in `generated`, so Revert still works afterwards. False when there is
/// nothing to restore.
pub fn restore_recap(c: &Connection, id: &str, to: RestoreTo) -> Result<bool> {
    let tx = c.unchecked_transaction()?;
    let sql = match to {
        RestoreTo::Generated => {
            "UPDATE meeting_recaps SET content=generated, generated=NULL, edited_at=NULL
             WHERE meeting_id=?1 AND generated IS NOT NULL AND edited_at IS NOT NULL"
        }
        RestoreTo::Edit => {
            "UPDATE meeting_recaps SET generated=content, content=replaced_edit,
               edited_at=datetime('now'), replaced_edit=NULL
             WHERE meeting_id=?1 AND replaced_edit IS NOT NULL"
        }
    };
    let changed = tx.execute(sql, [id])?;
    if changed != 0 {
        let content: String = tx.query_row(
            "SELECT content FROM meeting_recaps WHERE meeting_id=?1",
            [id],
            |r| r.get(0),
        )?;
        reindex_notes(&tx, id, &content)?;
    }
    tx.commit()?;
    Ok(changed != 0)
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MeetingRecord {
    pub id: String,
    pub title: String,
    pub context: String,
    pub language: Option<String>,
    pub started_at: String,
    pub ended_at: Option<String>,
    pub duration_seconds: i64,
    pub line_count: i64,
    #[serde(default)]
    pub capture_interrupted: bool,
}
pub fn chosen_language(language: &str) -> Option<&str> {
    let language = language.trim();
    (!language.is_empty() && !language.eq_ignore_ascii_case("en")).then_some(language)
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LineRecord {
    pub id: String,
    pub who: String,
    pub speaker: Option<i64>,
    pub text: String,
    pub start_time: f64,
    pub end_time: f64,
    /// What was first heard, when the line has been corrected.
    pub heard: Option<String>,
    /// Corrected at least once (a revert stays marked).
    pub edited: bool,
}
pub fn start(
    c: &Connection,
    title: &str,
    context: &str,
    language: &str,
    series_id: Option<&str>,
    mode: MeetingMode,
) -> Result<String> {
    let id = uuid::Uuid::new_v4().to_string();
    c.execute(
        "INSERT INTO meetings(id,title,context,language,series_id,mode) VALUES(?1,?2,?3,?4,?5,?6)",
        params![
            id,
            title,
            context,
            chosen_language(language).unwrap_or(""),
            series_id,
            mode.as_str()
        ],
    )?;
    Ok(id)
}
pub fn mode(c: &Connection, id: &str) -> MeetingMode {
    c.query_row("SELECT mode FROM meetings WHERE id=?1", [id], |r| {
        r.get::<_, String>(0)
    })
    .ok()
    .and_then(|s| MeetingMode::parse(&s))
    .unwrap_or_default()
}
pub fn set_recurrence(c: &Connection, meeting: &str, recurrence: &str) -> Result<()> {
    c.execute(
        "UPDATE meetings SET recurrence=?2 WHERE id=?1",
        params![meeting, recurrence],
    )?;
    Ok(())
}

pub fn recurrence(c: &Connection, meeting: &str) -> Result<Option<String>> {
    Ok(c.query_row(
        "SELECT recurrence FROM meetings WHERE id=?1",
        [meeting],
        |r| r.get(0),
    )
    .optional()?
    .flatten())
}

const SERIES_ELIGIBILITY: &str = "m.mode='team_meeting'
    AND NOT EXISTS (SELECT 1 FROM candidates WHERE meeting_id=m.id)";

pub fn eligible_for_series(c: &Connection, meeting: &str) -> Result<bool> {
    Ok(c.query_row(
        &format!("SELECT EXISTS(SELECT 1 FROM meetings m WHERE m.id=?1 AND {SERIES_ELIGIBILITY})"),
        [meeting],
        |r| r.get(0),
    )?)
}

pub fn series_candidates(
    c: &Connection,
    since: &str,
) -> Result<Vec<(String, String, Option<String>)>> {
    let mut statement = c.prepare(&format!(
        "SELECT m.id,m.started_at,m.recurrence FROM meetings m
         WHERE m.series_id IS NULL AND m.started_at>=?1 AND {SERIES_ELIGIBILITY}"
    ))?;
    Ok(statement
        .query_map([since], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
        .collect::<rusqlite::Result<_>>()?)
}

/// A session shorter than either bound, with no call or calendar event, is offered for discard.
pub const DISCARD_LINES: i64 = 10;
pub const DISCARD_SECONDS: i64 = 120;

/// Store whether a call app or calendar event was present (a new meeting).
pub fn set_signal(c: &Connection, id: &str, on: bool) -> Result<()> {
    c.execute(
        "UPDATE meetings SET signal=?2 WHERE id=?1",
        params![id, on as i64],
    )?;
    Ok(())
}

pub fn signal(c: &Connection, id: &str) -> Result<Option<i64>> {
    Ok(
        c.query_row("SELECT signal FROM meetings WHERE id=?1", [id], |r| {
            r.get(0)
        })
        .optional()?
        .flatten(),
    )
}

/// The 0 a finish deferred while a calendar lookup was pending, once it found nothing.
pub fn settle_signal_zero(c: &Connection, id: &str) -> Result<()> {
    c.execute(
        "UPDATE meetings SET signal=0 WHERE id=?1 AND signal IS NULL AND ended_at IS NOT NULL",
        [id],
    )?;
    Ok(())
}

/// Mark a signal; it never goes back to 0.
pub fn raise_signal(c: &Connection, id: &str) -> Result<()> {
    c.execute("UPDATE meetings SET signal=1 WHERE id=?1", [id])?;
    Ok(())
}

/// The discard rule. NULL (an old meeting) counts as a signal, so `signal IS 0`.
pub fn discardable(c: &Connection, id: &str) -> Result<bool> {
    Ok(c.query_row(
        "SELECT EXISTS(SELECT 1 FROM meetings m WHERE m.id=?1
           AND m.signal IS 0 AND m.ended_at IS NOT NULL
           AND ((SELECT count(*) FROM meeting_lines l WHERE l.meeting_id=m.id)<?2
                OR m.duration_seconds<?3)
           AND m.mode NOT IN ('interviewer','interview')
           AND NOT EXISTS (SELECT 1 FROM candidates WHERE meeting_id=m.id))",
        params![id, DISCARD_LINES, DISCARD_SECONDS],
        |r| r.get(0),
    )?)
}

pub fn set_attendees(c: &Connection, meeting: &str, names: &[String]) -> Result<()> {
    let json = if names.is_empty() {
        None
    } else {
        Some(
            serde_json::to_string(names)
                .map_err(|_| DbError::Storage("cannot encode attendees"))?,
        )
    };
    c.execute(
        "UPDATE meetings SET attendees=?2 WHERE id=?1",
        params![meeting, json],
    )?;
    Ok(())
}
pub fn attendees(c: &Connection, meeting: &str) -> Result<Vec<String>> {
    let json: Option<String> = c.query_row(
        "SELECT attendees FROM meetings WHERE id=?1",
        [meeting],
        |r| r.get(0),
    )?;
    Ok(json
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default())
}
/// Recipient addresses from the calendar invite (#154), as a JSON array; empty clears it.
pub fn set_attendee_emails(c: &Connection, meeting: &str, emails: &[String]) -> Result<()> {
    let json = if emails.is_empty() {
        None
    } else {
        Some(
            serde_json::to_string(emails)
                .map_err(|_| DbError::Storage("cannot encode attendee addresses"))?,
        )
    };
    c.execute(
        "UPDATE meetings SET attendee_emails=?2 WHERE id=?1",
        params![meeting, json],
    )?;
    Ok(())
}
pub fn attendee_emails(c: &Connection, meeting: &str) -> Result<Vec<String>> {
    let json: Option<String> = c.query_row(
        "SELECT attendee_emails FROM meetings WHERE id=?1",
        [meeting],
        |r| r.get(0),
    )?;
    Ok(json
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default())
}
pub fn add_line(
    c: &Connection,
    meeting_id: &str,
    who: &str,
    speaker: Option<i64>,
    text: &str,
    start_time: f64,
    end_time: f64,
) -> Result<String> {
    let id = uuid::Uuid::new_v4().to_string();
    add_line_as(c, &id, meeting_id, who, speaker, text, start_time, end_time)?;
    Ok(id)
}
/// As `add_line`, with an id made before. An id that is already stored counts as saved.
#[allow(clippy::too_many_arguments)]
pub fn add_line_as(
    c: &Connection,
    id: &str,
    meeting_id: &str,
    who: &str,
    speaker: Option<i64>,
    text: &str,
    start_time: f64,
    end_time: f64,
) -> Result<()> {
    c.execute("INSERT INTO meeting_lines(id,meeting_id,who,speaker,text,start_time,end_time) VALUES(?1,?2,?3,?4,?5,?6,?7) ON CONFLICT(id) DO NOTHING",params![id,meeting_id,who,speaker,text,start_time,end_time])?;
    Ok(())
}
/// One matching line with its meeting.
pub struct LineHit {
    pub meeting: String,
    pub title: String,
    pub started_at: String,
    pub id: String,
    pub who: String,
    pub speaker: Option<i64>,
    pub text: String,
    pub start_time: f64,
}
pub fn search_lines(
    c: &Connection,
    query: &str,
    meeting: Option<&str>,
    limit: usize,
    for_agent: bool,
) -> Result<Vec<LineHit>> {
    let mut s = c.prepare(
        "SELECT l.meeting_id,m.title,m.started_at,l.id,l.who,l.speaker,l.text,l.start_time
         FROM meeting_lines l JOIN meetings m ON m.id=l.meeting_id
         WHERE instr(lower(l.text),lower(?1))>0 AND (?2 IS NULL OR l.meeting_id=?2)
           AND NOT (?4 AND EXISTS(SELECT 1 FROM candidates x WHERE x.meeting_id=l.meeting_id AND x.local_only=1))
         ORDER BY m.started_at DESC,l.start_time LIMIT ?3",
    )?;
    Ok(s.query_map(
        params![query, meeting, limit.min(500) as i64, for_agent],
        |r| {
            Ok(LineHit {
                meeting: r.get(0)?,
                title: r.get(1)?,
                started_at: r.get(2)?,
                id: r.get(3)?,
                who: r.get(4)?,
                speaker: r.get(5)?,
                text: r.get(6)?,
                start_time: r.get(7)?,
            })
        },
    )?
    .collect::<std::result::Result<_, _>>()?)
}
pub fn finish(c: &Connection, meeting_id: &str, duration_seconds: i64) -> Result<()> {
    c.execute(
        "UPDATE meetings SET ended_at=datetime('now'),duration_seconds=?2,capture_interrupted=0 WHERE id=?1",
        params![meeting_id, duration_seconds],
    )?;
    Ok(())
}
/// End the meeting and store its settled signal in the same statement: a failure leaves it
/// unfinished, with the NULL it had while recording.
pub fn finish_with_signal(
    c: &Connection,
    meeting_id: &str,
    duration_seconds: i64,
    signal: Option<i64>,
) -> Result<()> {
    c.execute(
        "UPDATE meetings SET ended_at=datetime('now'),duration_seconds=?2,capture_interrupted=0,
           signal=?3 WHERE id=?1",
        params![meeting_id, duration_seconds, signal],
    )?;
    Ok(())
}
pub fn reopen(c: &Connection, id: &str) -> Result<()> {
    c.query_row(
        // Unknown again while recording, unless it is already 1: only a settled finish writes 0.
        "UPDATE meetings SET ended_at=NULL,capture_interrupted=0,
           signal=CASE WHEN signal=1 THEN 1 END WHERE id=?1 RETURNING id",
        [id],
        |_| Ok(()),
    )
    .optional()?
    .ok_or(DbError::Sqlite(rusqlite::Error::QueryReturnedNoRows))
}

/// Reconcile abandoned captures during startup, with exclusive daemon ownership held.
pub fn interrupt_open_captures(c: &Connection) -> Result<usize> {
    Ok(c.execute(
        "UPDATE meetings
         SET capture_interrupted=1,
             duration_seconds=COALESCE(
                 (SELECT CAST(MAX(end_time) AS INTEGER) FROM meeting_lines WHERE meeting_id=meetings.id),
                 duration_seconds)
         WHERE ended_at IS NULL AND capture_interrupted=0",
        [],
    )?)
}

pub fn set_language(c: &Connection, id: &str, language: &str) -> Result<()> {
    c.execute(
        "UPDATE meetings SET language=?2 WHERE id=?1",
        params![id, chosen_language(language).unwrap_or("")],
    )?;
    Ok(())
}
pub fn rename(c: &Connection, meeting_id: &str, title: &str) -> Result<()> {
    c.execute(
        "UPDATE meetings SET title=?2 WHERE id=?1",
        params![meeting_id, title],
    )?;
    Ok(())
}
pub fn untitled(c: &Connection, limit: usize) -> Result<Vec<(String, String)>> {
    let mut statement = c.prepare(
        "WITH newest AS (SELECT id,started_at,rowid AS ordinal FROM meetings WHERE instr(title,'Session · ')=1 ORDER BY started_at DESC,rowid DESC LIMIT ?1)
         SELECT id FROM newest WHERE (SELECT count(*) FROM meeting_lines WHERE meeting_id=newest.id)>=2 ORDER BY started_at DESC,ordinal DESC",
    )?;
    statement
        .query_map([limit as i64], |row| row.get::<_, String>(0))?
        .map(|found| {
            let id = found?;
            let names = speaker_names(c, &id)?;
            Ok((id.clone(), transcript_excerpt(c, &id, 6000, &names)?))
        })
        .collect()
}
/// When the meeting ended, in Unix seconds: None when it does not exist, Some(None) when it
/// has no end (it is open, or a crash left it open).
pub fn ended_unix(c: &Connection, id: &str) -> Result<Option<Option<i64>>> {
    Ok(c.query_row(
        "SELECT CAST(strftime('%s', ended_at) AS INTEGER) FROM meetings WHERE id=?1",
        [id],
        |r| r.get(0),
    )
    .optional()?)
}

/// Whether the meeting has any transcript line.
pub fn has_lines(c: &Connection, id: &str) -> Result<bool> {
    Ok(c.query_row(
        "SELECT EXISTS(SELECT 1 FROM meeting_lines WHERE meeting_id=?1)",
        [id],
        |r| r.get(0),
    )?)
}

pub fn delete(c: &Connection, meeting_id: &str) -> Result<()> {
    let tx = c.unchecked_transaction()?;
    tx.execute("DELETE FROM meetings WHERE id=?1", [meeting_id])?;
    tx.execute("DELETE FROM notes_fts WHERE meeting_id=?1", [meeting_id])?;
    tx.execute(
        "DELETE FROM meeting_speakers WHERE meeting_id=?1",
        [meeting_id],
    )?;
    tx.commit()?;
    Ok(())
}
pub fn list(c: &Connection, limit: usize) -> Result<Vec<MeetingRecord>> {
    search(c, "", limit)
}
/// Meetings whose title contains `query` (all when empty), without local-only interviews.
pub fn list_for_agents(c: &Connection, query: &str, limit: usize) -> Result<Vec<MeetingRecord>> {
    let mut s = c.prepare(
        "SELECT m.id,m.title,m.context,m.language,m.started_at,m.ended_at,m.duration_seconds,
           (SELECT count(*) FROM meeting_lines l WHERE l.meeting_id=m.id),m.capture_interrupted
         FROM meetings m
         WHERE NOT EXISTS(SELECT 1 FROM candidates x WHERE x.meeting_id=m.id AND x.local_only=1)
           AND (?1='' OR instr(lower(m.title),lower(?1))>0)
         ORDER BY m.started_at DESC,m.rowid DESC LIMIT ?2",
    )?;
    Ok(s.query_map(params![query, limit as i64], |r| {
        Ok(MeetingRecord {
            id: r.get(0)?,
            title: r.get(1)?,
            context: r.get(2)?,
            language: chosen_language(&r.get::<_, String>(3)?).map(str::to_owned),
            started_at: r.get(4)?,
            ended_at: r.get(5)?,
            duration_seconds: r.get(6)?,
            line_count: r.get(7)?,
            capture_interrupted: r.get(8)?,
        })
    })?
    .collect::<std::result::Result<_, _>>()?)
}
pub fn get(c: &Connection, id: &str) -> Result<Option<MeetingRecord>> {
    Ok(c.query_row(
        "SELECT m.id,m.title,m.context,m.language,m.started_at,m.ended_at,m.duration_seconds,
           (SELECT count(*) FROM meeting_lines l WHERE l.meeting_id=m.id),m.capture_interrupted
         FROM meetings m WHERE m.id=?1",
        [id],
        |r| {
            Ok(MeetingRecord {
                id: r.get(0)?,
                title: r.get(1)?,
                context: r.get(2)?,
                language: chosen_language(&r.get::<_, String>(3)?).map(str::to_owned),
                started_at: r.get(4)?,
                ended_at: r.get(5)?,
                duration_seconds: r.get(6)?,
                line_count: r.get(7)?,
                capture_interrupted: r.get(8)?,
            })
        },
    )
    .optional()?)
}
pub fn search(c: &Connection, query: &str, limit: usize) -> Result<Vec<MeetingRecord>> {
    let mut s=c.prepare(
        "SELECT m.id,m.title,m.context,m.language,m.started_at,m.ended_at,m.duration_seconds,
           (SELECT count(*) FROM meeting_lines l WHERE l.meeting_id=m.id),m.capture_interrupted
         FROM meetings m
         WHERE ?1='' OR instr(lower(m.title),lower(?1))>0 OR instr(lower(m.context),lower(?1))>0
           OR EXISTS(SELECT 1 FROM meeting_lines l WHERE l.meeting_id=m.id AND instr(lower(l.text),lower(?1))>0)
           OR m.id IN (SELECT meeting_id FROM notes_fts WHERE notes_fts MATCH ?3)
         ORDER BY m.started_at DESC,m.rowid DESC LIMIT ?2")?;
    let q = query.trim();
    let fts = format!("\"{}\"", q.replace('"', "\"\""));
    Ok(s.query_map(params![q, limit.min(500) as i64, fts], |r| {
        Ok(MeetingRecord {
            id: r.get(0)?,
            title: r.get(1)?,
            context: r.get(2)?,
            language: chosen_language(&r.get::<_, String>(3)?).map(str::to_owned),
            started_at: r.get(4)?,
            ended_at: r.get(5)?,
            duration_seconds: r.get(6)?,
            line_count: r.get(7)?,
            capture_interrupted: r.get(8)?,
        })
    })?
    .collect::<std::result::Result<_, _>>()?)
}
const LINE_COLS: &str = "id,who,speaker,text,start_time,end_time,heard,edited_at IS NOT NULL";
fn line_row(r: &rusqlite::Row, o: usize) -> rusqlite::Result<LineRecord> {
    Ok(LineRecord {
        id: r.get(o)?,
        who: r.get(o + 1)?,
        speaker: r.get(o + 2)?,
        text: r.get(o + 3)?,
        start_time: r.get(o + 4)?,
        end_time: r.get(o + 5)?,
        heard: r.get(o + 6)?,
        edited: r.get(o + 7)?,
    })
}
pub fn lines(c: &Connection, meeting_id: &str) -> Result<Vec<LineRecord>> {
    let mut s = c.prepare(&format!(
        "SELECT {LINE_COLS} FROM meeting_lines WHERE meeting_id=?1 ORDER BY start_time,rowid"
    ))?;
    Ok(s.query_map([meeting_id], |r| line_row(r, 0))?
        .collect::<std::result::Result<_, _>>()?)
}
pub fn line(c: &Connection, id: &str) -> Result<Option<LineRecord>> {
    Ok(c.query_row(
        &format!("SELECT {LINE_COLS} FROM meeting_lines WHERE id=?1"),
        [id],
        |r| line_row(r, 0),
    )
    .optional()?)
}
pub fn recent_lines(c: &Connection, meeting_id: &str, limit: usize) -> Result<Vec<LineRecord>> {
    let mut s=c.prepare("SELECT id,who,speaker,substr(text,1,8000),start_time,end_time,heard,edited_at IS NOT NULL FROM (SELECT rowid,id,who,speaker,text,start_time,end_time,heard,edited_at FROM meeting_lines WHERE meeting_id=?1 ORDER BY start_time DESC,rowid DESC LIMIT ?2) ORDER BY start_time,rowid")?;
    Ok(
        s.query_map(params![meeting_id, limit as i64], |r| line_row(r, 0))?
            .collect::<std::result::Result<_, _>>()?,
    )
}

pub fn recent_corrections(c: &Connection, limit: usize) -> Result<Vec<(String, String)>> {
    let mut statement = c.prepare(
        "SELECT l.heard,l.text FROM meeting_lines l JOIN meetings m ON m.id=l.meeting_id
         WHERE l.heard IS NOT NULL AND m.mode NOT IN ('interview','interviewer')
           AND NOT EXISTS (SELECT 1 FROM candidates WHERE meeting_id=m.id)
         ORDER BY l.edited_at DESC,l.rowid DESC LIMIT ?1",
    )?;
    Ok(statement
        .query_map([limit as i64], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<std::result::Result<_, _>>()?)
}

pub struct EditedLine {
    pub meeting_id: String,
    pub text: String,
    pub heard: Option<String>,
}
/// Replace a line's text. `heard` keeps the first text heard; editing back to it clears `heard`
/// but `edited_at` stays. `None` means no such line.
pub fn edit_line(c: &Connection, id: &str, text: &str) -> Result<Option<EditedLine>> {
    Ok(c.query_row(
        "UPDATE meeting_lines SET
           heard=CASE WHEN COALESCE(heard,text)=?2 THEN NULL ELSE COALESCE(heard,text) END,
           text=?2,edited_at=strftime('%Y-%m-%d %H:%M:%f','now')
         WHERE id=?1 RETURNING meeting_id,text,heard",
        params![id, text],
        |r| {
            Ok(EditedLine {
                meeting_id: r.get(0)?,
                text: r.get(1)?,
                heard: r.get(2)?,
            })
        },
    )
    .optional()?)
}
/// A recognised line for [`replace_lines`].
#[derive(Debug, Clone, PartialEq)]
pub struct NewLine {
    pub who: &'static str,
    pub text: String,
    pub start: f64,
    pub end: f64,
}

#[cfg(test)]
thread_local! {
    /// Fail `replace_lines` after its delete, to prove the transaction (tests only).
    pub static FAIL_AFTER_DELETE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// A calendar boundary inside one recording (#112): the next event started at meeting time `t`
/// (the clock of line start times) and wall time `at_ms`. IDs only, never the event's title.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Boundary {
    pub t: f64,
    pub at_ms: i64,
    pub calendar_id: String,
    pub event_id: String,
    pub recurring_id: String,
    pub ambiguous: bool,
}

/// What the part of a split meeting from its boundary onward is called and linked to.
#[derive(Clone, Debug, Default)]
pub struct NewMeeting {
    pub title: String,
    pub attendees: Vec<String>,
    pub attendee_emails: Vec<String>,
    pub recurrence: Option<String>,
    pub series_id: Option<String>,
}

/// The boundaries still to apply when the recording finishes.
pub fn boundaries(c: &Connection, meeting: &str) -> Result<Vec<Boundary>> {
    let json: Option<String> = c
        .query_row(
            "SELECT split_at FROM meetings WHERE id=?1",
            [meeting],
            |r| r.get(0),
        )
        .optional()?
        .flatten();
    Ok(json
        .and_then(|j| serde_json::from_str(&j).ok())
        .unwrap_or_default())
}

fn store_boundaries(c: &Connection, meeting: &str, list: &[Boundary]) -> Result<()> {
    let json = (!list.is_empty())
        .then(|| serde_json::to_string(list))
        .transpose()
        .map_err(|_| DbError::Storage("cannot encode the split"))?;
    c.execute(
        "UPDATE meetings SET split_at=?2 WHERE id=?1",
        params![meeting, json],
    )?;
    Ok(())
}

/// Store a boundary unless one for the same event is already pending.
pub fn add_boundary(c: &Connection, meeting: &str, b: &Boundary) -> Result<bool> {
    let mut list = boundaries(c, meeting)?;
    if list.iter().any(|o| o.event_id == b.event_id) {
        return Ok(false);
    }
    list.push(b.clone());
    store_boundaries(c, meeting, &list)?;
    Ok(true)
}

/// Keep as one: drop the pending boundary for `event_id`.
pub fn remove_boundary(c: &Connection, meeting: &str, event_id: &str) -> Result<()> {
    let mut list = boundaries(c, meeting)?;
    list.retain(|b| b.event_id != event_id);
    store_boundaries(c, meeting, &list)
}

/// Whether the meeting is a part of a split recording (the first part or a later one).
pub fn is_split(c: &Connection, meeting: &str) -> bool {
    c.query_row(
        "SELECT split_from IS NOT NULL FROM meetings WHERE id=?1",
        [meeting],
        |r| r.get(0),
    )
    .unwrap_or(false)
}

#[cfg(test)]
thread_local! {
    /// Fail `split_at` after its first move, to prove the transaction (tests only).
    pub static FAIL_AFTER_SPLIT: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Split a finished recording into meetings at its boundaries (#112), in one transaction.
/// Each part from a boundary onward gets a new meeting row copied from the first, with its own
/// name, attendees, recurrence and series; lines (rowids kept), bookmarks, typed notes,
/// screenshots, items and chat turns from the boundary on move to it, re-based to start at 0.
/// Note chunks are dropped and each part's `items_kept_through` covers the lines the rolling
/// passes already took items from, so Finalize extracts nothing twice. Recaps, exports and the
/// search index of the first meeting are left for Finalize. Returns the new meetings' ids.
pub fn split_at(
    c: &Connection,
    meeting: &str,
    parts: &[(Boundary, NewMeeting)],
) -> Result<Vec<String>> {
    let tx = c.unchecked_transaction()?;
    let covered: i64 = tx.query_row(
        "SELECT MAX(COALESCE((SELECT MAX(last_line) FROM meeting_note_chunks WHERE meeting_id=?1),0),
                items_kept_through) FROM meetings WHERE id=?1",
        [meeting],
        |r| r.get(0),
    )?;
    let columns: Vec<String> = tx
        .prepare("SELECT name FROM pragma_table_info('meetings') WHERE name<>'id'")?
        .query_map([], |r| r.get(0))?
        .collect::<std::result::Result<_, _>>()?;
    let columns = columns.join(",");
    let mut ordered: Vec<&(Boundary, NewMeeting)> = parts.iter().collect();
    ordered.sort_by(|a, b| a.0.t.total_cmp(&b.0.t));
    let (mut rest, mut base) = (meeting.to_owned(), 0.0_f64);
    let mut made = Vec::new();
    for (b, new) in ordered {
        let t = b.t - base;
        let id = uuid::Uuid::new_v4().to_string();
        tx.execute(
            &format!(
                "INSERT INTO meetings(id,{columns}) SELECT ?2,{columns} FROM meetings WHERE id=?1"
            ),
            params![rest, id],
        )?;
        tx.execute(
            "UPDATE meetings SET title=?2, started_at=datetime(?3/1000,'unixepoch'),
               duration_seconds=MAX(duration_seconds-CAST(?4 AS INTEGER),0), series_id=?5,
               attendees=NULL, attendee_emails=NULL, recurrence=?6, split_at=NULL,
               signal=COALESCE(signal,1) WHERE id=?1",
            params![id, new.title, b.at_ms, t, new.series_id, new.recurrence],
        )?;
        set_attendees(&tx, &id, &new.attendees)?;
        set_attendee_emails(&tx, &id, &new.attendee_emails)?;
        tx.execute(
            "UPDATE meeting_lines SET meeting_id=?2, start_time=start_time-?3, end_time=end_time-?3
             WHERE meeting_id=?1 AND start_time>=?3",
            params![rest, id, t],
        )?;
        #[cfg(test)]
        if FAIL_AFTER_SPLIT.with(std::cell::Cell::get) {
            return Err(DbError::Storage("split failed (test)"));
        }
        tx.execute(
            "UPDATE line_bookmarks SET meeting_id=?2
             WHERE line_id IN (SELECT id FROM meeting_lines WHERE meeting_id=?2)",
            params![rest, id],
        )?;
        tx.execute(
            "UPDATE meeting_typed_notes SET meeting_id=?2, t=t-?3 WHERE meeting_id=?1 AND t>=?3",
            params![rest, id, t],
        )?;
        tx.execute(
            "UPDATE meeting_screenshots SET meeting_id=?2, taken_at=taken_at-?3
             WHERE meeting_id=?1 AND taken_at>=?3",
            params![rest, id, t],
        )?;
        tx.execute(
            "UPDATE meeting_items SET meeting_id=?2, series_id=?3 WHERE meeting_id=?1
               AND source_line IN (SELECT rowid FROM meeting_lines WHERE meeting_id=?2)",
            params![rest, id, new.series_id],
        )?;
        tx.execute(
            "INSERT OR IGNORE INTO meeting_speakers(meeting_id,speaker_key,name,updated_at)
             SELECT ?2,speaker_key,name,updated_at FROM meeting_speakers WHERE meeting_id=?1",
            params![rest, id],
        )?;
        let chats: Vec<(String, String)> = tx
            .prepare(
                "SELECT c.id, c.title FROM meeting_conversations mc JOIN conversations c ON c.id=mc.conversation_id
                 WHERE mc.meeting_id=?1 AND EXISTS
                   (SELECT 1 FROM messages m WHERE m.conversation_id=c.id AND m.timestamp>=?2)",
            )?
            .query_map(params![rest, b.at_ms], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<std::result::Result<_, _>>()?;
        for (old, title) in chats {
            let conv = uuid::Uuid::new_v4().to_string();
            tx.execute(
                "INSERT INTO conversations(id,title,created_at,updated_at) VALUES(?1,?2,?3,?3)",
                params![conv, title, b.at_ms],
            )?;
            tx.execute(
                "INSERT INTO meeting_conversations(meeting_id,conversation_id) VALUES(?1,?2)",
                params![id, conv],
            )?;
            // So does the privacy of an interview it also belongs to: the same two ways as
            // `candidates::for_conversation` (#203).
            tx.execute(
                "INSERT OR IGNORE INTO candidate_conversations(candidate_id,conversation_id)
                 SELECT c.id,?2 FROM candidates c
                 WHERE c.meeting_id IN
                         (SELECT meeting_id FROM meeting_conversations WHERE conversation_id=?1)
                    OR c.id IN
                         (SELECT candidate_id FROM candidate_conversations WHERE conversation_id=?1)",
                params![old, conv],
            )?;
            // The chat's saved profile, sources and language go with it.
            tx.execute(
                "INSERT INTO conversation_state(conversation_id,context_json)
                 SELECT ?2,context_json FROM conversation_state WHERE conversation_id=?1",
                params![old, conv],
            )?;
            tx.execute(
                "UPDATE messages SET conversation_id=?2 WHERE conversation_id=?1 AND timestamp>=?3",
                params![old, conv, b.at_ms],
            )?;
        }
        tx.execute(
            "UPDATE meetings SET ended_at=datetime(?2/1000,'unixepoch'),
               duration_seconds=MIN(duration_seconds,CAST(?3 AS INTEGER)) WHERE id=?1",
            params![rest, b.at_ms, t],
        )?;
        made.push(id.clone());
        base = b.t;
        rest = id;
    }
    tx.execute(
        "DELETE FROM meeting_note_chunks WHERE meeting_id=?1",
        [meeting],
    )?;
    for part in std::iter::once(meeting.to_owned()).chain(made.iter().cloned()) {
        tx.execute(
            "UPDATE meetings SET items_kept_through=COALESCE(
               (SELECT MAX(rowid) FROM meeting_lines WHERE meeting_id=?1 AND rowid<=?2),0),
               split_from=CASE WHEN id=?3 THEN '' ELSE ?3 END, split_at=NULL WHERE id=?1",
            params![part, covered, meeting],
        )?;
    }
    tx.commit()?;
    Ok(made)
}

/// The last line rowid whose items the meeting already has from before Transcribe again (#174);
/// 0 when it was never transcribed again.
pub fn items_kept_through(c: &Connection, meeting: &str) -> Result<i64> {
    Ok(c.query_row(
        "SELECT items_kept_through FROM meetings WHERE id=?1",
        [meeting],
        |r| r.get(0),
    )
    .optional()?
    .unwrap_or(0))
}

/// An old line, read before [`replace_lines`] deletes it.
struct OldLine {
    rowid: i64,
    who: String,
    speaker: Option<i64>,
    start: f64,
    end: f64,
}

/// The `who` and speaker a new line takes from the old line on its channel that overlaps it
/// most (#174). Channel 0 is `me`/`room`, channel 1 is `them`. A tie goes to the earlier old
/// line; with no positive overlap the line keeps its own `who` and has no speaker.
fn carry<'a>(old: &'a [OldLine], line: &'a NewLine) -> (&'a str, Option<i64>) {
    let mine = |who: &str| (who == "them") == (line.who == "them");
    let mut best: Option<(&OldLine, f64)> = None;
    for o in old.iter().filter(|o| mine(&o.who)) {
        let overlap = o.end.min(line.end) - o.start.max(line.start);
        if overlap > 0.0
            && best.is_none_or(|(b, most)| overlap > most || (overlap == most && o.start < b.start))
        {
            best = Some((o, overlap));
        }
    }
    match best {
        Some((o, _)) if line.who == "them" => ("them", o.speaker),
        Some((o, _)) => (o.who.as_str(), None),
        None => (line.who, None),
    }
}

/// Replace a meeting's transcript in one transaction (#131). Bookmarks and items move to the
/// new line whose start is nearest their old line's start; an item whose line is not one of
/// the meeting's old lines loses its anchor, since rowids can be reused. New lines take `room`
/// and speaker numbers from the old lines they overlap (#174). The rolling note chunks
/// described the old lines, so they are deleted; Regenerate rebuilds them. Any failure leaves
/// everything as it was.
pub fn replace_lines(c: &Connection, meeting: &str, lines: &[NewLine]) -> Result<()> {
    let tx = c.unchecked_transaction()?;
    let marked: Vec<f64> = tx
        .prepare(
            "SELECT l.start_time FROM line_bookmarks b JOIN meeting_lines l ON l.id=b.line_id
             WHERE b.meeting_id=?1",
        )?
        .query_map([meeting], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    let old: Vec<OldLine> = tx
        .prepare(
            "SELECT rowid,who,speaker,start_time,end_time FROM meeting_lines
             WHERE meeting_id=?1 ORDER BY start_time,rowid",
        )?
        .query_map([meeting], |r| {
            Ok(OldLine {
                rowid: r.get(0)?,
                who: r.get(1)?,
                speaker: r.get(2)?,
                start: r.get(3)?,
                end: r.get(4)?,
            })
        })?
        .collect::<rusqlite::Result<_>>()?;
    let anchored: Vec<(String, Option<f64>)> = tx
        .prepare("SELECT id,source_line FROM meeting_items WHERE meeting_id=?1 AND source_line IS NOT NULL")?
        .query_map([meeting], |r| Ok((r.get(0)?, r.get::<_, i64>(1)?)))?
        .map(|row| {
            row.map(|(id, line)| {
                let at = old.iter().find(|o| o.rowid == line).map(|o| o.start);
                (id, at)
            })
        })
        .collect::<rusqlite::Result<_>>()?;
    tx.execute("DELETE FROM line_bookmarks WHERE meeting_id=?1", [meeting])?;
    tx.execute(
        "DELETE FROM meeting_note_chunks WHERE meeting_id=?1",
        [meeting],
    )?;
    tx.execute("DELETE FROM meeting_lines WHERE meeting_id=?1", [meeting])?;
    #[cfg(test)]
    if FAIL_AFTER_DELETE.with(std::cell::Cell::get) {
        return Err(rusqlite::Error::InvalidQuery.into());
    }
    let mut placed = Vec::with_capacity(lines.len());
    for line in lines {
        let (who, speaker) = carry(&old, line);
        let id = add_line(&tx, meeting, who, speaker, &line.text, line.start, line.end)?;
        let rowid: i64 =
            tx.query_row("SELECT rowid FROM meeting_lines WHERE id=?1", [&id], |r| {
                r.get(0)
            })?;
        placed.push((id, rowid, line.start));
    }
    let nearest = |at: f64| {
        placed
            .iter()
            .min_by(|a, b| (a.2 - at).abs().total_cmp(&(b.2 - at).abs()))
    };
    for at in marked {
        if let Some((id, _, _)) = nearest(at) {
            tx.execute(
                "INSERT OR IGNORE INTO line_bookmarks(line_id,meeting_id) VALUES(?1,?2)",
                params![id, meeting],
            )?;
        }
    }
    for (item, at) in anchored {
        let line = at.and_then(nearest).map(|(_, rowid, _)| *rowid);
        tx.execute(
            "UPDATE meeting_items SET source_line=?2 WHERE id=?1",
            params![item, line],
        )?;
    }
    // The meeting keeps its items: no notes run, now or after a failure, extracts them again
    // from these lines. Lines recorded later (a resume) get items as usual.
    let through = placed.iter().map(|(_, rowid, _)| *rowid).max().unwrap_or(0);
    tx.execute(
        "UPDATE meetings SET items_kept_through=?2 WHERE id=?1",
        params![meeting, through],
    )?;
    tx.commit()?;
    Ok(())
}

/// Bookmark or unbookmark a line; false when the line does not exist.
pub fn set_bookmark(c: &Connection, line: &str, on: bool) -> Result<bool> {
    let found = if on {
        c.execute(
            "INSERT OR IGNORE INTO line_bookmarks(line_id,meeting_id)
             SELECT id,meeting_id FROM meeting_lines WHERE id=?1",
            [line],
        )?;
        c.query_row(
            "SELECT 1 FROM meeting_lines WHERE id=?1",
            [line],
            |_| Ok(()),
        )
        .optional()?
        .is_some()
    } else {
        c.execute("DELETE FROM line_bookmarks WHERE line_id=?1", [line])?;
        c.query_row(
            "SELECT 1 FROM meeting_lines WHERE id=?1",
            [line],
            |_| Ok(()),
        )
        .optional()?
        .is_some()
    };
    Ok(found)
}
pub fn bookmarks(c: &Connection, meeting_id: &str) -> Result<Vec<LineRecord>> {
    let mut s = c.prepare(
        "SELECT l.id,l.who,l.speaker,l.text,l.start_time,l.end_time,l.heard,l.edited_at IS NOT NULL
         FROM line_bookmarks b JOIN meeting_lines l ON l.id=b.line_id
         WHERE b.meeting_id=?1 ORDER BY l.start_time,l.rowid",
    )?;
    Ok(s.query_map([meeting_id], |r| line_row(r, 0))?
        .collect::<std::result::Result<_, _>>()?)
}
pub fn bookmarked_ids(c: &Connection, meeting_id: &str) -> Result<HashSet<String>> {
    let mut s = c.prepare("SELECT line_id FROM line_bookmarks WHERE meeting_id=?1")?;
    Ok(s.query_map([meeting_id], |r| r.get(0))?
        .collect::<std::result::Result<_, _>>()?)
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct NoteChunk {
    pub id: i64,
    pub t0: f64,
    pub t1: f64,
    pub last_line: i64,
    pub body: String,
    pub created_at: String,
    /// When the lines were read to write this chunk (milliseconds); None for old rows.
    pub read_at: Option<String>,
}
pub fn add_chunk(c: &Connection, meeting_id: &str, chunk: &NoteChunk) -> Result<()> {
    c.execute(
        "INSERT INTO meeting_note_chunks(meeting_id,t0,t1,last_line,body,read_at) VALUES(?1,?2,?3,?4,?5,?6)",
        params![meeting_id, chunk.t0, chunk.t1, chunk.last_line, chunk.body, chunk.read_at],
    )?;
    Ok(())
}
/// Whether a line was corrected at or after the read time of the chunk that covers it.
pub fn edited_after_chunk(c: &Connection, meeting_id: &str) -> Result<bool> {
    Ok(c.query_row(
        "SELECT EXISTS(
           SELECT 1 FROM (
             SELECT last_line, COALESCE(read_at, created_at) AS r,
                    LAG(last_line, 1, 0) OVER (ORDER BY id) AS prev
             FROM meeting_note_chunks WHERE meeting_id=?1) ch
           JOIN meeting_lines l ON l.meeting_id=?1 AND l.rowid>ch.prev AND l.rowid<=ch.last_line
           WHERE l.edited_at>=ch.r)",
        [meeting_id],
        |r| r.get(0),
    )?)
}
pub fn update_chunk_body(c: &Connection, chunk_id: i64, body: &str, read_at: &str) -> Result<()> {
    c.execute(
        "UPDATE meeting_note_chunks SET body=?2,read_at=?3 WHERE id=?1",
        params![chunk_id, body, read_at],
    )?;
    Ok(())
}
pub fn chunks(c: &Connection, meeting_id: &str) -> Result<Vec<NoteChunk>> {
    let mut s = c.prepare(
        "SELECT t0,t1,last_line,body,created_at,id,read_at FROM meeting_note_chunks WHERE meeting_id=?1 ORDER BY id",
    )?;
    Ok(s.query_map([meeting_id], |r| {
        Ok(NoteChunk {
            t0: r.get(0)?,
            t1: r.get(1)?,
            last_line: r.get(2)?,
            body: r.get(3)?,
            created_at: r.get(4)?,
            id: r.get(5)?,
            read_at: r.get(6)?,
        })
    })?
    .collect::<std::result::Result<_, _>>()?)
}
pub fn lines_after(
    c: &Connection,
    meeting_id: &str,
    last_line: i64,
) -> Result<Vec<(i64, LineRecord)>> {
    let mut s = c.prepare(&format!(
        "SELECT rowid,{LINE_COLS} FROM meeting_lines WHERE meeting_id=?1 AND rowid>?2 ORDER BY rowid"
    ))?;
    Ok(s.query_map(params![meeting_id, last_line], |r| {
        Ok((r.get(0)?, line_row(r, 1)?))
    })?
    .collect::<std::result::Result<_, _>>()?)
}
pub fn label(names: &BTreeMap<String, String>, who: &str, speaker: Option<i64>) -> String {
    match who {
        "me" => "You".into(),
        "room" => "Someone in the room".into(),
        _ => match speaker {
            Some(n) => names
                .get(&n.to_string())
                .cloned()
                .unwrap_or_else(|| format!("Speaker {}", n + 1)),
            None => names.get("them").cloned().unwrap_or_else(|| "Them".into()),
        },
    }
}
pub fn format_lines(lines: &[LineRecord], names: &BTreeMap<String, String>) -> String {
    lines
        .iter()
        .map(|l| format!("{}: {}\n", label(names, &l.who, l.speaker), l.text))
        .collect()
}

pub fn transcript_excerpt(
    c: &Connection,
    meeting_id: &str,
    max_chars: usize,
    names: &BTreeMap<String, String>,
) -> Result<String> {
    let mut statement = c.prepare(
        "SELECT who,speaker,text FROM meeting_lines WHERE meeting_id=?1 ORDER BY start_time,rowid",
    )?;
    let lines = statement
        .query_map([meeting_id], |r| {
            let (who, speaker, text): (String, Option<i64>, String) =
                (r.get(0)?, r.get(1)?, r.get(2)?);
            Ok(format!("{}: {text}\n", label(names, &who, speaker)))
        })?
        .collect::<std::result::Result<Vec<String>, _>>()?;
    let total: usize = lines.iter().map(|l| l.chars().count()).sum();
    if total <= max_chars {
        return Ok(lines.concat());
    }
    let half = max_chars / 2;
    let head: String = lines.iter().flat_map(|l| l.chars()).take(half).collect();
    let tail: String = lines
        .iter()
        .flat_map(|l| l.chars())
        .skip(total - half)
        .collect();
    Ok(format!(
        "{head}\n[Middle omitted; excerpts from the start and end]\n{tail}"
    ))
}
pub fn name_speaker(c: &Connection, meeting_id: &str, key: &str, name: &str) -> Result<()> {
    // An empty name stays as a row, so `changed_at` still sees the reset.
    let name = name.trim();
    c.execute(
        "INSERT INTO meeting_speakers(meeting_id,speaker_key,name,updated_at)
         VALUES(?1,?2,?3,strftime('%Y-%m-%d %H:%M:%f','now'))
         ON CONFLICT(meeting_id,speaker_key) DO UPDATE SET
           name=excluded.name,
           updated_at=excluded.updated_at",
        params![meeting_id, key, name],
    )?;
    Ok(())
}
/// The latest of the last speaker rename, line edit and typed-note change.
pub fn changed_at(c: &Connection, meeting_id: &str) -> Result<Option<String>> {
    Ok(c.query_row(
        "SELECT MAX(t) FROM (
           SELECT updated_at AS t FROM meeting_speakers WHERE meeting_id=?1
           UNION ALL SELECT edited_at FROM meeting_lines WHERE meeting_id=?1
           UNION ALL SELECT updated_at FROM meeting_typed_notes WHERE meeting_id=?1)",
        [meeting_id],
        |r| r.get(0),
    )?)
}
pub fn speaker_names(c: &Connection, meeting_id: &str) -> Result<BTreeMap<String, String>> {
    let mut s = c.prepare(
        "SELECT speaker_key,name FROM meeting_speakers WHERE meeting_id=?1 AND name<>''",
    )?;
    Ok(s.query_map([meeting_id], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<std::result::Result<_, _>>()?)
}
/// The first speaker number the meeting has not used, in its lines or in a saved name: a split
/// copies every name to each part, also of speakers that part never hears (#203).
pub fn next_speaker(c: &Connection, meeting_id: &str) -> Result<i64> {
    Ok(c.query_row(
        "SELECT COALESCE(MAX(n)+1,0) FROM (
           SELECT speaker AS n FROM meeting_lines WHERE meeting_id=?1
           UNION ALL SELECT CAST(speaker_key AS INTEGER) FROM meeting_speakers
             WHERE meeting_id=?1 AND speaker_key GLOB '[0-9]*')",
        [meeting_id],
        |r| r.get(0),
    )?)
}
pub fn format_duration(seconds: i64) -> String {
    let s = seconds.max(0);
    format!("{:02}:{:02}", s / 60, s % 60)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn new_line(who: &'static str, text: &str, start: f64) -> NewLine {
        NewLine {
            who,
            text: text.to_owned(),
            start,
            end: start + 1.0,
        }
    }

    #[test]
    fn replace_lines_swaps_the_transcript_and_moves_bookmarks_to_the_nearest_new_line() {
        let db = Database::in_memory().unwrap();
        let c = db.connection();
        let m = start(c, "Retake", "", "", None, MeetingMode::TeamMeeting).unwrap();
        let other = start(c, "Other", "", "", None, MeetingMode::TeamMeeting).unwrap();
        let early = add_line(c, &m, "me", None, "early", 1.0, 2.0).unwrap();
        let late = add_line(c, &m, "them", None, "late", 600.0, 601.0).unwrap();
        let kept = add_line(c, &other, "me", None, "untouched", 1.0, 2.0).unwrap();
        edit_line(c, &early, "early, edited").unwrap();
        set_bookmark(c, &late, true).unwrap();
        set_bookmark(c, &kept, true).unwrap();
        replace_lines(
            c,
            &m,
            &[
                new_line("me", "hello", 0.5),
                new_line("them", "overlapping", 0.8),
                new_line("them", "near the end", 590.0),
            ],
        )
        .unwrap();
        let now = lines(c, &m).unwrap();
        let texts: Vec<&str> = now.iter().map(|l| l.text.as_str()).collect();
        assert_eq!(texts, ["hello", "overlapping", "near the end"]);
        assert!(now.iter().all(|l| !l.edited));
        let marks = bookmarks(c, &m).unwrap();
        assert_eq!(marks.len(), 1);
        assert_eq!(marks[0].text, "near the end");
        assert_eq!(bookmarks(c, &other).unwrap()[0].id, kept);
    }

    fn rowid(c: &Connection, line: &str) -> i64 {
        c.query_row("SELECT rowid FROM meeting_lines WHERE id=?1", [line], |r| {
            r.get(0)
        })
        .unwrap()
    }

    fn chunk(c: &Connection, m: &str, last_line: i64) {
        add_chunk(
            c,
            m,
            &NoteChunk {
                t0: 0.0,
                t1: 10.0,
                last_line,
                body: "old summary".into(),
                ..Default::default()
            },
        )
        .unwrap();
    }

    fn item(c: &Connection, m: &str, text: &str, source_line: Option<i64>) -> String {
        crate::db::items::insert(
            c,
            &crate::db::items::NewItem {
                meeting_id: m,
                series_id: None,
                kind: "action",
                text,
                owner: None,
                due: None,
                source_line,
                origin_item: None,
                is_final: true,
            },
        )
        .unwrap()
    }

    fn items_of(c: &Connection, m: &str) -> Vec<crate::db::items::ItemRecord> {
        crate::db::items::list(c, crate::db::items::Scope::Meeting(m), None).unwrap()
    }

    fn boundary(t: f64, event: &str) -> Boundary {
        Boundary {
            t,
            at_ms: 1_800_000_000_000 + (t * 1000.0) as i64,
            calendar_id: "cal".into(),
            event_id: event.into(),
            ..Default::default()
        }
    }

    fn named(title: &str, series: Option<&str>) -> NewMeeting {
        NewMeeting {
            title: title.into(),
            attendees: vec!["Kiran Rao".into()],
            series_id: series.map(str::to_owned),
            ..Default::default()
        }
    }

    fn count(c: &Connection, sql: &str, m: &str) -> i64 {
        if sql.contains("?1") {
            c.query_row(sql, [m], |r| r.get(0)).unwrap()
        } else {
            c.query_row(sql, [], |r| r.get(0)).unwrap()
        }
    }

    #[test]
    fn deleting_a_meeting_removes_only_its_speaker_names() {
        let db = Database::in_memory().unwrap();
        let c = db.connection();
        let gone = start(c, "Gone", "", "", None, MeetingMode::TeamMeeting).unwrap();
        let kept = start(c, "Kept", "", "", None, MeetingMode::TeamMeeting).unwrap();
        name_speaker(c, &gone, "0", "Ada").unwrap();
        name_speaker(c, &kept, "0", "Bo").unwrap();
        delete(c, &gone).unwrap();
        assert_eq!(speaker_names(c, &kept).unwrap()["0"], "Bo");
        assert!(speaker_names(c, &gone).unwrap().is_empty());
    }

    #[test]
    fn a_line_added_twice_is_stored_once() {
        let database = Database::in_memory().unwrap();
        let c = database.connection();
        let m = start(c, "Call", "", "en", None, Default::default()).unwrap();
        add_line_as(c, "line", &m, "me", None, "first", 1.0, 2.0).unwrap();
        add_line_as(c, "line", &m, "me", None, "again", 3.0, 4.0).unwrap();
        let stored = lines(c, &m).unwrap();
        assert_eq!(stored.len(), 1);
        assert_eq!(stored[0].text, "first");
        assert!(add_line_as(c, "other", "gone", "me", None, "x", 1.0, 2.0).is_err());
    }

    #[test]
    fn next_speaker_counts_lines_and_saved_names() {
        let database = Database::in_memory().unwrap();
        let c = database.connection();
        let m = start(c, "Call", "", "en", None, Default::default()).unwrap();
        assert_eq!(next_speaker(c, &m).unwrap(), 0);
        let name = |key: &str| {
            c.execute(
                "INSERT INTO meeting_speakers(meeting_id,speaker_key,name) VALUES(?1,?2,'Ines')",
                params![m, key],
            )
            .unwrap()
        };
        name("them");
        assert_eq!(next_speaker(c, &m).unwrap(), 0, "not a number");
        add_line(c, &m, "them", None, "x", 0.0, 1.0).unwrap();
        add_line(c, &m, "them", Some(2), "x", 1.0, 2.0).unwrap();
        assert_eq!(next_speaker(c, &m).unwrap(), 3);
        name("10");
        assert_eq!(next_speaker(c, &m).unwrap(), 11);
    }

    #[test]
    fn split_at_moves_each_table_by_time() {
        let db = Database::in_memory().unwrap();
        let c = db.connection();
        let m = start(c, "First", "", "", None, MeetingMode::TeamMeeting).unwrap();
        c.execute(
            "INSERT INTO series(id,name) VALUES('s2','Second series')",
            [],
        )
        .unwrap();
        let before = add_line(c, &m, "them", Some(2), "before", 99.999, 101.0).unwrap();
        let after = add_line(c, &m, "them", Some(2), "after", 100.0, 102.0).unwrap();
        set_bookmark(c, &after, true).unwrap();
        crate::db::repos::typed_notes::add(c, &m, Some(50.0), "early note").unwrap();
        crate::db::repos::typed_notes::add(c, &m, Some(130.0), "late note").unwrap();
        crate::db::repos::typed_notes::add(c, &m, None, "added afterwards").unwrap();
        crate::db::repos::screenshots::add(c, &m, 120.0, "q", "image/png", b"x").unwrap();
        let stay = item(c, &m, "stays", Some(rowid(c, &before)));
        let go = item(c, &m, "moves", Some(rowid(c, &after)));
        let loose = item(c, &m, "no anchor", None);
        c.execute(
            "INSERT INTO meeting_speakers(meeting_id,speaker_key,name) VALUES(?1,'2','Ines')",
            [&m],
        )
        .unwrap();
        c.execute(
            "INSERT INTO conversations(id,title,created_at,updated_at) VALUES('conv','Chat',0,0)",
            [],
        )
        .unwrap();
        c.execute(
            "INSERT INTO meeting_conversations(meeting_id,conversation_id) VALUES(?1,'conv')",
            [&m],
        )
        .unwrap();
        c.execute(
            "INSERT INTO conversation_state(conversation_id,context_json) VALUES('conv','{}')",
            [],
        )
        .unwrap();
        c.execute(
            "INSERT INTO meeting_exports(meeting_id,dir) VALUES(?1,'/x')",
            [&m],
        )
        .unwrap();
        let at = boundary(100.0, "e2").at_ms;
        for (id, ts) in [("m1", at - 1), ("m2", at)] {
            c.execute(
                "INSERT INTO messages(id,conversation_id,role,content,timestamp) VALUES(?1,'conv','user','hi',?2)",
                params![id, ts],
            )
            .unwrap();
        }
        chunk(c, &m, rowid(c, &after));
        c.execute(
            "INSERT INTO meeting_recaps(meeting_id,content,status) VALUES(?1,'old notes','done')",
            [&m],
        )
        .unwrap();
        let made = split_at(
            c,
            &m,
            &[(boundary(100.0, "e2"), named("Second", Some("s2")))],
        )
        .unwrap();
        let n = &made[0];
        let texts = |id: &str| {
            lines(c, id)
                .unwrap()
                .into_iter()
                .map(|l| (l.text, l.start_time))
                .collect::<Vec<_>>()
        };
        assert_eq!(texts(&m), [("before".to_owned(), 99.999)]);
        assert_eq!(texts(n), [("after".to_owned(), 0.0)]);
        assert_eq!(bookmarks(c, n).unwrap().len(), 1);
        assert_eq!(
            count(
                c,
                "SELECT COUNT(*) FROM meeting_typed_notes WHERE meeting_id=?1",
                &m
            ),
            2
        );
        assert_eq!(
            count(
                c,
                "SELECT CAST(t AS INTEGER) FROM meeting_typed_notes WHERE meeting_id=?1",
                n
            ),
            30
        );
        assert_eq!(
            count(
                c,
                "SELECT CAST(taken_at AS INTEGER) FROM meeting_screenshots WHERE meeting_id=?1",
                n
            ),
            20
        );
        let moved: Vec<String> = items_of(c, n).into_iter().map(|i| i.id).collect();
        assert_eq!(moved, std::slice::from_ref(&go));
        assert_eq!(
            count(
                c,
                "SELECT COUNT(*) FROM meeting_items WHERE meeting_id=?1 AND series_id='s2'",
                n
            ),
            1
        );
        let kept: HashSet<String> = items_of(c, &m).into_iter().map(|i| i.id).collect();
        assert_eq!(kept, HashSet::from([stay, loose]));
        assert_eq!(
            count(
                c,
                "SELECT COUNT(*) FROM meeting_speakers WHERE meeting_id=?1",
                n
            ),
            1
        );
        assert_eq!(
            count(
                c,
                "SELECT COUNT(*) FROM messages WHERE conversation_id='conv'",
                "x"
            ),
            1
        );
        assert_eq!(
            count(
                c,
                "SELECT COUNT(*) FROM messages m JOIN meeting_conversations mc ON mc.conversation_id=m.conversation_id WHERE mc.meeting_id=?1",
                n
            ),
            1
        );
        assert_eq!(
            count(
                c,
                "SELECT COUNT(*) FROM meeting_note_chunks WHERE meeting_id=?1",
                &m
            ),
            0,
            "chunks dropped"
        );
        assert_eq!(
            count(
                c,
                "SELECT COUNT(*) FROM meeting_recaps WHERE meeting_id=?1",
                &m
            ),
            1,
            "recap left for Finalize"
        );
        assert_eq!(
            count(
                c,
                "SELECT COUNT(*) FROM meeting_exports WHERE meeting_id=?1",
                &m
            ),
            1,
            "export left for Finalize"
        );
        assert_eq!(
            count(
                c,
                "SELECT COUNT(*) FROM conversation_state s JOIN meeting_conversations mc ON mc.conversation_id=s.conversation_id WHERE mc.meeting_id=?1",
                n
            ),
            1,
            "the chat's state goes with it"
        );
        assert_eq!(attendees(c, n).unwrap(), ["Kiran Rao"]);
        assert_eq!(
            count(
                c,
                "SELECT COUNT(*) FROM meetings WHERE id=?1 AND title='Second' AND series_id='s2'",
                n
            ),
            1
        );
    }

    #[test]
    fn split_at_sets_items_kept_through_per_part() {
        let db = Database::in_memory().unwrap();
        let c = db.connection();
        let m = start(c, "First", "", "", None, MeetingMode::TeamMeeting).unwrap();
        let a = add_line(c, &m, "me", None, "a", 10.0, 11.0).unwrap();
        let b = add_line(c, &m, "me", None, "b", 110.0, 111.0).unwrap();
        let late = add_line(c, &m, "me", None, "c", 120.0, 121.0).unwrap();
        // The rolling passes covered a and b, not c.
        chunk(c, &m, rowid(c, &b));
        let n = split_at(c, &m, &[(boundary(100.0, "e2"), named("Second", None))])
            .unwrap()
            .remove(0);
        assert_eq!(items_kept_through(c, &m).unwrap(), rowid(c, &a));
        assert_eq!(items_kept_through(c, &n).unwrap(), rowid(c, &b));
        assert!(rowid(c, &late) > items_kept_through(c, &n).unwrap());
    }

    #[test]
    fn split_at_rebases_times_and_ends_the_first_meeting() {
        let db = Database::in_memory().unwrap();
        let c = db.connection();
        let m = start(c, "First", "", "", None, MeetingMode::TeamMeeting).unwrap();
        add_line(c, &m, "me", None, "late", 150.0, 155.0).unwrap();
        finish_with_signal(c, &m, 200, Some(1)).unwrap();
        let n = split_at(c, &m, &[(boundary(100.0, "e2"), named("Second", None))])
            .unwrap()
            .remove(0);
        let line = &lines(c, &n).unwrap()[0];
        assert_eq!((line.start_time, line.end_time), (50.0, 55.0));
        assert_eq!(
            count(c, "SELECT duration_seconds FROM meetings WHERE id=?1", &m),
            100
        );
        assert_eq!(
            count(c, "SELECT duration_seconds FROM meetings WHERE id=?1", &n),
            100
        );
        let ended: String = c
            .query_row("SELECT ended_at FROM meetings WHERE id=?1", [&m], |r| {
                r.get(0)
            })
            .unwrap();
        let started: String = c
            .query_row("SELECT started_at FROM meetings WHERE id=?1", [&n], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(ended, started);
    }

    #[test]
    fn split_at_three_parts() {
        let db = Database::in_memory().unwrap();
        let c = db.connection();
        let m = start(c, "First", "", "", None, MeetingMode::TeamMeeting).unwrap();
        for t in [10.0, 110.0, 210.0] {
            add_line(c, &m, "me", None, &format!("at {t}"), t, t + 1.0).unwrap();
        }
        let made = split_at(
            c,
            &m,
            &[
                (boundary(200.0, "e3"), named("Third", None)),
                (boundary(100.0, "e2"), named("Second", None)),
            ],
        )
        .unwrap();
        let only = |id: &str| {
            lines(c, id)
                .unwrap()
                .into_iter()
                .map(|l| (l.text, l.start_time))
                .collect::<Vec<_>>()
        };
        assert_eq!(only(&m), [("at 10".to_owned(), 10.0)]);
        assert_eq!(only(&made[0]), [("at 110".to_owned(), 10.0)]);
        assert_eq!(only(&made[1]), [("at 210".to_owned(), 10.0)]);
    }

    #[test]
    fn split_at_rollback_keeps_everything() {
        let db = Database::in_memory().unwrap();
        let c = db.connection();
        let m = start(c, "First", "", "", None, MeetingMode::TeamMeeting).unwrap();
        let line = add_line(c, &m, "me", None, "late", 150.0, 151.0).unwrap();
        chunk(c, &m, rowid(c, &line));
        add_boundary(c, &m, &boundary(100.0, "e2")).unwrap();
        FAIL_AFTER_SPLIT.with(|f| f.set(true));
        let failed = split_at(c, &m, &[(boundary(100.0, "e2"), named("Second", None))]);
        FAIL_AFTER_SPLIT.with(|f| f.set(false));
        assert!(failed.is_err());
        assert_eq!(lines(c, &m).unwrap().len(), 1);
        assert_eq!(count(c, "SELECT COUNT(*) FROM meetings", "x"), 1);
        assert_eq!(
            count(
                c,
                "SELECT COUNT(*) FROM meeting_note_chunks WHERE meeting_id=?1",
                &m
            ),
            1
        );
        assert_eq!(boundaries(c, &m).unwrap().len(), 1);
        assert!(!is_split(c, &m));
    }

    #[test]
    fn split_at_clears_pending_and_marks_parts() {
        let db = Database::in_memory().unwrap();
        let c = db.connection();
        let m = start(c, "First", "", "", None, MeetingMode::TeamMeeting).unwrap();
        assert!(add_boundary(c, &m, &boundary(100.0, "e2")).unwrap());
        assert!(
            !add_boundary(c, &m, &boundary(101.0, "e2")).unwrap(),
            "same event once"
        );
        assert!(add_boundary(c, &m, &boundary(200.0, "e3")).unwrap());
        remove_boundary(c, &m, "e3").unwrap();
        assert_eq!(boundaries(c, &m).unwrap(), [boundary(100.0, "e2")]);
        let n = split_at(c, &m, &[(boundary(100.0, "e2"), named("Second", None))])
            .unwrap()
            .remove(0);
        assert!(boundaries(c, &m).unwrap().is_empty());
        assert!(is_split(c, &m) && is_split(c, &n));
        let other = start(c, "Other", "", "", None, MeetingMode::TeamMeeting).unwrap();
        assert!(!is_split(c, &other));
    }

    #[test]
    fn replace_lines_clears_note_chunks() {
        let db = Database::in_memory().unwrap();
        let c = db.connection();
        let m = start(c, "Retake", "", "", None, MeetingMode::TeamMeeting).unwrap();
        let other = start(c, "Other", "", "", None, MeetingMode::TeamMeeting).unwrap();
        let line = add_line(c, &m, "me", None, "old", 1.0, 2.0).unwrap();
        chunk(c, &m, rowid(c, &line));
        chunk(c, &other, 0);
        replace_lines(c, &m, &[new_line("me", "new", 1.0)]).unwrap();
        assert!(chunks(c, &m).unwrap().is_empty());
        assert_eq!(chunks(c, &other).unwrap().len(), 1);
    }

    #[test]
    fn replace_lines_keeps_every_item_and_reanchors_it_by_time() {
        let db = Database::in_memory().unwrap();
        let c = db.connection();
        let m = start(c, "Retake", "", "", None, MeetingMode::TeamMeeting).unwrap();
        let early = add_line(c, &m, "me", None, "early", 1.0, 2.0).unwrap();
        let late = add_line(c, &m, "them", None, "late", 300.0, 301.0).unwrap();
        let on_late = item(c, &m, "Ship the build", Some(rowid(c, &late)));
        let on_early = item(c, &m, "Write the notes", Some(rowid(c, &early)));
        let dangling = item(c, &m, "Dangling", Some(999_999));
        let unanchored = item(c, &m, "Unanchored", None);
        crate::db::items::update(
            c,
            &on_early,
            &crate::db::items::ItemPatch {
                status: Some("done".into()),
                ..Default::default()
            },
        )
        .unwrap();
        replace_lines(
            c,
            &m,
            &[
                new_line("them", "near the end", 295.0),
                new_line("me", "at the start", 0.0),
            ],
        )
        .unwrap();
        let now = items_of(c, &m);
        assert_eq!(now.len(), 4);
        let by_id = |id: &str| now.iter().find(|i| i.id == id).unwrap();
        let text_of = |line: &Option<String>| {
            lines(c, &m)
                .unwrap()
                .into_iter()
                .find(|l| Some(&l.id) == line.as_ref())
                .map(|l| l.text)
        };
        assert_eq!(
            text_of(&by_id(&on_late).line).as_deref(),
            Some("near the end")
        );
        assert_eq!(
            text_of(&by_id(&on_early).line).as_deref(),
            Some("at the start")
        );
        assert_eq!(by_id(&on_early).status, "done");
        assert_eq!(by_id(&on_late).text, "Ship the build");
        assert_eq!(by_id(&dangling).source_line, None);
        assert_eq!(by_id(&unanchored).source_line, None);
    }

    #[test]
    fn replace_lines_carries_room_and_speakers_by_overlap() {
        let db = Database::in_memory().unwrap();
        let c = db.connection();
        let m = start(c, "Retake", "", "", None, MeetingMode::TeamMeeting).unwrap();
        add_line(c, &m, "room", None, "aside", 10.0, 14.0).unwrap();
        add_line(c, &m, "me", None, "mine", 14.0, 20.0).unwrap();
        add_line(c, &m, "them", Some(2), "two", 0.0, 5.0).unwrap();
        add_line(c, &m, "them", Some(3), "three", 5.0, 6.0).unwrap();
        add_line(c, &m, "them", Some(4), "tie a", 30.0, 32.0).unwrap();
        add_line(c, &m, "them", Some(5), "tie b", 32.0, 34.0).unwrap();
        add_line(c, &m, "them", None, "unnamed", 50.0, 60.0).unwrap();
        add_line(c, &m, "them", Some(7), "brief", 59.5, 61.0).unwrap();
        let line = |who, start: f64, end: f64| NewLine {
            who,
            text: format!("{who} {start}"),
            start,
            end,
        };
        replace_lines(
            c,
            &m,
            &[
                // Mostly inside the room aside.
                line("me", 11.0, 15.0),
                // Mostly inside "mine".
                line("me", 15.0, 19.0),
                // Overlaps 2 by 4 s and 3 by 1 s.
                line("them", 1.0, 6.0),
                // Equal overlap with 4 and 5: the earlier line wins.
                line("them", 31.0, 33.0),
                // Overlaps the speakerless line most: no speaker.
                line("them", 52.0, 60.5),
                // Touches nothing; speaker 2's line is on the other channel's time only.
                line("them", 100.0, 101.0),
                // Overlaps only `them` lines: the me channel takes nothing from them.
                line("me", 1.0, 4.0),
                // Ends exactly where speaker 2's line starts: zero overlap.
                line("them", -1.0, 0.0),
            ],
        )
        .unwrap();
        let got: Vec<(String, String, Option<i64>)> = lines(c, &m)
            .unwrap()
            .into_iter()
            .map(|l| (l.text, l.who, l.speaker))
            .collect();
        let want = |text: &str, who: &str, speaker: Option<i64>| {
            (text.to_owned(), who.to_owned(), speaker)
        };
        let expected = [
            want("them -1", "them", None),
            want("them 1", "them", Some(2)),
            want("me 1", "me", None),
            want("me 11", "room", None),
            want("me 15", "me", None),
            want("them 31", "them", Some(4)),
            want("them 52", "them", None),
            want("them 100", "them", None),
        ];
        for row in expected {
            assert!(got.contains(&row), "missing {row:?} in {got:?}");
        }
    }

    #[test]
    fn replace_lines_rollback_keeps_chunks_and_item_anchors() {
        let db = Database::in_memory().unwrap();
        let c = db.connection();
        let m = start(c, "Retake", "", "", None, MeetingMode::TeamMeeting).unwrap();
        let line = add_line(c, &m, "me", None, "original", 1.0, 2.0).unwrap();
        let anchor = rowid(c, &line);
        chunk(c, &m, anchor);
        let kept = item(c, &m, "Keep me", Some(anchor));
        FAIL_AFTER_DELETE.with(|f| f.set(true));
        let failed = replace_lines(c, &m, &[new_line("me", "new", 0.0)]);
        FAIL_AFTER_DELETE.with(|f| f.set(false));
        assert!(failed.is_err());
        assert_eq!(chunks(c, &m).unwrap().len(), 1);
        let now = items_of(c, &m);
        assert_eq!(now[0].id, kept);
        assert_eq!(now[0].source_line, Some(anchor));
    }

    #[test]
    fn a_failure_inside_replace_lines_leaves_lines_and_bookmarks() {
        let db = Database::in_memory().unwrap();
        let c = db.connection();
        let m = start(c, "Retake", "", "", None, MeetingMode::TeamMeeting).unwrap();
        let line = add_line(c, &m, "me", None, "original", 1.0, 2.0).unwrap();
        set_bookmark(c, &line, true).unwrap();
        FAIL_AFTER_DELETE.with(|f| f.set(true));
        let failed = replace_lines(c, &m, &[new_line("me", "new", 0.0)]);
        FAIL_AFTER_DELETE.with(|f| f.set(false));
        assert!(failed.is_err());
        assert_eq!(lines(c, &m).unwrap()[0].id, line);
        assert_eq!(bookmarks(c, &m).unwrap()[0].id, line);
    }

    #[test]
    fn series_candidates_filter_mode_candidate_series_and_start() {
        let db = Database::in_memory().unwrap();
        let c = db.connection();
        let team = MeetingMode::TeamMeeting;
        let meeting = start(c, "Comet", "", "", None, team).unwrap();
        let date = get(c, &meeting).unwrap().unwrap().started_at;
        assert_eq!(recurrence(c, &meeting).unwrap(), None);
        set_recurrence(c, &meeting, "rec-comet").unwrap();
        assert_eq!(
            recurrence(c, &meeting).unwrap().as_deref(),
            Some("rec-comet")
        );
        for mode in [
            MeetingMode::Interview,
            MeetingMode::Interviewer,
            MeetingMode::General,
        ] {
            let id = start(c, "Echo", "", "", None, mode).unwrap();
            assert!(!eligible_for_series(c, &id).unwrap());
        }
        let linked = start(c, "Nova", "", "", None, team).unwrap();
        c.execute(
            "INSERT INTO candidates(id,meeting_id) VALUES ('ember',?1),('lunar',NULL)",
            [&linked],
        )
        .unwrap();
        assert!(!eligible_for_series(c, &linked).unwrap());
        assert!(eligible_for_series(c, &meeting).unwrap());
        let series = crate::db::items::series_create(c, "Mica").unwrap();
        start(c, "Quartz", "", "", Some(&series), team).unwrap();
        let old = start(c, "Beryl", "", "", None, team).unwrap();
        c.execute(
            "UPDATE meetings SET started_at='2000-01-01' WHERE id=?1",
            [&old],
        )
        .unwrap();
        assert_eq!(
            series_candidates(c, &date).unwrap(),
            [(meeting, date, Some("rec-comet".into()))]
        );
    }

    #[test]
    fn attendees_round_trip_and_tolerate_missing_or_corrupt_names() {
        let db = Database::in_memory().unwrap();
        let c = db.connection();
        let id = start(c, "", "", "", None, MeetingMode::General).unwrap();
        let names = ["Kiran Rao".to_owned(), "Ann Lee".to_owned()];
        set_attendees(c, &id, &names).unwrap();
        assert_eq!(attendees(c, &id).unwrap(), names);

        set_attendees(c, &id, &[]).unwrap();
        let stored: Option<String> = c
            .query_row("SELECT attendees FROM meetings WHERE id=?1", [&id], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(stored, None);
        assert!(attendees(c, &id).unwrap().is_empty());

        c.execute("UPDATE meetings SET attendees='[' WHERE id=?1", [&id])
            .unwrap();
        assert!(attendees(c, &id).unwrap().is_empty());
    }

    #[test]
    fn recent_corrections_limit_the_newest_eligible_edits() {
        let db = Database::in_memory().unwrap();
        let c = db.connection();
        c.execute_batch(
            "INSERT INTO meetings(id,mode) VALUES ('a','general'),('b','general'),
               ('i','interview'),('j','interviewer'),('k','general');
             INSERT INTO candidates(id,meeting_id) VALUES ('linked','k'),('unlinked',NULL);
             INSERT INTO meeting_lines(id,meeting_id,who,heard,text,edited_at) VALUES
               ('1','a','me','one','first','02'),
               ('2','b','me','two','second','03'),
               ('3','a','me','old','oldest','01'),
               ('4','i','me','x','private','04'),
               ('5','j','me','x','private','05'),
               ('6','k','me','x','private','06'),
               ('7','a','me',NULL,'restored','07');",
        )
        .unwrap();
        assert_eq!(
            recent_corrections(c, 2).unwrap(),
            [
                ("two".into(), "second".into()),
                ("one".into(), "first".into())
            ]
        );
    }

    #[test]
    fn old_english_rows_and_cleared_choices_read_as_no_choice() {
        let db = crate::db::Database::in_memory().unwrap();
        let c = db.connection();
        let id = start(c, "Old", "", "en", None, MeetingMode::General).unwrap();
        assert_eq!(get(c, &id).unwrap().unwrap().language, None);
        c.execute("UPDATE meetings SET language='en' WHERE id=?1", [&id])
            .unwrap();
        assert_eq!(get(c, &id).unwrap().unwrap().language, None);
        assert_eq!(search(c, "", 10).unwrap()[0].language, None);
        set_language(c, &id, "pl").unwrap();
        assert_eq!(
            get(c, &id).unwrap().unwrap().language.as_deref(),
            Some("pl")
        );
        set_language(c, &id, "en").unwrap();
        assert_eq!(
            c.query_row("SELECT language FROM meetings WHERE id=?1", [&id], |r| {
                r.get::<_, String>(0)
            })
            .unwrap(),
            ""
        );
    }
    use crate::db::Database;

    #[test]
    fn capture_reconciliation_preserves_saved_history_and_is_idempotent() {
        let db = Database::in_memory().unwrap();
        let c = db.connection();
        let captured = start(c, "Captured", "", "en", None, MeetingMode::General).unwrap();
        let empty = start(c, "Empty", "", "en", None, MeetingMode::General).unwrap();
        let closed = start(c, "Closed", "", "en", None, MeetingMode::General).unwrap();
        add_line(c, &captured, "them", None, "long line", 1.0, 7.9).unwrap();
        add_line(c, &captured, "me", None, "overlap", 4.0, 5.0).unwrap();
        finish(c, &closed, 15).unwrap();
        let closed_before = get(c, &closed).unwrap();
        c.execute(
            "INSERT INTO meeting_recaps(meeting_id,content,status) VALUES(?1,'indexed recap','ready')",
            [&captured],
        )
        .unwrap();
        c.execute(
            "INSERT INTO notes_fts(meeting_id,body) VALUES(?1,'indexed recap')",
            [&captured],
        )
        .unwrap();
        let recap_before = recap(c, &captured).unwrap();

        assert_eq!(interrupt_open_captures(c).unwrap(), 2);
        assert_eq!(interrupt_open_captures(c).unwrap(), 0);
        let recovered = search(c, "indexed recap", 10).unwrap().pop().unwrap();
        assert_eq!(recovered.id, captured);
        assert!(recovered.capture_interrupted);
        assert_eq!(recovered.ended_at, None);
        assert_eq!(recovered.duration_seconds, 7);
        assert_eq!(recovered.line_count, 2);
        assert_eq!(recap(c, &captured).unwrap(), recap_before);
        let empty = get(c, &empty).unwrap().unwrap();
        assert!(empty.capture_interrupted);
        assert_eq!(empty.ended_at, None);
        assert_eq!(empty.duration_seconds, 0);
        assert_eq!(get(c, &closed).unwrap(), closed_before);

        reopen(c, &captured).unwrap();
        assert!(!get(c, &captured).unwrap().unwrap().capture_interrupted);
        assert_eq!(interrupt_open_captures(c).unwrap(), 1);
        finish(c, &captured, 12).unwrap();
        assert!(!get(c, &captured).unwrap().unwrap().capture_interrupted);
        assert_eq!(interrupt_open_captures(c).unwrap(), 0);
    }

    #[test]
    fn archive_search_and_lifecycle() {
        let database = Database::in_memory().unwrap();
        let c = database.connection();
        let id = start(
            c,
            "Orchid review",
            "Saffron agenda",
            "en",
            None,
            Default::default(),
        )
        .unwrap();
        add_line(c, &id, "me", None, "Piñata %_ shipment", 4.0, 5.0).unwrap();
        add_line(c, &id, "them", Some(1), "Earlier", 1.0, 2.0).unwrap();
        let other = start(c, "Other", "", "en", None, Default::default()).unwrap();
        for q in ["ORCHID", "saffron", "%_", "Piñata"] {
            let found = search(c, q, 10).unwrap();
            assert_eq!(found.len(), 1);
            assert_eq!(found[0].id, id);
        }
        assert!(search(c, "%_missing", 10).unwrap().is_empty());
        assert_eq!(lines(c, &id).unwrap()[0].text, "Earlier");
        assert_eq!(
            list(c, 10)
                .unwrap()
                .iter()
                .find(|m| m.id == id)
                .unwrap()
                .line_count,
            2
        );
        assert!(
            list(c, 10)
                .unwrap()
                .iter()
                .find(|m| m.id == id)
                .unwrap()
                .ended_at
                .is_none()
        );
        finish(c, &id, 75).unwrap();
        let record = list(c, 10)
            .unwrap()
            .into_iter()
            .find(|m| m.id == id)
            .unwrap();
        assert_eq!(record.duration_seconds, 75);
        assert!(record.ended_at.is_some());
        reopen(c, &id).unwrap();
        assert!(
            list(c, 10)
                .unwrap()
                .iter()
                .find(|m| m.id == id)
                .unwrap()
                .ended_at
                .is_none()
        );
        rename(c, &id, "Renamed").unwrap();
        assert_eq!(search(c, "Renamed", 10).unwrap()[0].id, id);
        name_speaker(c, &id, "two", "Ada").unwrap();
        name_speaker(c, &id, "two", "Bea").unwrap();
        assert_eq!(speaker_names(c, &id).unwrap()["two"], "Bea");
        let cutoff = begin_recap(c, &id).unwrap();
        finish_recap(c, &id, Ok(("zebra approval", &cutoff))).unwrap();
        assert_eq!(search(c, "zebra", 10).unwrap()[0].id, id);
        for q in ["'", "+", ")", "NEAR / *"] {
            search(c, q, 10).unwrap();
        }
        let cutoff = begin_recap(c, &id).unwrap();
        finish_recap(c, &id, Ok(("ready text", &cutoff))).unwrap();
        begin_recap(c, &id).unwrap();
        assert_eq!(recap(c, &id).unwrap().unwrap().content, "ready text");
        finish_recap(c, &id, Err("provider failed")).unwrap();
        assert_eq!(recap(c, &id).unwrap().unwrap().status, "failed");
        delete(c, &id).unwrap();
        assert!(lines(c, &id).unwrap().is_empty());
        assert!(search(c, "ready text", 10).unwrap().is_empty());
        assert_eq!(list(c, 10).unwrap()[0].id, other);
        assert!(!finish_recap(c, &id, Ok(("late", &cutoff))).unwrap());
        assert!(recap(c, &id).unwrap().is_none());
    }

    #[test]
    fn bounded_transcript_and_chunks() {
        let database = Database::in_memory().unwrap();
        let c = database.connection();
        let id = start(c, "Session · 09:00", "", "en", None, Default::default()).unwrap();
        for n in 0..1000 {
            let text = format!("line-{n} {}", "界".repeat(500));
            add_line(c, &id, "them", Some(0), &text, n as f64, n as f64 + 1.0).unwrap();
        }
        let excerpt = transcript_excerpt(c, &id, 6000, &BTreeMap::new()).unwrap();
        assert!(excerpt.contains("line-0") && excerpt.contains("line-999"));
        assert!(excerpt.contains("Middle omitted"));
        assert!(!excerpt.contains("line-500"));
        assert!(
            excerpt.chars().count()
                <= 6000
                    + "\n[Middle omitted; excerpts from the start and end]\n"
                        .chars()
                        .count()
        );
        assert_eq!(recent_lines(c, &id, 3).unwrap().len(), 3);
        assert!(
            recent_lines(c, &id, 3).unwrap()[0]
                .text
                .starts_with("line-997")
        );
        assert_eq!(lines(c, &id).unwrap().len(), 1000);
        assert_eq!(untitled(c, 1).unwrap().len(), 1);
        add_chunk(
            c,
            &id,
            &NoteChunk {
                t0: 0.0,
                t1: 1.0,
                last_line: 1,
                body: "summary".into(),
                created_at: String::new(),
                ..Default::default()
            },
        )
        .unwrap();
        let saved_chunks = chunks(c, &id).unwrap();
        assert_eq!(saved_chunks.len(), 1);
        assert!(!saved_chunks[0].created_at.is_empty());
        assert_eq!(lines_after(c, &id, 1).unwrap().len(), 999);
        delete(c, &id).unwrap();
        assert!(chunks(c, &id).unwrap().is_empty());
    }

    #[test]
    fn duration_format() {
        assert_eq!(format_duration(0), "00:00");
        assert_eq!(format_duration(63), "01:03");
        assert_eq!(format_duration(3700), "61:40");
        assert_eq!(format_duration(-42), "00:00");
    }

    #[test]
    fn notes_search_finds_only_the_indexed_meeting_and_delete_removes_it() {
        let database = Database::in_memory().unwrap();
        let c = database.connection();
        let older = start(c, "Old", "", "en", None, Default::default()).unwrap();
        let newer = start(c, "New", "", "en", None, Default::default()).unwrap();
        for (id, body) in [(&older, "maple decision"), (&newer, "cedar decision")] {
            let cutoff = begin_recap(c, id).unwrap();
            finish_recap(c, id, Ok((body, &cutoff))).unwrap();
        }
        let found = search(c, "cedar", 10).unwrap();
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].id, newer);
        for query in ["'", "+", ")", "NEAR / *"] {
            search(c, query, 10).unwrap();
        }
        delete(c, &newer).unwrap();
        assert!(search(c, "cedar", 10).unwrap().is_empty());
        assert_eq!(search(c, "maple", 10).unwrap()[0].id, older);
    }

    #[test]
    fn recent_lines_keep_the_last_three_in_time_order() {
        let database = Database::in_memory().unwrap();
        let c = database.connection();
        let id = start(c, "Call", "", "en", None, Default::default()).unwrap();
        for n in [4, 1, 3, 2] {
            add_line(
                c,
                &id,
                "them",
                None,
                &format!("utterance {n}"),
                n as f64,
                n as f64,
            )
            .unwrap();
        }
        let recent = recent_lines(c, &id, 3).unwrap();
        assert_eq!(
            recent
                .iter()
                .map(|line| line.text.as_str())
                .collect::<Vec<_>>(),
            ["utterance 2", "utterance 3", "utterance 4"]
        );
        assert_eq!(lines(c, &id).unwrap().len(), 4);
    }

    #[test]
    fn renamed_meeting_and_replaced_speaker_are_visible() {
        let database = Database::in_memory().unwrap();
        let c = database.connection();
        let id = start(c, "Before", "", "en", None, Default::default()).unwrap();
        rename(c, &id, "After").unwrap();
        let listed = list(c, 10).unwrap();
        assert_eq!(listed[0].title, "After");
        name_speaker(c, &id, "speaker-a", "Mira").unwrap();
        let first_ts = changed_at(c, &id).unwrap().unwrap();
        name_speaker(c, &id, "speaker-a", "Nora").unwrap();
        let second_ts = changed_at(c, &id).unwrap().unwrap();
        assert!(second_ts >= first_ts);
        let names = speaker_names(c, &id).unwrap();
        assert_eq!(names.len(), 1);
        assert_eq!(names["speaker-a"], "Nora");
        name_speaker(c, &id, "speaker-a", "  ").unwrap();
        assert!(speaker_names(c, &id).unwrap().is_empty());
        // Clearing a name is a rename too: notes written before it are stale.
        assert!(changed_at(c, &id).unwrap().unwrap() >= second_ts);
    }

    #[test]
    fn edit_line_keeps_the_first_heard_text_and_reverts() {
        let database = Database::in_memory().unwrap();
        let c = database.connection();
        let m = start(c, "T", "", "en", None, Default::default()).unwrap();
        let l = add_line(c, &m, "them", None, "Anna", 0.0, 1.0).unwrap();
        let first = edit_line(c, &l, "Hannah").unwrap().unwrap();
        assert_eq!(
            (
                first.meeting_id.as_str(),
                first.text.as_str(),
                first.heard.as_deref()
            ),
            (m.as_str(), "Hannah", Some("Anna"))
        );
        let second = edit_line(c, &l, "Hanna").unwrap().unwrap();
        assert_eq!(second.heard.as_deref(), Some("Anna"));
        let back = edit_line(c, &l, "Anna").unwrap().unwrap();
        assert_eq!(back.heard, None);
        let rec = &lines(c, &m).unwrap()[0];
        assert_eq!(
            (rec.text.as_str(), rec.heard.as_deref(), rec.edited),
            ("Anna", None, true)
        );
        assert!(edit_line(c, "nope", "x").unwrap().is_none());
    }

    #[test]
    fn changed_at_is_the_later_of_renames_and_edits() {
        let database = Database::in_memory().unwrap();
        let c = database.connection();
        let m = start(c, "T", "", "en", None, Default::default()).unwrap();
        let l = add_line(c, &m, "them", None, "a", 0.0, 1.0).unwrap();
        assert_eq!(changed_at(c, &m).unwrap(), None);
        edit_line(c, &l, "b").unwrap();
        let edited = changed_at(c, &m).unwrap().unwrap();
        c.execute(
            "UPDATE meeting_lines SET edited_at='2000-01-01 00:00:00.000' WHERE id=?1",
            [&l],
        )
        .unwrap();
        name_speaker(c, &m, "0", "Ada").unwrap();
        let renamed = changed_at(c, &m).unwrap().unwrap();
        assert!(renamed >= edited && renamed.as_str() > "2000-01-01 00:00:00.000");
        edit_line(c, &l, "c").unwrap();
        assert!(changed_at(c, &m).unwrap().unwrap() >= renamed);
    }

    #[test]
    fn bookmarks_follow_the_line_and_cascade() {
        let database = Database::in_memory().unwrap();
        let c = database.connection();
        let m = start(c, "T", "", "en", None, Default::default()).unwrap();
        let late = add_line(c, &m, "them", None, "late", 5.0, 6.0).unwrap();
        let early = add_line(c, &m, "me", None, "early", 1.0, 2.0).unwrap();
        assert!(!set_bookmark(c, "nope", true).unwrap());
        assert!(set_bookmark(c, &late, true).unwrap());
        assert!(set_bookmark(c, &late, true).unwrap());
        assert!(set_bookmark(c, &early, true).unwrap());
        let ids = bookmarked_ids(c, &m).unwrap();
        assert_eq!(ids.len(), 2);
        let texts: Vec<_> = bookmarks(c, &m)
            .unwrap()
            .into_iter()
            .map(|l| l.text)
            .collect();
        assert_eq!(texts, ["early", "late"]);
        assert!(set_bookmark(c, &early, false).unwrap());
        assert_eq!(bookmarked_ids(c, &m).unwrap().len(), 1);
        delete(c, &m).unwrap();
        let left: i64 = c
            .query_row("SELECT COUNT(*) FROM line_bookmarks", [], |r| r.get(0))
            .unwrap();
        assert_eq!(left, 0);
    }

    #[test]
    fn an_edit_after_its_chunk_was_read_is_detected() {
        let database = Database::in_memory().unwrap();
        let c = database.connection();
        let m = start(c, "T", "", "en", None, Default::default()).unwrap();
        let first = add_line(c, &m, "them", None, "one", 0.0, 1.0).unwrap();
        let row = |id: &str| -> i64 {
            c.query_row("SELECT rowid FROM meeting_lines WHERE id=?1", [id], |r| {
                r.get(0)
            })
            .unwrap()
        };
        let second = add_line(c, &m, "them", None, "two", 1.0, 2.0).unwrap();
        for (line, read_at) in [
            (&first, "2026-11-04 10:00:00.000"),
            (&second, "2026-11-04 10:00:00.000"),
        ] {
            add_chunk(
                c,
                &m,
                &NoteChunk {
                    last_line: row(line),
                    body: "b".into(),
                    read_at: Some(read_at.into()),
                    ..Default::default()
                },
            )
            .unwrap();
        }
        assert!(!edited_after_chunk(c, &m).unwrap());
        // A correction older than the chunk's read time is already in it.
        c.execute(
            "UPDATE meeting_lines SET edited_at='2026-11-04 09:59:59.999' WHERE id=?1",
            [&second],
        )
        .unwrap();
        assert!(!edited_after_chunk(c, &m).unwrap());
        // One at or after the read time is not, whichever chunk covers it.
        c.execute(
            "UPDATE meeting_lines SET edited_at='2026-11-04 10:00:00.000' WHERE id=?1",
            [&second],
        )
        .unwrap();
        assert!(edited_after_chunk(c, &m).unwrap());
    }

    #[test]
    fn chunk_and_recap_remember_when_they_were_read() {
        let database = Database::in_memory().unwrap();
        let c = database.connection();
        let m = start(c, "T", "", "en", None, Default::default()).unwrap();
        add_chunk(
            c,
            &m,
            &NoteChunk {
                body: "old".into(),
                read_at: Some("2020-01-01 00:00:00.000".into()),
                ..Default::default()
            },
        )
        .unwrap();
        let chunk = chunks(c, &m).unwrap().remove(0);
        assert_eq!(chunk.read_at.as_deref(), Some("2020-01-01 00:00:00.000"));
        update_chunk_body(c, chunk.id, "new", "2021-01-01 00:00:00.000").unwrap();
        let chunk = chunks(c, &m).unwrap().remove(0);
        assert_eq!(
            (chunk.body.as_str(), chunk.read_at.as_deref()),
            ("new", Some("2021-01-01 00:00:00.000"))
        );
        let first = begin_recap(c, &m).unwrap();
        assert_eq!(first.len(), 23);
        assert!(recap(c, &m).unwrap().unwrap().read_at.is_none());
        finish_recap(c, &m, Ok(("saved", "2000-01-01 00:00:00.000"))).unwrap();
        begin_recap(c, &m).unwrap();
        assert_eq!(
            recap(c, &m).unwrap().unwrap().read_at.as_deref(),
            Some("2000-01-01 00:00:00.000")
        );
    }

    #[test]
    fn untitled_limit_applies_before_skipping_short_transcripts() {
        let database = Database::in_memory().unwrap();
        let c = database.connection();
        let ready = start(c, "Session · 10:00", "", "en", None, Default::default()).unwrap();
        add_line(c, &ready, "me", None, "first", 0.0, 1.0).unwrap();
        add_line(c, &ready, "them", None, "second", 1.0, 2.0).unwrap();
        let short = start(c, "Session · 10:01", "", "en", None, Default::default()).unwrap();
        add_line(c, &short, "me", None, "only", 0.0, 1.0).unwrap();
        assert!(untitled(c, 1).unwrap().is_empty());
        let eligible = untitled(c, 2).unwrap();
        assert_eq!(eligible.len(), 1);
        assert_eq!(eligible[0].0, ready);
        assert_eq!(eligible[0].1, "You: first\nThem: second\n");
    }

    /// A meeting with ready notes "alpha generated" (#151).
    fn edited_meeting(c: &Connection) -> String {
        let id = start(c, "Edit me", "", "en", None, Default::default()).unwrap();
        let cutoff = begin_recap(c, &id).unwrap();
        finish_recap(c, &id, Ok(("alpha generated", &cutoff))).unwrap();
        id
    }

    fn found(c: &Connection, word: &str) -> bool {
        !search(c, word, 10).unwrap().is_empty()
    }

    #[test]
    fn an_edit_replaces_the_notes_and_their_search_and_keeps_the_generated_text() {
        let db = Database::in_memory().unwrap();
        let c = db.connection();
        let id = edited_meeting(c);
        assert!(edit_recap(c, &id, "bravo edited").unwrap());
        let r = recap(c, &id).unwrap().unwrap();
        assert_eq!(r.content, "bravo edited");
        assert_eq!(r.generated.as_deref(), Some("alpha generated"));
        assert!(r.edited_at.is_some());
        assert!(found(c, "bravo") && !found(c, "alpha"));
        // A second edit keeps the first generated text.
        edit_recap(c, &id, "charlie edited").unwrap();
        let r = recap(c, &id).unwrap().unwrap();
        assert_eq!(r.generated.as_deref(), Some("alpha generated"));
        // Revert to generated.
        assert!(restore_recap(c, &id, RestoreTo::Generated).unwrap());
        let r = recap(c, &id).unwrap().unwrap();
        assert_eq!(
            (r.content.as_str(), r.generated, r.edited_at),
            ("alpha generated", None, None)
        );
        assert!(found(c, "alpha") && !found(c, "charlie"));
        assert!(!restore_recap(c, &id, RestoreTo::Generated).unwrap());
        assert!(!restore_recap(c, &id, RestoreTo::Edit).unwrap());
    }

    #[test]
    fn generated_notes_over_an_edit_keep_it_for_undo_and_revert_still_works() {
        let db = Database::in_memory().unwrap();
        let c = db.connection();
        let id = edited_meeting(c);
        edit_recap(c, &id, "bravo edited").unwrap();
        let cutoff = begin_recap(c, &id).unwrap();
        // A failed generation keeps the edit untouched.
        finish_recap(c, &id, Err("provider failed")).unwrap();
        let r = recap(c, &id).unwrap().unwrap();
        assert_eq!(
            (r.content.as_str(), r.replaced_edit.as_deref()),
            ("bravo edited", None)
        );
        assert!(r.edited_at.is_some());
        finish_recap(c, &id, Ok(("delta generated", &cutoff))).unwrap();
        let r = recap(c, &id).unwrap().unwrap();
        assert_eq!(r.content, "delta generated");
        assert_eq!(r.replaced_edit.as_deref(), Some("bravo edited"));
        assert_eq!((r.generated, r.edited_at), (None, None));
        assert!(found(c, "delta"));
        // Undo brings the edit back and keeps the newest generated text for Revert.
        assert!(restore_recap(c, &id, RestoreTo::Edit).unwrap());
        let r = recap(c, &id).unwrap().unwrap();
        assert_eq!(r.content, "bravo edited");
        assert_eq!(r.generated.as_deref(), Some("delta generated"));
        assert!(r.edited_at.is_some() && r.replaced_edit.is_none());
        assert!(found(c, "bravo") && !found(c, "delta"));
        assert!(restore_recap(c, &id, RestoreTo::Generated).unwrap());
        assert_eq!(recap(c, &id).unwrap().unwrap().content, "delta generated");
    }

    #[test]
    fn a_fresh_edit_drops_an_older_undo() {
        let db = Database::in_memory().unwrap();
        let c = db.connection();
        let id = edited_meeting(c);
        edit_recap(c, &id, "bravo edited").unwrap();
        let cutoff = begin_recap(c, &id).unwrap();
        finish_recap(c, &id, Ok(("delta generated", &cutoff))).unwrap();
        edit_recap(c, &id, "echo edited").unwrap();
        let r = recap(c, &id).unwrap().unwrap();
        assert_eq!(r.replaced_edit, None);
        assert_eq!(r.generated.as_deref(), Some("delta generated"));
        assert!(!restore_recap(c, &id, RestoreTo::Edit).unwrap());
        assert_eq!(recap(c, &id).unwrap().unwrap().content, "echo edited");
    }

    #[test]
    fn saving_the_regenerated_text_unchanged_keeps_undo() {
        let db = Database::in_memory().unwrap();
        let c = db.connection();
        let id = edited_meeting(c);
        edit_recap(c, &id, "bravo edited").unwrap();
        let cutoff = begin_recap(c, &id).unwrap();
        finish_recap(c, &id, Ok(("delta generated", &cutoff))).unwrap();
        assert!(edit_recap(c, &id, "delta generated").unwrap());
        let r = recap(c, &id).unwrap().unwrap();
        assert_eq!(
            (r.replaced_edit.as_deref(), r.edited_at),
            (Some("bravo edited"), None)
        );
        assert!(restore_recap(c, &id, RestoreTo::Edit).unwrap());
        assert_eq!(recap(c, &id).unwrap().unwrap().content, "bravo edited");
    }

    #[test]
    fn only_ready_notes_can_be_edited() {
        let db = Database::in_memory().unwrap();
        let c = db.connection();
        let id = start(c, "No notes", "", "en", None, Default::default()).unwrap();
        assert!(!edit_recap(c, &id, "x").unwrap());
        begin_recap(c, &id).unwrap();
        assert!(!edit_recap(c, &id, "x").unwrap());
    }

    #[test]
    fn recap_retries_keep_previous_content_until_a_new_result() {
        let database = Database::in_memory().unwrap();
        let c = database.connection();
        let id = start(c, "Review", "", "en", None, Default::default()).unwrap();
        assert!(recap(c, &id).unwrap().is_none());
        let first = begin_recap(c, &id).unwrap();
        assert_eq!(recap(c, &id).unwrap().unwrap().status, "pending");
        finish_recap(c, &id, Ok(("first pass", &first))).unwrap();
        let saved = recap(c, &id).unwrap().unwrap();
        begin_recap(c, &id).unwrap();
        let r = recap(c, &id).unwrap().unwrap();
        assert_eq!(
            (r.content.as_str(), r.status.as_str(), r.error.as_str()),
            ("first pass", "pending", "")
        );
        finish_recap(c, &id, Err("timeout")).unwrap();
        let r = recap(c, &id).unwrap().unwrap();
        assert_eq!(
            (r.content.as_str(), r.status.as_str(), r.error.as_str()),
            ("first pass", "failed", "timeout")
        );
        assert_eq!(r.read_at, saved.read_at);
        assert_eq!(r.updated_at, saved.updated_at);
        assert_eq!(search(c, "first pass", 10).unwrap()[0].id, id);
        assert!(!finish_recap(c, "absent", Ok(("late", &first))).unwrap());
        assert!(recap(c, "absent").unwrap().is_none());
        finish_recap(c, &id, Err("")).unwrap();
        assert_eq!(recap(c, &id).unwrap().unwrap().status, "failed");
    }

    #[test]
    fn failed_recap_index_write_rolls_back_body_and_cutoff() {
        let database = Database::in_memory().unwrap();
        let c = database.connection();
        let id = start(c, "Review", "", "en", None, Default::default()).unwrap();
        c.execute_batch(
            "DROP TABLE notes_fts;
            CREATE TABLE notes_fts(meeting_id TEXT, body TEXT CHECK(body != 'replacement'));",
        )
        .unwrap();
        let first = begin_recap(c, &id).unwrap();
        finish_recap(c, &id, Ok(("original", &first))).unwrap();
        begin_recap(c, &id).unwrap();
        let before = recap(c, &id).unwrap();
        assert!(finish_recap(c, &id, Ok(("replacement", "later"))).is_err());
        assert_eq!(recap(c, &id).unwrap(), before);
        let body: String = c
            .query_row("SELECT body FROM notes_fts", [], |r| r.get(0))
            .unwrap();
        assert_eq!(body, "original");
    }

    #[test]
    fn format_lines_uses_app_speaker_labels() {
        let utterances = [
            LineRecord {
                id: "1".into(),
                who: "me".into(),
                speaker: Some(9),
                text: "hello".into(),
                start_time: 0.0,
                end_time: 1.0,
                heard: None,
                edited: false,
            },
            LineRecord {
                id: "2".into(),
                who: "other".into(),
                speaker: None,
                text: "welcome".into(),
                start_time: 1.0,
                end_time: 2.0,
                heard: None,
                edited: false,
            },
            LineRecord {
                id: "3".into(),
                who: "other".into(),
                speaker: Some(2),
                text: "next".into(),
                start_time: 2.0,
                end_time: 3.0,
                heard: None,
                edited: false,
            },
            LineRecord {
                id: "4".into(),
                who: "room".into(),
                speaker: Some(0),
                text: "passing by".into(),
                start_time: 3.0,
                end_time: 4.0,
                heard: None,
                edited: false,
            },
        ];
        assert_eq!(
            format_lines(&utterances, &BTreeMap::new()),
            "You: hello\nThem: welcome\nSpeaker 3: next\nSomeone in the room: passing by\n"
        );
        let mut names = BTreeMap::new();
        names.insert("2".into(), "Ada".into());
        names.insert("them".into(), "Panel".into());
        assert_eq!(label(&names, "me", Some(2)), "You");
        assert_eq!(label(&names, "room", Some(2)), "Someone in the room");
        assert_eq!(label(&names, "them", Some(2)), "Ada");
        assert_eq!(label(&names, "them", Some(0)), "Speaker 1");
        assert_eq!(label(&names, "them", None), "Panel");
        assert_eq!(label(&BTreeMap::new(), "them", None), "Them");
        assert_eq!(
            format_lines(&utterances, &names),
            "You: hello\nPanel: welcome\nAda: next\nSomeone in the room: passing by\n"
        );
        let database = Database::in_memory().unwrap();
        let c = database.connection();
        let id = start(c, "Named", "", "en", None, Default::default()).unwrap();
        add_line(c, &id, "them", Some(2), "from ada", 0.0, 1.0).unwrap();
        add_line(c, &id, "them", None, "from panel", 1.0, 2.0).unwrap();
        add_line(c, &id, "them", Some(0), "from one", 2.0, 3.0).unwrap();
        assert_eq!(
            transcript_excerpt(c, &id, 6000, &names).unwrap(),
            "Ada: from ada\nPanel: from panel\nSpeaker 1: from one\n"
        );
    }

    #[test]
    fn discardable_rule() {
        let db = Database::in_memory().unwrap();
        let c = db.connection();
        let short = |mode| {
            let id = start(c, "Orbit", "", "", None, mode).unwrap();
            finish(c, &id, 30).unwrap();
            id
        };
        let id = short(MeetingMode::General);
        // NULL (recorded before the signal column) is never discardable.
        assert!(!discardable(c, &id).unwrap());
        set_signal(c, &id, false).unwrap();
        assert!(discardable(c, &id).unwrap());
        raise_signal(c, &id).unwrap();
        assert!(!discardable(c, &id).unwrap());

        // Long and many lines: kept. Either short bound alone makes it discardable.
        let long = short(MeetingMode::TeamMeeting);
        set_signal(c, &long, false).unwrap();
        finish(c, &long, DISCARD_SECONDS).unwrap();
        for i in 0..DISCARD_LINES {
            add_line(
                c,
                &long,
                "them",
                None,
                "Hello there",
                i as f64,
                i as f64 + 1.0,
            )
            .unwrap();
        }
        assert!(!discardable(c, &long).unwrap());
        finish(c, &long, DISCARD_SECONDS - 1).unwrap();
        assert!(discardable(c, &long).unwrap());

        // Unfinished meetings are not discardable.
        let open = start(c, "Open", "", "", None, MeetingMode::General).unwrap();
        set_signal(c, &open, false).unwrap();
        assert!(!discardable(c, &open).unwrap());

        for mode in [MeetingMode::Interviewer, MeetingMode::Interview] {
            let id = short(mode);
            set_signal(c, &id, false).unwrap();
            assert!(!discardable(c, &id).unwrap());
        }
        let linked = short(MeetingMode::General);
        set_signal(c, &linked, false).unwrap();
        c.execute(
            "INSERT INTO candidates(id,meeting_id) VALUES ('ember',?1)",
            [&linked],
        )
        .unwrap();
        assert!(!discardable(c, &linked).unwrap());
    }

    #[test]
    fn search_ignores_lower_case_and_capitals_of_all_letters() {
        let db = Database::in_memory().unwrap();
        let c = db.connection();
        let id = start(c, "Orbit", "", "en", None, MeetingMode::General).unwrap();
        for text in ["Åse takes the ØSTERS task", "ΟΔΟΣ", "ΠΡΟΟΔΟΣΑ"] {
            add_line(c, &id, "them", None, text, 1.0, 2.0).unwrap();
        }
        let hits = |q: &str| {
            (
                search(c, q, 10).unwrap().len(),
                search_lines(c, q, None, 10, false).unwrap().len(),
            )
        };
        let found = ["ase", "ΟΔΟΣ", "åse", "østers", "οδος"].map(|q| (q, hits(q)));
        assert_eq!(
            found,
            [
                ("ase", (0, 0)),
                ("ΟΔΟΣ", (1, 2)),
                ("åse", (1, 1)),
                ("østers", (1, 1)),
                ("οδος", (1, 2)),
            ]
        );
    }

    #[test]
    #[ignore = "timing for #209, run by hand"]
    fn search_cost() {
        let db = Database::in_memory().unwrap();
        let c = db.connection();
        let found = ["basalt", "cobalt", "marble", "quartz"];
        let absent = ["granite", "obsidian", "pumice", "feldspar"];
        let tx = c.unchecked_transaction().unwrap();
        for m in 0..500 {
            let id = start(c, "Orbit", "", "en", None, MeetingMode::General).unwrap();
            for l in 0..1000 {
                let text = match found.get(m % 25) {
                    Some(word) if l == 500 => {
                        format!("The crew put the {word} sample on the shelf and wrote its number on the list")
                    }
                    _ if l % 4 == 0 => {
                        "På mötet gick alla igenom øvelsen och skrev en kort lista för nästa omgång".into()
                    }
                    _ => {
                        "The crew checked the harbour lights and wrote a short list for the next round".into()
                    }
                };
                add_line(c, &id, "them", None, &text, l as f64, l as f64 + 1.0).unwrap();
            }
        }
        tx.commit().unwrap();

        let clock = std::time::Instant::now();
        let hits = search(c, absent[0], 500).unwrap();
        let one = clock.elapsed().as_millis();
        assert!(hits.is_empty());

        // The searches of `meetings_ask`.
        let words = [found, absent].concat();
        let clock = std::time::Instant::now();
        let mut meetings = Vec::new();
        for word in &words {
            meetings.extend(search(c, word, 500).unwrap());
        }
        let mut lines = 0;
        for m in meetings.iter().take(12) {
            for word in &words {
                lines += search_lines(c, word, Some(&m.id), 8, false).unwrap().len();
            }
        }
        let eight = clock.elapsed().as_millis();
        assert_eq!((meetings.len(), lines), (80, 12));

        println!("search_cost one word: {one} ms");
        println!("search_cost eight words: {eight} ms");
    }
}
