//! One copy at a time, and a clean end on Ctrl+C or when the window closes.

use super::wide;
use crate::error::{Error, Result};
use std::ffi::c_void;
use std::fs::{File, OpenOptions};
use std::os::windows::io::AsRawHandle;
use std::ptr::null;
use std::sync::OnceLock;
use std::time::Duration;

const ERROR_ALREADY_EXISTS: i32 = 183;
const CTRL_C: u32 = 0;
const CTRL_BREAK: u32 = 1;
const ENABLE_QUICK_EDIT_MODE: u32 = 0x40;
const ENABLE_EXTENDED_FLAGS: u32 = 0x80;

#[link(name = "kernel32")]
unsafe extern "system" {
    fn CreateMutexW(security: *const c_void, owned: i32, name: *const u16) -> *mut c_void;
    fn CloseHandle(handle: *mut c_void) -> i32;
    fn SetConsoleCtrlHandler(handler: extern "system" fn(u32) -> i32, add: i32) -> i32;
    fn GetConsoleMode(console: *mut c_void, mode: *mut u32) -> i32;
    fn SetConsoleMode(console: *mut c_void, mode: u32) -> i32;
    #[cfg(test)]
    fn AllocConsole() -> i32;
    #[cfg(test)]
    fn FreeConsole() -> i32;
}

fn last_error(call: &'static str) -> Error {
    Error::io(call, &std::io::Error::last_os_error())
}

/// Holds a name until it is dropped or the program ends.
pub struct InstanceGuard(*mut c_void);

impl Drop for InstanceGuard {
    fn drop(&mut self) {
        // SAFETY: the handle is valid and owned by `self`.
        unsafe { CloseHandle(self.0) };
    }
}

/// `None` when another copy already holds `name`.
pub fn single_instance(name: &str) -> Result<Option<InstanceGuard>> {
    let name = wide(&format!("Local\\{name}"));
    // SAFETY: `name` ends with zero. The mutex is only a name here; nobody waits for it.
    let handle = unsafe { CreateMutexW(null(), 0, name.as_ptr()) };
    // Read at once, before another call can replace it.
    let existed = std::io::Error::last_os_error().raw_os_error() == Some(ERROR_ALREADY_EXISTS);
    if handle.is_null() {
        return Err(last_error("CreateMutexW"));
    }
    let guard = InstanceGuard(handle);
    Ok((!existed).then_some(guard))
}

/// `None` without a console. Works also when stdin is redirected.
fn console_input() -> Option<File> {
    OpenOptions::new().read(true).write(true).open("CONIN$").ok()
}

fn mode(console: &File) -> Option<u32> {
    let mut mode = 0;
    // SAFETY: the handle is open for the call and `mode` is live.
    (unsafe { GetConsoleMode(console.as_raw_handle(), &mut mode) } != 0).then_some(mode)
}

fn set_mode(console: &File, mode: u32) {
    // SAFETY: the handle is open for the call. A refused mode changes nothing.
    unsafe { SetConsoleMode(console.as_raw_handle(), mode) };
}

/// Puts the old console mode back when it is dropped.
pub struct QuickEditOff {
    console: File,
    before: u32,
}

impl Drop for QuickEditOff {
    fn drop(&mut self) {
        set_mode(&self.console, self.before | ENABLE_EXTENDED_FLAGS);
    }
}

/// Stops a click inside the console window from freezing the program at its next log line.
pub fn quick_edit_off() -> Option<QuickEditOff> {
    let console = console_input()?;
    let before = mode(&console)?;
    set_mode(&console, before & !ENABLE_QUICK_EDIT_MODE | ENABLE_EXTENDED_FLAGS);
    Some(QuickEditOff { console, before })
}

type Action = Box<dyn Fn() + Send + Sync>;
static ON_STOP: OnceLock<Action> = OnceLock::new();

extern "system" fn console_event(kind: u32) -> i32 {
    if let Some(action) = ON_STOP.get() {
        action();
    }
    // When the window closes, Windows ends the program as soon as this returns. So it waits for
    // `main` to return first. Windows allows about 5 seconds.
    if kind != CTRL_C && kind != CTRL_BREAK {
        std::thread::sleep(Duration::from_secs(10));
    }
    1
}

/// Calls `action` on Ctrl+C, and when the window closes or the user signs out. Only the first call counts.
pub fn on_stop_request(action: impl Fn() + Send + Sync + 'static) -> Result<()> {
    let _ = ON_STOP.set(Box::new(action));
    // SAFETY: the handler is a plain function that lives as long as the program.
    if unsafe { SetConsoleCtrlHandler(console_event, 1) } == 0 {
        return Err(last_error("SetConsoleCtrlHandler"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "opens a console window for a moment"]
    fn quick_edit_is_off_and_comes_back() {
        // SAFETY: neither call has arguments.
        unsafe { (FreeConsole(), AllocConsole()) };
        let input = console_input().unwrap();
        set_mode(&input, ENABLE_EXTENDED_FLAGS | ENABLE_QUICK_EDIT_MODE | 7);
        let guard = quick_edit_off().unwrap();
        assert_eq!(mode(&input).unwrap() & ENABLE_QUICK_EDIT_MODE, 0);
        drop(guard);
        assert_ne!(mode(&input).unwrap() & ENABLE_QUICK_EDIT_MODE, 0);
    }

    #[test]
    fn second_copy_waits_for_the_first_to_end() {
        let name = format!("oc24-test-{}", crate::codec::hex(&crate::win::crypto::random::<8>().unwrap()));
        let first = single_instance(&name).unwrap();
        assert!(first.is_some());
        assert!(single_instance(&name).unwrap().is_none());
        assert!(single_instance(&format!("{name}-other")).unwrap().is_some());
        drop(first);
        assert!(single_instance(&name).unwrap().is_some());
    }
}
