//! Puts text on the Windows clipboard.

use crate::win::wide;
use std::ffi::c_void;

const CF_UNICODETEXT: u32 = 13;
const GMEM_MOVEABLE: u32 = 0x2;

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

/// True when the text is on the clipboard.
pub fn set_text(text: &str) -> bool {
    let Some(_open) = Open::new() else { return false };
    let units = wide(text);
    // SAFETY: plain calls on a block we allocate; ownership passes to the clipboard only when
    // SetClipboardData succeeds, else we free it.
    unsafe {
        EmptyClipboard();
        let block = GlobalAlloc(GMEM_MOVEABLE, units.len() * 2);
        if block.is_null() {
            return false;
        }
        let data = GlobalLock(block) as *mut u16;
        if data.is_null() {
            GlobalFree(block);
            return false;
        }
        std::ptr::copy_nonoverlapping(units.as_ptr(), data, units.len());
        GlobalUnlock(block);
        if SetClipboardData(CF_UNICODETEXT, block).is_null() {
            GlobalFree(block);
            return false;
        }
    }
    true
}

#[link(name = "user32")]
unsafe extern "system" {
    fn OpenClipboard(owner: *mut c_void) -> i32;
    fn CloseClipboard() -> i32;
    fn EmptyClipboard() -> i32;
    fn SetClipboardData(format: u32, data: *mut c_void) -> *mut c_void;
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn GlobalAlloc(flags: u32, bytes: usize) -> *mut c_void;
    fn GlobalFree(block: *mut c_void) -> *mut c_void;
    fn GlobalLock(block: *mut c_void) -> *mut c_void;
    fn GlobalUnlock(block: *mut c_void) -> i32;
}
