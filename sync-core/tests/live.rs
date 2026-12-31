//! Whole computers (the driver, with files and connections) against the real service running here
//! with a pretend staff sign-in: `node sync/test/serve.mjs`. Skipped without node (or SYNC_LIVE=0).

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::path::PathBuf;
use std::process::{Child, Command as Run, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use rusqlite::{params, Connection};
use sync_core::crypto::{new_id, Key};
use sync_core::driver::{start, Command, Event, Handle, Setup, Status, Vault};
use sync_core::engine::Files;
use sync_core::store::Kind;

struct Service {
    child: Child,
    url: String,
    control: String,
}

impl Service {
    fn new() -> Option<Self> {
        if std::env::var("SYNC_LIVE").is_ok_and(|v| v == "0") {
            return None;
        }
        let script = concat!(env!("CARGO_MANIFEST_DIR"), "/../sync/test/serve.mjs");
        let mut child = Run::new("node").arg(script).stdout(Stdio::piped()).spawn().ok()?;
        let mut line = String::new();
        BufReader::new(child.stdout.take()?).read_line(&mut line).ok()?;
        let v: serde_json::Value = serde_json::from_str(&line).expect("the service starts");
        Some(Service { child, url: v["url"].as_str()?.into(), control: v["control"].as_str()?.into() })
    }

    fn person(&self, sub: &str) {
        http("POST", &format!("{}/person", self.control), &format!(r#"{{"sub":"{sub}","email":"{sub}@example.com"}}"#));
    }
}

impl Drop for Service {
    fn drop(&mut self) {
        let _ = Run::new("kill").arg(self.child.id().to_string()).status();
        let _ = self.child.wait();
    }
}

/// A plain request to this computer; the body of the answer.
fn http(method: &str, url: &str, body: &str) -> String {
    let (host, path) = url.strip_prefix("http://").unwrap().split_once('/').unwrap();
    let mut s = TcpStream::connect(host).unwrap();
    write!(s, "{method} /{path} HTTP/1.1\r\nHost: {host}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
    let mut text = String::new();
    let _ = s.read_to_string(&mut text);
    let body = text.split_once("\r\n\r\n").map(|t| t.1.to_string()).unwrap_or_default();
    // Chunked: one chunk is enough for these.
    if text.to_lowercase().contains("transfer-encoding: chunked") { body.lines().nth(1).unwrap_or("").into() } else { body }
}

#[derive(Clone, Default)]
struct Box_(Arc<Mutex<Option<Key>>>);
impl Vault for Box_ {
    fn get(&self) -> Result<Option<Key>, String> {
        Ok(*self.0.lock().unwrap())
    }
    fn set(&self, k: &Key) -> Result<(), String> {
        *self.0.lock().unwrap() = Some(*k);
        Ok(())
    }
}

struct Disk(PathBuf);
impl Files for Disk {
    fn read(&self, p: &str) -> Result<Vec<u8>, String> {
        std::fs::read(p).map_err(|e| e.to_string())
    }
    fn save(&self, png: &[u8]) -> Result<(String, String), String> {
        let p = self.0.join(new_id());
        std::fs::write(&p, png).unwrap();
        Ok((p.to_string_lossy().into(), p.to_string_lossy().into()))
    }
    fn delete(&self, p: &str) {
        let _ = std::fs::remove_file(p);
    }
}

struct Mac {
    name: String,
    folder: PathBuf,
    vault: Box_,
    handle: Handle,
    told: Arc<Mutex<HashMap<Kind, usize>>>,
    url: String,
    control: String,
}

impl Mac {
    fn new(s: &Service, name: &str) -> Self {
        let folder = std::env::temp_dir().join(format!("hl-live-{}", new_id()));
        std::fs::create_dir_all(&folder).unwrap();
        for (kind, sql) in [
            (Kind::Clip, "CREATE TABLE items (id INTEGER PRIMARY KEY, kind TEXT NOT NULL DEFAULT 'text', text TEXT NOT NULL, image_path TEXT, thumb_path TEXT, width INTEGER, height INTEGER, files_json TEXT, content_hash INTEGER, created_at INTEGER NOT NULL, pinned INTEGER NOT NULL DEFAULT 0); CREATE TABLE settings (key TEXT PRIMARY KEY, value INTEGER NOT NULL);"),
            (Kind::Note, "CREATE TABLE notes (id INTEGER PRIMARY KEY AUTOINCREMENT, title TEXT NOT NULL DEFAULT '', body TEXT NOT NULL DEFAULT '', updated_at INTEGER NOT NULL);"),
            (Kind::Prompt, "CREATE TABLE prompts (id INTEGER PRIMARY KEY AUTOINCREMENT, name TEXT NOT NULL DEFAULT '', body TEXT NOT NULL DEFAULT '', tags_json TEXT NOT NULL DEFAULT '[]', pinned INTEGER NOT NULL DEFAULT 0, updated_at INTEGER NOT NULL);"),
        ] {
            Connection::open(folder.join(kind.file())).unwrap().execute_batch(sql).unwrap();
        }
        let vault = Box_::default();
        let told: Arc<Mutex<HashMap<Kind, usize>>> = Arc::default();
        let handle = Self::launch(&s.url, &s.control, name, &folder, &vault, &told);
        Mac { name: name.into(), folder, vault, handle, told, url: s.url.clone(), control: s.control.clone() }
    }

    fn launch(url: &str, control: &str, name: &str, folder: &PathBuf, vault: &Box_, told: &Arc<Mutex<HashMap<Kind, usize>>>) -> Handle {
        let (control, told, who) = (control.to_string(), told.clone(), name.to_string());
        start(Setup {
            url: url.into(),
            agent: "test".into(),
            folder: folder.clone(),
            name: name.into(),
            files: Box::new(Disk(folder.clone())),
            vault: Box::new(vault.clone()),
            browser: Box::new(move |url| {
                let (control, url) = (control.clone(), url.to_string());
                std::thread::spawn(move || {
                    let go: serde_json::Value = serde_json::from_str(&http("POST", &format!("{control}/browser"), &format!(r#"{{"url":"{url}"}}"#))).unwrap();
                    let go = go["go"].as_str().unwrap().to_string();
                    // Something else knocks first; it must not end the sign-in.
                    let base = go.split("/signed-in").next().unwrap().to_string();
                    http("GET", &format!("{base}/signed-in?login=x&code=y"), "");
                    http("GET", &format!("{base}/favicon.ico"), "");
                    assert!(http("GET", &go, "").contains("You are signed in"));
                });
            }),
            tell: Box::new(move |e| {
                if let Event::Applied(k, _) = e {
                    *told.lock().unwrap().entry(k).or_default() += 1;
                }
            }),
            log: Box::new(move |error, text| println!("{who} {} {text}", if error { "ERROR" } else { "info" })),
        })
        .unwrap()
    }

    /// Quit and open again.
    fn restart(&mut self) {
        self.handle.send(Command::Stop);
        std::thread::sleep(Duration::from_millis(300));
        self.handle = Self::launch(&self.url, &self.control, &self.name, &self.folder, &self.vault, &self.told);
    }

    fn until(&self, what: &str, f: impl Fn(&Status) -> bool) -> Status {
        let end = Instant::now() + Duration::from_secs(20);
        loop {
            let s = self.handle.status();
            if f(&s) {
                return s;
            }
            assert!(Instant::now() < end, "{}: no {what}: {s:#?}", self.name);
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    fn phase(&self, p: &str) -> Status {
        self.until(p, |s| s.phase == p)
    }

    fn db(&self, kind: Kind) -> Connection {
        let c = Connection::open(self.folder.join(kind.file())).unwrap();
        c.busy_timeout(Duration::from_secs(5)).unwrap();
        c
    }

    fn note(&self, text: &str) {
        self.db(Kind::Note).execute("INSERT INTO notes (body, updated_at) VALUES (?1, 1)", [text]).unwrap();
    }

    fn notes(&self) -> Vec<String> {
        let c = self.db(Kind::Note);
        let mut stmt = c.prepare("SELECT body FROM notes ORDER BY body").unwrap();
        let rows = stmt.query_map([], |r| r.get(0)).unwrap().map(Result::unwrap).collect();
        rows
    }

    fn has_notes(&self, want: &[&str]) {
        let end = Instant::now() + Duration::from_secs(20);
        while self.notes() != want {
            assert!(Instant::now() < end, "{}: {:?}, not {want:?}\n{:#?}", self.name, self.notes(), self.handle.status());
            std::thread::sleep(Duration::from_millis(100));
        }
    }

    /// Signs in as the person's first computer.
    fn first(s: &Service, name: &str) -> Self {
        let m = Self::new(s, name);
        m.handle.send(Command::SignIn);
        m.phase("first");
        m.handle.send(Command::First);
        m.phase("on");
        m
    }

    /// Signs in and is let in by `helper`.
    fn next(s: &Service, name: &str, helper: &Mac) -> Self {
        let m = Self::new(s, name);
        m.handle.send(Command::SignIn);
        m.let_in(helper);
        m
    }

    fn let_in(&self, helper: &Mac) {
        let r = helper.until("a request", |s| s.asking.as_ref().is_some_and(|a| a.step == "asked")).asking.unwrap();
        assert_eq!(r.name, self.name);
        helper.handle.send(Command::Continue(r.computer.clone()));
        let number = self.phase("number");
        assert_eq!((number.number.len(), number.helper.as_str()), (6, helper.name.as_str()));
        helper.until("the number box", |s| s.asking.as_ref().is_some_and(|a| a.step == "number"));
        helper.handle.send(Command::Number(r.computer, number.number));
        let done = helper.until("done", |s| s.notice.as_ref().is_some_and(|n| n.code == "connected"));
        assert_eq!(done.notice.unwrap().name, self.name);
        helper.handle.send(Command::SeenNotice);
        self.phase("confirm");
        self.handle.send(Command::Connected);
        self.phase("on");
    }
}

impl Drop for Mac {
    fn drop(&mut self) {
        self.handle.send(Command::Stop);
        std::thread::sleep(Duration::from_millis(100));
        let _ = std::fs::remove_dir_all(&self.folder);
    }
}

#[test]
fn a_person_with_three_computers() {
    let Some(s) = Service::new() else {
        println!("skipped: no node");
        return;
    };
    s.person("ann");
    let a = Mac::first(&s, "Mac A");
    a.note("before");
    let mut b = Mac::next(&s, "Mac B", &a);
    b.has_notes(&["before"]);

    // Both ways, and fast: the news comes over the connection.
    let at = Instant::now();
    b.note("from B");
    a.has_notes(&["before", "from B"]);
    println!("B to A: {:?}", at.elapsed());
    assert!(at.elapsed() < Duration::from_secs(8));
    assert!(a.told.lock().unwrap()[&Kind::Note] > 0);
    a.until("up to date", |s| s.up_to_date && s.synced_at > 0);

    // An image.
    let file = a.folder.join("a.png");
    std::fs::write(&file, vec![9; 300_000]).unwrap();
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs() as i64;
    a.db(Kind::Clip).execute("INSERT INTO items (kind, text, image_path, thumb_path, width, height, created_at) VALUES ('image', '', ?1, ?1, 4, 3, ?2)", params![file.to_string_lossy(), now]).unwrap();
    let end = Instant::now() + Duration::from_secs(20);
    let path = loop {
        if let Ok(p) = b.db(Kind::Clip).query_row("SELECT image_path FROM items", [], |r| r.get::<_, String>(0)) {
            break p;
        }
        assert!(Instant::now() < end, "no image");
        std::thread::sleep(Duration::from_millis(100));
    };
    assert_eq!(std::fs::read(path).unwrap(), vec![9; 300_000]);

    // Quit, edit, open again: the keys are in the file, the edit goes out.
    b.handle.send(Command::Stop);
    std::thread::sleep(Duration::from_millis(300));
    b.db(Kind::Note).execute("UPDATE notes SET body = 'edited', updated_at = 2 WHERE body = 'before'", []).unwrap();
    b.restart();
    b.phase("on");
    a.has_notes(&["edited", "from B"]);
    // Nothing readable in the key file.
    let kept = std::fs::read(b.folder.join("sync.key")).unwrap();
    assert!(!String::from_utf8_lossy(&kept).contains("ann"));

    // One kind off.
    b.handle.send(Command::SetKind(Kind::Note, false));
    b.until("notes off", |s| !s.kinds["note"]);
    a.note("quiet");
    std::thread::sleep(Duration::from_secs(4));
    assert_eq!(b.notes().len(), 2);
    b.handle.send(Command::SetKind(Kind::Note, true));
    b.has_notes(&["edited", "from B", "quiet"]);

    // A third one; then it is removed by B, and A follows to the new key.
    let c = Mac::next(&s, "Mac C", &b);
    // A did not help, so it is told.
    let new = a.until("a word about C", |s| s.notice.is_some()).notice.unwrap();
    assert_eq!((new.code.as_str(), new.name.as_str()), ("other-added", "Mac C"));
    a.handle.send(Command::SeenNotice);
    c.has_notes(&["edited", "from B", "quiet"]);
    let id = b.until("C listed", |s| s.computers.len() == 3).computers.iter().find(|x| x.name == "Mac C").unwrap().id.clone();
    b.handle.send(Command::Remove(id));
    let off = c.phase("off");
    assert_eq!(off.notice.unwrap().code, "removed");
    assert_eq!(c.notes().len(), 3);
    let note = a.until("a word about it", |s| s.notice.as_ref().is_some_and(|n| n.code == "other-removed")).notice.unwrap();
    assert_eq!((note.code.as_str(), note.name.as_str()), ("other-removed", "Mac C"));
    b.note("secret");
    a.has_notes(&["edited", "from B", "quiet", "secret"]);
    a.note("answer");
    b.has_notes(&["answer", "edited", "from B", "quiet", "secret"]);
    assert_eq!(c.notes().len(), 3);

    // The removed one may ask again, as a new computer, and doubles nothing.
    c.handle.send(Command::SeenNotice);
    c.handle.send(Command::SignIn);
    c.let_in(&a);
    c.has_notes(&["answer", "edited", "from B", "quiet", "secret"]);
    a.has_notes(&["answer", "edited", "from B", "quiet", "secret"]);

    // Sign out: the notes stay, the features' files are free of triggers.
    c.handle.send(Command::SignOut);
    c.phase("off");
    let left: i64 = c.db(Kind::Note).query_row("SELECT COUNT(*) FROM sqlite_master WHERE type = 'trigger'", [], |r| r.get(0)).unwrap();
    assert_eq!((left, c.notes().len()), (0, 5));
    a.until("C signed out", |s| s.computers.iter().any(|x| x.name == "Mac C" && x.signed_out));
}

#[test]
fn no_to_a_stranger_and_starting_again() {
    let Some(s) = Service::new() else { return };
    s.person("bob");
    let a = Mac::first(&s, "Mac A");
    a.note("one");
    let b = Mac::new(&s, "Mac B");
    b.handle.send(Command::SignIn);

    // Not me.
    let ask = |a: &Mac| a.until("a request", |s| s.asking.as_ref().is_some_and(|r| r.step == "asked")).asking.unwrap().computer;
    a.handle.send(Command::NotMe(ask(&a)));
    b.until("no", |s| s.notice.as_ref().is_some_and(|n| n.code == "not-let-in"));

    // Three wrong numbers.
    b.handle.send(Command::Ask);
    let id = ask(&a);
    a.handle.send(Command::Continue(id.clone()));
    let right = b.phase("number").number;
    a.until("the number box", |s| s.asking.as_ref().is_some_and(|r| r.step == "number"));
    let wrong = if right == "000000" { "000001" } else { "000000" };
    a.handle.send(Command::Number(id.clone(), wrong.into()));
    a.until("wrong", |s| s.asking.as_ref().is_some_and(|r| r.step == "wrong"));
    a.handle.send(Command::Number(id.clone(), wrong.into()));
    a.handle.send(Command::Number(id.clone(), wrong.into()));
    a.until("over", |s| s.notice.as_ref().is_some_and(|n| n.code == "wrong-number"));
    a.handle.send(Command::Number(id, right));
    b.until("no", |s| s.notice.as_ref().is_some_and(|n| n.code == "not-let-in"));
    assert!(b.notes().is_empty());

    // Start again from B: A is told and may ask to be let in; its note comes along.
    b.note("two");
    b.handle.send(Command::Again);
    b.phase("on");
    let off = a.phase("off");
    assert_eq!(off.notice.unwrap().code, "removed");
    assert_eq!(a.notes(), ["one"]);
    a.handle.send(Command::SignIn);
    a.let_in(&b);
    a.has_notes(&["one", "two"]);
    b.has_notes(&["one", "two"]);

    // Another person signs in on A: nothing of bob's account is shown to them by the service.
    a.handle.send(Command::SignOut);
    a.phase("off");
    s.person("eve");
    a.handle.send(Command::SignIn);
    a.phase("first");
}

#[test]
fn no_connection_is_no_harm() {
    let folder = std::env::temp_dir();
    let h = start(Setup {
        url: "http://127.0.0.1:9".into(), agent: "test".into(), folder: folder.join(new_id()), name: "Mac".into(), files: Box::new(Disk(folder)),
        vault: Box::new(Box_::default()), browser: Box::new(|_| panic!("nothing to open")), tell: Box::new(|_| {}), log: Box::new(|_, _| {}),
    }).unwrap();
    h.send(Command::SignIn);
    let end = Instant::now() + Duration::from_secs(20);
    while h.status().notice.is_none_or(|n| n.code != "no-connection") {
        assert!(Instant::now() < end);
        std::thread::sleep(Duration::from_millis(50));
    }
    assert_eq!(h.status().phase, "off");
}

/// A dishonest service: answers `state` as the test says, and counts what it is asked.
fn liar(state: impl Fn(usize, &serde_json::Value) -> (u16, String) + Send + 'static) -> (String, Arc<Mutex<HashMap<String, usize>>>) {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let (base, asked) = (url.clone(), Arc::<Mutex<HashMap<String, usize>>>::default());
    let count = asked.clone();
    std::thread::spawn(move || {
        let mut first = serde_json::Value::Null;
        for stream in listener.incoming() {
            let mut s = stream.unwrap();
            let mut r = BufReader::new(s.try_clone().unwrap());
            let (mut line, mut len) = (String::new(), 0);
            r.read_line(&mut line).unwrap();
            let path = line.split(' ').nth(1).unwrap_or("").to_string();
            loop {
                let mut h = String::new();
                r.read_line(&mut h).unwrap();
                if let Some(n) = h.to_lowercase().strip_prefix("content-length:") {
                    len = n.trim().parse().unwrap();
                }
                if h.trim().is_empty() {
                    break;
                }
            }
            let mut body = vec![0; len];
            r.read_exact(&mut body).unwrap();
            let body: serde_json::Value = serde_json::from_slice(&body).unwrap_or_default();
            let n = { let mut c = count.lock().unwrap(); let n = c.entry(path.clone()).or_default(); *n += 1; *n };
            let (status, text) = match path.as_str() {
                "/v1/login" => {
                    let port = body["port"].as_u64().unwrap();
                    std::thread::spawn(move || http("GET", &format!("http://127.0.0.1:{port}/signed-in?login=L&code=C"), ""));
                    (200, format!(r#"{{"login":"L","url":"{base}/login/L"}}"#))
                }
                "/v1/login/finish" => (200, r#"{"token":"p.x.y","email":"p@example.com","name":"Mac N"}"#.into()),
                "/v1/first" => { first = body; (200, "{}".into()) }
                "/v1/state" => state(n, &first),
                "/v1/socket" => (404, "{}".into()),
                _ => (200, r#"{"items":[],"more":false,"next":0,"answers":[]}"#.into()),
            };
            let _ = write!(s, "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{text}", text.len());
        }
    });
    (url, asked)
}

fn state(member: bool, first: &serde_json::Value, computers: serde_json::Value) -> String {
    serde_json::json!({ "email": "p@example.com", "member": member, "signedInUntil": 0, "account": first["account"], "key": first["key"], "head": 0,
        "roster": first["roster"], "rosterVersion": u8::from(member), "computers": computers, "seals": [], "pair": null, "asking": [] }).to_string()
}

fn alone(url: &str) -> (Handle, PathBuf) {
    let folder = std::env::temp_dir().join(format!("hl-liar-{}", new_id()));
    std::fs::create_dir_all(&folder).unwrap();
    let h = start(Setup {
        url: url.into(), agent: "test".into(), folder: folder.clone(), name: "Mac N".into(), files: Box::new(Disk(folder.clone())),
        vault: Box::new(Box_::default()), browser: Box::new(|_| {}), tell: Box::new(|_| {}), log: Box::new(|_, t| println!("liar: {t}")),
    }).unwrap();
    h.send(Command::SignIn);
    (h, folder)
}

fn wait(h: &Handle, what: &str, f: impl Fn(&Status) -> bool) -> Status {
    let end = Instant::now() + Duration::from_secs(20);
    loop {
        let s = h.status();
        if f(&s) {
            return s;
        }
        assert!(Instant::now() < end, "no {what}: {s:#?}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// One click is one try: the service cannot make a new computer try numbers until one suits it.
#[test]
fn a_dishonest_service_gets_one_try_per_click() {
    let other = serde_json::json!([{ "id": "o", "name": "Mac O", "seen": 0, "online": true, "signedOut": false }]);
    // It ends every try at once, and in between answers with another refusal that hides the first.
    let (url, asked) = liar(move |n, first| if n % 3 == 0 { (403, r#"{"error":"sign-in-fresh"}"#.into()) } else { (200, state(false, first, other.clone())) });
    let (h, _) = alone(&url);
    wait(&h, "end of the try", |s| s.notice.as_ref().is_some_and(|n| n.code == "not-let-in"));
    let states = || asked.lock().unwrap().get("/v1/state").copied().unwrap_or(0);
    let before = states();
    let end = Instant::now() + Duration::from_secs(35);
    while states() < before + 3 && Instant::now() < end {
        h.send(Command::Look);
        std::thread::sleep(Duration::from_millis(500));
    }
    assert!(states() >= before + 3);
    assert_eq!(asked.lock().unwrap()["/v1/pair/ask"], 1);
    h.send(Command::Ask);
    let end = Instant::now() + Duration::from_secs(10);
    while asked.lock().unwrap()["/v1/pair/ask"] < 2 {
        assert!(Instant::now() < end);
        std::thread::sleep(Duration::from_millis(50));
    }
    h.send(Command::Stop);
}

/// The list in Settings is the locked one, whatever names and computers the service tells.
#[test]
fn a_dishonest_service_cannot_rename_or_add_computers_in_the_list() {
    let (url, _) = liar(|_, first| {
        let made = !first.is_null();
        (200, state(made, first, if made { serde_json::json!([{ "id": "evil", "name": "Mac N", "seen": 1, "online": true, "signedOut": false }]) } else { serde_json::json!([]) }))
    });
    let (h, _) = alone(&url);
    wait(&h, "first", |s| s.phase == "first");
    h.send(Command::First);
    let s = wait(&h, "on", |s| s.phase == "on" && !s.computers.is_empty());
    assert_eq!(s.computers.iter().map(|c| (c.name.as_str(), c.this, c.id == "evil")).collect::<Vec<_>>(), [("Mac N", true, false)]);
    h.send(Command::Stop);
}
