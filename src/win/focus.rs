//! Brings the open window of another process to the front, found by its title.

use crate::win::wide;
use std::ffi::c_void;

const SW_RESTORE: i32 = 9;

#[link(name = "user32")]
unsafe extern "system" {
    fn FindWindowExW(parent: *mut c_void, after: *mut c_void, class: *const u16, title: *const u16) -> *mut c_void;
    fn IsWindowVisible(window: *mut c_void) -> i32;
    fn IsIconic(window: *mut c_void) -> i32;
    fn ShowWindow(window: *mut c_void, command: i32) -> i32;
    fn SetForegroundWindow(window: *mut c_void) -> i32;
}

/// Shows the visible top-level window with exactly this title. False when there is none. Hidden
/// windows are skipped: the engine's tray keeps one with the same title.
pub fn show_titled(title: &str) -> bool {
    let title = wide(title);
    let mut window = std::ptr::null_mut();
    loop {
        // SAFETY: top-level windows only, after the last one found; a zero-terminated title.
        window = unsafe { FindWindowExW(std::ptr::null_mut(), window, std::ptr::null(), title.as_ptr()) };
        if window.is_null() {
            return false;
        }
        // SAFETY: a window handle Windows just gave; the call only reads its style.
        if unsafe { IsWindowVisible(window) } != 0 {
            break;
        }
    }
    // SAFETY: a window handle Windows just gave; these calls only fail.
    unsafe {
        if IsIconic(window) != 0 {
            ShowWindow(window, SW_RESTORE);
        }
        SetForegroundWindow(window);
    }
    true
}
