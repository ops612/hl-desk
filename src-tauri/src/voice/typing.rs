//! Types text into the app the person is in, as key events that carry the characters themselves
//! (KEYEVENTF_UNICODE on Windows, CGEventKeyboardSetUnicodeString on macOS). The clipboard is not
//! touched, so nothing the person copied is lost. Where typing cannot arrive (an app running as
//! administrator, no text field to type into) the caller copies the text instead.

/// UTF-16 units sent at a time.
const CHUNK: usize = 20;

/// The text in pieces of at most CHUNK UTF-16 units, never splitting a character.
fn chunks(text: &str) -> Vec<Vec<u16>> {
    let mut out: Vec<Vec<u16>> = Vec::new();
    for c in text.chars() {
        let mut units = [0u16; 2];
        let units = c.encode_utf16(&mut units);
        match out.last_mut() {
            Some(last) if last.len() + units.len() <= CHUNK => last.extend_from_slice(units),
            _ => out.push(units.to_vec()),
        }
    }
    out
}

#[cfg(windows)]
pub use win::{can_type, front, type_text};

#[cfg(windows)]
mod win {
    use std::time::{Duration, Instant};

    use windows_sys::Win32::{
        Foundation::{CloseHandle, HANDLE, HWND},
        Security::{GetTokenInformation, TokenElevation, TOKEN_ELEVATION, TOKEN_QUERY},
        System::Threading::{
            GetCurrentProcess, OpenProcess, OpenProcessToken, PROCESS_QUERY_LIMITED_INFORMATION,
        },
        UI::{
            Input::KeyboardAndMouse::{
                GetAsyncKeyState, SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP,
                KEYEVENTF_UNICODE, VK_CONTROL, VK_LWIN, VK_MENU, VK_RWIN, VK_SHIFT,
            },
            WindowsAndMessaging::{
                GetClassNameW, GetForegroundWindow, GetGUIThreadInfo, GetWindowThreadProcessId, GUITHREADINFO,
            },
        },
    };

    /// The window in front, to notice when the person moved to another one. 0: none.
    pub fn front() -> isize {
        // SAFETY: plain Win32 call with no arguments.
        unsafe { GetForegroundWindow() as isize }
    }

    /// Whether the process behind a token runs elevated; None when it may not be read.
    fn elevated(process: HANDLE) -> Option<bool> {
        let mut token: HANDLE = std::ptr::null_mut();
        // SAFETY: `process` is a valid handle; the token handle is closed below.
        if unsafe { OpenProcessToken(process, TOKEN_QUERY, &mut token) } == 0 {
            return None;
        }
        let mut info = TOKEN_ELEVATION { TokenIsElevated: 0 };
        let mut len = 0u32;
        // SAFETY: the buffer is a TOKEN_ELEVATION and its size is passed.
        let ok = unsafe {
            let ok = GetTokenInformation(
                token,
                TokenElevation,
                (&mut info as *mut TOKEN_ELEVATION).cast(),
                std::mem::size_of::<TOKEN_ELEVATION>() as u32,
                &mut len,
            );
            CloseHandle(token);
            ok
        };
        (ok != 0).then_some(info.TokenIsElevated != 0)
    }

    /// False when keys sent to `window` would not arrive: it runs as administrator and HL Desk does
    /// not (Windows drops them silently), or it is the desktop or taskbar, or nothing in it has the
    /// keyboard.
    pub fn can_type(window: isize) -> bool {
        let hwnd = window as HWND;
        if hwnd.is_null() {
            return false;
        }
        let mut pid = 0u32;
        // SAFETY: hwnd may be stale; the calls then fail and return 0.
        let thread = unsafe { GetWindowThreadProcessId(hwnd, &mut pid) };
        if thread == 0 {
            return false;
        }
        let mut class = [0u16; 64];
        // SAFETY: the buffer and its length match.
        let n = unsafe { GetClassNameW(hwnd, class.as_mut_ptr(), class.len() as i32) }.max(0) as usize;
        if matches!(
            String::from_utf16_lossy(&class[..n]).as_str(),
            "Progman" | "WorkerW" | "Shell_TrayWnd" | "Shell_SecondaryTrayWnd"
        ) {
            return false;
        }
        // SAFETY: a zeroed GUITHREADINFO with its size set, as the API asks.
        let mut info: GUITHREADINFO = unsafe { std::mem::zeroed() };
        info.cbSize = std::mem::size_of::<GUITHREADINFO>() as u32;
        if unsafe { GetGUIThreadInfo(thread, &mut info) } != 0 && info.hwndFocus.is_null() && info.hwndActive.is_null() {
            return false;
        }
        // SAFETY: the pseudo handle needs no closing; the opened one is closed.
        unsafe {
            if elevated(GetCurrentProcess()) == Some(true) {
                return true;
            }
            let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if process.is_null() {
                return false;
            }
            let theirs = elevated(process);
            CloseHandle(process);
            theirs == Some(false)
        }
    }

    fn key(vk: u16, scan: u16, flags: u32) -> INPUT {
        INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: vk, wScan: scan, dwFlags: flags, time: 0, dwExtraInfo: 0 } },
        }
    }

    fn send(inputs: &[INPUT]) -> Result<(), String> {
        // SAFETY: a valid slice of INPUT structs, and cbSize is their size.
        let sent = unsafe { SendInput(inputs.len() as u32, inputs.as_ptr(), std::mem::size_of::<INPUT>() as i32) };
        if sent as usize == inputs.len() {
            Ok(())
        } else {
            Err(format!("{sent} of {} keys were accepted", inputs.len()))
        }
    }

    /// The shortcut's own keys may still be down; held with the text they would make commands.
    fn release_modifiers() -> Result<(), String> {
        // SAFETY: plain Win32 call with a virtual-key code.
        let down = |vk: &u16| unsafe { GetAsyncKeyState(*vk as i32) } < 0;
        let all = [VK_CONTROL, VK_SHIFT, VK_MENU, VK_LWIN, VK_RWIN];
        let deadline = Instant::now() + Duration::from_millis(1500);
        while all.iter().any(down) && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(20));
        }
        let held: Vec<INPUT> = all.iter().filter(|vk| down(vk)).map(|vk| key(*vk, 0, KEYEVENTF_KEYUP)).collect();
        if held.is_empty() { Ok(()) } else { send(&held) }
    }

    /// Types into `window` while it stays in front. An error may leave part of the text typed.
    pub fn type_text(window: isize, text: &str) -> Result<(), String> {
        release_modifiers()?;
        for chunk in super::chunks(text) {
            if front() != window {
                return Err("another window came to the front".into());
            }
            let inputs: Vec<INPUT> = chunk
                .iter()
                .flat_map(|u| [key(0, *u, KEYEVENTF_UNICODE), key(0, *u, KEYEVENTF_UNICODE | KEYEVENTF_KEYUP)])
                .collect();
            send(&inputs)?;
            std::thread::sleep(Duration::from_millis(8));
        }
        Ok(())
    }
}

#[cfg(target_os = "macos")]
pub use super::mac::{can_type, front, type_text};

#[cfg(target_os = "macos")]
pub(super) fn text_chunks(text: &str) -> Vec<Vec<u16>> {
    chunks(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chunks_keep_characters_whole_and_in_order() {
        let text = format!("{}😀你好", "a".repeat(CHUNK - 1));
        let parts = chunks(&text);
        assert_eq!(parts[0].len(), CHUNK - 1, "the emoji needs two units and moves to the next piece");
        assert!(parts.iter().all(|p| p.len() <= CHUNK));
        assert_eq!(String::from_utf16(&parts.concat()).unwrap(), text);
        assert!(chunks("").is_empty());
    }
}
