//! Unicode text to and from the Windows clipboard.

use crate::ui::edit::Clipboard;
use std::ffi::c_void;

const CF_UNICODETEXT: u32 = 13;
const GMEM_MOVEABLE: u32 = 0x2;

/// The clipboard of this Windows session.
pub struct WinClipboard;

/// Holds the clipboard open; closes it when dropped.
struct Open;

impl Open {
    fn new() -> Option<Open> {
        // Another program may hold it for a moment.
        for _ in 0..10 {
            // SAFETY: plain call; a null owner is allowed.
            if unsafe { OpenClipboard(std::ptr::null_mut()) } != 0 {
                return Some(Open);
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        None
    }
}

impl Drop for Open {
    fn drop(&mut self) {
        // SAFETY: this thread opened the clipboard.
        unsafe { CloseClipboard() };
    }
}

impl Clipboard for WinClipboard {
    fn get(&mut self) -> Option<String> {
        let _open = Open::new()?;
        // SAFETY: the clipboard is open; the handle belongs to the clipboard and is not freed here.
        let handle = unsafe { GetClipboardData(CF_UNICODETEXT) };
        if handle.is_null() {
            return None;
        }
        // SAFETY: a clipboard memory handle; unlocked below.
        let data = unsafe { GlobalLock(handle) } as *const u16;
        if data.is_null() {
            return None;
        }
        // SAFETY: the block holds a zero-ended UTF-16 string no longer than its size.
        let units = unsafe { GlobalSize(handle) } / 2;
        let slice = unsafe { std::slice::from_raw_parts(data, units) };
        let end = slice.iter().position(|c| *c == 0).unwrap_or(units);
        let text = String::from_utf16_lossy(&slice[..end]);
        // SAFETY: locked above.
        unsafe { GlobalUnlock(handle) };
        Some(text)
    }

    fn set(&mut self, text: &str) {
        let Some(_open) = Open::new() else { return };
        let mut units: Vec<u16> = text.encode_utf16().collect();
        units.push(0);
        // SAFETY: plain calls on a block we allocate; ownership passes to the clipboard only when
        // SetClipboardData succeeds, else we free it.
        unsafe {
            EmptyClipboard();
            let block = GlobalAlloc(GMEM_MOVEABLE, units.len() * 2);
            if block.is_null() {
                return;
            }
            let data = GlobalLock(block) as *mut u16;
            if data.is_null() {
                GlobalFree(block);
                return;
            }
            std::ptr::copy_nonoverlapping(units.as_ptr(), data, units.len());
            GlobalUnlock(block);
            if SetClipboardData(CF_UNICODETEXT, block).is_null() {
                GlobalFree(block);
            }
        }
    }
}

#[link(name = "user32")]
unsafe extern "system" {
    fn OpenClipboard(owner: *mut c_void) -> i32;
    fn CloseClipboard() -> i32;
    fn EmptyClipboard() -> i32;
    fn GetClipboardData(format: u32) -> *mut c_void;
    fn SetClipboardData(format: u32, data: *mut c_void) -> *mut c_void;
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn GlobalAlloc(flags: u32, bytes: usize) -> *mut c_void;
    fn GlobalFree(block: *mut c_void) -> *mut c_void;
    fn GlobalLock(block: *mut c_void) -> *mut c_void;
    fn GlobalUnlock(block: *mut c_void) -> i32;
    fn GlobalSize(block: *mut c_void) -> usize;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::edit::Clipboard;

    #[test]
    fn windows_clipboard_round_trips() {
        let mut clip = WinClipboard;
        let old = clip.get();
        clip.set("One Click 24 — عالم");
        assert_eq!(clip.get().as_deref(), Some("One Click 24 — عالم"));
        if let Some(old) = old {
            clip.set(&old);
        }
    }
}
