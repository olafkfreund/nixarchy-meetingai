//! Notes the user types during or after a meeting (#128); they anchor the generated notes.

use rusqlite::{Connection, OptionalExtension, params};
use serde::Serialize;

use crate::db::{DbError, Result};

pub const MAX_CHARS: usize = 500;
pub const MAX_PER_MEETING: i64 = 200;

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct TypedNote {
    pub id: i64,
    /// Transcript time in seconds; `None` = added after the meeting.
    pub t: Option<f64>,
    pub text: String,
}

fn checked(text: &str) -> Result<&str> {
    let text = text.trim();
    if text.is_empty() {
        return Err(DbError::Storage("The note is empty."));
    }
    if text.chars().count() > MAX_CHARS {
        return Err(DbError::Storage("A note can be at most 500 characters."));
    }
    Ok(text)
}

pub fn add(c: &Connection, meeting_id: &str, t: Option<f64>, text: &str) -> Result<i64> {
    let text = checked(text)?;
    let live: i64 = c.query_row(
        "SELECT COUNT(*) FROM meeting_typed_notes WHERE meeting_id=?1 AND deleted=0",
        [meeting_id],
        |r| r.get(0),
    )?;
    if live >= MAX_PER_MEETING {
        return Err(DbError::Storage("A meeting can hold at most 200 notes."));
    }
    c.execute(
        "INSERT INTO meeting_typed_notes(meeting_id,t,text) VALUES(?1,?2,?3)",
        params![meeting_id, t, text],
    )?;
    Ok(c.last_insert_rowid())
}

pub fn list(c: &Connection, meeting_id: &str) -> Result<Vec<TypedNote>> {
    let mut s = c.prepare(
        "SELECT id,t,text FROM meeting_typed_notes WHERE meeting_id=?1 AND deleted=0
         ORDER BY t IS NULL, t, id",
    )?;
    Ok(s.query_map([meeting_id], |r| {
        Ok(TypedNote {
            id: r.get(0)?,
            t: r.get(1)?,
            text: r.get(2)?,
        })
    })?
    .collect::<std::result::Result<_, _>>()?)
}

/// The meeting a note that is not deleted belongs to.
pub fn meeting_of(c: &Connection, id: i64) -> Result<Option<String>> {
    Ok(c.query_row(
        "SELECT meeting_id FROM meeting_typed_notes WHERE id=?1 AND deleted=0",
        [id],
        |r| r.get(0),
    )
    .optional()?)
}

/// Returns the note's meeting.
pub fn edit(c: &Connection, id: i64, text: &str) -> Result<String> {
    let text = checked(text)?;
    let meeting = meeting_of(c, id)?.ok_or(DbError::Storage("That note no longer exists."))?;
    c.execute(
        "UPDATE meeting_typed_notes SET text=?2,updated_at=strftime('%Y-%m-%d %H:%M:%f','now')
         WHERE id=?1",
        params![id, text],
    )?;
    Ok(meeting)
}

/// Soft delete: the row keeps a timestamp so `changed_at` sees it, and nothing else. Returns the meeting.
pub fn delete(c: &Connection, id: i64) -> Result<String> {
    let meeting = meeting_of(c, id)?.ok_or(DbError::Storage("That note no longer exists."))?;
    c.execute(
        "UPDATE meeting_typed_notes SET text='',deleted=1,updated_at=strftime('%Y-%m-%d %H:%M:%f','now')
         WHERE id=?1",
        [id],
    )?;
    Ok(meeting)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::{Database, meetings};

    fn meeting(c: &Connection) -> String {
        meetings::start(c, "One", "", "en", None, Default::default()).unwrap()
    }

    #[test]
    fn add_list_edit_and_order() {
        let db = Database::in_memory().unwrap();
        let c = db.connection();
        let m = meeting(c);
        let late = add(c, &m, None, "  after the call ").unwrap();
        let b = add(c, &m, Some(30.0), "ship on Friday").unwrap();
        let a = add(c, &m, Some(5.0), "owner is Dev 2").unwrap();
        let got: Vec<_> = list(c, &m).unwrap().into_iter().map(|n| n.id).collect();
        assert_eq!(got, [a, b, late]);
        assert_eq!(list(c, &m).unwrap()[2].text, "after the call");
        assert_eq!(edit(c, b, "ship on Monday").unwrap(), m);
        assert_eq!(list(c, &m).unwrap()[1].text, "ship on Monday");
        assert!(add(c, &m, None, "   ").is_err());
    }

    #[test]
    fn limits_apply_to_add_and_edit() {
        let db = Database::in_memory().unwrap();
        let c = db.connection();
        let m = meeting(c);
        let long = "x".repeat(MAX_CHARS + 1);
        assert!(add(c, &m, None, &long).is_err());
        let id = add(c, &m, None, &"x".repeat(MAX_CHARS)).unwrap();
        assert!(edit(c, id, &long).is_err());
        for _ in 1..MAX_PER_MEETING {
            add(c, &m, None, "n").unwrap();
        }
        assert!(add(c, &m, None, "one too many").is_err());
        // A delete frees a slot.
        delete(c, id).unwrap();
        add(c, &m, None, "fits again").unwrap();
    }

    #[test]
    fn delete_hides_clears_and_blocks_edits() {
        let db = Database::in_memory().unwrap();
        let c = db.connection();
        let m = meeting(c);
        let id = add(c, &m, Some(1.0), "ship on Friday").unwrap();
        assert_eq!(delete(c, id).unwrap(), m);
        assert!(list(c, &m).unwrap().is_empty());
        let text: String = c
            .query_row(
                "SELECT text FROM meeting_typed_notes WHERE id=?1",
                [id],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(text, "");
        assert!(edit(c, id, "back").is_err());
        assert!(delete(c, id).is_err());
    }

    #[test]
    fn meeting_delete_cascades() {
        let db = Database::in_memory().unwrap();
        let c = db.connection();
        let m = meeting(c);
        add(c, &m, None, "ship on Friday").unwrap();
        meetings::delete(c, &m).unwrap();
        let n: i64 = c
            .query_row("SELECT COUNT(*) FROM meeting_typed_notes", [], |r| r.get(0))
            .unwrap();
        assert_eq!(n, 0);
    }

    #[test]
    fn changed_at_follows_every_note_change_within_the_same_second() {
        let db = Database::in_memory().unwrap();
        let c = db.connection();
        let m = meeting(c);
        let cutoff = || -> String {
            c.query_row("SELECT strftime('%Y-%m-%d %H:%M:%f','now')", [], |r| {
                r.get(0)
            })
            .unwrap()
        };
        let later = |before: &str| {
            let changed = meetings::changed_at(c, &m).unwrap().unwrap();
            assert!(changed.as_str() >= before, "{changed} < {before}");
        };
        let before = cutoff();
        let id = add(c, &m, None, "ship on Friday").unwrap();
        later(&before);
        let before = cutoff();
        edit(c, id, "ship on Monday").unwrap();
        later(&before);
        let before = cutoff();
        delete(c, id).unwrap();
        later(&before);
    }
}
