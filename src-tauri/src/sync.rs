//! Sync between one person's computers, the app side. The work is in ../sync-core (docs/sync-plan.md);
//! this file gives it the app's folder, the system's key store, the browser and the windows.
//!
//! The service's address is baked in at build time (HL_SYNC_URL, build.yml). Without it there is no
//! Sync part in Settings and no thread. A person who does not sign in: no request, no trigger.
//! Page events: "sync://status" (Status), "notes://changed" and "prompts://changed" (Applied),
//! "clipboard://changed". Commands are named "sync_<name>" and routed here by lib.rs.

use std::sync::OnceLock;

use serde::Deserialize;
use sync_core::crypto::Key;
use sync_core::driver::{self, Command, Event, Handle, Setup, Status, Vault};
use sync_core::engine::Files;
use sync_core::store::Kind;
use tauri::{ipc::Invoke, AppHandle, Emitter, Manager};

use crate::applog;

const URL: Option<&str> = option_env!("HL_SYNC_URL");

static HANDLE: OnceLock<Handle> = OnceLock::new();

/// The service's address. For tests on this computer only, the environment may name a local one.
fn url() -> Option<String> {
    let port = |u: &str| u.strip_prefix("http://127.0.0.1:").is_some_and(|p| p.parse::<u16>().is_ok());
    let local = std::env::var("HL_SYNC_URL").ok().filter(|u| port(u));
    local.or_else(|| URL.map(str::trim).filter(|u| u.starts_with("https://")).map(Into::into))
}

/// The name in System Settings (macOS) or the computer name (Windows).
fn computer_name() -> String {
    #[cfg(target_os = "macos")]
    let name = std::process::Command::new("scutil").args(["--get", "ComputerName"]).output().ok().map(|o| String::from_utf8_lossy(&o.stdout).into_owned());
    #[cfg(not(target_os = "macos"))]
    let name = std::env::var("COMPUTERNAME").ok();
    // The service trims it once more and says what it made of it.
    let name: String = name.unwrap_or_default().split_whitespace().collect::<Vec<_>>().join(" ").chars().filter(|c| !c.is_control()).take(60).collect();
    let name = name.trim();
    if name.is_empty() { "Computer".into() } else { name.into() }
}

/// Keychain on macOS, Credential Manager on Windows.
struct System;

impl System {
    fn entry() -> Result<keyring::Entry, String> {
        keyring::Entry::new("HL Desk", "Sync key").map_err(|e| e.to_string())
    }
}

/// Test hook (no window): `hl-desk --sync-test` stores a key in the system's store, reads it back,
/// deletes it and writes the result and this computer's name to <temp>/hl-desk-sync-test.txt.
pub fn cli_test(args: &[String]) -> bool {
    if !args.iter().any(|a| a == "--sync-test") {
        return false;
    }
    let round = || -> Result<bool, keyring::Error> {
        let entry = keyring::Entry::new("HL Desk", "Sync test")?;
        entry.set_secret(&[7; 32])?;
        let same = entry.get_secret()? == [7; 32];
        entry.delete_credential()?;
        Ok(same && matches!(entry.get_secret(), Err(keyring::Error::NoEntry)))
    };
    let _ = std::fs::write(std::env::temp_dir().join("hl-desk-sync-test.txt"), format!("key store: {:?}\nname: {}\n", round(), computer_name()));
    true
}

impl Vault for System {
    fn get(&self) -> Result<Option<Key>, String> {
        match Self::entry()?.get_secret() {
            Ok(k) => k.try_into().map(Some).map_err(|_| "the stored key has another length".into()),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(e) => Err(e.to_string()),
        }
    }

    fn set(&self, key: &Key) -> Result<(), String> {
        Self::entry()?.set_secret(key).map_err(|e| e.to_string())
    }
}

struct Images(AppHandle);

impl Files for Images {
    fn read(&self, path: &str) -> Result<Vec<u8>, String> {
        std::fs::read(path).map_err(|e| e.to_string())
    }

    fn save(&self, png: &[u8]) -> Result<(String, String), String> {
        crate::clipboard::save_synced_image(&self.0, png)
    }

    fn delete(&self, path: &str) {
        crate::clipboard::delete_synced_image(&self.0, path);
    }
}

fn tell(app: &AppHandle, event: Event) {
    let sent = match event {
        Event::Status(s) => app.emit("sync://status", s),
        Event::Applied(Kind::Clip, _) => app.emit("clipboard://changed", ()),
        Event::Applied(Kind::Note, a) => app.emit("notes://changed", a),
        Event::Applied(Kind::Prompt, a) => app.emit("prompts://changed", a),
    };
    if let Err(e) = sent {
        applog::warn(&format!("sync: could not tell the window: {e}"));
    }
}

/// Called once at start-up, after the three stores have made their tables.
pub fn init(app: &AppHandle) {
    let Some(url) = url() else { return };
    let folder = match app.path().app_data_dir() {
        Ok(d) => d,
        Err(e) => return applog::error(&format!("sync: no app data folder: {e}")),
    };
    let events = app.clone();
    let started = driver::start(Setup {
        url,
        agent: concat!("HL-Desk/", env!("CARGO_PKG_VERSION")).into(),
        folder,
        name: computer_name(),
        files: Box::new(Images(app.clone())),
        vault: Box::new(System),
        browser: Box::new(|url| {
            if let Err(e) = crate::open_in_browser(url) {
                applog::error(&format!("sync: could not open the browser: {e}"));
            }
        }),
        tell: Box::new(move |e| tell(&events, e)),
        log: Box::new(|error, text| if error { applog::error(&format!("sync: {text}")) } else { applog::info(&format!("sync: {text}")) }),
    });
    match started {
        Ok(h) => drop(HANDLE.set(h)),
        Err(e) => applog::error(&format!("sync: could not start: {e}")),
    }
}

/// None: this build has no sync.
#[tauri::command]
fn sync_status() -> Option<Status> {
    HANDLE.get().map(Handle::status)
}

#[derive(Deserialize)]
#[serde(tag = "do", rename_all = "kebab-case")]
enum Ask {
    SignIn,
    CancelSignIn,
    SignOut,
    First,
    Again,
    Ask,
    CancelAsk,
    Connected,
    Continue { computer: String },
    NotMe { computer: String },
    Number { computer: String, number: String },
    Remove { computer: String },
    SetKind { kind: Kind, on: bool },
    SeenNotice,
    Look,
}

/// What a person clicked. The answer comes as a new status.
#[tauri::command]
fn sync_do(ask: Ask) -> Result<(), String> {
    let command = match ask {
        Ask::SignIn => Command::SignIn,
        Ask::CancelSignIn => Command::CancelSignIn,
        Ask::SignOut => Command::SignOut,
        Ask::First => Command::First,
        Ask::Again => Command::Again,
        Ask::Ask => Command::Ask,
        Ask::CancelAsk => Command::CancelAsk,
        Ask::Connected => Command::Connected,
        Ask::Continue { computer } => Command::Continue(computer),
        Ask::NotMe { computer } => Command::NotMe(computer),
        Ask::Number { computer, number } => Command::Number(computer, number),
        Ask::Remove { computer } => Command::Remove(computer),
        Ask::SetKind { kind, on } => Command::SetKind(kind, on),
        Ask::SeenNotice => Command::SeenNotice,
        Ask::Look => Command::Look,
    };
    HANDLE.get().ok_or("Sync is not part of this build.")?.send(command);
    Ok(())
}

pub fn commands() -> impl Fn(Invoke) -> bool + Send + Sync + 'static {
    tauri::generate_handler![sync_status, sync_do]
}
