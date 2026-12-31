//! A second computer without a window, for the test of the installed app (test-ui/app-sync.mjs):
//! it reads one command per line and prints one line of JSON for each.
//!   cargo run --example computer -- <service url> <folder> <name> <control url>
//!   status | signin | ask | connected | dump | sql <clip|note|prompt> <statement> | image <file>

use std::io::{BufRead, Read, Write};
use std::net::TcpStream;
use std::path::PathBuf;

use rusqlite::{params, Connection};
use serde_json::{json, Value};
use sync_core::crypto::{new_id, Key};
use sync_core::driver::{start, Command, Setup, Vault};
use sync_core::engine::Files;
use sync_core::store::Kind;

/// Only for tests: a real vault is the system's own.
struct File(PathBuf);
impl Vault for File {
    fn get(&self) -> Result<Option<Key>, String> {
        Ok(std::fs::read(&self.0).ok().and_then(|k| k.try_into().ok()))
    }
    fn set(&self, k: &Key) -> Result<(), String> {
        std::fs::write(&self.0, k).map_err(|e| e.to_string())
    }
}

struct Disk(PathBuf);
impl Files for Disk {
    fn read(&self, p: &str) -> Result<Vec<u8>, String> {
        std::fs::read(p).map_err(|e| e.to_string())
    }
    fn save(&self, png: &[u8]) -> Result<(String, String), String> {
        let p = self.0.join(format!("{}.png", new_id())).to_string_lossy().into_owned();
        std::fs::write(&p, png).map_err(|e| e.to_string())?;
        Ok((p.clone(), p))
    }
    fn delete(&self, p: &str) {
        let _ = std::fs::remove_file(p);
    }
}

fn http(method: &str, url: &str, body: &str) -> String {
    let (host, path) = url.strip_prefix("http://").unwrap().split_once('/').unwrap();
    let mut s = TcpStream::connect(host).unwrap();
    write!(s, "{method} /{path} HTTP/1.0\r\nHost: {host}\r\nContent-Length: {}\r\n\r\n{body}", body.len()).unwrap();
    let mut text = String::new();
    let _ = s.read_to_string(&mut text);
    text.split_once("\r\n\r\n").map(|t| t.1.to_string()).unwrap_or_default()
}

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let (url, folder, name, control) = (a[1].clone(), PathBuf::from(&a[2]), a[3].clone(), a[4].clone());
    std::fs::create_dir_all(&folder).unwrap();
    let db = |kind: Kind| Connection::open(folder.join(kind.file())).unwrap();
    db(Kind::Clip).execute_batch("CREATE TABLE IF NOT EXISTS items (id INTEGER PRIMARY KEY, kind TEXT NOT NULL DEFAULT 'text', text TEXT NOT NULL, image_path TEXT, thumb_path TEXT, width INTEGER, height INTEGER, files_json TEXT, content_hash INTEGER, created_at INTEGER NOT NULL, pinned INTEGER NOT NULL DEFAULT 0); CREATE TABLE IF NOT EXISTS settings (key TEXT PRIMARY KEY, value INTEGER NOT NULL);").unwrap();
    db(Kind::Note).execute_batch("CREATE TABLE IF NOT EXISTS notes (id INTEGER PRIMARY KEY AUTOINCREMENT, title TEXT NOT NULL DEFAULT '', body TEXT NOT NULL DEFAULT '', updated_at INTEGER NOT NULL);").unwrap();
    db(Kind::Prompt).execute_batch("CREATE TABLE IF NOT EXISTS prompts (id INTEGER PRIMARY KEY AUTOINCREMENT, name TEXT NOT NULL DEFAULT '', body TEXT NOT NULL DEFAULT '', tags_json TEXT NOT NULL DEFAULT '[]', pinned INTEGER NOT NULL DEFAULT 0, updated_at INTEGER NOT NULL);").unwrap();
    let handle = start(Setup {
        url, agent: "second computer".into(), folder: folder.clone(), name,
        files: Box::new(Disk(folder.clone())),
        vault: Box::new(File(folder.join("vault"))),
        browser: Box::new(move |url| {
            let (control, body) = (control.clone(), json!({ "url": url }).to_string());
            std::thread::spawn(move || {
                let go: Value = serde_json::from_str(&http("POST", &format!("{control}/browser"), &body)).unwrap();
                http("GET", go["go"].as_str().unwrap(), "");
            });
        }),
        tell: Box::new(|_| {}),
        log: Box::new(|error, text| eprintln!("second computer {}: {text}", if error { "ERROR" } else { "info" })),
    })
    .unwrap();
    for line in std::io::stdin().lock().lines().map_while(Result::ok) {
        let (what, rest) = line.split_once(' ').unwrap_or((&line, ""));
        let kind = |k: &str| serde_json::from_value::<Kind>(json!(k)).unwrap();
        let out = match what {
            "status" => json!(handle.status()),
            "signin" => { handle.send(Command::SignIn); json!("ok") }
            "ask" => { handle.send(Command::Ask); json!("ok") }
            "connected" => { handle.send(Command::Connected); json!("ok") }
            "sql" => {
                let (k, sql) = rest.split_once(' ').unwrap();
                json!(db(kind(k)).execute(sql, []).map_err(|e| e.to_string()))
            }
            "image" => {
                let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs() as i64;
                json!(db(Kind::Clip).execute("INSERT INTO items (kind, text, image_path, thumb_path, width, height, created_at) VALUES ('image', '', ?1, ?1, 32, 32, ?2)", params![rest, now]).map_err(|e| e.to_string()))
            }
            "dump" => {
                let all = |k: Kind, sql: &str| -> Vec<String> { db(k).prepare(sql).unwrap().query_map([], |r| r.get(0)).unwrap().map(Result::unwrap).collect() };
                json!({
                    "clip": all(Kind::Clip, "SELECT kind || ':' || text FROM items ORDER BY id"),
                    "note": all(Kind::Note, "SELECT body FROM notes ORDER BY body"),
                    "prompt": all(Kind::Prompt, "SELECT name || '|' || body || '|' || tags_json || '|' || pinned FROM prompts ORDER BY id"),
                })
            }
            _ => json!("unknown"),
        };
        println!("{out}");
    }
    handle.send(Command::Stop);
}
