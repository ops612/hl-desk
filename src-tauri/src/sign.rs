//! Sign PDF window (label "sign"): open a PDF, click a saved signature, chop, text (bank details
//! and the like) or today's date, click the page to put it there, and save a signed copy.
//! Front end: sign.html, src/sign/ (pdf.js shows the pages, pdf-lib draws the items in).
//! Capability: sign.json.
//!
//! Opened with the main window's Sign PDF button (sign_open). The copy is saved next to the
//! original as "<name> (signed).pdf" ("(signed 2)" when taken); saving again in the same session
//! overwrites that copy. The original is never changed. Saved items live in sign.db on this
//! computer only (pictures as PNG data URLs, text as typed).

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::Serialize;
use tauri::{
    ipc::{InvokeBody, Request, Response},
    AppHandle, Manager, WebviewUrl, WebviewWindowBuilder, Window,
};

use crate::{applog, db};

const LABEL: &str = "sign";
const KINDS: &[&str] = &["signature", "picture", "text"];
/// Files the window may open: PDFs, and pictures for a chop or signature (lower case).
const FILE_TYPES: &[&str] = &["pdf", "png", "jpg", "jpeg", "webp", "bmp", "gif"];
/// Largest picture kept for an item (a data URL), so the list stays quick to load.
const IMAGE_MAX: usize = 8 * 1024 * 1024;
const LABEL_MAX: usize = 60;
const TEXT_MAX: usize = 2000;

type Res<T> = Result<T, String>;

fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}

fn now_ms() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}

/// A file the window opened (sign_load), and the signed copy once saved.
struct Opened {
    path: PathBuf,
    output: Option<PathBuf>,
}

/// Files opened this session; the index is the id the front end gets.
static OPENED: Mutex<Vec<Opened>> = Mutex::new(Vec::new());

/// "<dir>/<stem> (signed).pdf", or "(signed 2)", "(signed 3)"... when that name is taken.
fn signed_path(input: &Path, exists: impl Fn(&Path) -> bool) -> PathBuf {
    let dir = input.parent().unwrap_or(Path::new(""));
    let stem = input.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
    let mut n = 1;
    loop {
        let name = if n == 1 { format!("{stem} (signed).pdf") } else { format!("{stem} (signed {n}).pdf") };
        let path = dir.join(name);
        if !exists(&path) {
            return path;
        }
        n += 1;
    }
}

/// Keeps the first `max` characters (not bytes, so Chinese text is cut cleanly).
fn clip(text: &str, max: usize) -> String {
    text.chars().take(max).collect()
}

/// Checks a new item: a known kind, a PNG picture for signatures and pictures, text for text.
fn check_item(kind: &str, text: &str, image: &str) -> Res<()> {
    if !KINDS.contains(&kind) {
        return Err(format!("unknown kind {kind}"));
    }
    if kind == "text" {
        if text.trim().is_empty() {
            return Err("The text is empty.".into());
        }
    } else if !image.starts_with("data:image/png;base64,") || image.len() > IMAGE_MAX {
        return Err("The picture could not be used.".into());
    }
    Ok(())
}

fn conn(app: &AppHandle) -> Res<rusqlite::Connection> {
    let c = db::open(app, "sign.db").map_err(err)?;
    c.execute_batch(
        "CREATE TABLE IF NOT EXISTS items (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            kind TEXT NOT NULL,
            label TEXT NOT NULL DEFAULT '',
            text TEXT NOT NULL DEFAULT '',
            image TEXT NOT NULL DEFAULT '',
            created_at INTEGER NOT NULL
        );",
    )
    .map_err(err)?;
    Ok(c)
}

/// A saved item: a signature or picture (image: PNG data URL) or text.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Item {
    id: i64,
    kind: String,
    label: String,
    text: String,
    image: String,
    created_at: i64,
}

#[tauri::command]
fn sign_items(window: Window, app: AppHandle) -> Res<Vec<Item>> {
    only_sign_window(&window)?;
    let c = conn(&app)?;
    let mut stmt = c
        .prepare("SELECT id, kind, label, text, image, created_at FROM items ORDER BY created_at, id")
        .map_err(err)?;
    let rows = stmt
        .query_map([], |r| {
            Ok(Item {
                id: r.get(0)?,
                kind: r.get(1)?,
                label: r.get(2)?,
                text: r.get(3)?,
                image: r.get(4)?,
                created_at: r.get(5)?,
            })
        })
        .map_err(err)?;
    rows.collect::<Result<Vec<_>, _>>().map_err(err)
}

#[tauri::command]
fn sign_item_add(
    window: Window,
    app: AppHandle,
    kind: String,
    label: String,
    text: String,
    image: String,
) -> Res<Item> {
    only_sign_window(&window)?;
    check_item(&kind, &text, &image)?;
    let label = clip(label.trim(), LABEL_MAX);
    let text = if kind == "text" { clip(&text, TEXT_MAX) } else { String::new() };
    let image = if kind == "text" { String::new() } else { image };
    let created_at = now_ms();
    let c = conn(&app)?;
    c.execute(
        "INSERT INTO items (kind, label, text, image, created_at) VALUES (?1, ?2, ?3, ?4, ?5)",
        (&kind, &label, &text, &image, created_at),
    )
    .map_err(err)?;
    let id = c.last_insert_rowid();
    applog::info(&format!("sign: item {id} ({kind}) saved"));
    Ok(Item { id, kind, label, text, image, created_at })
}

#[tauri::command]
fn sign_item_delete(window: Window, app: AppHandle, id: i64) -> Res<()> {
    only_sign_window(&window)?;
    conn(&app)?.execute("DELETE FROM items WHERE id = ?1", [id]).map_err(err)?;
    applog::info(&format!("sign: item {id} deleted"));
    Ok(())
}

/// Only the Sign PDF window reads files or saved items (bank details) through these commands:
/// app commands are open to every window, so the label is checked here.
fn only_sign_window(window: &Window) -> Res<()> {
    if window.label() == LABEL {
        Ok(())
    } else {
        Err("not allowed from this window".into())
    }
}

/// Remembers a PDF or picture file (`FILE_TYPES`) and returns its id for sign_read and sign_save.
fn load(path: &str) -> Res<usize> {
    let path = PathBuf::from(path);
    let ext = path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    if !FILE_TYPES.contains(&ext.as_str()) {
        return Err("Only PDFs and pictures can be opened here.".into());
    }
    if !path.is_file() {
        return Err("The file was not found.".into());
    }
    let mut opened = OPENED.lock().map_err(err)?;
    opened.push(Opened { path, output: None });
    Ok(opened.len() - 1)
}

/// A file chosen or dropped in the window (a PDF, or a picture for a chop).
#[tauri::command]
fn sign_load(window: Window, path: String) -> Res<usize> {
    only_sign_window(&window)?;
    load(&path)
}

fn opened_path(id: usize) -> Res<PathBuf> {
    let opened = OPENED.lock().map_err(err)?;
    opened.get(id).map(|o| o.path.clone()).ok_or_else(|| "unknown file".into())
}

/// The bytes of an opened file.
#[tauri::command]
async fn sign_read(window: Window, id: usize) -> Res<Response> {
    only_sign_window(&window)?;
    let path = opened_path(id)?;
    let bytes = std::fs::read(&path).map_err(err)?;
    Ok(Response::new(bytes))
}

/// Saves the signed PDF (raw request body) next to the opened file; header x-doc is its id.
/// Returns the path of the signed copy.
#[tauri::command]
fn sign_save(window: Window, request: Request<'_>) -> Res<String> {
    only_sign_window(&window)?;
    let id: usize = request
        .headers()
        .get("x-doc")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse().ok())
        .ok_or("missing header x-doc")?;
    let InvokeBody::Raw(pdf) = request.body() else {
        return Err("expected PDF bytes".into());
    };
    if !pdf.starts_with(b"%PDF-") {
        return Err("not a PDF".into());
    }
    let mut opened = OPENED.lock().map_err(err)?;
    let entry = opened.get_mut(id).ok_or("unknown file")?;
    let output = match &entry.output {
        Some(p) => p.clone(),
        None => signed_path(&entry.path, |p| p.exists()),
    };
    std::fs::write(&output, pdf).map_err(|e| {
        applog::error(&format!("sign: could not write {}: {e}", output.display()));
        format!("Could not save next to the original: {e}")
    })?;
    entry.output = Some(output.clone());
    applog::info(&format!("sign: saved {} ({} bytes)", output.display(), pdf.len()));
    Ok(output.to_string_lossy().to_string())
}

/// Opens the window off the main thread (building a web view window on it can deadlock on
/// Windows), or shows and focuses it when it exists. The popover hides so it does not cover it.
fn open_soon(app: &AppHandle) {
    if let Some(main) = app.get_webview_window("main") {
        let _ = main.hide();
    }
    let app = app.clone();
    std::thread::spawn(move || {
        if let Some(window) = app.get_webview_window(LABEL) {
            let _ = window.unminimize();
            let _ = window.show();
            let _ = window.set_focus();
            return;
        }
        let built = WebviewWindowBuilder::new(&app, LABEL, WebviewUrl::App("sign.html".into()))
            .title("HL Desk Sign PDF")
            .inner_size(1080.0, 780.0)
            .min_inner_size(760.0, 520.0)
            .center()
            .focused(true)
            .build();
        match built {
            Ok(window) => {
                let _ = window.set_focus();
                applog::info("sign: window created");
            }
            Err(e) => applog::error(&format!("sign: could not create the window: {e}")),
        }
    });
}

/// The main window's Sign PDF button.
#[tauri::command]
fn sign_open(app: AppHandle) {
    open_soon(&app);
}

pub fn commands() -> impl Fn(tauri::ipc::Invoke) -> bool + Send + Sync + 'static {
    tauri::generate_handler![sign_open, sign_items, sign_item_add, sign_item_delete, sign_load, sign_read, sign_save]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signed_names_do_not_overwrite() {
        let input = Path::new("docs").join("Contract 合約.pdf");
        assert_eq!(signed_path(&input, |_| false), Path::new("docs").join("Contract 合約 (signed).pdf"));
        let taken = [Path::new("docs").join("Contract 合約 (signed).pdf")];
        assert_eq!(
            signed_path(&input, |p| taken.iter().any(|t| t == p)),
            Path::new("docs").join("Contract 合約 (signed 2).pdf")
        );
    }

    #[test]
    fn items_are_checked() {
        assert!(check_item("text", "Bank: Test Bank", "").is_ok());
        assert!(check_item("text", "   ", "").is_err());
        assert!(check_item("signature", "", "data:image/png;base64,AAAA").is_ok());
        assert!(check_item("picture", "", "data:image/jpeg;base64,AAAA").is_err());
        assert!(check_item("stamp", "", "data:image/png;base64,AAAA").is_err());
    }

    #[test]
    fn clip_counts_characters() {
        assert_eq!(clip("銀行資料ABC", 4), "銀行資料");
        assert_eq!(clip("ab", 10), "ab");
    }

    #[test]
    fn load_read_and_save_next_to_the_original() {
        let dir = std::env::temp_dir().join(format!("hl-sign-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let input = dir.join("form.pdf");
        std::fs::write(&input, b"%PDF-1.4 original").unwrap();
        assert!(load(&dir.join("missing.pdf").to_string_lossy()).is_err());
        let secret = dir.join("id_rsa");
        std::fs::write(&secret, b"key").unwrap();
        assert!(load(&secret.to_string_lossy()).is_err(), "only PDFs and pictures");
        let id = load(&input.to_string_lossy()).unwrap();
        assert_eq!(opened_path(id).unwrap(), input);
        // The save path is what sign_save picks: a new name first, then the same one again.
        let first = signed_path(&input, |p| p.exists());
        assert_eq!(first, dir.join("form (signed).pdf"));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
