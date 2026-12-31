//! Several computers against a pretend service that cuts the line anywhere. The rule: every text a
//! person typed is still there, unless a person replaced or deleted it with it before their eyes;
//! and in the end all computers show the same.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::PathBuf;
use std::rc::Rc;

use rusqlite::{params, Connection};
use sync_core::crypto::{new_id, Pair};
use sync_core::engine::{sync, Answer, Done, Fail, Files, Page, Service, Wire};
use sync_core::keys::Member;
use sync_core::pair::{Asker, Asking, Helping, Typed};
use sync_core::store::{quietly, Kind, Store};

const NOW: i64 = 1_800_000_000_000;

// ---- chance ----

struct Rng(u64);
impl Rng {
    fn next(&mut self, n: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 11) % n
    }
}

// ---- the service, as sync/src/account.js decides ----

#[derive(Default)]
struct Cloud {
    items: BTreeMap<String, Wire>,
    head: u64,
    key: String,
    pictures: HashMap<String, Vec<u8>>,
    pushes: usize,
}

struct Line {
    cloud: Rc<RefCell<Cloud>>,
    /// Chance in 100 that a request is lost, before or after the service did it.
    cut: u64,
    rng: Rng,
}

impl Line {
    fn run<T>(&mut self, f: impl FnOnce(&mut Cloud) -> Result<T, Fail>) -> Result<T, Fail> {
        if self.rng.next(100) < self.cut {
            return Err(Fail::Offline("cut before".into()));
        }
        let r = f(&mut self.cloud.borrow_mut());
        if self.rng.next(100) < self.cut {
            return Err(Fail::Offline("cut after".into()));
        }
        r
    }
}

impl Service for Line {
    fn changes(&mut self, kind: Kind, since: i64) -> Result<Page, Fail> {
        self.run(|c| {
            let mut items: Vec<Wire> = c.items.values().filter(|i| i.kind == kind && i.seq > since as u64).cloned().collect();
            items.sort_by_key(|i| i.seq);
            let more = items.len() > 3;
            items.truncate(3);
            let next = if more { items.last().unwrap().seq } else { c.head };
            Ok(Page { items, more, next: next as i64 })
        })
    }

    fn push(&mut self, key: &str, items: &[Wire]) -> Result<Vec<Answer>, Fail> {
        // Through JSON, as on the line.
        let items: Vec<Wire> = serde_json::from_str(&serde_json::to_string(items).unwrap()).unwrap();
        self.run(|c| {
            if key != c.key {
                return Err(Fail::Moved);
            }
            c.pushes += 1;
            Ok(items
                .into_iter()
                .map(|mut i| {
                    let had = c.items.get(&i.id);
                    if had.is_some_and(|h| h.change == i.change) {
                        return Answer::Taken;
                    }
                    if had.is_none() && i.deleted {
                        return Answer::Conflict(None);
                    }
                    if i.ver != had.map_or(0, |h| h.ver) + 1 {
                        return Answer::Conflict(had.cloned().map(Box::new));
                    }
                    if i.picture.as_ref().is_some_and(|p| !c.pictures.contains_key(p)) {
                        return Answer::MissingPicture;
                    }
                    c.head += 1;
                    i.seq = c.head;
                    c.items.insert(i.id.clone(), i);
                    Answer::Taken
                })
                .collect())
        })
    }

    fn put_picture(&mut self, id: &str, locked: Vec<u8>) -> Result<(), Fail> {
        self.run(|c| {
            c.pictures.insert(id.into(), locked);
            Ok(())
        })
    }

    fn get_picture(&mut self, id: &str) -> Result<Option<Vec<u8>>, Fail> {
        self.run(|c| Ok(c.pictures.get(id).cloned()))
    }
}

// ---- a computer ----

struct Disk(PathBuf);
impl Files for Disk {
    fn read(&self, path: &str) -> Result<Vec<u8>, String> {
        std::fs::read(path).map_err(|e| e.to_string())
    }
    fn save(&self, png: &[u8]) -> Result<(String, String), String> {
        let p = self.0.join(new_id());
        std::fs::write(&p, png).unwrap();
        Ok((p.to_string_lossy().into(), p.to_string_lossy().into()))
    }
    fn delete(&self, path: &str) {
        let _ = std::fs::remove_file(path);
    }
}

struct Mac {
    member: Member,
    /// The feature's own connection.
    app: Connection,
    store: Store,
    disk: Disk,
    line: Line,
}

fn tables(kind: Kind) -> &'static str {
    match kind {
        Kind::Clip => "CREATE TABLE items (id INTEGER PRIMARY KEY, kind TEXT NOT NULL DEFAULT 'text', text TEXT NOT NULL, image_path TEXT, thumb_path TEXT, width INTEGER, height INTEGER, files_json TEXT, content_hash INTEGER, created_at INTEGER NOT NULL, pinned INTEGER NOT NULL DEFAULT 0);
            CREATE TABLE settings (key TEXT PRIMARY KEY, value INTEGER NOT NULL);",
        Kind::Note => "CREATE TABLE notes (id INTEGER PRIMARY KEY AUTOINCREMENT, title TEXT NOT NULL DEFAULT '', body TEXT NOT NULL DEFAULT '', updated_at INTEGER NOT NULL);",
        Kind::Prompt => "CREATE TABLE prompts (id INTEGER PRIMARY KEY AUTOINCREMENT, name TEXT NOT NULL DEFAULT '', body TEXT NOT NULL DEFAULT '', tags_json TEXT NOT NULL DEFAULT '[]', pinned INTEGER NOT NULL DEFAULT 0, updated_at INTEGER NOT NULL);",
    }
}

impl Mac {
    fn new(cloud: &Rc<RefCell<Cloud>>, member: Member, kind: Kind, cut: u64, seed: u64) -> Self {
        let dir = std::env::temp_dir().join(format!("hl-sim-{}", new_id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join(kind.file());
        let app = Connection::open(&file).unwrap();
        app.execute_batch("PRAGMA synchronous = OFF; PRAGMA journal_mode = MEMORY;").unwrap();
        app.execute_batch(tables(kind)).unwrap();
        let own = Connection::open(&file).unwrap();
        own.execute_batch("PRAGMA synchronous = OFF; PRAGMA journal_mode = MEMORY;").unwrap();
        let store = Store::new(own, kind, &member.name).unwrap();
        Mac { member, app, store, disk: Disk(dir), line: Line { cloud: cloud.clone(), cut, rng: Rng(seed | 1) } }
    }

    fn start(&mut self) {
        self.store.start(&self.member.account().to_string()).unwrap();
    }

    fn sync(&mut self) -> (Result<(), Fail>, Done) {
        let mut done = Done::default();
        let r = sync(&mut self.line, &self.member, &mut self.store, &self.disk, NOW, &mut done);
        if let Err(Fail::Local(e)) = &r {
            panic!("local: {e}");
        }
        (r, done)
    }

    /// Until everything is in and out.
    fn settle(&mut self) -> Done {
        self.line.cut = 0;
        let (r, done) = self.sync();
        r.unwrap();
        assert!(!self.store.waiting().unwrap());
        done
    }

    fn texts(&self) -> Vec<(i64, String)> {
        let sql = match self.store.kind {
            Kind::Clip => "SELECT id, kind || '|' || text || '|' || created_at || '|' || pinned FROM items ORDER BY 2",
            Kind::Note => "SELECT id, body FROM notes ORDER BY 2",
            Kind::Prompt => "SELECT id, name || '|' || body || '|' || tags_json || '|' || pinned FROM prompts ORDER BY 2",
        };
        let mut stmt = self.app.prepare(sql).unwrap();
        let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?))).unwrap().map(Result::unwrap).collect();
        rows
    }

    fn list(&self) -> Vec<String> {
        self.texts().into_iter().map(|t| t.1).collect()
    }

    fn add(&self, text: &str) -> i64 {
        match self.store.kind {
            Kind::Clip => self.app.execute("INSERT INTO items (text, created_at) VALUES (?1, ?2)", params![text, NOW / 1000 - 60]),
            Kind::Note => self.app.execute("INSERT INTO notes (body, updated_at) VALUES (?1, ?2)", params![text, NOW]),
            Kind::Prompt => self.app.execute("INSERT INTO prompts (body, updated_at) VALUES (?1, ?2)", params![text, NOW]),
        }
        .unwrap();
        self.app.last_insert_rowid()
    }

    fn table(&self) -> &'static str {
        match self.store.kind {
            Kind::Clip => "items",
            Kind::Note => "notes",
            Kind::Prompt => "prompts",
        }
    }

    fn edit(&self, row: i64, text: &str) {
        self.app.execute(&format!("UPDATE {} SET body = ?2 WHERE id = ?1", self.table()), params![row, text]).unwrap();
    }

    fn pin(&self, row: i64, on: bool) {
        self.app.execute(&format!("UPDATE {} SET pinned = ?2 WHERE id = ?1", self.table()), params![row, on]).unwrap();
    }

    fn delete(&self, row: i64) {
        self.app.execute(&format!("DELETE FROM {} WHERE id = ?1", self.table()), [row]).unwrap();
    }
}

impl Drop for Mac {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.disk.0);
    }
}

/// `n` computers of one person that are in, sync started.
fn macs(n: usize, kind: Kind, cut: u64, seed: u64) -> Vec<Mac> {
    let cloud = Rc::new(RefCell::new(Cloud::default()));
    let mut all = vec![Member::first("id-0".into(), "Mac 0".into(), &Pair::new())];
    cloud.borrow_mut().key = all[0].key_id().into();
    for i in 1..n {
        let asker = Asker { person: "p".into(), computer: format!("id-{i}"), name: format!("Mac {i}") };
        let mut new = Asking::new(asker.clone());
        let mut helper = Helping::new(&all[0], asker, &new.commit()).unwrap();
        let (public, nonce) = new.answered(&helper.answer).unwrap();
        helper.revealed(&public, &nonce).unwrap();
        assert_eq!(helper.typed(&new.number().unwrap()), Typed::Right);
        let done = helper.allow(&all[0]).unwrap();
        all[0] = done.member;
        all.push(new.allowed(&done.seal).unwrap());
    }
    let mut out: Vec<Mac> = all.into_iter().enumerate().map(|(i, m)| Mac::new(&cloud, m, kind, cut, seed * 31 + i as u64 * 7919 + 1)).collect();
    out.iter_mut().for_each(Mac::start);
    out
}

fn settle_all(all: &mut [Mac]) {
    for _ in 0..4 {
        all.iter_mut().for_each(|m| {
            m.settle();
        });
    }
}

/// Which typed texts ("t17.") a computer still shows.
fn tokens(list: &[String]) -> BTreeSet<String> {
    list.iter().flat_map(|l| l.split_inclusive('.')).filter_map(|w| w.rfind('t').map(|at| w[at..].to_string())).filter(|t| t.ends_with('.')).collect()
}

fn random_life(kind: Kind, seed: u64) {
    let mut rng = Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
    let cut = [0, 10, 30][rng.next(3) as usize];
    let mut all = macs(3, kind, cut, seed);
    let mut n = 0;
    // What a person replaced or deleted while seeing it.
    let mut over: BTreeSet<String> = BTreeSet::new();
    let mut typed: BTreeSet<String> = BTreeSet::new();
    for _ in 0..60 {
        let who = rng.next(3) as usize;
        let m = &mut all[who];
        let rows = m.texts();
        let some = (!rows.is_empty()).then(|| rows[rng.next(rows.len() as u64) as usize].clone());
        match (rng.next(10), some) {
            (0..=1, _) | (_, None) => {
                n += 1;
                m.add(&format!("t{n}."));
                typed.insert(format!("t{n}."));
            }
            (2..=4, Some((row, seen))) if kind != Kind::Clip => {
                n += 1;
                over.extend(tokens(&[seen]));
                m.edit(row, &format!("t{n}."));
                typed.insert(format!("t{n}."));
            }
            (5, Some((row, seen))) => {
                over.extend(tokens(&[seen]));
                m.delete(row);
            }
            (2..=6, Some((row, seen))) if kind != Kind::Note => m.pin(row, !seen.ends_with('1')),
            _ => {
                let _ = m.sync();
            }
        }
    }
    settle_all(&mut all);
    let lists: Vec<_> = all.iter().map(Mac::list).collect();
    assert!(lists.iter().all(|l| *l == lists[0]), "{kind:?} seed {seed}: the computers differ\n{lists:#?}");
    let left = tokens(&lists[0]);
    let lost: Vec<_> = typed.iter().filter(|t| !over.contains(*t) && !left.contains(*t)).collect();
    assert!(lost.is_empty(), "{kind:?} seed {seed}: lost {lost:?}\n{:#?}", lists[0]);
}

fn lives(kind: Kind) {
    for seed in 1..=250 {
        random_life(kind, seed);
    }
}

#[test]
fn random_lives_of_notes() {
    lives(Kind::Note);
}

#[test]
fn random_lives_of_prompts() {
    lives(Kind::Prompt);
}

#[test]
fn random_lives_of_the_clipboard() {
    lives(Kind::Clip);
}

// ---- one case at a time ----

#[test]
fn what_is_there_before_sync_is_joined_not_doubled() {
    let mut all = macs(2, Kind::Note, 0, 1);
    for m in &mut all {
        m.store.stop().unwrap();
        m.add("the same");
    }
    all[0].add("only 0");
    all[1].add("only 1");
    all.iter_mut().for_each(Mac::start);
    settle_all(&mut all);
    for m in &all {
        assert_eq!(m.list(), ["only 0", "only 1", "the same"]);
    }
}

#[test]
fn two_edits_at_once_keep_both() {
    let mut all = macs(2, Kind::Note, 0, 1);
    let row = all[0].add("Title\nbody");
    settle_all(&mut all);
    let there = all[1].texts()[0].0;
    all[0].edit(row, "Title\nbody A");
    all[1].edit(there, "Title\nbody B");
    all[0].settle();
    let done = all[1].settle();
    // The window that has the note open follows its text into the copy.
    let copy = done.applied.moved[0].1;
    assert_eq!((done.applied.moved.len(), done.applied.moved[0].0), (1, there));
    assert!(all[1].texts().contains(&(copy, "Title (copy from Mac 1)\nbody B".into())));
    settle_all(&mut all);
    for m in &all {
        assert_eq!(m.list(), ["Title\nbody A", "Title (copy from Mac 1)\nbody B"]);
    }
}

#[test]
fn a_pin_there_and_an_edit_here_make_no_copy() {
    let mut all = macs(2, Kind::Prompt, 0, 1);
    let row = all[0].add("one");
    settle_all(&mut all);
    for (pinner, editor, text) in [(0, 1, "two"), (1, 0, "three")] {
        let r = all[pinner].texts()[0].0;
        let on = !all[pinner].list()[0].ends_with('1');
        all[pinner].pin(r, on);
        let r = all[editor].texts()[0].0;
        all[editor].edit(r, text);
        all[0].settle();
        settle_all(&mut all);
        for m in &all {
            assert_eq!(m.list(), [format!("|{text}|[]|{}", i32::from(on))]);
        }
    }
    let _ = row;
}

#[test]
fn an_edit_beats_a_delete_whoever_is_first() {
    for first in [0, 1] {
        let mut all = macs(2, Kind::Note, 0, 1);
        let row = all[0].add("one");
        settle_all(&mut all);
        all[0].delete(row);
        let there = all[1].texts()[0].0;
        all[1].edit(there, "two");
        all[first].settle();
        settle_all(&mut all);
        for m in &all {
            assert_eq!(m.list(), ["two"]);
        }
    }
}

#[test]
fn keep_deletes_only_here_and_its_undo_doubles_nothing() {
    let mut all = macs(2, Kind::Clip, 0, 1);
    all[0].add("a");
    settle_all(&mut all);
    quietly(&all[0].app, || all[0].app.execute("DELETE FROM items", [])).unwrap();
    settle_all(&mut all);
    assert_eq!((all[0].list().len(), all[1].list().len()), (0, 1));
    all[0].add("a");
    settle_all(&mut all);
    assert_eq!((all[0].list(), all[0].list().len()), (all[1].list(), 1));
    // By hand it goes everywhere, also when it is old.
    all[1].delete(all[1].texts()[0].0);
    settle_all(&mut all);
    assert_eq!((all[0].list().len(), all[1].list().len()), (0, 0));
}

#[test]
fn quietly_leaves_no_trace_when_it_fails_and_works_without_sync() {
    let conn = Connection::open_in_memory().unwrap();
    assert_eq!(quietly(&conn, || Ok(7)).unwrap(), 7);
    let mut all = macs(1, Kind::Clip, 0, 1);
    let m = &mut all[0];
    m.add("a");
    assert!(quietly(&m.app, || m.app.execute("DELETE FROM nothing", [])).is_err());
    let tx = m.app.unchecked_transaction().unwrap();
    quietly(&tx, || tx.execute("DELETE FROM items", [])).unwrap();
    tx.commit().unwrap();
    m.add("b");
    m.settle();
    assert_eq!(m.line.cloud.borrow().items.len(), 1);
}

#[test]
fn an_item_past_the_keep_time_is_not_taken_in() {
    let mut all = macs(2, Kind::Clip, 0, 1);
    all[0].app.execute("INSERT INTO settings VALUES ('keep_hours', 720)", []).unwrap();
    all[0].app.execute("INSERT INTO items (text, created_at) VALUES ('old', ?1), ('new', ?2)", params![NOW / 1000 - 90_000, NOW / 1000]).unwrap();
    all[0].app.execute("INSERT INTO items (text, created_at, pinned) VALUES ('old pinned', ?1, 1)", [NOW / 1000 - 90_000]).unwrap();
    settle_all(&mut all);
    assert_eq!((all[0].list().len(), all[1].list().len()), (3, 2));
    // The service may forget them when the Keep time of their computer is over; never a pinned one.
    let c = all[0].line.cloud.borrow();
    let mut expires: Vec<_> = c.items.values().map(|i| i.expires).collect();
    expires.sort();
    assert_eq!(expires, [None, Some(NOW - 90_000_000 + 720 * 3_600_000), Some(NOW + 720 * 3_600_000)]);
}

#[test]
fn images_travel_once_and_copied_files_stay() {
    let mut all = macs(2, Kind::Clip, 0, 1);
    let png = vec![7; 5000];
    let (path, _) = all[0].disk.save(&png).unwrap();
    all[0].app.execute("INSERT INTO items (kind, text, image_path, thumb_path, width, height, created_at) VALUES ('image', '', ?1, ?1, 4, 3, ?2)", params![path, NOW / 1000]).unwrap();
    all[0].app.execute("INSERT INTO items (kind, text, files_json, created_at) VALUES ('files', 'a.txt', '[]', ?1)", [NOW / 1000]).unwrap();
    settle_all(&mut all);
    let (row, file): (i64, String) = all[1].app.query_row("SELECT id, image_path FROM items", [], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
    assert_eq!(std::fs::read(&file).unwrap(), png);
    assert_eq!(all[1].list().len(), 1);
    all[1].pin(row, true);
    settle_all(&mut all);
    assert_eq!(all[0].line.cloud.borrow().pictures.len(), 1);
    assert!(all[0].list().contains(&format!("image||{}|1", NOW / 1000)));
    // Deleted there: the file goes here too.
    all[0].app.execute("DELETE FROM items WHERE kind = 'image'", []).unwrap();
    settle_all(&mut all);
    assert!(all[1].list().is_empty() && !std::path::Path::new(&file).exists());
}

#[test]
fn the_service_forgot_an_item_and_it_is_pinned_afterwards() {
    let mut all = macs(2, Kind::Clip, 0, 1);
    all[0].add("a");
    settle_all(&mut all);
    all[0].line.cloud.borrow_mut().items.clear();
    all[1].pin(all[1].texts()[0].0, true);
    all[1].settle();
    settle_all(&mut all);
    for m in &all {
        assert_eq!(m.list(), [format!("text|a|{}|1", NOW / 1000 - 60)]);
    }
}

#[test]
fn signing_out_and_in_again_doubles_nothing_and_keeps_deletes() {
    let mut all = macs(2, Kind::Note, 0, 1);
    for t in ["keep", "edit", "delete"] {
        all[0].add(t);
    }
    settle_all(&mut all);
    all[1].store.stop().unwrap();
    let rows = all[1].texts();
    let row = |t: &str| rows.iter().find(|r| r.1 == t).unwrap().0;
    all[1].edit(row("edit"), "edited");
    all[1].delete(row("delete"));
    all[1].add("new");
    all[1].start();
    settle_all(&mut all);
    for m in &all {
        assert_eq!(m.list(), ["edited", "keep", "new"]);
    }
}

#[test]
fn a_service_that_offers_an_old_version_or_bends_an_item_changes_nothing() {
    let mut all = macs(2, Kind::Note, 0, 1);
    let row = all[0].add("one");
    settle_all(&mut all);
    let cloud = all[0].line.cloud.clone();
    let old = cloud.borrow().items.values().next().unwrap().clone();
    all[0].edit(row, "two");
    settle_all(&mut all);
    let good = cloud.borrow().items[&old.id].clone();
    for (n, bent) in [
        // Yesterday's version as something new.
        Wire { seq: 9, ..old.clone() },
        // Its text under a higher version, another id or as a delete.
        Wire { seq: 9, ver: 9, ..old.clone() },
        Wire { seq: 9, id: new_id(), ..good.clone() },
        Wire { seq: 9, ver: 9, deleted: true, ..good.clone() },
        Wire { seq: 9, ver: 3, body: old.body.clone(), ..good.clone() },
    ].into_iter().enumerate() {
        let mut c = cloud.borrow_mut();
        c.head = 9 + n as u64;
        c.items = BTreeMap::from([(bent.id.clone(), Wire { seq: 9 + n as u64, ..bent })]);
        drop(c);
        let (r, done) = all[1].sync();
        r.unwrap();
        assert_eq!((all[1].list(), done.refused.len()), (vec!["two".to_string()], 1), "{:?}", done.refused);
    }
}

#[test]
fn a_deleted_note_does_not_come_back_in_an_old_version() {
    let mut all = macs(2, Kind::Note, 0, 1);
    let row = all[0].add("one");
    settle_all(&mut all);
    let cloud = all[0].line.cloud.clone();
    let old = cloud.borrow().items.values().next().unwrap().clone();
    all[0].delete(row);
    settle_all(&mut all);
    {
        let mut c = cloud.borrow_mut();
        c.head = 9;
        c.items = BTreeMap::from([(old.id.clone(), Wire { seq: 9, ..old })]);
    }
    for m in &mut all {
        let (r, done) = m.sync();
        r.unwrap();
        assert_eq!((m.list().len(), done.refused.len()), (0, 1));
    }
}

/// The service says "never heard of it" to a delete, then brings the note back.
#[test]
fn a_delete_the_service_denies_holds_all_the_same() {
    let mut all = macs(1, Kind::Note, 0, 1);
    let row = all[0].add("one");
    all[0].settle();
    let cloud = all[0].line.cloud.clone();
    let old = cloud.borrow().items.values().next().unwrap().clone();
    cloud.borrow_mut().items.clear();
    all[0].delete(row);
    all[0].settle();
    {
        let mut c = cloud.borrow_mut();
        c.head = 9;
        c.items = BTreeMap::from([(old.id.clone(), Wire { seq: 9, ..old })]);
    }
    all[0].settle();
    assert!(all[0].list().is_empty());
}

#[test]
fn an_answer_with_an_old_or_a_giant_number_changes_nothing() {
    /// Answers every push with the same item, and every question with the same pages in turn.
    struct Liar(Vec<Page>, Wire);
    impl Service for Liar {
        fn changes(&mut self, _: Kind, since: i64) -> Result<Page, Fail> { Ok(if self.0.is_empty() { Page { items: vec![], more: false, next: since } } else { self.0.remove(0) }) }
        fn push(&mut self, _: &str, i: &[Wire]) -> Result<Vec<Answer>, Fail> { Ok(i.iter().map(|_| Answer::Conflict(Some(Box::new(self.1.clone())))).collect()) }
        fn put_picture(&mut self, _: &str, _: Vec<u8>) -> Result<(), Fail> { Err(Fail::Moved) }
        fn get_picture(&mut self, _: &str) -> Result<Option<Vec<u8>>, Fail> { Ok(None) }
    }
    // The removed computer writes a new version of a note it knows, with the old key.
    let mut all = macs(2, Kind::Note, 0, 1);
    let row = all[0].add("one");
    settle_all(&mut all);
    all[1].edit(all[1].texts()[0].0, "forged");
    all[1].settle();
    let cloud = all[0].line.cloud.clone();
    let forged = cloud.borrow().items.values().next().unwrap().clone();
    let (_, member) = all[0].member.remove("id-1", 1).unwrap();
    all[0].member = member;
    all[0].edit(row, "mine");
    let m = &mut all[0];
    let mut done = Done::default();
    sync(&mut Liar(vec![], Wire { seq: 1, ..forged.clone() }), &m.member, &mut m.store, &m.disk, NOW, &mut done).unwrap();
    assert_eq!((m.list(), done.refused.is_empty()), (vec!["mine".to_string()], false));
    // A number beyond counting must not turn the position back.
    let before = m.store.position().unwrap();
    let giant = Page { items: vec![Wire { seq: (1 << 63) + 5, ..forged.clone() }, Wire { seq: 50, key: "unknown".into(), ..forged.clone() }], more: false, next: before };
    assert_eq!(sync(&mut Liar(vec![giant], forged), &m.member, &mut m.store, &m.disk, NOW, &mut done), Err(Fail::Moved));
    assert!(m.store.position().unwrap() >= before);
}

#[test]
fn an_old_number_or_a_step_back_is_refused() {
    let mut all = macs(2, Kind::Note, 0, 1);
    all[0].add("one");
    settle_all(&mut all);
    // The pretend service answers whatever is asked: an item with a number passed long ago.
    struct Liar(Page);
    impl Service for Liar {
        fn changes(&mut self, _: Kind, _: i64) -> Result<Page, Fail> { Ok(self.0.clone()) }
        fn push(&mut self, _: &str, _: &[Wire]) -> Result<Vec<Answer>, Fail> { Err(Fail::Moved) }
        fn put_picture(&mut self, _: &str, _: Vec<u8>) -> Result<(), Fail> { Err(Fail::Moved) }
        fn get_picture(&mut self, _: &str) -> Result<Option<Vec<u8>>, Fail> { Ok(None) }
    }
    let item = all[0].line.cloud.borrow().items.values().next().unwrap().clone();
    let m = &mut all[1];
    let mut done = Done::default();
    sync(&mut Liar(Page { items: vec![item], more: false, next: 5 }), &m.member, &mut m.store, &m.disk, NOW, &mut done).unwrap();
    assert_eq!(done.refused.len(), 1);
    let back = sync(&mut Liar(Page { items: vec![], more: false, next: 2 }), &m.member, &mut m.store, &m.disk, NOW, &mut done);
    assert!(matches!(back, Err(Fail::Offline(_))));
}

#[test]
fn after_a_removal_the_old_key_is_not_taken_any_more() {
    let mut all = macs(3, Kind::Note, 0, 1);
    all[0].add("before");
    settle_all(&mut all);
    let cloud = all[0].line.cloud.clone();
    let head = cloud.borrow().head;
    let (removal, member) = all[0].member.remove("id-2", head).unwrap();
    cloud.borrow_mut().key = removal.key.clone();
    all[0].member = member;
    // Mac 1 does not know yet: its change waits, nothing is lost.
    all[1].add("mine");
    assert_eq!(all[1].sync().0, Err(Fail::Moved));
    all[0].add("after");
    all[0].settle();
    assert_eq!(all[1].sync().0, Err(Fail::Moved));
    all[1].member.take_seal(&removal.key, "id-0", &removal.seals["id-1"]).unwrap();
    all[1].member.take_roster(&removal.roster, &removal.key, removal.version).unwrap();
    all[1].settle();
    all[0].settle();
    assert_eq!((all[0].list(), all[1].list()), (vec!["after".into(), "before".into(), "mine".into()], all[0].list()));
    // The removed one cannot read what is new, and what it slips in is refused.
    assert_eq!(all[2].sync().0, Err(Fail::Moved));
    cloud.borrow_mut().key = all[2].member.key_id().into();
    all[2].store.apply(&[], Some(3), NOW).unwrap();
    all[2].add("intruder");
    all[2].sync().0.unwrap();
    let (r, done) = all[0].sync();
    r.unwrap();
    assert_eq!((all[0].list().len(), done.refused.len()), (3, 1));
}

#[test]
fn a_text_too_long_stays_here_and_stops_nothing() {
    let mut all = macs(2, Kind::Note, 0, 1);
    all[0].add(&"x".repeat(2_000_000));
    all[0].add("short");
    all[0].settle();
    all[1].settle();
    assert_eq!((all[0].store.held().unwrap(), all[1].list()), ((1, 0), vec!["short".into()]));

    // One that grew too long is not overwritten by an edit or a delete from the other side.
    for delete in [false, true] {
        let mut all = macs(2, Kind::Note, 0, 1);
        let row = all[0].add("one");
        settle_all(&mut all);
        let long = "y".repeat(2_000_000);
        all[0].edit(row, &long);
        all[0].settle();
        let there = all[1].texts()[0].0;
        if delete { all[1].delete(there) } else { all[1].edit(there, "two") }
        settle_all(&mut all);
        assert!(all[0].list().iter().any(|t| t.contains(&long)), "delete: {delete}");
        assert_eq!(all[1].list(), if delete { vec![] } else { vec!["two".to_string()] });
        // Short again, it goes out.
        let row = all[0].texts().iter().find(|t| t.1.contains("yyy")).unwrap().0;
        all[0].edit(row, "short again");
        settle_all(&mut all);
        assert!(all[1].list().contains(&"short again".to_string()));
        assert_eq!(all[0].store.held().unwrap(), (0, 0));
    }
}

#[test]
fn a_lock_while_deleting_quietly_leaves_no_open_transaction() {
    let mut all = macs(1, Kind::Clip, 0, 1);
    let m = &mut all[0];
    m.add("a");
    m.app.busy_timeout(std::time::Duration::from_millis(20)).unwrap();
    let other = Connection::open(m.disk.0.join(Kind::Clip.file())).unwrap();
    other.execute_batch("BEGIN IMMEDIATE").unwrap();
    assert!(quietly(&m.app, || m.app.execute("DELETE FROM items", [])).is_err());
    other.execute_batch("COMMIT").unwrap();
    assert!(m.app.is_autocommit());
    m.add("b");
    assert_eq!(other.query_row("SELECT COUNT(*) FROM items", [], |r| r.get::<_, i64>(0)).unwrap(), 2);
}

#[test]
fn a_cut_among_pictures_keeps_those_that_came() {
    let mut all = macs(2, Kind::Clip, 0, 1);
    for i in 0..10 {
        let (path, _) = all[0].disk.save(&[i; 100]).unwrap();
        all[0].app.execute("INSERT INTO items (kind, text, image_path, thumb_path, width, height, created_at) VALUES ('image', '', ?1, ?1, 4, 3, ?2)", params![path, NOW / 1000 - i64::from(i)]).unwrap();
    }
    all[0].settle();
    all[1].line.cut = 30;
    let mut tries = 0;
    while all[1].sync().0.is_err() {
        tries += 1;
        assert!(tries < 60);
    }
    let files = std::fs::read_dir(&all[1].disk.0).unwrap().filter(|f| f.as_ref().unwrap().path().extension().is_none()).count();
    // One file per image (the test's thumbnail is the same file), none left over from the cuts.
    assert_eq!((all[1].list().len(), files), (10, 10));
}

#[test]
fn a_pin_elsewhere_does_not_change_where_a_copy_came_from() {
    let mut all = macs(2, Kind::Clip, 0, 1);
    all[0].add("a");
    settle_all(&mut all);
    all[1].pin(all[1].texts()[0].0, true);
    settle_all(&mut all);
    assert!(sync_core::store::origins(&all[0].app).is_empty());
    assert_eq!(sync_core::store::origins(&all[1].app).into_values().collect::<Vec<_>>(), ["Mac 0"]);
}

#[test]
fn nothing_new_sends_nothing() {
    let mut all = macs(2, Kind::Prompt, 0, 1);
    let row = all[0].add("one");
    settle_all(&mut all);
    let before = all[0].line.cloud.borrow().pushes;
    all[0].edit(row, "two");
    all[0].edit(row, "one");
    settle_all(&mut all);
    assert_eq!(all[0].line.cloud.borrow().pushes, before);
}
