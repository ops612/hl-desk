//! Prompts feature (Rust side). Only this file and src/features/prompts/ belong to it.
//!
//! One table in prompts.db. Tags are a JSON list on the prompt itself: a tag exists as long as a
//! prompt has it. Search, tag filters and the order of the list are done by the page
//! (src/features/prompts/logic.ts); this file only stores.

use std::error::Error;
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::{params, Connection, OptionalExtension, Row};
use serde::Serialize;
use tauri::{ipc::Invoke, AppHandle, Manager, State};

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS prompts (
    id         INTEGER PRIMARY KEY AUTOINCREMENT,
    name       TEXT    NOT NULL DEFAULT '',
    body       TEXT    NOT NULL DEFAULT '',
    tags_json  TEXT    NOT NULL DEFAULT '[]',
    pinned     INTEGER NOT NULL DEFAULT 0,
    updated_at INTEGER NOT NULL
);
";

const COLUMNS: &str = "id, name, body, tags_json, pinned, updated_at";

/// The open prompts.db, or the reason it could not be opened (shown by every command).
struct Store(Mutex<Result<Connection, String>>);

#[derive(Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
struct Prompt {
    id: i64,
    name: String,
    body: String,
    tags: Vec<String>,
    pinned: bool,
    updated_at: i64,
}

fn open_store(app: &AppHandle) -> Result<Connection, Box<dyn Error>> {
    let conn = crate::db::open(app, "prompts.db")?;
    conn.execute_batch(SCHEMA)?;
    Ok(conn)
}

/// Called once at start-up, after the plugins are ready.
pub fn init(app: &AppHandle) {
    let conn = open_store(app).map_err(|e| format!("Could not open prompts.db: {e}"));
    if let Err(e) = &conn {
        crate::applog::error(&format!("prompts: {e}"));
    }
    app.manage(Store(Mutex::new(conn)));
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn from_row(row: &Row) -> rusqlite::Result<Prompt> {
    let tags: String = row.get(3)?;
    Ok(Prompt {
        id: row.get(0)?,
        name: row.get(1)?,
        body: row.get(2)?,
        tags: serde_json::from_str(&tags).unwrap_or_default(),
        pinned: row.get(4)?,
        updated_at: row.get(5)?,
    })
}

fn list(conn: &Connection) -> rusqlite::Result<Vec<Prompt>> {
    let mut stmt = conn.prepare(&format!("SELECT {COLUMNS} FROM prompts ORDER BY id"))?;
    let rows = stmt.query_map([], from_row)?;
    rows.collect()
}

fn get(conn: &Connection, id: i64) -> rusqlite::Result<Option<Prompt>> {
    conn.query_row(&format!("SELECT {COLUMNS} FROM prompts WHERE id = ?1"), params![id], from_row)
        .optional()
}

/// Adds a prompt (id None) or changes one. Returns its id, or None when it no longer exists.
fn save(
    conn: &Connection,
    id: Option<i64>,
    name: &str,
    body: &str,
    tags: &[String],
    now: i64,
) -> rusqlite::Result<Option<i64>> {
    let tags = serde_json::to_string(tags).unwrap_or_else(|_| "[]".into());
    let Some(id) = id else {
        conn.execute(
            "INSERT INTO prompts (name, body, tags_json, updated_at) VALUES (?1, ?2, ?3, ?4)",
            params![name, body, tags, now],
        )?;
        return Ok(Some(conn.last_insert_rowid()));
    };
    let changed = conn.execute(
        "UPDATE prompts SET name = ?1, body = ?2, tags_json = ?3, updated_at = ?4 WHERE id = ?5",
        params![name, body, tags, now, id],
    )?;
    Ok((changed > 0).then_some(id))
}

/// Pinning is not an edit: updated_at stays, so unpinning puts the prompt back where it was.
fn pin(conn: &Connection, id: i64, pinned: bool) -> rusqlite::Result<()> {
    conn.execute("UPDATE prompts SET pinned = ?1 WHERE id = ?2", params![pinned, id]).map(|_| ())
}

fn delete(conn: &Connection, id: i64) -> rusqlite::Result<()> {
    conn.execute("DELETE FROM prompts WHERE id = ?1", params![id]).map(|_| ())
}

/// Runs `f` with the open connection, turning every error into a message for the front end.
fn with_conn<T>(
    store: &State<'_, Store>,
    f: impl FnOnce(&Connection) -> rusqlite::Result<T>,
) -> Result<T, String> {
    let guard = store.0.lock().map_err(|_| "The prompts store is unavailable.".to_string())?;
    let conn = guard.as_ref().map_err(|e| e.clone())?;
    f(conn).map_err(|e| e.to_string())
}

#[tauri::command]
fn prompts_list(store: State<'_, Store>) -> Result<Vec<Prompt>, String> {
    with_conn(&store, list)
}

#[tauri::command]
fn prompts_save(
    store: State<'_, Store>,
    id: Option<i64>,
    name: String,
    body: String,
    tags: Vec<String>,
) -> Result<i64, String> {
    with_conn(&store, |conn| save(conn, id, &name, &body, &tags, now_ms()))?
        .ok_or_else(|| "This prompt no longer exists.".into())
}

#[tauri::command]
fn prompts_pin(store: State<'_, Store>, id: i64, pinned: bool) -> Result<(), String> {
    with_conn(&store, |conn| pin(conn, id, pinned))
}

#[tauri::command]
fn prompts_delete(store: State<'_, Store>, id: i64) -> Result<(), String> {
    with_conn(&store, |conn| delete(conn, id))
}

/// Puts the whole prompt text on the clipboard. Like a click on a clipboard row, the copy is not
/// recorded in the clipboard history (it is already kept here).
#[tauri::command]
fn prompts_copy(app: AppHandle, store: State<'_, Store>, id: i64) -> Result<(), String> {
    let prompt = with_conn(&store, |conn| get(conn, id))?.ok_or("This prompt no longer exists.")?;
    if prompt.body.trim().is_empty() {
        return Err("This prompt has no text yet.".into());
    }
    crate::clipboard::copy_own_text(&app, &prompt.body)?;
    crate::applog::info(&format!("prompts: copied ({} chars)", prompt.body.chars().count()));
    Ok(())
}

/// This feature's commands. Name each one "prompts_<name>" so lib.rs routes it here, and list it
/// in generate_handler! below.
pub fn commands() -> impl Fn(Invoke) -> bool + Send + Sync + 'static {
    tauri::generate_handler![prompts_list, prompts_save, prompts_pin, prompts_delete, prompts_copy]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn db() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(SCHEMA).unwrap();
        conn
    }

    fn tags(list: &[&str]) -> Vec<String> {
        list.iter().map(|t| t.to_string()).collect()
    }

    #[test]
    fn saves_and_reads_back_every_field() {
        let conn = db();
        let body = "Line one\n第二行 \"quoted\"\n";
        let id = save(&conn, None, "回覆客人", body, &tags(&["email", "客人"]), 5).unwrap().unwrap();
        let want = Prompt {
            id,
            name: "回覆客人".into(),
            body: body.into(),
            tags: tags(&["email", "客人"]),
            pinned: false,
            updated_at: 5,
        };
        assert_eq!(get(&conn, id).unwrap(), Some(want));
    }

    #[test]
    fn an_edit_keeps_the_pin_and_a_pin_keeps_the_time() {
        let conn = db();
        let id = save(&conn, None, "a", "b", &[], 1).unwrap().unwrap();
        pin(&conn, id, true).unwrap();
        assert_eq!(get(&conn, id).unwrap().unwrap().updated_at, 1);
        assert_eq!(save(&conn, Some(id), "a2", "b2", &tags(&["x"]), 9).unwrap(), Some(id));
        let p = get(&conn, id).unwrap().unwrap();
        assert!(p.pinned);
        assert_eq!((p.name.as_str(), p.body.as_str(), p.tags, p.updated_at), ("a2", "b2", tags(&["x"]), 9));
        assert_eq!(list(&conn).unwrap().len(), 1);
    }

    #[test]
    fn a_deleted_prompt_is_gone_and_cannot_be_saved() {
        let conn = db();
        let id = save(&conn, None, "a", "b", &[], 1).unwrap().unwrap();
        delete(&conn, id).unwrap();
        assert_eq!(get(&conn, id).unwrap(), None);
        assert_eq!(save(&conn, Some(id), "a", "b", &[], 2).unwrap(), None);
        assert!(list(&conn).unwrap().is_empty());
    }

    #[test]
    fn opening_again_keeps_the_prompts() {
        let conn = db();
        save(&conn, None, "a", "b", &[], 1).unwrap();
        conn.execute_batch(SCHEMA).unwrap();
        assert_eq!(list(&conn).unwrap().len(), 1);
    }
}
