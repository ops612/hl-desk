//! macOS side of speak to type: the two permissions (microphone, and Accessibility to type into
//! other apps), the app in front, and typing with Quartz key events.

use std::{
    ffi::c_void,
    time::{Duration, Instant},
};

use objc2_app_kit::{NSApplicationActivationOptions, NSRunningApplication, NSWorkspace};
use objc2_av_foundation::{AVAuthorizationStatus, AVCaptureDevice, AVMediaTypeAudio};

type CGEventRef = *mut c_void;

#[link(name = "ApplicationServices", kind = "framework")]
extern "C" {
    fn AXIsProcessTrusted() -> bool;
    fn CGEventCreateKeyboardEvent(source: *const c_void, key: u16, down: bool) -> CGEventRef;
    fn CGEventKeyboardSetUnicodeString(event: CGEventRef, length: usize, string: *const u16);
    fn CGEventSetFlags(event: CGEventRef, flags: u64);
    fn CGEventPost(tap: u32, event: CGEventRef);
    fn CGEventSourceFlagsState(state: i32) -> u64;
}

#[link(name = "CoreFoundation", kind = "framework")]
extern "C" {
    fn CFRelease(object: *const c_void);
}

/// kCGHIDEventTap
const HID_TAP: u32 = 0;
/// kCGEventSourceStateHIDSystemState
const HID_STATE: i32 = 1;
/// Shift, Control, Option and Command in CGEventFlags.
const MODIFIERS: u64 = 0x0002_0000 | 0x0004_0000 | 0x0008_0000 | 0x0010_0000;

/// Accessibility is allowed for HL Desk (System Settings > Privacy & Security > Accessibility).
pub fn may_type() -> bool {
    // SAFETY: plain call with no arguments.
    unsafe { AXIsProcessTrusted() }
}

pub enum Microphone {
    Allowed,
    /// macOS is asking the person now.
    Asking,
    Denied,
}

pub fn microphone() -> Microphone {
    // SAFETY: a constant string of AVFoundation; the block does nothing and may run on any thread.
    unsafe {
        let Some(audio) = AVMediaTypeAudio else { return Microphone::Allowed };
        match AVCaptureDevice::authorizationStatusForMediaType(audio) {
            AVAuthorizationStatus::Authorized => Microphone::Allowed,
            AVAuthorizationStatus::NotDetermined => {
                let done = block2::RcBlock::new(|_allowed: objc2::runtime::Bool| {});
                AVCaptureDevice::requestAccessForMediaType_completionHandler(audio, &done);
                Microphone::Asking
            }
            _ => Microphone::Denied,
        }
    }
}

/// The process id of the app in front. 0: none.
pub fn front() -> isize {
    NSWorkspace::sharedWorkspace().frontmostApplication().map_or(0, |a| a.processIdentifier() as isize)
}

pub fn can_type(app: isize) -> bool {
    app != 0 && may_type()
}

/// Brings `app` back to the front (a click on the bar can make HL Desk the front app).
fn bring_back(app: isize) {
    if front() == app {
        return;
    }
    if let Some(running) = NSRunningApplication::runningApplicationWithProcessIdentifier(app as i32) {
        running.activateWithOptions(NSApplicationActivationOptions::empty());
    }
    let deadline = Instant::now() + Duration::from_millis(800);
    while front() != app && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
    // The app gives the keyboard back to its field a moment after it comes forward.
    std::thread::sleep(Duration::from_millis(80));
}

/// Types into `app` while it stays in front. An error may leave part of the text typed.
pub fn type_text(app: isize, text: &str) -> Result<(), String> {
    if front() == std::process::id() as isize && app != front() {
        bring_back(app);
    }
    // The shortcut's own keys may still be down.
    let deadline = Instant::now() + Duration::from_millis(1500);
    // SAFETY: plain call.
    while unsafe { CGEventSourceFlagsState(HID_STATE) } & MODIFIERS != 0 && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
    for chunk in super::typing::text_chunks(text) {
        if front() != app {
            return Err("another app came to the front".into());
        }
        for down in [true, false] {
            // SAFETY: the event is created, given the characters, posted and released here.
            unsafe {
                let event = CGEventCreateKeyboardEvent(std::ptr::null(), 0, down);
                if event.is_null() {
                    return Err("macOS made no key event".into());
                }
                CGEventSetFlags(event, 0);
                CGEventKeyboardSetUnicodeString(event, chunk.len(), chunk.as_ptr());
                CGEventPost(HID_TAP, event);
                CFRelease(event);
            }
        }
        std::thread::sleep(Duration::from_millis(12));
    }
    Ok(())
}
