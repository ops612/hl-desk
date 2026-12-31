//! One of the three stores (clipboard.db, notes.db, prompts.db) as sync sees it. Triggers note every
//! change in a map next to the feature's own table, so the features need not know about sync:
//!
//!   sync_map   row -> item id, version, a counter of unsent changes, what was last sent
//!   sync_gone  deleted rows whose delete is not sent yet
//!   sync_over  deleted items and the version they ended at (an older one never comes back)
//!   sync_state quiet (1 inside a transaction that must not count as a change), position
//!
//! The engine has its own connection to the file; every step here is one BEGIN IMMEDIATE.

use rusqlite::{params, Connection, OptionalExtension, Transaction, TransactionBehavior};
use serde::{Deserialize, Serialize};

use crate::crypto::{b64, hash, new_id};
use crate::Result;

/// Copied pictures above this (as PNG) stay on their computer.
const MAX_PICTURE: u64 = 10 * 1024 * 1024;

/// Why a row is held back (sync_map.held).
const HELD_LONG: i64 = 1;
const HELD_FULL: i64 = 2;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Clip,
    Note,
    Prompt,
}

impl Kind {
    pub const ALL: [Kind; 3] = [Kind::Clip, Kind::Note, Kind::Prompt];

    pub fn code(self) -> &'static str {
        match self {
            Kind::Clip => "clip",
            Kind::Note => "note",
            Kind::Prompt => "prompt",
        }
    }

    pub fn file(self) -> &'static str {
        match self {
            Kind::Clip => "clipboard.db",
            Kind::Note => "notes.db",
            Kind::Prompt => "prompts.db",
        }
    }

    fn table(self) -> &'static str {
        match self {
            Kind::Clip => "items",
            Kind::Note => "notes",
            Kind::Prompt => "prompts",
        }
    }

    /// The columns whose change is worth sending.
    fn columns(self) -> &'static str {
        match self {
            // image_path: a new image gets its file a moment after its row.
            Kind::Clip => "text, created_at, pinned, image_path",
            Kind::Note => "body",
            Kind::Prompt => "name, body, tags_json, pinned",
        }
    }
}

/// What travels, locked, inside an item.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "is", rename_all = "lowercase")]
pub enum Content {
    /// `created` in seconds, `updated` in milliseconds, as the stores have them.
    Text { text: String, created: i64, pinned: bool },
    Image { picture: Picture, width: i64, height: i64, created: i64, pinned: bool },
    Note { body: String, updated: i64 },
    Prompt { name: String, body: String, tags: Vec<String>, pinned: bool, updated: i64 },
}

/// Where an image's bytes are: stored apart, under the key that was in use then.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Picture {
    pub id: String,
    pub key: String,
    pub sha: String,
}

/// An item's plain text: the content and the name of the computer it was last changed on.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Plain {
    pub from: String,
    pub content: Content,
}

impl Content {
    /// Everything a person would call "the same". Two equal ones need no sending.
    fn state(&self) -> String {
        let pin = |p: &bool| if *p { "1" } else { "0" };
        let h = match self {
            Content::Text { text, created, pinned } => hash(&[b"text", text.as_bytes(), created.to_string().as_bytes(), pin(pinned).as_bytes()]),
            Content::Image { width, height, created, pinned, .. } => {
                hash(&[b"image", format!("{width} {height} {created}").as_bytes(), pin(pinned).as_bytes()])
            }
            Content::Note { body, .. } => hash(&[b"note", body.as_bytes()]),
            Content::Prompt { name, body, tags, pinned, .. } => {
                hash(&[b"prompt", name.as_bytes(), body.as_bytes(), tags.join("\n").as_bytes(), pin(pinned).as_bytes()])
            }
        };
        b64(&h[..16])
    }

    /// The same without the pin: joins one thing that two computers have under two ids.
    fn twin(&self) -> String {
        let mut c = self.clone();
        match &mut c {
            Content::Text { pinned, .. } | Content::Image { pinned, .. } | Content::Prompt { pinned, .. } => *pinned = false,
            Content::Note { .. } => {}
        }
        c.state()
    }

    fn pinned(&self) -> bool {
        match self {
            Content::Text { pinned, .. } | Content::Image { pinned, .. } | Content::Prompt { pinned, .. } => *pinned,
            Content::Note { .. } => false,
        }
    }

    fn set_pinned(&mut self, on: bool) {
        if let Content::Text { pinned, .. } | Content::Image { pinned, .. } | Content::Prompt { pinned, .. } = self {
            *pinned = on;
        }
    }

    fn created(&self) -> Option<i64> {
        match self {
            Content::Text { created, .. } | Content::Image { created, .. } => Some(*created),
            _ => None,
        }
    }
}

/// A change to send.
#[derive(Clone, Debug)]
pub struct Outgoing {
    pub item: String,
    /// The version it becomes.
    pub ver: i64,
    pub change: String,
    /// None: deleted.
    pub content: Option<Content>,
    /// A picture that has to be stored first: the file.
    pub picture_file: Option<String>,
    /// Clipboard: when the service may forget it (ms). None: pinned, or not a clipboard item.
    pub expires: Option<i64>,
    /// The counter this change covers.
    dirty: i64,
}

/// A change from the service, opened.
#[derive(Clone, Debug)]
pub struct Incoming {
    pub item: String,
    pub ver: i64,
    pub change: String,
    /// None: deleted.
    pub plain: Option<Plain>,
    /// An image's files on this computer (picture, thumbnail), when it is new here.
    pub files: Option<(String, String)>,
}

/// What applying changes did, for the windows.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Applied {
    /// Rows that are new, different or gone.
    pub rows: Vec<i64>,
    /// Two edits at once: the text of the first row is now in the second.
    pub moved: Vec<(i64, i64)>,
    /// Image files no row needs any more.
    #[serde(skip)]
    pub files: Vec<String>,
    /// Older versions the service offered (never taken).
    pub refused: usize,
}

struct Mapped {
    row: i64,
    ver: i64,
    dirty: i64,
    change: Option<String>,
    state: Option<String>,
}

pub struct Store {
    conn: Connection,
    pub kind: Kind,
    /// This computer's name, for copies.
    name: String,
}

type Sql<T> = rusqlite::Result<T>;
fn err(e: rusqlite::Error) -> String {
    e.to_string()
}

const TABLES: &str = "
CREATE TABLE IF NOT EXISTS sync_state (one INTEGER PRIMARY KEY CHECK (one = 1), quiet INTEGER NOT NULL DEFAULT 0,
    account TEXT, position INTEGER NOT NULL DEFAULT 0);
INSERT OR IGNORE INTO sync_state (one) VALUES (1);
CREATE TABLE IF NOT EXISTS sync_map (row INTEGER PRIMARY KEY, item TEXT UNIQUE, ver INTEGER NOT NULL DEFAULT 0,
    dirty INTEGER NOT NULL DEFAULT 1, change TEXT, sent INTEGER, state TEXT, origin TEXT,
    picture TEXT, picture_key TEXT, sha TEXT, stored INTEGER NOT NULL DEFAULT 0, held INTEGER NOT NULL DEFAULT 0);
CREATE TABLE IF NOT EXISTS sync_gone (item TEXT PRIMARY KEY, ver INTEGER NOT NULL, sent TEXT, change TEXT);
CREATE TABLE IF NOT EXISTS sync_over (item TEXT PRIMARY KEY, ver INTEGER NOT NULL);
";

/// The Keep time and the size limit delete only here: runs `f` so that nothing it does is sent.
/// Works on the feature's own connection, also inside its transaction, and without sync.
pub fn quietly<T>(conn: &Connection, f: impl FnOnce() -> Sql<T>) -> Sql<T> {
    let known: bool = conn.query_row("SELECT EXISTS (SELECT 1 FROM sqlite_master WHERE name = 'sync_state')", [], |r| r.get(0))?;
    if !known {
        return f();
    }
    // A savepoint, not BEGIN: the caller may be inside a transaction already.
    conn.execute_batch("SAVEPOINT quietly;")?;
    let done = (|| {
        conn.execute("UPDATE sync_state SET quiet = 1", [])?;
        let v = f()?;
        conn.execute_batch("UPDATE sync_state SET quiet = 0; RELEASE quietly;")?;
        Ok(v)
    })();
    if done.is_err() {
        // Whatever failed (also a lock): never leave the feature inside an open transaction.
        let _ = conn.execute_batch("ROLLBACK TO quietly; RELEASE quietly;");
    }
    done
}

/// The name of the computer each row came from, for the lists. Empty without sync.
pub fn origins(conn: &Connection) -> std::collections::HashMap<i64, String> {
    let read = || -> Sql<_> {
        let mut stmt = conn.prepare("SELECT row, origin FROM sync_map WHERE origin IS NOT NULL")?;
        let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?.collect();
        rows
    };
    read().unwrap_or_default()
}

impl Store {
    /// `conn` is sync's own connection to the feature's file; the feature has made its table.
    pub fn new(conn: Connection, kind: Kind, name: &str) -> Result<Self> {
        conn.busy_timeout(std::time::Duration::from_secs(10)).map_err(err)?;
        Ok(Store { conn, kind, name: name.into() })
    }

    /// Starts noting changes for `account`, and catches up with what changed while it did not.
    /// Another account starts from nothing: every row here is new for it.
    pub fn start(&mut self, account: &str) -> Result<()> {
        let kind = self.kind;
        let t = kind.table();
        self.write(|tx| {
            tx.execute_batch(TABLES)?;
            let before: Option<String> = tx.query_row("SELECT account FROM sync_state", [], |r| r.get(0))?;
            if before.as_deref() != Some(account) {
                tx.execute_batch("DELETE FROM sync_map; DELETE FROM sync_gone; DELETE FROM sync_over;")?;
                tx.execute("UPDATE sync_state SET account = ?1, position = 0", [account])?;
            }
            tx.execute("UPDATE sync_state SET quiet = 0", [])?;
            tx.execute_batch(&format!(
                "DROP TRIGGER IF EXISTS sync_new; DROP TRIGGER IF EXISTS sync_edit; DROP TRIGGER IF EXISTS sync_delete; DROP TRIGGER IF EXISTS sync_forget;
                 CREATE TRIGGER sync_new AFTER INSERT ON {t} WHEN (SELECT quiet FROM sync_state) = 0 BEGIN
                     INSERT OR REPLACE INTO sync_map (row) VALUES (NEW.id); END;
                 CREATE TRIGGER sync_edit AFTER UPDATE OF {columns} ON {t} WHEN (SELECT quiet FROM sync_state) = 0 BEGIN
                     INSERT INTO sync_map (row) VALUES (NEW.id) ON CONFLICT (row) DO UPDATE SET dirty = dirty + 1, held = 0; END;
                 CREATE TRIGGER sync_delete AFTER DELETE ON {t} WHEN (SELECT quiet FROM sync_state) = 0 BEGIN
                     INSERT OR REPLACE INTO sync_gone (item, ver, sent)
                         SELECT item, ver, change FROM sync_map WHERE row = OLD.id AND item IS NOT NULL AND (ver > 0 OR change IS NOT NULL);
                     DELETE FROM sync_map WHERE row = OLD.id; END;
                 CREATE TRIGGER sync_forget AFTER DELETE ON {t} WHEN (SELECT quiet FROM sync_state) = 1 BEGIN
                     DELETE FROM sync_map WHERE row = OLD.id; END;",
                columns = kind.columns(),
            ))?;
            // There may be room again.
            tx.execute("UPDATE sync_map SET dirty = dirty + 1, held = 0 WHERE held = ?1", [HELD_FULL])?;
            // Rows that came, changed or went while the triggers were off.
            tx.execute(&format!("INSERT INTO sync_map (row) SELECT id FROM {t} WHERE id NOT IN (SELECT row FROM sync_map)"), [])?;
            let known: Vec<(i64, Option<String>)> = {
                let mut stmt = tx.prepare("SELECT row, state FROM sync_map WHERE ver > 0 AND dirty = 0")?;
                let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<Sql<_>>()?;
                rows
            };
            for (row, state) in known {
                match read_row(tx, kind, row)?.map(|(c, _)| c.state()) {
                    Some(now) if Some(&now) == state.as_ref() => {}
                    // The clipboard uses row numbers again: a different text there is another item.
                    Some(_) if kind == Kind::Clip => {
                        tx.execute("INSERT OR REPLACE INTO sync_map (row) VALUES (?1)", [row])?;
                    }
                    Some(_) => {
                        tx.execute("UPDATE sync_map SET dirty = dirty + 1 WHERE row = ?1", [row])?;
                    }
                    None => {}
                }
            }
            if kind != Kind::Clip {
                tx.execute(&format!(
                    "INSERT OR REPLACE INTO sync_gone (item, ver, sent) SELECT item, ver, change FROM sync_map
                     WHERE item IS NOT NULL AND ver > 0 AND row NOT IN (SELECT id FROM {t})"), [])?;
            }
            tx.execute(&format!("DELETE FROM sync_map WHERE row NOT IN (SELECT id FROM {t})"), [])?;
            Ok(())
        })
    }

    /// Stops noting changes. The map stays, so signing in again doubles nothing.
    pub fn stop(&mut self) -> Result<()> {
        self.write(|tx| {
            tx.execute_batch("DROP TRIGGER IF EXISTS sync_new; DROP TRIGGER IF EXISTS sync_edit; DROP TRIGGER IF EXISTS sync_delete; DROP TRIGGER IF EXISTS sync_forget;")
        })
    }

    fn write<T>(&mut self, f: impl FnOnce(&Transaction) -> Sql<T>) -> Result<T> {
        let tx = self.conn.transaction_with_behavior(TransactionBehavior::Immediate).map_err(err)?;
        let v = f(&tx).map_err(err)?;
        tx.commit().map_err(err)?;
        Ok(v)
    }

    /// The last number of the service this store has taken in.
    pub fn position(&self) -> Result<i64> {
        self.conn.query_row("SELECT position FROM sync_state", [], |r| r.get(0)).map_err(err)
    }

    /// Whether something waits to be sent.
    pub fn waiting(&self) -> Result<bool> {
        self.conn
            .query_row("SELECT EXISTS (SELECT 1 FROM sync_map WHERE dirty > 0) OR EXISTS (SELECT 1 FROM sync_gone)", [], |r| r.get(0))
            .map_err(err)
    }

    /// Changes with every unsent change, so a caller can wait until the typing stops. 0: nothing waits.
    pub fn unsent(&self) -> Result<i64> {
        self.conn
            .query_row("SELECT (SELECT COALESCE(SUM(dirty), 0) FROM sync_map) + (SELECT COUNT(*) FROM sync_gone)", [], |r| r.get(0))
            .map_err(err)
    }

    /// Whether an incoming image has to be fetched: not when the item is here already (or was
    /// deleted here), nor when Keep would delete it at once.
    pub fn wants_picture(&self, item: &str, content: &Content, now_ms: i64) -> Result<bool> {
        let known: bool = self.conn
            .query_row("SELECT EXISTS (SELECT 1 FROM sync_map WHERE item = ?1) OR EXISTS (SELECT 1 FROM sync_gone WHERE item = ?1)", [item], |r| r.get(0))
            .map_err(err)?;
        Ok(!known && !past_keep(&self.conn, content, now_ms).map_err(err)?)
    }

    // ---- sending ----

    /// The next changes to send, at most `limit`. Each keeps its change id until it is answered, so
    /// one that was sent and not answered goes out the same way again.
    pub fn collect(&mut self, limit: usize, now_ms: i64) -> Result<Vec<Outgoing>> {
        let kind = self.kind;
        self.write(|tx| {
            let mut out = vec![];
            let gone: Vec<(String, i64, Option<String>)> = {
                let mut stmt = tx.prepare("SELECT item, ver, change FROM sync_gone LIMIT ?1")?;
                let rows = stmt.query_map([limit as i64], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?.collect::<Sql<_>>()?;
                rows
            };
            for (item, ver, change) in gone {
                let change = change.unwrap_or_else(new_id);
                tx.execute("UPDATE sync_gone SET change = ?2 WHERE item = ?1", params![item, change])?;
                out.push(Outgoing { item, ver: ver + 1, change, content: None, picture_file: None, expires: None, dirty: 0 });
            }
            let keep_ms = keep_hours(tx)? * 3_600_000;
            let rows: Vec<i64> = {
                let mut stmt = tx.prepare("SELECT row FROM sync_map WHERE dirty > 0 ORDER BY row")?;
                let rows = stmt.query_map([], |r| r.get(0))?.collect::<Sql<_>>()?;
                rows
            };
            for row in rows {
                if out.len() >= limit {
                    break;
                }
                let Some((mut content, file)) = read_row(tx, kind, row)? else {
                    // Copied files, or a picture too large: only for this computer.
                    tx.execute("UPDATE sync_map SET dirty = 0 WHERE row = ?1", [row])?;
                    continue;
                };
                let state = content.state();
                type Row = (Option<String>, i64, i64, Option<String>, Option<i64>, Option<String>, bool);
                let (mut item, ver, dirty, change, sent, last, stored): Row = tx.query_row(
                    "SELECT item, ver, dirty, change, sent, state, stored FROM sync_map WHERE row = ?1", [row],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?)),
                )?;
                if ver > 0 && last.as_ref() == Some(&state) {
                    tx.execute("UPDATE sync_map SET dirty = 0 WHERE row = ?1", [row])?;
                    continue;
                }
                if item.is_none() {
                    let id = new_id();
                    tx.execute("UPDATE sync_map SET item = ?2 WHERE row = ?1", params![row, id])?;
                    item = Some(id);
                }
                let change = match (change, sent) {
                    (Some(c), Some(s)) if s == dirty => c,
                    _ => new_id(),
                };
                tx.execute("UPDATE sync_map SET change = ?2, sent = ?3 WHERE row = ?1", params![row, change, dirty])?;
                let mut picture_file = None;
                if let Content::Image { picture, .. } = &mut content {
                    if stored {
                        *picture = tx.query_row("SELECT picture, picture_key, sha FROM sync_map WHERE row = ?1", [row], |r| {
                            Ok(Picture { id: r.get(0)?, key: r.get(1)?, sha: r.get(2)? })
                        })?;
                    } else {
                        picture_file = file;
                    }
                }
                let expires = content.created().filter(|_| !content.pinned()).map(|c| (c * 1000 + keep_ms).max(now_ms));
                out.push(Outgoing { item: item.expect("set above"), ver: ver + 1, change, content: Some(content), picture_file, expires, dirty });
            }
            Ok(out)
        })
    }

    /// The picture is with the service.
    pub fn picture_stored(&mut self, item: &str, picture: &Picture) -> Result<()> {
        self.write(|tx| {
            tx.execute("UPDATE sync_map SET picture = ?2, picture_key = ?3, sha = ?4, stored = 1 WHERE item = ?1",
                params![item, picture.id, picture.key, picture.sha])
        })?;
        Ok(())
    }

    /// The service does not have the picture (any more): it goes up again with the next try.
    pub fn picture_missing(&mut self, item: &str) -> Result<()> {
        self.write(|tx| tx.execute("UPDATE sync_map SET stored = 0 WHERE item = ?1", [item]))?;
        Ok(())
    }

    /// The service took a change. Edits made meanwhile stay unsent.
    pub fn taken(&mut self, o: &Outgoing) -> Result<()> {
        self.write(|tx| {
            let Some(content) = &o.content else {
                over(tx, &o.item, o.ver)?;
                return tx.execute("DELETE FROM sync_gone WHERE item = ?1", [&o.item]).map(|_| ());
            };
            tx.execute(
                "UPDATE sync_map SET ver = ?2, state = ?3, dirty = CASE WHEN dirty = ?4 THEN 0 ELSE dirty END, change = NULL, sent = NULL
                 WHERE item = ?1",
                params![o.item, o.ver, content.state(), o.dirty],
            )?;
            // Deleted while it was on its way: the delete follows it.
            tx.execute("UPDATE sync_gone SET ver = ?2 WHERE item = ?1 AND ver < ?2", params![o.item, o.ver])?;
            Ok(())
        })
    }

    /// This change cannot be sent: not again until it is edited (full: or the app starts again).
    pub fn hold(&mut self, o: &Outgoing, full: bool) -> Result<()> {
        self.write(|tx| {
            tx.execute("UPDATE sync_map SET dirty = 0, held = ?3 WHERE item = ?1 AND dirty = ?2",
                params![o.item, o.dirty, if full { HELD_FULL } else { HELD_LONG }])
        })?;
        Ok(())
    }

    /// Rows that stay on this computer: (too long, no room at the service).
    pub fn held(&self) -> Result<(i64, i64)> {
        self.conn
            .query_row("SELECT COALESCE(SUM(held = ?1), 0), COALESCE(SUM(held = ?2), 0) FROM sync_map", [HELD_LONG, HELD_FULL], |r| Ok((r.get(0)?, r.get(1)?)))
            .map_err(err)
    }

    /// The service has no such item any more (a clipboard item past its time): it starts anew.
    pub fn unknown(&mut self, o: &Outgoing) -> Result<()> {
        self.write(|tx| {
            if o.content.is_none() {
                over(tx, &o.item, o.ver)?;
                tx.execute("DELETE FROM sync_gone WHERE item = ?1", [&o.item])?;
            } else {
                tx.execute("UPDATE sync_map SET item = ?2, ver = 0, change = NULL, sent = NULL, state = NULL, stored = 0 WHERE item = ?1",
                    params![o.item, new_id()])?;
            }
            Ok(())
        })
    }

    // ---- receiving ----

    /// Takes changes in, all or none. `position`: the number they reach (None: the answer to a
    /// change of ours, out of order).
    pub fn apply(&mut self, items: &[Incoming], position: Option<i64>, now_ms: i64) -> Result<Applied> {
        let (kind, name) = (self.kind, self.name.clone());
        self.write(|tx| {
            tx.execute("UPDATE sync_state SET quiet = 1", [])?;
            let mut done = Applied::default();
            for i in items {
                Apply { tx, kind, name: &name, now_ms, done: &mut done }.one(i)?;
            }
            if let Some(p) = position {
                tx.execute("UPDATE sync_state SET position = MAX(position, ?1)", [p])?;
            }
            tx.execute("UPDATE sync_state SET quiet = 0", [])?;
            Ok(done)
        })
    }
}

struct Apply<'a> {
    tx: &'a Transaction<'a>,
    kind: Kind,
    name: &'a str,
    now_ms: i64,
    done: &'a mut Applied,
}

impl Apply<'_> {
    fn one(&mut self, i: &Incoming) -> Sql<()> {
        let mapped = self
            .tx
            .query_row("SELECT row, ver, dirty, change, state FROM sync_map WHERE item = ?1", [&i.item], |r| {
                Ok(Mapped { row: r.get(0)?, ver: r.get(1)?, dirty: r.get(2)?, change: r.get(3)?, state: r.get(4)? })
            })
            .optional()?;
        if let Some(m) = mapped {
            return self.known(i, m);
        }
        let gone: Option<(i64, Option<String>, Option<String>)> = self
            .tx
            .query_row("SELECT ver, sent, change FROM sync_gone WHERE item = ?1", [&i.item], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .optional()?;
        if let Some((ver, sent, change)) = gone {
            return self.deleted_here(i, ver, [sent, change]);
        }
        let ended: Option<i64> = self.tx.query_row("SELECT ver FROM sync_over WHERE item = ?1", [&i.item], |r| r.get(0)).optional()?;
        if ended.is_some_and(|v| i.ver <= v) {
            self.done.refused += usize::from(i.plain.is_some());
            return self.unused(i);
        }
        match &i.plain {
            Some(p) => self.new_here(i, p),
            None => {
                over(self.tx, &i.item, i.ver)?;
                self.unused(i)
            }
        }
    }

    fn unused(&mut self, i: &Incoming) -> Sql<()> {
        if let Some((a, b)) = &i.files {
            self.done.files.extend([a.clone(), b.clone()]);
        }
        Ok(())
    }

    /// The row is here.
    fn known(&mut self, i: &Incoming, m: Mapped) -> Sql<()> {
        self.unused(i)?;
        if i.ver <= m.ver {
            if i.ver < m.ver {
                self.done.refused += 1;
            }
            return Ok(());
        }
        let Some((local, _)) = read_row(self.tx, self.kind, m.row)? else {
            return Ok(());
        };
        let ours = m.change.as_ref() == Some(&i.change);
        // By the content, not by the counter: a text that is too long to send counts as an edit too.
        let edited = !ours && m.state.as_ref() != Some(&local.state()) && (m.dirty > 0 || self.kind != Kind::Clip);
        // Our own change came back (the answer to it was lost): what we sent is what they have.
        if ours {
            let state = i.plain.as_ref().map(|p| p.content.state());
            self.tx.execute("UPDATE sync_map SET ver = ?2, state = ?3, dirty = CASE WHEN dirty = sent THEN 0 ELSE dirty END, change = NULL, sent = NULL WHERE row = ?1",
                params![m.row, i.ver, state])?;
            return Ok(());
        }
        let Some(plain) = &i.plain else {
            if edited && self.kind != Kind::Clip {
                // An edit here beats a delete there: it is sent again on top.
                self.tx.execute("UPDATE sync_map SET ver = ?2, state = NULL, dirty = MAX(dirty, 1) WHERE row = ?1", params![m.row, i.ver])?;
            } else {
                over(self.tx, &i.item, i.ver)?;
                self.delete(m.row)?;
            }
            return Ok(());
        };
        let mut theirs = plain.content.clone();
        let mut dirty = 0;
        if edited && m.state == Some(with_pin(&theirs, !theirs.pinned()).state()) && theirs.pinned() != local.pinned() {
            // Only the pin was changed there: our edit goes on top of it.
            let merged = if self.kind == Kind::Clip { theirs.clone() } else { with_pin(&local, theirs.pinned()) };
            write_row(self.tx, m.row, &merged)?;
            self.tx.execute("UPDATE sync_map SET ver = ?2, state = ?3, dirty = MAX(dirty, 1) WHERE row = ?1", params![m.row, i.ver, plain.content.state()])?;
            self.done.rows.push(m.row);
            return Ok(());
        }
        if edited && self.kind != Kind::Clip && theirs.state() != local.state() {
            if theirs.twin() == local.twin() || m.state == Some(with_pin(&local, !local.pinned()).state()) {
                // Only the pin was changed here: it goes on top of their edit.
                theirs.set_pinned(local.pinned());
                dirty = i64::from(theirs.state() != plain.content.state());
            } else {
                let copy = self.copy_of(&local)?;
                self.done.moved.push((m.row, copy));
                self.done.rows.push(copy);
            }
        }
        write_row(self.tx, m.row, &theirs)?;
        self.tx.execute(
            "UPDATE sync_map SET ver = ?2, state = ?3, dirty = ?4, change = NULL, sent = NULL, held = 0 WHERE row = ?1",
            params![m.row, i.ver, plain.content.state(), dirty],
        )?;
        self.picture(m.row, &plain.content)?;
        self.done.rows.push(m.row);
        Ok(())
    }

    /// The row was deleted here and that is not sent yet.
    fn deleted_here(&mut self, i: &Incoming, ver: i64, ours: [Option<String>; 2]) -> Sql<()> {
        if i.ver <= ver {
            return self.unused(i);
        }
        let own = ours.iter().flatten().any(|c| *c == i.change);
        match &i.plain {
            // Deleted there too, or our delete came back.
            None => {
                over(self.tx, &i.item, i.ver)?;
                self.tx.execute("DELETE FROM sync_gone WHERE item = ?1", [&i.item])?;
                self.unused(i)
            }
            // Edited there meanwhile: an edit beats a delete.
            Some(p) if !own && self.kind != Kind::Clip => {
                self.tx.execute("DELETE FROM sync_gone WHERE item = ?1", [&i.item])?;
                self.new_here(i, p)
            }
            // Our own earlier change, or a pin: the delete goes on top.
            Some(_) => {
                self.tx.execute("UPDATE sync_gone SET ver = ?2, change = NULL WHERE item = ?1", params![i.item, i.ver])?;
                self.unused(i)
            }
        }
    }

    fn new_here(&mut self, i: &Incoming, plain: &Plain) -> Sql<()> {
        let mut content = plain.content.clone();
        if let Content::Text { created, .. } | Content::Image { created, .. } = &mut content {
            // A computer with a wrong clock does not keep things for ever.
            *created = (*created).min(self.now_ms / 1000);
        }
        if past_keep(self.tx, &content, self.now_ms)? {
            return self.unused(i);
        }
        // The same thing is here already under another id, or none yet.
        if let Some((row, _)) = self.twin_of(&content)? {
            self.unused(i)?;
            let (local, _) = read_row(self.tx, self.kind, row)?.expect("just found");
            let edited: bool = self.tx.query_row("SELECT dirty > 0 FROM sync_map WHERE row = ?1", [row], |r| r.get(0))?;
            // They can differ only in the pin: theirs counts, but one set here stays.
            let merged = if edited { with_pin(&content, content.pinned() || local.pinned()) } else { content.clone() };
            if merged.state() != local.state() {
                write_row(self.tx, row, &merged)?;
                self.done.rows.push(row);
            }
            let same = merged.state() == plain.content.state();
            self.tx.execute(
                "UPDATE sync_map SET item = ?2, ver = ?3, state = ?4, dirty = ?5, change = NULL, sent = NULL WHERE row = ?1",
                params![row, i.item, i.ver, plain.content.state(), i64::from(!same)],
            )?;
            return self.picture(row, &plain.content);
        }
        let row = insert_row(self.tx, &content, i.files.as_ref())?;
        self.tx.execute(
            "INSERT OR REPLACE INTO sync_map (row, item, ver, dirty, state, origin) VALUES (?1, ?2, ?3, 0, ?4, ?5)",
            params![row, i.item, i.ver, content.state(), plain.from],
        )?;
        self.picture(row, &plain.content)?;
        self.done.rows.push(row);
        Ok(())
    }

    /// A row with the same content that is not synced yet; for the clipboard also one that is: the
    /// same text at the same second is the same copy, back after an Undo of Keep or after the
    /// service forgot it.
    fn twin_of(&self, content: &Content) -> Sql<Option<(i64, i64)>> {
        let (sql, value): (_, &dyn rusqlite::ToSql) = match content {
            Content::Text { created, .. } | Content::Image { created, .. } => {
                ("SELECT m.row, m.ver FROM sync_map m JOIN items t ON t.id = m.row WHERE t.created_at = ?1 ORDER BY m.row", created)
            }
            Content::Note { body, .. } => ("SELECT m.row, m.ver FROM sync_map m JOIN notes t ON t.id = m.row WHERE t.body = ?1 AND m.ver = 0 ORDER BY m.row", body),
            Content::Prompt { body, .. } => {
                ("SELECT m.row, m.ver FROM sync_map m JOIN prompts t ON t.id = m.row WHERE t.body = ?1 AND m.ver = 0 ORDER BY m.row", body)
            }
        };
        let rows = self.tx.prepare(sql)?.query_map([value], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<Sql<Vec<(i64, i64)>>>()?;
        for (row, ver) in rows {
            if read_row(self.tx, self.kind, row)?.is_some_and(|(c, _)| c.twin() == content.twin()) {
                return Ok(Some((row, ver)));
            }
        }
        Ok(None)
    }

    /// Remembers where an image's bytes are, so a later pin does not send them again.
    fn picture(&self, row: i64, content: &Content) -> Sql<()> {
        if let Content::Image { picture, .. } = content {
            self.tx.execute("UPDATE sync_map SET picture = ?2, picture_key = ?3, sha = ?4, stored = 1 WHERE row = ?1",
                params![row, picture.id, picture.key, picture.sha])?;
        }
        Ok(())
    }

    fn delete(&mut self, row: i64) -> Sql<()> {
        if self.kind == Kind::Clip {
            let files: (Option<String>, Option<String>) =
                self.tx.query_row("SELECT image_path, thumb_path FROM items WHERE id = ?1", [row], |r| Ok((r.get(0)?, r.get(1)?)))?;
            self.done.files.extend([files.0, files.1].into_iter().flatten());
        }
        // The quiet trigger forgets the map entry.
        self.tx.execute(&format!("DELETE FROM {} WHERE id = ?1", self.kind.table()), [row])?;
        self.done.rows.push(row);
        Ok(())
    }

    /// Two edits at once: the text from here becomes a row of its own, named after this computer.
    fn copy_of(&mut self, local: &Content) -> Sql<i64> {
        let suffix = format!(" (copy from {})", self.name);
        let copy = match local.clone() {
            Content::Note { body, .. } => {
                let (first, rest) = body.split_once('\n').map_or((body.as_str(), None), |(a, b)| (a, Some(b)));
                let body = format!("{}{suffix}{}", first.trim_end(), rest.map(|r| format!("\n{r}")).unwrap_or_default());
                Content::Note { body, updated: self.now_ms }
            }
            Content::Prompt { name, body, tags, pinned, .. } => {
                let title = if name.trim().is_empty() { body.trim().lines().next().unwrap_or("").chars().take(60).collect() } else { name };
                Content::Prompt { name: format!("{}{suffix}", title.trim()), body, tags, pinned, updated: self.now_ms }
            }
            clip => clip,
        };
        let row = insert_row(self.tx, &copy, None)?;
        self.tx.execute("INSERT OR REPLACE INTO sync_map (row) VALUES (?1)", [row])?;
        Ok(row)
    }
}

/// The item ended at this version.
fn over(tx: &Connection, item: &str, ver: i64) -> Sql<()> {
    tx.execute("INSERT INTO sync_over VALUES (?1, ?2) ON CONFLICT (item) DO UPDATE SET ver = MAX(ver, excluded.ver)", params![item, ver]).map(|_| ())
}

fn with_pin(content: &Content, on: bool) -> Content {
    let mut c = content.clone();
    c.set_pinned(on);
    c
}

/// A clipboard item this computer's Keep time would delete at once.
fn past_keep(tx: &Connection, content: &Content, now_ms: i64) -> Sql<bool> {
    let Some(created) = content.created().filter(|_| !content.pinned()) else { return Ok(false) };
    Ok(created * 1000 + keep_hours(tx)? * 3_600_000 < now_ms)
}

// ---- the features' own tables ----

fn keep_hours(tx: &Connection) -> Sql<i64> {
    let table: bool = tx.query_row("SELECT EXISTS (SELECT 1 FROM sqlite_master WHERE name = 'settings')", [], |r| r.get(0))?;
    if !table {
        return Ok(24);
    }
    Ok(tx.query_row("SELECT value FROM settings WHERE key = 'keep_hours'", [], |r| r.get(0)).optional()?.unwrap_or(24))
}

/// A row, and an image's file. None: gone, copied files, or a picture too large.
fn read_row(tx: &Connection, kind: Kind, row: i64) -> Sql<Option<(Content, Option<String>)>> {
    match kind {
        Kind::Clip => {
            type Clip = (String, String, i64, bool, Option<String>, Option<i64>, Option<i64>);
            let clip: Option<Clip> = tx
                .query_row("SELECT kind, text, created_at, pinned, image_path, width, height FROM items WHERE id = ?1", [row], |r| {
                    Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?))
                })
                .optional()?;
            Ok(clip.and_then(|(what, text, created, pinned, file, width, height)| match (what.as_str(), file) {
                ("text", _) => Some((Content::Text { text, created, pinned }, None)),
                ("image", Some(file)) if std::fs::metadata(&file).is_ok_and(|m| m.len() <= MAX_PICTURE) => Some((
                    Content::Image { picture: Picture::default(), width: width.unwrap_or(0), height: height.unwrap_or(0), created, pinned },
                    Some(file),
                )),
                _ => None,
            }))
        }
        Kind::Note => tx
            .query_row("SELECT body, updated_at FROM notes WHERE id = ?1", [row], |r| {
                Ok((Content::Note { body: r.get(0)?, updated: r.get(1)? }, None))
            })
            .optional(),
        Kind::Prompt => tx
            .query_row("SELECT name, body, tags_json, pinned, updated_at FROM prompts WHERE id = ?1", [row], |r| {
                let tags: String = r.get(2)?;
                let tags = serde_json::from_str(&tags).unwrap_or_default();
                Ok((Content::Prompt { name: r.get(0)?, body: r.get(1)?, tags, pinned: r.get(3)?, updated: r.get(4)? }, None))
            })
            .optional(),
    }
}

/// As notes.rs makes it: the first line, at most 120 characters.
fn note_title(body: &str) -> String {
    body.lines().next().unwrap_or("").trim().chars().take(120).collect()
}

fn write_row(tx: &Connection, row: i64, content: &Content) -> Sql<()> {
    match content {
        Content::Text { text, created, pinned } => {
            tx.execute("UPDATE items SET text = ?2, created_at = ?3, pinned = ?4 WHERE id = ?1", params![row, text, created, pinned])?
        }
        Content::Image { created, pinned, .. } => {
            tx.execute("UPDATE items SET created_at = ?2, pinned = ?3 WHERE id = ?1", params![row, created, pinned])?
        }
        Content::Note { body, updated } => tx.execute(
            "UPDATE notes SET title = ?2, body = ?3, updated_at = ?4 WHERE id = ?1", params![row, note_title(body), body, updated])?,
        Content::Prompt { name, body, tags, pinned, updated } => tx.execute(
            "UPDATE prompts SET name = ?2, body = ?3, tags_json = ?4, pinned = ?5, updated_at = ?6 WHERE id = ?1",
            params![row, name, body, serde_json::to_string(tags).unwrap_or_else(|_| "[]".into()), pinned, updated],
        )?,
    };
    Ok(())
}

fn insert_row(tx: &Connection, content: &Content, files: Option<&(String, String)>) -> Sql<i64> {
    match content {
        Content::Text { text, created, pinned } => tx.execute(
            "INSERT INTO items (kind, text, created_at, pinned) VALUES ('text', ?1, ?2, ?3)", params![text, created, pinned])?,
        Content::Image { width, height, created, pinned, .. } => tx.execute(
            "INSERT INTO items (kind, text, image_path, thumb_path, width, height, created_at, pinned) VALUES ('image', '', ?1, ?2, ?3, ?4, ?5, ?6)",
            params![files.map(|f| &f.0), files.map(|f| &f.1), width, height, created, pinned],
        )?,
        Content::Note { body, updated } => {
            tx.execute("INSERT INTO notes (title, body, updated_at) VALUES (?1, ?2, ?3)", params![note_title(body), body, updated])?
        }
        Content::Prompt { name, body, tags, pinned, updated } => tx.execute(
            "INSERT INTO prompts (name, body, tags_json, pinned, updated_at) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![name, body, serde_json::to_string(tags).unwrap_or_else(|_| "[]".into()), pinned, updated],
        )?,
    };
    Ok(tx.last_insert_rowid())
}
