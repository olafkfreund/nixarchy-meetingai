//! Recipes (#129): saved prompts the user runs against a meeting.

use rusqlite::{Connection, OptionalExtension, params};
use serde::Serialize;

use crate::db::seed::DEFAULT_RECIPES;
use crate::db::{DbError, Result, settings};

pub const MAX_NAME: usize = 60;
pub const MAX_PROMPT: usize = 4000;
pub const MAX_RECIPES: i64 = 50;
const SEEDED: &str = "recipes_seeded";

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Recipe {
    pub id: i64,
    pub name: String,
    pub prompt: String,
    pub builtin: Option<String>,
}

fn row(r: &rusqlite::Row) -> rusqlite::Result<Recipe> {
    Ok(Recipe {
        id: r.get(0)?,
        name: r.get(1)?,
        prompt: r.get(2)?,
        builtin: r.get(3)?,
    })
}

pub fn list(c: &Connection) -> Result<Vec<Recipe>> {
    let mut s = c.prepare(
        "SELECT id,name,prompt,builtin FROM recipes ORDER BY builtin IS NULL, position, id",
    )?;
    Ok(s.query_map([], row)?
        .collect::<std::result::Result<_, _>>()?)
}

pub fn get(c: &Connection, id: i64) -> Result<Option<Recipe>> {
    Ok(c.query_row(
        "SELECT id,name,prompt,builtin FROM recipes WHERE id=?1",
        [id],
        row,
    )
    .optional()?)
}

/// Creates (`id` None) or updates a recipe. Returns its id.
pub fn save(c: &Connection, id: Option<i64>, name: &str, prompt: &str) -> Result<i64> {
    let (name, prompt) = (name.trim(), prompt.trim());
    if name.is_empty() || prompt.is_empty() {
        return Err(DbError::Storage("A recipe needs a name and a prompt."));
    }
    if name.chars().count() > MAX_NAME {
        return Err(DbError::Storage(
            "A recipe name can be at most 60 characters.",
        ));
    }
    if prompt.chars().count() > MAX_PROMPT {
        return Err(DbError::Storage(
            "A recipe prompt can be at most 4,000 characters.",
        ));
    }
    if let Some(id) = id {
        let n = c.execute(
            "UPDATE recipes SET name=?2,prompt=?3,updated_at=datetime('now') WHERE id=?1",
            params![id, name, prompt],
        )?;
        if n == 0 {
            return Err(DbError::Storage("That recipe no longer exists."));
        }
        return Ok(id);
    }
    // Room is kept for every deleted shipped recipe, so Restore defaults never goes over the limit.
    let count: i64 = c.query_row("SELECT COUNT(*) FROM recipes", [], |r| r.get(0))?;
    if count + missing_builtins(c)? >= MAX_RECIPES {
        return Err(DbError::Storage("You can keep at most 50 recipes."));
    }
    c.execute(
        "INSERT INTO recipes(name,prompt,position)
         VALUES(?1,?2,(SELECT COALESCE(MAX(position),-1)+1 FROM recipes))",
        params![name, prompt],
    )?;
    Ok(c.last_insert_rowid())
}

fn missing_builtins(c: &Connection) -> Result<i64> {
    let mut n = 0;
    for (key, ..) in DEFAULT_RECIPES {
        let there: bool = c.query_row(
            "SELECT EXISTS(SELECT 1 FROM recipes WHERE builtin=?1)",
            [key],
            |r| r.get(0),
        )?;
        n += i64::from(!there);
    }
    Ok(n)
}

pub fn delete(c: &Connection, id: i64) -> Result<()> {
    if c.execute("DELETE FROM recipes WHERE id=?1", [id])? == 0 {
        return Err(DbError::Storage("That recipe no longer exists."));
    }
    Ok(())
}

fn put_builtins(c: &Connection, overwrite: bool) -> Result<()> {
    for (position, (key, name, prompt)) in DEFAULT_RECIPES.iter().enumerate() {
        let sql = if overwrite {
            "INSERT INTO recipes(builtin,name,prompt,position) VALUES(?1,?2,?3,?4)
             ON CONFLICT(builtin) DO UPDATE SET name=?2,prompt=?3,position=?4,updated_at=datetime('now')"
        } else {
            "INSERT OR IGNORE INTO recipes(builtin,name,prompt,position) VALUES(?1,?2,?3,?4)"
        };
        c.execute(sql, params![key, name, prompt, position as i64])?;
    }
    Ok(())
}

/// Restore defaults: puts back missing shipped recipes and resets their text; the user's own stay.
pub fn reset(c: &Connection) -> Result<()> {
    let tx = c.unchecked_transaction()?;
    put_builtins(&tx, true)?;
    tx.commit()?;
    Ok(())
}

/// Seeds the shipped recipes once per database, so a deleted one stays deleted.
pub fn seed_once(c: &Connection) -> Result<()> {
    if settings::get(c, SEEDED)?.is_some() {
        return Ok(());
    }
    let tx = c.unchecked_transaction()?;
    put_builtins(&tx, false)?;
    settings::set(&tx, SEEDED, "true")?;
    tx.commit()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::Database;

    fn names(c: &Connection) -> Vec<String> {
        list(c).unwrap().into_iter().map(|r| r.name).collect()
    }

    #[test]
    fn seeded_once_and_a_deleted_shipped_recipe_stays_deleted() {
        let dir = std::env::temp_dir().join(format!("nm-recipes-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("db.sqlite");
        {
            let db = Database::open(&path).unwrap();
            let c = db.connection();
            assert_eq!(names(c), ["Follow-up email", "Status update"]);
            let first = list(c).unwrap()[0].id;
            delete(c, first).unwrap();
        }
        let db = Database::open(&path).unwrap();
        assert_eq!(names(db.connection()), ["Status update"]);
        drop(db);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn save_edit_delete_and_order() {
        let db = Database::in_memory().unwrap();
        let c = db.connection();
        let id = save(c, None, "  Risks ", " List the risks. ").unwrap();
        assert_eq!(names(c), ["Follow-up email", "Status update", "Risks"]);
        assert_eq!(get(c, id).unwrap().unwrap().prompt, "List the risks.");
        save(c, Some(id), "Risks only", "Only risks.").unwrap();
        assert_eq!(get(c, id).unwrap().unwrap().name, "Risks only");
        assert!(get(c, id).unwrap().unwrap().builtin.is_none());
        delete(c, id).unwrap();
        assert!(delete(c, id).is_err());
        assert!(save(c, Some(id), "x", "y").is_err());
        assert!(save(c, None, " ", "y").is_err());
        assert!(save(c, None, "x", "").is_err());
    }

    #[test]
    fn reset_restores_shipped_recipes_and_keeps_the_users() {
        let db = Database::in_memory().unwrap();
        let c = db.connection();
        let [a, b] = [0, 1].map(|i| list(c).unwrap()[i].id);
        save(c, Some(a), "Mine now", "changed").unwrap();
        delete(c, b).unwrap();
        let own = save(c, None, "Own", "my prompt").unwrap();
        reset(c).unwrap();
        assert_eq!(names(c), ["Follow-up email", "Status update", "Own"]);
        assert_eq!(list(c).unwrap()[0].prompt, DEFAULT_RECIPES[0].2);
        assert_eq!(get(c, own).unwrap().unwrap().prompt, "my prompt");
    }

    #[test]
    fn limits_count_characters() {
        let db = Database::in_memory().unwrap();
        let c = db.connection();
        let name = "é".repeat(MAX_NAME);
        let prompt = "é".repeat(MAX_PROMPT);
        let id = save(c, None, &name, &prompt).unwrap();
        assert!(save(c, Some(id), &format!("{name}é"), &prompt).is_err());
        assert!(save(c, Some(id), &name, &format!("{prompt}é")).is_err());
    }

    #[test]
    fn capacity_keeps_room_for_restore_defaults() {
        let db = Database::in_memory().unwrap();
        let c = db.connection();
        for r in list(c).unwrap() {
            delete(c, r.id).unwrap();
        }
        for i in 0..MAX_RECIPES - 2 {
            save(c, None, &format!("r{i}"), "p").unwrap();
        }
        assert!(save(c, None, "one more", "p").is_err());
        reset(c).unwrap();
        assert_eq!(list(c).unwrap().len() as i64, MAX_RECIPES);
        assert!(save(c, None, "one more", "p").is_err());
    }
}
