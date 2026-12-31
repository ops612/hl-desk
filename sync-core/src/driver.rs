//! One thread that owns everything about sync. The window sends commands and gets a `Status` to
//! draw; the service's news and the window's edits wake it. Nothing here knows Tauri.

use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::crypto::{b64, lock, new_id, open, random, Key, Pair};
use crate::engine::{sync, Done, Fail, Files};
use crate::keys::Member;
use crate::net::{Http, PairView, State};
use crate::pair::{Asker, Asking, Helping, Typed};
use crate::store::{Applied, Kind, Store};

/// Edits go out when the typing has stopped this long.
const QUIET: Duration = Duration::from_secs(2);
const LOOK: Duration = Duration::from_secs(1);
/// Without news the state is asked for anyway: the connection may be blocked somewhere.
const REFRESH: Duration = Duration::from_secs(300);
/// Unfinished tries to let a computer in, per hour: each one is a chance for a dishonest service.
const HELP_TRIES: usize = 5;
const SIGN_IN_WAIT: Duration = Duration::from_secs(600);

/// Where the key of the key file is kept: Keychain, Windows Credential Manager.
pub trait Vault: Send {
    /// None: there is none (yet).
    fn get(&self) -> Result<Option<Key>, String>;
    fn set(&self, key: &Key) -> Result<(), String>;
}

pub enum Event {
    Status(Status),
    /// Rows changed in a store: the lists and an open editor follow.
    Applied(Kind, Applied),
}

pub struct Setup {
    pub url: String,
    pub agent: String,
    /// The folder with clipboard.db, notes.db, prompts.db; the key file goes there too.
    pub folder: PathBuf,
    /// This computer's name, as the person's other computers show it.
    pub name: String,
    pub files: Box<dyn Files + Send>,
    pub vault: Box<dyn Vault>,
    pub browser: Box<dyn Fn(&str) + Send>,
    pub tell: Box<dyn Fn(Event) + Send>,
    /// (is it an error, text). Never contents, names of things or keys.
    pub log: Box<dyn Fn(bool, &str) + Send>,
}

/// What the window shows.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Status {
    /// off, signing-in, first, alone, waiting, number, confirm, on
    pub phase: String,
    pub email: String,
    /// number: to type on the helper.
    pub number: String,
    /// waiting, number, confirm: the name of the computer that helps.
    pub helper: String,
    pub computers: Vec<Listed>,
    pub kinds: BTreeMap<String, bool>,
    /// Another computer wants in.
    pub asking: Option<Request>,
    /// Something to say once: a code the window has words for, and a name in it.
    pub notice: Option<Notice>,
    pub up_to_date: bool,
    /// Milliseconds; 0: never.
    pub synced_at: i64,
    pub sign_in_again: bool,
    /// The service's room for this person is used up.
    pub full: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Listed {
    pub id: String,
    pub name: String,
    pub this: bool,
    pub seen: i64,
    pub online: bool,
    pub signed_out: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Request {
    pub computer: String,
    pub name: String,
    /// asked, busy (waiting for its key), number, wrong
    pub step: String,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Notice {
    pub code: String,
    pub name: String,
}

#[derive(Debug)]
pub enum Command {
    SignIn,
    CancelSignIn,
    SignOut,
    /// "Yes, this is my first computer."
    First,
    /// "Start again from this one."
    Again,
    /// Ask to be let in (again).
    Ask,
    CancelAsk,
    /// "My other computer says it is connected."
    Connected,
    Continue(String),
    NotMe(String),
    Number(String, String),
    Remove(String),
    SetKind(Kind, bool),
    SeenNotice,
    /// The window opened: look now.
    Look,
    // From inside.
    News(u64),
    SignedIn(u64, Result<(String, String), String>),
    Stop,
}

/// The window's handle on the thread.
#[derive(Clone)]
pub struct Handle {
    to: Sender<Command>,
    status: Arc<Mutex<Status>>,
}

impl Handle {
    pub fn send(&self, c: Command) {
        let _ = self.to.send(c);
    }

    pub fn status(&self) -> Status {
        self.status.lock().map(|s| s.clone()).unwrap_or_default()
    }
}

/// The key file, locked with the vault's key.
#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct Saved {
    computer: String,
    token: String,
    email: String,
    member: Option<Member>,
    /// Sent, and the answer not seen: it counts if the service has it.
    pending: Option<Member>,
    off: Vec<Kind>,
    synced_at: i64,
}

impl Saved {
    /// The staff ID: the first part of the token.
    fn person(&self) -> String {
        self.token.split('.').next().unwrap_or("").into()
    }
}

struct Driver {
    s: Setup,
    http: Http,
    saved: Saved,
    status: Status,
    shared: Arc<Mutex<Status>>,
    me: Sender<Command>,
    stores: Vec<Store>,
    line: Option<tokio::task::JoinHandle<()>>,
    /// Old connections and sign-ins speak with an old number.
    round: Arc<AtomicU64>,
    asking: Option<Asking>,
    gift: Option<Member>,
    helping: Option<(String, Helping)>,
    helped: Vec<Instant>,
    /// Ask the service for its state first.
    stale: bool,
    pull: bool,
    checked: Instant,
    retry_at: Option<Instant>,
    fails: u32,
    unsent: (i64, Instant),
}

pub fn start(s: Setup) -> Result<Handle, String> {
    let (to, from) = channel();
    let shared = Arc::new(Mutex::new(Status { phase: "off".into(), ..Default::default() }));
    let handle = Handle { to: to.clone(), status: shared.clone() };
    let http = Http::new(&s.url, &s.agent)?;
    std::thread::Builder::new()
        .name("sync".into())
        .spawn(move || {
            let now = Instant::now();
            let mut d = Driver {
                saved: Saved::default(), status: Status::default(), shared, me: to, stores: vec![], line: None, round: Arc::default(),
                asking: None, gift: None, helping: None, helped: vec![], stale: true, pull: true, checked: now, retry_at: None, fails: 0, unsent: (0, now), s, http,
            };
            d.saved = d.load();
            d.begin();
            d.run(&from);
        })
        .map_err(|e| e.to_string())?;
    Ok(handle)
}

fn now_ms() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}

impl Driver {
    // ---- the key file ----

    fn file(&self) -> PathBuf {
        self.s.folder.join("sync.key")
    }

    fn load(&self) -> Saved {
        let Ok(bytes) = std::fs::read(self.file()) else { return Saved::default() };
        let read = || -> Result<Saved, String> {
            let key = self.s.vault.get()?.ok_or("the system's store has no key for it")?;
            serde_json::from_slice(&open(&key, &[b"key file"], &bytes)?).map_err(|e| e.to_string())
        };
        read().unwrap_or_else(|e| {
            (self.s.log)(true, &format!("the key file cannot be opened, signed out: {e}"));
            Saved::default()
        })
    }

    /// Before anything is sent that depends on it: a key that is only in memory is lost with a crash.
    fn save(&self) -> Result<(), Fail> {
        let write = || -> Result<(), String> {
            let key = match self.s.vault.get()? {
                Some(k) => k,
                None => {
                    let k = random();
                    self.s.vault.set(&k)?;
                    k
                }
            };
            let bytes = lock(&key, &[b"key file"], &serde_json::to_vec(&self.saved).map_err(|e| e.to_string())?);
            let part = self.file().with_extension("part");
            let mut f = std::fs::File::create(&part).map_err(|e| e.to_string())?;
            f.write_all(&bytes).and_then(|()| f.sync_all()).map_err(|e| e.to_string())?;
            drop(f);
            std::fs::rename(&part, self.file()).map_err(|e| e.to_string())
        };
        write().map_err(|e| Fail::Local(format!("could not keep the keys: {e}")))
    }

    // ---- the loop ----

    fn run(&mut self, from: &Receiver<Command>) {
        self.show();
        loop {
            match from.recv_timeout(if self.saved.token.is_empty() { REFRESH } else { LOOK }) {
                Ok(Command::Stop) | Err(RecvTimeoutError::Disconnected) => {
                    self.hang_up();
                    return;
                }
                Ok(c) => {
                    if let Err(e) = self.command(c) {
                        self.failed(e);
                    }
                }
                Err(RecvTimeoutError::Timeout) => {}
            }
            if let Err(e) = self.look() {
                self.failed(e);
            }
            self.show();
        }
    }

    fn show(&mut self) {
        let s = &mut self.status;
        s.email = self.saved.email.clone();
        s.kinds = Kind::ALL.iter().map(|k| (k.code().to_string(), !self.saved.off.contains(k))).collect();
        s.synced_at = self.saved.synced_at;
        if self.saved.token.is_empty() && s.phase != "signing-in" {
            s.phase = "off".into();
            s.up_to_date = false;
        }
        let mut shared = self.shared.lock().expect("status");
        if *shared != *s {
            *shared = s.clone();
            (self.s.tell)(Event::Status(s.clone()));
        }
    }

    fn notice(&mut self, code: &str, name: &str) {
        self.status.notice = Some(Notice { code: code.into(), name: name.into() });
    }

    fn failed(&mut self, e: Fail) {
        self.status.up_to_date = false;
        match e {
            Fail::Offline(why) => {
                self.fails += 1;
                let wait = [5, 15, 30, 60, 300][(self.fails as usize - 1).min(4)];
                self.retry_at = Some(Instant::now() + Duration::from_secs(wait));
                if self.fails == 1 {
                    (self.s.log)(false, &format!("not reached: {why}"));
                }
            }
            Fail::Moved => self.stale = true,
            Fail::Refused(code) => self.refused(&code),
            Fail::Local(why) => {
                (self.s.log)(true, &why);
                self.notice("failed", "");
                self.retry_at = Some(Instant::now() + Duration::from_secs(60));
            }
        }
    }

    fn refused(&mut self, code: &str) {
        (self.s.log)(false, &format!("refused: {code}"));
        match code {
            // Removed on another computer, or "Start again" there.
            "signed-out" => {
                let was_in = self.saved.member.is_some();
                self.forget();
                self.notice(if was_in { "removed" } else { "signed-out" }, "");
            }
            "sign-in-again" => {
                self.hang_up();
                self.status.sign_in_again = true;
            }
            "sign-in-fresh" => self.notice("sign-in-fresh", ""),
            // The keys went, the place stayed (the app was closed in the middle of Allow).
            "already-in" => {
                self.leave();
                self.notice("sign-in-once-more", "");
            }
            "pair-over" => {
                self.helping = None;
                self.status.asking = None;
                self.stale = true;
            }
            "roster-moved" | "other-account" | "not-in" | "not-first" => self.stale = true,
            _ => {
                self.notice("failed", "");
                self.retry_at = Some(Instant::now() + Duration::from_secs(60));
            }
        }
    }

    fn hang_up(&mut self) {
        self.round.fetch_add(1, Ordering::SeqCst);
        if let Some(l) = self.line.take() {
            l.abort();
        }
    }

    /// Signed in (or not) at start, after sign-in, and when this computer got in.
    fn begin(&mut self) {
        self.hang_up();
        self.http.token = self.saved.token.clone();
        self.http.account = self.saved.member.as_ref().map(|m| m.account().to_string()).unwrap_or_default();
        self.stores.clear();
        self.stale = true;
        self.pull = true;
        self.retry_at = None;
        self.status.sign_in_again = false;
        if self.saved.token.is_empty() {
            return;
        }
        let round = self.round.load(Ordering::SeqCst);
        self.line = Some(self.http.listen(self.me.clone(), move || Command::News(round)));
        if self.saved.member.is_some() {
            self.status.phase = "on".into();
            for kind in Kind::ALL {
                if !self.saved.off.contains(&kind) {
                    self.open_store(kind);
                }
            }
        }
    }

    fn open_store(&mut self, kind: Kind) {
        let Some(m) = &self.saved.member else { return };
        let file = self.s.folder.join(kind.file());
        if !file.exists() {
            return;
        }
        let made = Connection::open(file).map_err(|e| e.to_string()).and_then(|c| Store::new(c, kind, &m.name)).and_then(|mut s| s.start(m.account()).map(|()| s));
        match made {
            Ok(s) => self.stores.push(s),
            Err(e) => (self.s.log)(true, &format!("{}: {e}", kind.file())),
        }
    }

    /// Takes the triggers out; the features then work as if there never was sync.
    fn close_stores(&mut self) {
        for mut s in std::mem::take(&mut self.stores) {
            if let Err(e) = s.stop() {
                (self.s.log)(true, &format!("{}: {e}", s.kind.file()));
            }
        }
    }

    /// Signed out here: keys and token go, the items stay.
    fn forget(&mut self) {
        self.hang_up();
        self.close_stores();
        self.saved = Saved { off: self.saved.off.clone(), ..Default::default() };
        if let Err(Fail::Local(e)) = self.save() {
            (self.s.log)(true, &e);
            let _ = std::fs::remove_file(self.file());
        }
        self.http.token.clear();
        self.http.account.clear();
        (self.asking, self.gift, self.helping) = (None, None, None);
        self.status = Status { phase: "off".into(), notice: self.status.notice.take(), ..Default::default() };
    }

    fn leave(&mut self) {
        if !self.saved.token.is_empty() {
            // Without a connection the computer stays listed until somebody removes it.
            let _ = self.http.post("leave", json!({}));
        }
        self.forget();
    }

    // ---- commands ----

    fn command(&mut self, c: Command) -> Result<(), Fail> {
        match c {
            Command::SignIn => self.sign_in(),
            Command::CancelSignIn => {
                self.round.fetch_add(1, Ordering::SeqCst);
                self.status.phase = if self.saved.member.is_some() { "on" } else { "off" }.into();
                self.begin();
                Ok(())
            }
            Command::SignedIn(round, r) => {
                if round != self.round.load(Ordering::SeqCst) {
                    return Ok(());
                }
                match r {
                    Ok((token, email)) => {
                        let before = self.saved.person();
                        self.saved.token = token;
                        self.saved.email = email;
                        // Another person on this computer: not their keys.
                        if !before.is_empty() && before != self.saved.person() {
                            self.close_stores();
                            (self.saved.member, self.saved.pending) = (None, None);
                        }
                        self.save()?;
                        self.status.phase = "waiting".into();
                        self.begin();
                    }
                    Err(code) => {
                        self.status.phase = if self.saved.member.is_some() { "on" } else { "off" }.into();
                        self.begin();
                        self.notice(&code, "");
                    }
                }
                Ok(())
            }
            Command::SignOut => {
                self.status.notice = None;
                self.leave();
                Ok(())
            }
            Command::First => self.first("first"),
            Command::Again => self.first("again"),
            Command::Ask => {
                (self.asking, self.gift) = (None, None);
                self.status.notice = None;
                self.ask()
            }
            Command::CancelAsk => {
                let id = self.saved.computer.clone();
                let _ = self.http.post("pair/stop", json!({ "computer": id }));
                self.status.notice = None;
                self.leave();
                Ok(())
            }
            Command::Connected => {
                if let Some(m) = self.gift.take() {
                    self.saved.member = Some(m);
                    self.save()?;
                    self.asking = None;
                    let id = self.saved.computer.clone();
                    self.begin();
                    let _ = self.http.post("pair/stop", json!({ "computer": id }));
                }
                Ok(())
            }
            Command::Continue(computer) => self.help(&computer),
            Command::NotMe(computer) => {
                self.helping = None;
                self.status.asking = None;
                self.stale = true;
                self.http.post("pair/stop", json!({ "computer": computer })).map(|_| ())
            }
            Command::Number(computer, number) => self.number(&computer, &number),
            Command::Remove(computer) => self.remove(&computer),
            Command::SetKind(kind, on) => {
                self.saved.off.retain(|k| *k != kind);
                if !on {
                    self.saved.off.push(kind);
                }
                self.save()?;
                if let Some(at) = self.stores.iter().position(|s| s.kind == kind) {
                    let mut s = self.stores.remove(at);
                    s.stop()?;
                }
                if on {
                    self.open_store(kind);
                    self.pull = true;
                }
                Ok(())
            }
            Command::SeenNotice => {
                self.status.notice = None;
                Ok(())
            }
            Command::Look => {
                self.retry_at = None;
                self.stale |= self.checked.elapsed() > Duration::from_secs(10);
                Ok(())
            }
            Command::News(round) => {
                if round == self.round.load(Ordering::SeqCst) {
                    (self.stale, self.pull, self.retry_at) = (true, true, None);
                }
                Ok(())
            }
            Command::Stop => Ok(()),
        }
    }

    // ---- sign-in ----

    fn sign_in(&mut self) -> Result<(), Fail> {
        self.status.notice = None;
        if self.saved.computer.is_empty() {
            self.saved.computer = new_id();
        }
        let listener = TcpListener::bind("127.0.0.1:0").map_err(|e| Fail::Local(e.to_string()))?;
        let port = listener.local_addr().map_err(|e| Fail::Local(e.to_string()))?.port();
        let verifier = b64(&random::<32>());
        let challenge = b64(ring::digest::digest(&ring::digest::SHA256, verifier.as_bytes()).as_ref());
        let begun = self.http.post("login", json!({ "challenge": challenge, "port": port }));
        let answer = match begun {
            Ok(a) => a,
            Err(e) => {
                self.notice("no-connection", "");
                return Err(e);
            }
        };
        let text = |k: &str| answer.get(k).and_then(|v| v.as_str()).unwrap_or("").to_string();
        let (login, url) = (text("login"), text("url"));
        if !url.starts_with(&format!("{}/login/", self.http.url)) {
            return Err(Fail::Offline("a sign-in address that is not the service's".into()));
        }
        self.hang_up();
        let round = self.round.fetch_add(1, Ordering::SeqCst) + 1;
        self.status.phase = "signing-in".into();
        (self.s.browser)(&url);
        let finish = Http::new(&self.http.url, &self.s.agent)?;
        let (me, now, computer, name) = (self.me.clone(), self.round.clone(), self.saved.computer.clone(), self.s.name.clone());
        std::thread::spawn(move || {
            let over = Instant::now() + SIGN_IN_WAIT;
            let result = wait_for_code(&listener, &login, || now.load(Ordering::SeqCst) == round && Instant::now() < over).and_then(|code| {
                let body = json!({ "login": login, "code": code, "verifier": verifier, "device": computer, "name": name });
                let r = finish.post("login/finish", body).map_err(|e| match e {
                    Fail::Refused(c) if c == "too-many-computers" => c,
                    _ => "sign-in-failed".into(),
                })?;
                let text = |k: &str| r.get(k).and_then(|v| v.as_str()).unwrap_or("").to_string();
                Ok((text("token"), text("email")))
            });
            let _ = me.send(Command::SignedIn(round, result));
        });
        Ok(())
    }

    // ---- first computer ----

    fn first(&mut self, path: &str) -> Result<(), Fail> {
        self.status.notice = None;
        let m = Member::first(self.saved.computer.clone(), self.s.name.clone(), &Pair::new());
        self.saved.pending = Some(m.clone());
        self.save()?;
        self.http.post(path, json!({ "account": m.account(), "key": m.key_id(), "roster": m.locked_roster(&m.roster)? }))?;
        self.adopt()?;
        self.begin();
        Ok(())
    }

    fn adopt(&mut self) -> Result<(), Fail> {
        self.saved.member = self.saved.pending.take();
        self.save()
    }

    // ---- a new computer asks ----

    fn ask(&mut self) -> Result<(), Fail> {
        let asking = Asking::new(Asker { person: self.saved.person(), computer: self.saved.computer.clone(), name: self.s.name.clone() });
        self.http.post("pair/ask", json!({ "commit": asking.commit() }))?;
        self.asking = Some(asking);
        self.gift = None;
        self.status.phase = "waiting".into();
        self.stale = true;
        Ok(())
    }

    fn asked(&mut self, st: &State) -> Result<(), Fail> {
        let Some(asking) = &mut self.asking else {
            let live = st.computers.iter().any(|c| !c.signed_out);
            if st.computers.is_empty() || !live {
                // Nobody who could help: the person decides.
                self.status.phase = if st.computers.is_empty() { "first" } else { "alone" }.into();
                return Ok(());
            }
            if self.status.notice.as_ref().is_some_and(|n| n.code == "not-let-in") {
                return Ok(());
            }
            return self.ask();
        };
        let Some(pair) = &st.pair else {
            // Not me, a wrong number, or too late.
            self.asking = None;
            self.gift = None;
            self.status.phase = "waiting".into();
            self.notice("not-let-in", "");
            return Ok(());
        };
        if let Some(a) = &pair.answer {
            self.status.helper = a.name.clone();
            let first = asking.number().is_none();
            let (public, nonce) = match asking.answered(&a.answer) {
                Ok(r) => r,
                Err(e) => return self.wrong_talk(&e),
            };
            if first || pair.step == "answered" {
                self.http.post("pair/reveal", json!({ "pub": public, "nonce": nonce }))?;
            }
            self.status.phase = "number".into();
            self.status.number = asking.number().unwrap_or_default();
        }
        if let (Some(seal), None) = (&pair.seal, &self.gift) {
            match asking.allowed(seal) {
                Ok(m) => self.gift = Some(m),
                Err(e) => return self.wrong_talk(&e),
            }
        }
        if self.gift.is_some() {
            self.status.phase = "confirm".into();
        }
        Ok(())
    }

    /// Something in Allow does not add up: a fault, or somebody in the middle. It ends here.
    fn wrong_talk(&mut self, why: &str) -> Result<(), Fail> {
        (self.s.log)(true, &format!("allow: {why}"));
        (self.asking, self.gift) = (None, None);
        self.status.phase = "waiting".into();
        self.notice("not-let-in", "");
        let id = self.saved.computer.clone();
        self.http.post("pair/stop", json!({ "computer": id })).map(|_| ())
    }

    // ---- this computer helps ----

    fn requests(&mut self, st: &State) -> Result<(), Fail> {
        if let Some((id, helping)) = &mut self.helping {
            let id = id.clone();
            match st.asking.iter().find(|p| p.computer == id) {
                Some(PairView { reveal: Some(r), .. }) => {
                    let fresh = !helping.ready();
                    if let Err(e) = helping.revealed(&r.public, &r.nonce) {
                        (self.s.log)(true, &format!("allow: {e}"));
                        self.helping = None;
                        self.status.asking = None;
                        return self.http.post("pair/stop", json!({ "computer": id })).map(|_| ());
                    }
                    if let (true, Some(a)) = (fresh, &mut self.status.asking) {
                        a.step = "number".into();
                    }
                    return Ok(());
                }
                Some(_) => return Ok(()),
                // The other side stopped.
                None => self.helping = None,
            }
        }
        self.status.asking = st.asking.iter().find(|p| p.step == "asked").map(|p| Request { computer: p.computer.clone(), name: p.asked.name.clone(), step: "asked".into() });
        Ok(())
    }

    fn help(&mut self, computer: &str) -> Result<(), Fail> {
        self.helped.retain(|t| t.elapsed() < Duration::from_secs(3600));
        if self.helped.len() >= HELP_TRIES {
            self.notice("too-many-tries", "");
            return Ok(());
        }
        let st = self.http.state()?;
        let Some(p) = st.asking.iter().find(|p| p.computer == computer && p.step == "asked") else {
            self.stale = true;
            return Ok(());
        };
        let member = self.saved.member.as_ref().ok_or("not in")
            .map_err(|e| Fail::Local(e.into()))?;
        let asker = Asker { person: self.saved.person(), computer: p.computer.clone(), name: p.asked.name.clone() };
        let helping = Helping::new(member, asker, &p.asked.commit)?;
        self.helped.push(Instant::now());
        let a = &helping.answer;
        self.http.post("pair/answer", json!({ "computer": p.computer, "commit": p.asked.commit, "pub": a.public, "nonce": a.nonce }))?;
        self.status.asking = Some(Request { computer: p.computer.clone(), name: p.asked.name.clone(), step: "busy".into() });
        self.helping = Some((p.computer.clone(), helping));
        self.stale = true;
        Ok(())
    }

    fn number(&mut self, computer: &str, number: &str) -> Result<(), Fail> {
        let Some((id, helping)) = &mut self.helping else { return Ok(()) };
        if id != computer || !helping.ready() {
            return Ok(());
        }
        match helping.typed(number) {
            Typed::Wrong => {
                if let Some(a) = &mut self.status.asking {
                    a.step = "wrong".into();
                }
                Ok(())
            }
            Typed::Over => {
                self.helping = None;
                self.status.asking = None;
                self.notice("wrong-number", "");
                self.http.post("pair/stop", json!({ "computer": computer })).map(|_| ())
            }
            Typed::Right => {
                for _ in 0..3 {
                    let member = self.saved.member.clone().ok_or_else(|| Fail::Local("not in".into()))?;
                    let Some((_, helping)) = &self.helping else { return Ok(()) };
                    let done = helping.allow(&member)?;
                    match self.http.post("pair/allow", json!({ "computer": computer, "seal": done.seal, "roster": done.roster, "rosterVersion": done.version })) {
                        Ok(_) => {
                            self.saved.member = Some(done.member);
                            self.save()?;
                            let name = self.status.asking.take().map(|a| a.name).unwrap_or_default();
                            self.helping = None;
                            self.helped.pop();
                            self.stale = true;
                            self.notice("connected", &name);
                            return Ok(());
                        }
                        // Another computer changed the list in between: on top of that.
                        Err(Fail::Refused(c)) if c == "roster-moved" => {
                            let st = self.http.state()?;
                            self.follow(&st)?;
                        }
                        Err(e) => return Err(e),
                    }
                }
                Err(Fail::Refused("roster-moved".into()))
            }
        }
    }

    fn remove(&mut self, computer: &str) -> Result<(), Fail> {
        for _ in 0..5 {
            let st = self.http.state()?;
            self.follow(&st)?;
            let Some(member) = self.saved.member.clone() else { return Ok(()) };
            if !member.roster.computers.iter().any(|c| c.id == computer) {
                self.stale = true;
                return Ok(());
            }
            let (r, next) = member.remove(computer, st.head)?;
            self.saved.pending = Some(next);
            self.save()?;
            let body = json!({ "computer": computer, "key": r.key, "head": st.head, "roster": r.roster, "rosterVersion": r.version, "seals": r.seals });
            match self.http.post("remove", body) {
                Ok(_) => {
                    self.adopt()?;
                    (self.stale, self.pull) = (true, true);
                    return Ok(());
                }
                Err(Fail::Refused(c)) if c == "roster-moved" => {}
                Err(e) => return Err(e),
            }
        }
        Err(Fail::Refused("roster-moved".into()))
    }

    // ---- keeping up ----

    /// Follows the keys and the list of computers. False: this computer is not in any more.
    fn follow(&mut self, st: &State) -> Result<bool, Fail> {
        // The answer to our last First, Again or Remove was lost: the service has it or not.
        if let Some(p) = &self.saved.pending {
            let theirs = st.member && st.account.as_deref() == Some(p.account()) && st.roster_version == p.roster.version && st.key.as_deref() == Some(p.key_id());
            let first = self.saved.member.is_none();
            if theirs {
                self.adopt()?;
                if first {
                    self.begin();
                }
            } else if self.saved.member.is_some() {
                self.saved.pending = None;
                self.save()?;
            }
        }
        let Some(m) = &mut self.saved.member else { return Ok(false) };
        if !st.member || st.account.as_deref() != Some(m.account()) {
            // "Start again" on another computer.
            self.close_stores();
            (self.saved.member, self.saved.pending) = (None, None);
            self.save()?;
            self.http.account.clear();
            self.notice("started-again", "");
            return Ok(false);
        }
        let key = st.key.clone().unwrap_or_default();
        let before = (m.roster.version, m.key_id().to_string());
        for s in &st.seals {
            if let Err(e) = m.take_seal(&s.key, &s.sender, &s.body) {
                (self.s.log)(true, &format!("a new key: {e}"));
            }
        }
        let gone = m.take_roster(st.roster.as_deref().unwrap_or(""), &key, st.roster_version)?;
        if (m.roster.version, m.key_id().to_string()) != before {
            self.save()?;
        }
        if let Some(name) = gone.first() {
            self.notice("other-removed", name);
        }
        Ok(true)
    }

    fn look(&mut self) -> Result<(), Fail> {
        if self.saved.token.is_empty() || self.status.phase == "signing-in" || self.status.sign_in_again || self.retry_at.is_some_and(|t| Instant::now() < t) {
            return Ok(());
        }
        self.retry_at = None;
        if self.stale || self.checked.elapsed() > REFRESH {
            // Without news for long: look at the items too.
            self.pull |= self.checked.elapsed() > REFRESH;
            let st = self.http.state()?;
            self.checked = Instant::now();
            self.stale = false;
            if let Some(e) = &st.email {
                self.saved.email = e.clone();
            }
            let inside = self.follow(&st)?;
            self.status.computers = st.computers.iter().map(|c| Listed { id: c.id.clone(), name: c.name.clone(), this: c.id == self.saved.computer, seen: c.seen, online: c.online, signed_out: c.signed_out }).collect();
            if !inside {
                self.status.up_to_date = false;
                self.fails = 0;
                return self.asked(&st);
            }
            self.status.phase = "on".into();
            (self.status.number, self.status.helper) = (String::new(), String::new());
            self.requests(&st)?;
        }
        self.fails = 0;
        self.exchange()
    }

    fn exchange(&mut self) -> Result<(), Fail> {
        if self.stores.is_empty() && self.status.phase != "on" {
            return Ok(());
        }
        let mut unsent = 0;
        for s in &self.stores {
            unsent += s.unsent()?;
        }
        if unsent != self.unsent.0 {
            self.unsent = (unsent, Instant::now());
        }
        let send = unsent > 0 && self.unsent.1.elapsed() >= QUIET;
        if !self.pull && !send {
            if unsent > 0 {
                self.status.up_to_date = false;
            }
            return Ok(());
        }
        self.pull = false;
        let member = self.saved.member.clone().ok_or_else(|| Fail::Local("not in".into()))?;
        let mut full = false;
        let mut result = Ok(());
        for store in &mut self.stores {
            let mut done = Done::default();
            result = sync(&mut self.http, &member, store, &*self.s.files, now_ms(), &mut done);
            for why in done.refused.iter().take(5) {
                (self.s.log)(true, &format!("{}: left out: {why}", store.kind.code()));
            }
            if done.too_long > 0 {
                (self.s.log)(false, &format!("{}: {} too long to sync", store.kind.code(), done.too_long));
            }
            full |= done.full;
            if done.applied != Applied::default() {
                (self.s.tell)(Event::Applied(store.kind, done.applied));
            }
            if result.is_err() {
                break;
            }
        }
        self.status.full = full;
        if let Err(e) = result {
            self.pull = true;
            return Err(e);
        }
        self.unsent = (0, Instant::now());
        self.status.up_to_date = true;
        // Once a minute is enough for the file.
        let now = now_ms();
        let old = now - self.saved.synced_at > 60_000;
        self.saved.synced_at = now;
        if old {
            self.save()?;
        }
        Ok(())
    }
}

/// The browser comes back to 127.0.0.1 with the one-time code for this sign-in. Anything else that
/// knocks gets nothing.
fn wait_for_code(listener: &TcpListener, login: &str, go_on: impl Fn() -> bool) -> Result<String, String> {
    listener.set_nonblocking(true).map_err(|e| e.to_string())?;
    while go_on() {
        let Ok((mut stream, _)) = listener.accept() else {
            std::thread::sleep(Duration::from_millis(100));
            continue;
        };
        let _ = stream.set_nonblocking(false);
        let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
        let mut head = [0; 4096];
        let n = stream.read(&mut head).unwrap_or(0);
        let head = String::from_utf8_lossy(&head[..n]);
        let query = head.strip_prefix("GET /signed-in?").and_then(|r| r.split(' ').next()).unwrap_or("");
        let value = |k: &str| query.split('&').find_map(|p| p.strip_prefix(k)?.strip_prefix('=')).unwrap_or("").to_string();
        let ours = !login.is_empty() && value("login") == login && !value("code").is_empty();
        let (status, text) = if ours { ("200 OK", "You are signed in. You can close this page and go back to HL Desk.") } else { ("404 Not Found", "") };
        let page = format!("<!doctype html><meta charset=utf-8><title>HL Desk</title><body style=\"font:16px sans-serif;text-align:center;margin-top:20vh\">{text}");
        let _ = write!(stream, "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nCache-Control: no-store\r\nReferrer-Policy: no-referrer\r\nConnection: close\r\n\r\n{page}", page.len());
        if ours {
            return Ok(value("code"));
        }
    }
    Err("sign-in-stopped".into())
}
