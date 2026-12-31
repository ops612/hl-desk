//! One round of sync for one store: take in what is new, then send what waits. The network is behind
//! `Service`, so tests run several computers against a pretend one that cuts the line anywhere.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};

use crate::crypto::{b64, hash, lock, new_id, open, unb64};
use crate::keys::Member;
use crate::store::{Applied, Content, Incoming, Kind, Outgoing, Picture, Plain, Store};

/// Items per request, and their locked size (the service takes 4 MB).
const BATCH: usize = 50;
const BATCH_BYTES: usize = 3_000_000;
/// Longest locked item (service: MAX_BODY).
const MAX_BODY: usize = 1_500_000;
/// Pull and push end on their own; this only stops a service that never lets them.
const ROUNDS: usize = 500;

/// An item as it travels.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Wire {
    pub id: String,
    pub kind: Kind,
    pub ver: i64,
    pub key: String,
    pub change: String,
    #[serde(default)]
    pub deleted: bool,
    #[serde(default)]
    pub picture: Option<String>,
    pub body: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires: Option<i64>,
    /// Set by the service.
    #[serde(default, skip_serializing)]
    pub seq: u64,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Page {
    pub items: Vec<Wire>,
    pub more: bool,
    pub next: i64,
}

/// The service's answer to one change.
#[derive(Clone, Debug, PartialEq)]
pub enum Answer {
    Taken,
    /// Somebody was first. None: the service does not have the item.
    Conflict(Option<Box<Wire>>),
    MissingPicture,
    Full,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Fail {
    /// No connection, or it was cut: try later.
    Offline(String),
    /// The keys or the list of computers moved on: ask for the state first.
    Moved,
    /// The service said no (its code): sign in, get in again, ...
    Refused(String),
    /// Something here: the store, a file.
    Local(String),
    /// The person clicked something: that first, then on from here.
    Later,
}

impl From<String> for Fail {
    fn from(e: String) -> Self {
        Fail::Local(e)
    }
}

pub trait Service {
    fn changes(&mut self, kind: Kind, since: i64) -> Result<Page, Fail>;
    fn push(&mut self, key: &str, items: &[Wire]) -> Result<Vec<Answer>, Fail>;
    fn put_picture(&mut self, id: &str, locked: Vec<u8>) -> Result<(), Fail>;
    /// None: the service does not have it (any more).
    fn get_picture(&mut self, id: &str) -> Result<Option<Vec<u8>>, Fail>;
    /// Whether to stop before the next picture (Fail::Later).
    fn busy(&self) -> bool {
        false
    }
}

/// This computer's image files.
pub trait Files {
    fn read(&self, path: &str) -> Result<Vec<u8>, String>;
    /// Stores a picture and its thumbnail as the clipboard feature does.
    fn save(&self, png: &[u8]) -> Result<(String, String), String>;
    fn delete(&self, path: &str);
}

/// What a round did.
#[derive(Debug, Default)]
pub struct Done {
    pub applied: Applied,
    /// Items that did not open or did not fit: left out, for the log.
    pub refused: Vec<String>,
}

impl Done {
    fn add(&mut self, files: &dyn Files, a: Applied) {
        for f in &a.files {
            files.delete(f);
        }
        if a.refused > 0 {
            self.refused.push(format!("{} older version(s)", a.refused));
        }
        self.applied.rows.extend(a.rows);
        self.applied.moved.extend(a.moved);
    }
}

fn tie<'a>(member: &'a Member, key: &'a str, kind: Kind, id: &'a str, ver: &'a [u8; 8], deleted: &'a [u8; 1]) -> [&'a [u8]; 7] {
    [b"item", member.account().as_bytes(), key.as_bytes(), kind.code().as_bytes(), id.as_bytes(), ver, deleted]
}

fn lock_item(member: &Member, kind: Kind, o: &Outgoing) -> Result<Wire, String> {
    let key = member.key_id().to_string();
    let k = member.key(&key, "items").ok_or("the key in use is missing")?;
    let plain = match &o.content {
        Some(content) => serde_json::to_vec(&Plain { from: member.name.clone(), content: content.clone() }).map_err(|e| e.to_string())?,
        None => vec![],
    };
    let (ver, deleted) = (o.ver.to_be_bytes(), [u8::from(o.content.is_none())]);
    let body = b64(&lock(&k, &tie(member, &key, kind, &o.item, &ver, &deleted), &plain));
    let picture = match &o.content {
        Some(Content::Image { picture, .. }) => Some(picture.id.clone()),
        _ => None,
    };
    Ok(Wire { id: o.item.clone(), kind, ver: o.ver, change: o.change.clone(), deleted: o.content.is_none(), picture, body, expires: o.expires, seq: 0, key })
}

enum Opened {
    Yes(Option<Plain>),
    /// We do not have its key yet.
    NoKey,
    No(String),
}

fn open_item(member: &Member, kind: Kind, w: &Wire) -> Opened {
    if w.kind != kind {
        return Opened::No("another kind".into());
    }
    let Some(k) = member.key(&w.key, "items") else { return Opened::NoKey };
    if !member.key_fits(&w.key, w.seq) {
        return Opened::No("locked with a key that was no longer in use".into());
    }
    let (ver, deleted) = (w.ver.to_be_bytes(), [u8::from(w.deleted)]);
    let plain = match unb64(&w.body).and_then(|b| open(&k, &tie(member, &w.key, kind, &w.id, &ver, &deleted), &b)) {
        Ok(p) => p,
        Err(e) => return Opened::No(e),
    };
    if w.deleted {
        return Opened::Yes(None);
    }
    match serde_json::from_slice::<Plain>(&plain) {
        Ok(p) if fits(kind, &p.content) => Opened::Yes(Some(p)),
        Ok(_) => Opened::No("another kind inside".into()),
        // Written by a newer HL Desk.
        Err(e) => Opened::No(format!("not understood: {e}")),
    }
}

fn fits(kind: Kind, c: &Content) -> bool {
    matches!(
        (kind, c),
        (Kind::Clip, Content::Text { .. } | Content::Image { .. }) | (Kind::Note, Content::Note { .. }) | (Kind::Prompt, Content::Prompt { .. })
    )
}

fn picture_tie<'a>(member: &'a Member, p: &'a Picture) -> [&'a [u8]; 4] {
    [b"picture", member.account().as_bytes(), p.key.as_bytes(), p.id.as_bytes()]
}

/// Whether the service gave it a number after everything this store has taken in.
fn is_new(w: &Wire, position: i64) -> bool {
    i64::try_from(w.seq).is_ok_and(|seq| seq > position)
}

/// Opens a page of items and gets the pictures that are missing here.
fn receive(service: &mut dyn Service, member: &Member, store: &Store, files: &dyn Files, wires: &[Wire], now_ms: i64, done: &mut Done) -> Result<Vec<Incoming>, Fail> {
    let mut out = vec![];
    for w in wires {
        let plain = match open_item(member, store.kind, w) {
            Opened::Yes(p) => p,
            // Not skipped: the position stays before it until the key is here.
            Opened::NoKey => return Err(Fail::Moved),
            Opened::No(why) => {
                done.refused.push(format!("{}: {why}", w.id));
                continue;
            }
        };
        let mut saved = None;
        if let Some(Plain { content: c @ Content::Image { picture, .. }, .. }) = &plain {
            if store.wants_picture(&w.id, c, now_ms)? {
                let Some(k) = member.key(&picture.key, "pictures") else { return Err(Fail::Moved) };
                if service.busy() {
                    return Err(Fail::Later);
                }
                let png = match service.get_picture(&picture.id)? {
                    Some(locked) => open(&k, &picture_tie(member, picture), &locked),
                    None => Err("the picture is gone".into()),
                };
                match png.and_then(|p| if b64(&hash(&[&p])) == picture.sha { files.save(&p) } else { Err("another picture".into()) }) {
                    Ok(paths) => saved = Some(paths),
                    Err(why) => {
                        done.refused.push(format!("{}: {why}", w.id));
                        continue;
                    }
                }
            }
        }
        out.push(Incoming { item: w.id.clone(), ver: w.ver, change: w.change.clone(), plain, files: saved });
    }
    Ok(out)
}

/// Takes in everything new and sends everything that waits.
pub fn sync(service: &mut dyn Service, member: &Member, store: &mut Store, files: &dyn Files, now_ms: i64, done: &mut Done) -> Result<(), Fail> {
    let kind = store.kind;
    for _ in 0..ROUNDS {
        let position = store.position()?;
        let mut page = service.changes(kind, position)?;
        if page.next < position {
            return Err(Fail::Offline("the service went back".into()));
        }
        // The number decides whether an old key was still good, so it must be a new one.
        page.items.retain(|w| {
            let new = is_new(w, position);
            if !new {
                done.refused.push(format!("{}: an old number", w.id));
            }
            new
        });
        // One after the other: a cut in the middle of many pictures loses at most one of them.
        let mut ready = vec![];
        let mut reached = position;
        for w in &page.items {
            match receive(service, member, store, files, std::slice::from_ref(w), now_ms, done) {
                Ok(items) => {
                    let picture = items.iter().any(|i| i.files.is_some());
                    ready.extend(items);
                    reached = w.seq as i64;
                    if picture {
                        let applied = store.apply(&std::mem::take(&mut ready), Some(reached), now_ms)?;
                        done.add(files, applied);
                    }
                }
                Err(e) => {
                    let applied = store.apply(&ready, Some(reached), now_ms)?;
                    done.add(files, applied);
                    return Err(e);
                }
            }
        }
        let applied = store.apply(&ready, Some(page.next), now_ms)?;
        done.add(files, applied);
        if !page.more {
            break;
        }
    }

    // How often each item was refused in this call: a service that keeps saying no is left alone.
    let mut tries: HashMap<String, u32> = HashMap::new();
    for _ in 0..ROUNDS {
        let mut waiting = store.collect(BATCH, now_ms)?;
        waiting.retain(|o| tries.get(&o.item).is_none_or(|n| *n < 5));
        let mut wires = vec![];
        let mut sent = vec![];
        let mut bytes = 0;
        for mut o in waiting {
            if let (Some(Content::Image { picture, .. }), Some(file)) = (&mut o.content, &o.picture_file) {
                let png = match files.read(file) {
                    Ok(p) => p,
                    Err(e) => {
                        done.refused.push(format!("{}: {e}", o.item));
                        store.hold(&o, false)?;
                        continue;
                    }
                };
                if service.busy() {
                    return Err(Fail::Later);
                }
                let key = member.key_id().to_string();
                let k = member.key(&key, "pictures").ok_or_else(|| Fail::Local("the key in use is missing".into()))?;
                *picture = Picture { id: new_id(), key, sha: b64(&hash(&[&png])) };
                match service.put_picture(&picture.id, lock(&k, &picture_tie(member, picture), &png)) {
                    Ok(()) => store.picture_stored(&o.item, picture)?,
                    Err(Fail::Refused(code)) if code == "full" || code == "too-large" => {
                        store.hold(&o, code == "full")?;
                        continue;
                    }
                    Err(e) => return Err(e),
                }
            }
            let w = lock_item(member, kind, &o)?;
            if w.body.len() > MAX_BODY {
                store.hold(&o, false)?;
                continue;
            }
            // The rest goes with the next request.
            if bytes + w.body.len() > BATCH_BYTES && !wires.is_empty() {
                break;
            }
            bytes += w.body.len();
            wires.push(w);
            sent.push(o);
        }
        if wires.is_empty() {
            return Ok(());
        }
        let answers = service.push(member.key_id(), &wires)?;
        if answers.len() != sent.len() {
            return Err(Fail::Offline("an answer that does not fit the question".into()));
        }
        for (o, answer) in sent.iter().zip(answers) {
            if answer != Answer::Taken {
                *tries.entry(o.item.clone()).or_default() += 1;
            }
            match answer {
                Answer::Taken => store.taken(o)?,
                Answer::Conflict(Some(theirs)) if theirs.id == o.item && !is_new(&theirs, store.position()?) => {
                    done.refused.push(format!("{}: an old number", theirs.id));
                }
                Answer::Conflict(Some(theirs)) if theirs.id == o.item => {
                    let items = receive(service, member, store, files, &[*theirs], now_ms, done)?;
                    let applied = store.apply(&items, None, now_ms)?;
                    done.add(files, applied);
                }
                Answer::Conflict(Some(_)) => return Err(Fail::Offline("an answer about another item".into())),
                Answer::Conflict(None) => store.unknown(o)?,
                Answer::MissingPicture => store.picture_missing(&o.item)?,
                Answer::Full => store.hold(o, true)?,
            }
        }
    }
    Ok(())
}
