//! Speak to type: the shortcut (shortcuts.rs "speak") starts listening, the same keys or Done stop
//! it, and the words are typed where the person was typing. A small bar at the bottom of the
//! screen (speak.html, src/speak/, label "speak") says what is going on. It never takes the
//! keyboard: the app the person is in keeps it.
//!
//! The bar's page draws the current view and asks for its window size (voice_speak_show); views
//! are numbered, so a late answer for an old one is ignored.

use std::{
    sync::{
        atomic::{AtomicIsize, AtomicU64, Ordering},
        Mutex,
    },
    time::{Duration, Instant},
};

use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager, WebviewUrl, WebviewWindow, WebviewWindowBuilder};
use tauri_plugin_clipboard_manager::ClipboardExt;
use tauri_plugin_global_shortcut::{Code, GlobalShortcutExt, Shortcut, ShortcutState};

use super::{lock, typing};
use crate::applog;

const LABEL: &str = "speak";
const VIEW_EVENT: &str = "speak://view";
/// To the main window: stop the Notes recording (src/features/notes/index.ts).
const STOP_NOTE_EVENT: &str = "voice://stop-note";
/// Gap between the bar and the bottom of the work area, in points.
const MARGIN: f64 = 48.0;
const SHORT: Duration = Duration::from_millis(3500);
const LONG: Duration = Duration::from_secs(8);
/// The end of the download: nobody is waiting for it, so it stays longer.
const NOTICE: Duration = Duration::from_secs(12);
/// Stopped sooner than this after it started: a double press, not words.
const TOO_SHORT: Duration = Duration::from_millis(500);

#[derive(Clone, Copy, Debug, PartialEq)]
enum Phase {
    Idle,
    /// The microphone is opening.
    Opening,
    Listening,
    Writing,
}

static PHASE: Mutex<Phase> = Mutex::new(Phase::Idle);
/// When listening started.
static SINCE: Mutex<Option<Instant>> = Mutex::new(None);

/// What the bar shows.
#[derive(Clone, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
enum Show {
    Hidden,
    Listening { language: String },
    Writing,
    /// The model is on its way; the page follows super::DOWNLOAD_EVENT from here on.
    Downloading { done: u64, total: u64 },
    /// It has arrived: "Voice is ready", with the keys to press.
    Ready { combo: String },
    /// `button`: "accessibility" or "microphone" (macOS settings), or none.
    Message { text: String, button: Option<&'static str> },
}

#[derive(Clone, Serialize)]
pub(crate) struct View {
    n: u64,
    #[serde(flatten)]
    show: Show,
}

static N: AtomicU64 = AtomicU64::new(0);
static VIEW: Mutex<View> = Mutex::new(View { n: 0, show: Show::Hidden });

/// What pressing the shortcut does in a phase, and the phase after it.
fn press(phase: Phase) -> Option<Phase> {
    match phase {
        Phase::Idle => Some(Phase::Opening),
        Phase::Listening => Some(Phase::Writing),
        // A double press: no words yet, so it only closes. Else the microphone would stay on.
        Phase::Opening => Some(Phase::Idle),
        Phase::Writing => None,
    }
}

/// Moves from `from` to `to`; false when something else came first.
fn step(from: Phase, to: Phase) -> bool {
    let mut phase = lock(&PHASE);
    let ok = *phase == from;
    if ok {
        *phase = to;
    }
    ok
}

/// The shortcut. The work runs on its own thread: this is the main thread.
pub(crate) fn toggle(app: &AppHandle) {
    let next = {
        let mut phase = lock(&PHASE);
        let next = press(*phase);
        // cancel() leaves Opening itself, to know what to stop.
        if let Some(next) = next.filter(|n| *n != Phase::Idle) {
            *phase = next;
        }
        next
    };
    let app = app.clone();
    match next {
        Some(Phase::Opening) => drop(std::thread::spawn(move || begin(&app))),
        Some(Phase::Writing) => drop(std::thread::spawn(move || finish(&app))),
        Some(Phase::Idle) => drop(std::thread::spawn(move || cancel(&app))),
        _ => applog::info("speak: busy, shortcut ignored"),
    }
}

/// Why listening cannot start.
fn not_ready(app: &AppHandle) -> Option<Show> {
    let message = |text: &str, button| Some(Show::Message { text: text.into(), button });
    if !super::installed(app) {
        if super::DOWNLOADING.load(Ordering::SeqCst) {
            return Some(Show::Downloading { done: super::DOWNLOADED.load(Ordering::SeqCst), total: super::MODEL.size });
        }
        return message(super::MISSING, None);
    }
    #[cfg(target_os = "macos")]
    {
        use super::mac::{may_type, microphone, Microphone};
        if !may_type() {
            return message("Allow HL Desk to type for you", Some("accessibility"));
        }
        match microphone() {
            Microphone::Allowed => {}
            Microphone::Asking => return message("Allow the microphone, then try again.", None),
            Microphone::Denied => return message("Allow HL Desk to use the microphone", Some("microphone")),
        }
    }
    None
}

fn begin(app: &AppHandle) {
    BEFORE.store(typing::front(), Ordering::SeqCst);
    // The Notes mic is recording: these keys stop it, as they do in Notes with this switch off.
    if crate::notes::recording() {
        step(Phase::Opening, Phase::Idle);
        let _ = app.emit_to("main", STOP_NOTE_EVENT, ());
        return;
    }
    if let Some(why) = not_ready(app) {
        applog::info("speak: not ready, not started");
        step(Phase::Opening, Phase::Idle);
        flash(app, why, LONG);
        return;
    }
    let path = super::model_path(app);
    std::thread::spawn(move || {
        if let Ok(path) = path {
            super::engine::preload(&path);
        }
    });
    if let Err(e) = super::start(app) {
        // Cancelled while the microphone was opening: nothing to say.
        if step(Phase::Opening, Phase::Idle) {
            applog::warn(&format!("speak: not started: {e}"));
            message(app, e, None, LONG);
        }
        return;
    }
    *lock(&SINCE) = Some(Instant::now());
    if !step(Phase::Opening, Phase::Listening) {
        super::cancel();
        return;
    }
    applog::info("speak: listening");
    let n = {
        // Stopped or cancelled already: whoever did that shows the next view.
        let phase = lock(&PHASE);
        if *phase != Phase::Listening {
            return;
        }
        set_view(Show::Listening { language: super::language(app) })
    };
    publish(app);
    sync_escape(app);
    // The recording ends by itself after MAX_RECORDING: write down what there is.
    let app = app.clone();
    std::thread::spawn(move || {
        std::thread::sleep(super::MAX_RECORDING);
        // Locked apart: begin holds PHASE while it sets the view.
        let current = lock(&VIEW).n == n;
        if current && step(Phase::Listening, Phase::Writing) {
            finish(&app);
        }
    });
}

/// The phase is Writing already.
fn finish(app: &AppHandle) {
    let since = *lock(&SINCE);
    if since.is_some_and(|t| t.elapsed() < TOO_SHORT) {
        super::cancel();
        applog::info("speak: stopped at once, nothing kept");
        step(Phase::Writing, Phase::Idle);
        sync_escape(app);
        show(app, Show::Hidden);
        return;
    }
    let target = target(app);
    sync_escape(app);
    show(app, Show::Writing);
    let result = tauri::async_runtime::block_on(super::stop(app));
    // The bar goes first, so the next press starts a new one.
    let after = match result {
        Ok(text) if text.is_empty() => Some((super::NO_WORDS.to_string(), SHORT)),
        Ok(text) => deliver(app, target, &text),
        Err(e) => {
            applog::warn(&format!("speak: {e}"));
            Some((e, LONG))
        }
    };
    step(Phase::Writing, Phase::Idle);
    match after {
        Some((text, time)) => message(app, text, None, time),
        None => {
            show(app, Show::Hidden);
        }
    }
}

/// Where the words go: the window (Windows) or app (macOS) in front. A click on Done must not make
/// the bar the target, so then it is the one in front when listening started.
fn target(app: &AppHandle) -> isize {
    let now = typing::front();
    if !is_bar(app, now) {
        return now;
    }
    applog::info("speak: the bar was in front; using the window from the start");
    BEFORE.load(Ordering::SeqCst)
}

#[cfg(windows)]
fn is_bar(app: &AppHandle, window: isize) -> bool {
    app.get_webview_window(LABEL).and_then(|w| w.hwnd().ok()).is_some_and(|h| h.0 as isize == window)
}

/// macOS: any click on the bar makes HL Desk the app in front. With the main window focused the
/// person is in HL Desk itself, for example in a note.
#[cfg(target_os = "macos")]
fn is_bar(app: &AppHandle, front: isize) -> bool {
    let in_main = app.get_webview_window("main").is_some_and(|w| w.is_focused().unwrap_or(false));
    front == std::process::id() as isize && !in_main
}

/// What was in front when the shortcut was pressed.
static BEFORE: AtomicIsize = AtomicIsize::new(0);

/// Types the words, or copies them when they cannot be typed there. Returns what to say.
/// Windows and macOS do not say whether a text field took the keys, so the words also go into HL
/// Desk's own clipboard history; the computer's clipboard is left alone.
fn deliver(app: &AppHandle, target: isize, text: &str) -> Option<(String, Duration)> {
    crate::clipboard::remember_text(app, text);
    let typed = if typing::can_type(target) {
        typing::type_text(target, text)
    } else {
        Err("this window takes no typing".into())
    };
    match typed {
        Ok(()) => {
            applog::info(&format!("speak: typed {} characters", text.chars().count()));
            None
        }
        Err(e) => {
            applog::info(&format!("speak: copied instead of typed ({e})"));
            let paste = if cfg!(target_os = "macos") { "Cmd+V" } else { "Ctrl+V" };
            Some(match app.clipboard().write_text(text.to_string()) {
                Ok(()) => (format!("Copied. Press {paste} to paste."), LONG),
                Err(e) => {
                    applog::error(&format!("speak: could not copy: {e}"));
                    ("The words could not be typed or copied. Try again.".into(), LONG)
                }
            })
        }
    }
}

/// The x, Esc, or voice to text turned off: throws the recording away.
pub(crate) fn cancel(app: &AppHandle) {
    let was = {
        let mut phase = lock(&PHASE);
        let was = *phase;
        if matches!(was, Phase::Opening | Phase::Listening) {
            *phase = Phase::Idle;
        }
        was
    };
    match was {
        Phase::Opening | Phase::Listening => {
            super::cancel();
            applog::info("speak: cancelled");
            show(app, Show::Hidden);
        }
        // The x on a message.
        Phase::Idle => {
            show(app, Show::Hidden);
        }
        Phase::Writing => {}
    }
    sync_escape(app);
}

/// Esc cancels while listening. The bar never has the keyboard, so Esc is a global key just then.
/// Called after every change of phase, off the main thread: whoever comes last sets the key from
/// the phase as it is by then, so Esc can never stay held.
fn sync_escape(app: &AppHandle) {
    static ESCAPE: Mutex<()> = Mutex::new(());
    let _one = lock(&ESCAPE);
    let on = *lock(&PHASE) == Phase::Listening;
    let escape = Shortcut::new(None, Code::Escape);
    let keys = app.global_shortcut();
    if on == keys.is_registered(escape) {
        return;
    }
    let result = if on {
        keys.on_shortcut(escape, |app, _shortcut, event| {
            if event.state() == ShortcutState::Pressed {
                let app = app.clone();
                std::thread::spawn(move || cancel(&app));
            }
        })
    } else {
        keys.unregister(escape)
    };
    if let Err(e) = result {
        applog::warn(&format!("speak: Esc could not be {}: {e}", if on { "claimed" } else { "released" }));
    }
}

// ---------- the bar ----------

/// The model download ended (voice.rs): says so on screen, as Settings is most likely closed by
/// then. `free`: the keys could be taken.
pub(super) fn download_ended(app: &AppHandle, ok: bool, free: bool) {
    let line = |text: &str| Show::Message { text: text.into(), button: None };
    let what = match (ok, free, crate::shortcuts::combo("speak")) {
        (false, ..) => line("The voice download stopped. Press Retry in Settings."),
        (true, true, Some(combo)) => Show::Ready { combo },
        (true, ..) => line("Voice is ready. Choose its keys in Settings, under Shortcuts."),
    };
    let n = {
        // Never over a recording that just started: the bar and its Done belong to that.
        let phase = lock(&PHASE);
        if matches!(*phase, Phase::Listening | Phase::Writing) {
            return;
        }
        set_view(what)
    };
    publish(app);
    hide_later(app, n, NOTICE);
}

fn message(app: &AppHandle, text: String, button: Option<&'static str>, time: Duration) {
    flash(app, Show::Message { text, button }, time);
}

/// Shows a view for `time`, unless something newer is shown meanwhile.
fn flash(app: &AppHandle, what: Show, time: Duration) {
    let n = show(app, what);
    hide_later(app, n, time);
}

fn hide_later(app: &AppHandle, n: u64, time: Duration) {
    let app = app.clone();
    std::thread::spawn(move || {
        std::thread::sleep(time);
        {
            // One lock for the check and the change, so a view shown right now is not wiped.
            let mut view = lock(&VIEW);
            if view.n != n {
                return;
            }
            *view = View { n: N.fetch_add(1, Ordering::SeqCst) + 1, show: Show::Hidden };
        }
        publish(&app);
    });
}

/// Makes `show` the current view. Returns its number.
fn set_view(show: Show) -> u64 {
    let mut view = lock(&VIEW);
    let n = N.fetch_add(1, Ordering::SeqCst) + 1;
    *view = View { n, show };
    n
}

/// Makes `show` the current view and tells the page. Returns its number.
fn show(app: &AppHandle, show: Show) -> u64 {
    let n = set_view(show);
    publish(app);
    n
}

/// Tells the page the current view; creates the bar the first time.
fn publish(app: &AppHandle) {
    let view = lock(&VIEW).clone();
    let hidden = matches!(view.show, Show::Hidden);
    match app.get_webview_window(LABEL) {
        Some(window) => {
            if hidden {
                hide(&window);
            }
            let _ = app.emit_to(LABEL, VIEW_EVENT, view);
        }
        // The page asks for the view when it has loaded (voice_speak_view).
        None if !hidden => create(app),
        None => {}
    }
}

fn create(app: &AppHandle) {
    let builder = WebviewWindowBuilder::new(app, LABEL, WebviewUrl::App("speak.html".into()))
        .title("HL Desk")
        .inner_size(320.0, 42.0)
        .decorations(false)
        .resizable(false)
        .always_on_top(true)
        .skip_taskbar(true)
        .focused(false)
        // Windows: WS_EX_NOACTIVATE, so a click on Done leaves the keyboard where it was.
        .focusable(false)
        .visible(false);
    #[cfg(windows)]
    let builder = builder.shadow(false);
    #[cfg(not(windows))]
    let builder = builder.shadow(true).visible_on_all_workspaces(true).accept_first_mouse(true);
    match builder.build() {
        Ok(_) => applog::info("speak: bar created"),
        Err(e) => applog::error(&format!("speak: could not create the bar: {e}")),
    }
}

/// Bottom centre of `area` (x, y, width, height), all in physical pixels.
fn bar_position(area: (i32, i32, i32, i32), size: (i32, i32), margin: i32) -> (i32, i32) {
    (area.0 + (area.2 - size.0) / 2, area.1 + area.3 - size.1 - margin)
}

/// On the screen with the pointer, else the main one: (x, y, width, height).
fn placement(app: &AppHandle, w: f64, h: f64) -> (i32, i32, i32, i32) {
    let monitor = app
        .cursor_position()
        .ok()
        .and_then(|p| app.monitor_from_point(p.x, p.y).ok().flatten())
        .or_else(|| app.primary_monitor().ok().flatten());
    let scale = monitor.as_ref().map_or(1.0, |m| m.scale_factor());
    let px = |v: f64| (v * scale).ceil() as i32;
    let area = monitor.as_ref().map_or((0, 0, px(1280.0), px(800.0)), |m| {
        let a = m.work_area();
        (a.position.x, a.position.y, a.size.width as i32, a.size.height as i32)
    });
    let size = (px(w), px(h));
    let (x, y) = bar_position(area, size, px(MARGIN));
    (x, y, size.0, size.1)
}

/// Windows: size, place and show in one call without activating, then nudge the height so the web
/// view paints (as screenshot/toast.rs does).
#[cfg(windows)]
fn show_window(window: &WebviewWindow, (x, y, w, h): (i32, i32, i32, i32)) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        SetWindowPos, HWND_TOPMOST, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOZORDER, SWP_SHOWWINDOW,
    };
    let Ok(handle) = window.hwnd() else { return };
    let flags = SWP_NOACTIVATE | SWP_SHOWWINDOW | SWP_FRAMECHANGED;
    // SAFETY: plain Win32 call on this window's handle.
    if unsafe { SetWindowPos(handle.0 as _, HWND_TOPMOST, x, y, w, h, flags) } == 0 {
        applog::error("speak: could not show the bar");
        return;
    }
    let window = window.clone();
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(60));
        let target = window.clone();
        let _ = window.run_on_main_thread(move || {
            let Ok(handle) = target.hwnd() else { return };
            let flags = SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE;
            // SAFETY: as above.
            unsafe {
                SetWindowPos(handle.0 as _, std::ptr::null_mut(), 0, 0, w, h + 1, flags);
                SetWindowPos(handle.0 as _, std::ptr::null_mut(), 0, 0, w, h, flags);
            }
        });
    });
}

/// macOS: shown with orderFrontRegardless, which does not make HL Desk the active app.
#[cfg(target_os = "macos")]
fn show_window(window: &WebviewWindow, (x, y, w, h): (i32, i32, i32, i32)) {
    let _ = window.set_size(tauri::PhysicalSize::new(w as u32, h as u32));
    let _ = window.set_position(tauri::PhysicalPosition::new(x, y));
    if let Ok(ptr) = window.ns_window() {
        // SAFETY: Tauri's NSWindow pointer for this window; sync commands run on the main thread.
        unsafe {
            let ns_window: &objc2_app_kit::NSWindow = &*(ptr as *const objc2_app_kit::NSWindow);
            ns_window.orderFrontRegardless();
        }
    }
}

/// Shown with OS calls that Tauri does not track, so it is hidden with them too.
fn hide(window: &WebviewWindow) {
    let target = window.clone();
    let _ = window.run_on_main_thread(move || {
        // A newer view may have been shown since.
        if !matches!(lock(&VIEW).show, Show::Hidden) {
            return;
        }
        #[cfg(windows)]
        if let Ok(handle) = target.hwnd() {
            use windows_sys::Win32::UI::WindowsAndMessaging::{ShowWindow, SW_HIDE};
            // SAFETY: plain Win32 call on this window's handle.
            unsafe { ShowWindow(handle.0 as _, SW_HIDE) };
        }
        #[cfg(target_os = "macos")]
        if let Ok(ptr) = target.ns_window() {
            // SAFETY: Tauri's NSWindow pointer, on the main thread.
            unsafe {
                let ns_window: &objc2_app_kit::NSWindow = &*(ptr as *const objc2_app_kit::NSWindow);
                ns_window.orderOut(None);
            }
        }
        let _ = target.hide();
    });
}

/// The page has loaded: what to show.
#[tauri::command]
pub(crate) fn voice_speak_view() -> View {
    lock(&VIEW).clone()
}

/// The page has drawn view `n`, `width` x `height` points: size the bar to it and show it.
#[tauri::command]
pub(crate) fn voice_speak_show(window: WebviewWindow, n: u64, width: f64, height: f64) {
    {
        let view = lock(&VIEW);
        if view.n != n || matches!(view.show, Show::Hidden) {
            return;
        }
    }
    if window.label() != LABEL || !(20.0..=1200.0).contains(&width) || !(20.0..=200.0).contains(&height) {
        return;
    }
    show_window(&window, placement(window.app_handle(), width, height));
}

/// Done.
#[tauri::command]
pub(crate) fn voice_speak_done(app: AppHandle) {
    if *lock(&PHASE) == Phase::Listening {
        toggle(&app);
    }
}

#[tauri::command]
pub(crate) async fn voice_speak_cancel(app: AppHandle) {
    cancel(&app);
}

/// macOS: opens the settings page for a permission.
#[tauri::command]
pub(crate) fn voice_speak_permission(app: AppHandle, button: String) -> Result<(), String> {
    show(&app, Show::Hidden);
    #[cfg(target_os = "macos")]
    {
        let pane = match button.as_str() {
            "accessibility" => "Privacy_Accessibility",
            "microphone" => "Privacy_Microphone",
            _ => return Err("unknown permission".into()),
        };
        return std::process::Command::new("open")
            .arg(format!("x-apple.systempreferences:com.apple.preference.security?{pane}"))
            .spawn()
            .map(|_| ())
            .map_err(|e| e.to_string());
    }
    #[cfg(not(target_os = "macos"))]
    Err(format!("no settings page for {button}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_shortcut_starts_then_finishes() {
        assert_eq!(press(Phase::Idle), Some(Phase::Opening));
        assert_eq!(press(Phase::Opening), Some(Phase::Idle), "a double press while the microphone opens closes it");
        assert_eq!(press(Phase::Listening), Some(Phase::Writing));
        assert_eq!(press(Phase::Writing), None, "a press while writing down");
    }

    #[test]
    fn the_bar_sits_at_the_bottom_centre_of_any_screen() {
        assert_eq!(bar_position((0, 0, 1600, 860), (320, 42), 48), (640, 770));
        assert_eq!(bar_position((-1920, 100, 1920, 1040), (320, 42), 48), (-1120, 1050));
    }

    #[test]
    fn a_view_reaches_the_page_flat() {
        let view = View { n: 3, show: Show::Message { text: "Hi".into(), button: None } };
        let json = serde_json::to_value(view).unwrap();
        assert_eq!(json, serde_json::json!({ "n": 3, "kind": "message", "text": "Hi", "button": null }));
        let view = View { n: 4, show: Show::Downloading { done: 1, total: 2 } };
        let json = serde_json::to_value(view).unwrap();
        assert_eq!(json, serde_json::json!({ "n": 4, "kind": "downloading", "done": 1, "total": 2 }));
    }
}
