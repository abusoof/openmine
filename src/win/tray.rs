//! The tray icon, its menu, and a hidden window that hears when Windows signs out or shuts down.

use super::wide;
use crate::error::{Error, Result};
use std::ffi::c_void;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicPtr, Ordering};

const WM_DESTROY: u32 = 0x0002;
const WM_QUERYENDSESSION: u32 = 0x0011;
const WM_ENDSESSION: u32 = 0x0016;
const WM_RBUTTONUP: u32 = 0x0205;
const WM_APP: u32 = 0x8000;
/// The icon's mouse events.
const TRAY_EVENT: u32 = WM_APP + 1;
/// Asks the window to close, from any thread.
const CLOSE: u32 = WM_APP + 2;
const NIM_ADD: u32 = 0;
const NIM_MODIFY: u32 = 1;
const NIM_DELETE: u32 = 2;
const NIF_MESSAGE: u32 = 1;
const NIF_ICON: u32 = 2;
const NIF_TIP: u32 = 4;
const NIF_INFO: u32 = 0x10;
const NIIF_WARNING: u32 = 2;
/// The person clicked a notification.
const NIN_BALLOONUSERCLICK: u32 = 0x0405;
const IDI_APPLICATION: usize = 32512;
const MF_STRING: u32 = 0;
const TPM_RIGHTBUTTON: u32 = 0x2;
const TPM_NONOTIFY: u32 = 0x80;
const TPM_RETURNCMD: u32 = 0x100;
const MB_ICONERROR: u32 = 0x10;
const TITLE: &str = "One Click 24";
const WM_LBUTTONDBLCLK: u32 = 0x0203;

/// The engine's tray menu. A double click on the icon does what the first item does.
pub const ENGINE_MENU: [&str; 3] = ["Open One Click 24", "Open logs folder", "Stop all and exit"];

type WindowProc = extern "system" fn(*mut c_void, u32, usize, isize) -> isize;

#[repr(C)]
struct WindowClass {
    style: u32,
    proc_: WindowProc,
    class_extra: i32,
    window_extra: i32,
    instance: *mut c_void,
    icon: *mut c_void,
    cursor: *mut c_void,
    background: *mut c_void,
    menu_name: *const u16,
    class_name: *const u16,
}

#[repr(C)]
#[derive(Default)]
struct Point {
    x: i32,
    y: i32,
}

#[repr(C)]
struct Message {
    window: *mut c_void,
    message: u32,
    wparam: usize,
    lparam: isize,
    time: u32,
    point: Point,
    private: u32,
}

#[repr(C)]
struct Guid {
    data1: u32,
    data2: u16,
    data3: u16,
    data4: [u8; 8],
}

#[repr(C)]
struct NotifyIconData {
    size: u32,
    window: *mut c_void,
    id: u32,
    flags: u32,
    callback_message: u32,
    icon: *mut c_void,
    tip: [u16; 128],
    state: u32,
    state_mask: u32,
    info: [u16; 256],
    timeout_or_version: u32,
    info_title: [u16; 64],
    info_flags: u32,
    guid: Guid,
    balloon_icon: *mut c_void,
}

struct Tray {
    items: Vec<Vec<u16>>,
    on_command: Box<dyn Fn(usize) + Send + Sync>,
    on_end_session: Box<dyn Fn() + Send + Sync>,
    /// Sent to every window when Explorer restarts; the icon must then be added again.
    taskbar_created: u32,
}

static TRAY: OnceLock<Tray> = OnceLock::new();
static WINDOW: AtomicPtr<c_void> = AtomicPtr::new(std::ptr::null_mut());

fn icon_data(window: *mut c_void) -> NotifyIconData {
    let mut tip = [0u16; 128];
    for (slot, unit) in tip.iter_mut().zip(TITLE.encode_utf16().take(127)) {
        *slot = unit;
    }
    NotifyIconData {
        size: size_of::<NotifyIconData>() as u32,
        window,
        id: 1,
        flags: NIF_MESSAGE | NIF_ICON | NIF_TIP,
        callback_message: TRAY_EVENT,
        icon: app_icon(),
        tip,
        state: 0,
        state_mask: 0,
        info: [0; 256],
        timeout_or_version: 0,
        info_title: [0; 64],
        info_flags: 0,
        guid: Guid { data1: 0, data2: 0, data3: 0, data4: [0; 8] },
        balloon_icon: std::ptr::null_mut(),
    }
}

fn show_menu(window: *mut c_void, tray: &Tray) {
    // SAFETY: the menu is created, used and destroyed in this block; the strings outlive it.
    let chosen = unsafe {
        let menu = CreatePopupMenu();
        if menu.is_null() {
            return;
        }
        for (index, item) in tray.items.iter().enumerate() {
            AppendMenuW(menu, MF_STRING, index + 1, item.as_ptr());
        }
        let mut point = Point::default();
        GetCursorPos(&mut point);
        // Without this the menu stays open when the user clicks elsewhere.
        SetForegroundWindow(window);
        let chosen = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON, point.x, point.y, 0, window, std::ptr::null());
        DestroyMenu(menu);
        chosen
    };
    if chosen > 0 {
        (tray.on_command)(chosen as usize - 1);
    }
}

extern "system" fn window_proc(window: *mut c_void, message: u32, wparam: usize, lparam: isize) -> isize {
    let reason = wide("Stopping Minecraft worlds safely");
    match (TRAY.get(), message) {
        (Some(tray), TRAY_EVENT) => {
            let event = (lparam & 0xFFFF) as u32;
            match event {
                WM_RBUTTONUP => show_menu(window, tray),
                WM_LBUTTONDBLCLK | NIN_BALLOONUSERCLICK => (tray.on_command)(0),
                _ => {}
            }
            0
        }
        (_, CLOSE) => {
            // SAFETY: our own window, on its own thread.
            unsafe { DestroyWindow(window) };
            0
        }
        (_, WM_QUERYENDSESSION) => {
            // SAFETY: our window and a zero-terminated string. Windows shows it while we stop.
            unsafe { ShutdownBlockReasonCreate(window, reason.as_ptr()) };
            1
        }
        (Some(tray), WM_ENDSESSION) => {
            if wparam != 0 {
                (tray.on_end_session)();
            }
            // SAFETY: our own window.
            unsafe { ShutdownBlockReasonDestroy(window) };
            0
        }
        (_, WM_DESTROY) => {
            let data = icon_data(window);
            // SAFETY: removes the icon this window added; `data` names it by window and id.
            unsafe {
                Shell_NotifyIconW(NIM_DELETE, &data);
                PostQuitMessage(0);
            }
            0
        }
        (Some(tray), m) if m == tray.taskbar_created => {
            let data = icon_data(window);
            // SAFETY: as in `run`.
            unsafe { Shell_NotifyIconW(NIM_ADD, &data) };
            0
        }
        // SAFETY: the default handling of a message for our window.
        _ => unsafe { DefWindowProcW(window, message, wparam, lparam) },
    }
}

/// Shows the tray icon and runs its window until `close` is called. Menu items are numbered from
/// 0 in `on_command`. `on_end_session` runs when Windows signs out or shuts down; Windows waits
/// for it, showing why. Call once, on the thread that should own the window.
pub fn run(items: &[&str], on_command: impl Fn(usize) + Send + Sync + 'static, on_end_session: impl Fn() + Send + Sync + 'static) -> Result<()> {
    let class_name = wide("oc24-tray");
    let taskbar = wide("TaskbarCreated");
    // SAFETY: a zero-terminated name.
    let taskbar_created = unsafe { RegisterWindowMessageW(taskbar.as_ptr()) };
    let tray = Tray { items: items.iter().map(|i| wide(i)).collect(), on_command: Box::new(on_command), on_end_session: Box::new(on_end_session), taskbar_created };
    if TRAY.set(tray).is_err() {
        return Err(Error::Invalid("The tray icon is already shown.".into()));
    }
    // SAFETY: null asks for this program's own module.
    let instance = unsafe { GetModuleHandleW(std::ptr::null()) };
    let class = WindowClass {
        style: 0,
        proc_: window_proc,
        class_extra: 0,
        window_extra: 0,
        instance,
        icon: std::ptr::null_mut(),
        cursor: std::ptr::null_mut(),
        background: std::ptr::null_mut(),
        menu_name: std::ptr::null(),
        class_name: class_name.as_ptr(),
    };
    // SAFETY: `class` and its strings live for the call.
    if unsafe { RegisterClassW(&class) } == 0 {
        return Err(Error::Os { call: "RegisterClassW", code: std::io::Error::last_os_error().raw_os_error().unwrap_or(0) as u32 });
    }
    let title = wide(TITLE);
    // A hidden top-level window: a message-only window would not hear WM_QUERYENDSESSION.
    // SAFETY: the class is registered; all other values are plain or null.
    let window = unsafe { CreateWindowExW(0, class_name.as_ptr(), title.as_ptr(), 0, 0, 0, 0, 0, std::ptr::null_mut(), std::ptr::null_mut(), instance, std::ptr::null_mut()) };
    if window.is_null() {
        return Err(Error::Os { call: "CreateWindowExW", code: std::io::Error::last_os_error().raw_os_error().unwrap_or(0) as u32 });
    }
    WINDOW.store(window, Ordering::SeqCst);
    let data = icon_data(window);
    // SAFETY: `data` is a filled NOTIFYICONDATAW for our window. A failure (no taskbar yet) is
    // repaired when Explorer sends TaskbarCreated.
    unsafe { Shell_NotifyIconW(NIM_ADD, &data) };
    let mut message = Message { window: std::ptr::null_mut(), message: 0, wparam: 0, lparam: 0, time: 0, point: Point::default(), private: 0 };
    // SAFETY: `message` is a valid MSG; the loop ends on WM_QUIT (0) or an error (-1).
    unsafe {
        while GetMessageW(&mut message, std::ptr::null_mut(), 0, 0) > 0 {
            TranslateMessage(&message);
            DispatchMessageW(&message);
        }
    }
    WINDOW.store(std::ptr::null_mut(), Ordering::SeqCst);
    Ok(())
}

/// Shows a Windows notification from the icon. Works from any thread; without an icon it does
/// nothing. A click on it opens the app.
pub fn notify(title: &str, text: &str) {
    let window = WINDOW.load(Ordering::SeqCst);
    if window.is_null() {
        return;
    }
    let mut data = icon_data(window);
    data.flags = NIF_INFO;
    data.info_flags = NIIF_WARNING;
    // The last slot of each stays zero.
    for (slot, unit) in data.info_title.iter_mut().zip(title.encode_utf16().take(63)) {
        *slot = unit;
    }
    for (slot, unit) in data.info.iter_mut().zip(text.encode_utf16().take(255)) {
        *slot = unit;
    }
    // SAFETY: `data` is a filled NOTIFYICONDATAW that names the icon by window and id.
    unsafe { Shell_NotifyIconW(NIM_MODIFY, &data) };
}

/// Removes the icon and ends `run`. Works from any thread.
pub fn close() {
    let window = WINDOW.load(Ordering::SeqCst);
    if !window.is_null() {
        // SAFETY: posting to a window that may already be gone only fails.
        unsafe { PostMessageW(window, CLOSE, 0, 0) };
    }
}

/// A message box for errors when there is no console to print to.
pub fn show_error(text: &str) {
    let (text, title) = (wide(text), wide(TITLE));
    // SAFETY: zero-terminated strings; no owner window.
    unsafe { MessageBoxW(std::ptr::null_mut(), text.as_ptr(), title.as_ptr(), MB_ICONERROR) };
}

#[link(name = "user32")]
unsafe extern "system" {
    fn RegisterClassW(class: *const WindowClass) -> u16;
    fn CreateWindowExW(ex_style: u32, class: *const u16, title: *const u16, style: u32, x: i32, y: i32, width: i32, height: i32, parent: *mut c_void, menu: *mut c_void, instance: *mut c_void, param: *mut c_void) -> *mut c_void;
    fn DefWindowProcW(window: *mut c_void, message: u32, wparam: usize, lparam: isize) -> isize;
    fn DestroyWindow(window: *mut c_void) -> i32;
    fn GetMessageW(message: *mut Message, window: *mut c_void, min: u32, max: u32) -> i32;
    fn TranslateMessage(message: *const Message) -> i32;
    fn DispatchMessageW(message: *const Message) -> isize;
    fn PostMessageW(window: *mut c_void, message: u32, wparam: usize, lparam: isize) -> i32;
    fn PostQuitMessage(code: i32);
    fn LoadIconW(instance: *mut c_void, name: *const u16) -> *mut c_void;
    fn CreatePopupMenu() -> *mut c_void;
    fn AppendMenuW(menu: *mut c_void, flags: u32, id: usize, text: *const u16) -> i32;
    fn TrackPopupMenu(menu: *mut c_void, flags: u32, x: i32, y: i32, reserved: i32, window: *mut c_void, rect: *const c_void) -> i32;
    fn DestroyMenu(menu: *mut c_void) -> i32;
    fn SetForegroundWindow(window: *mut c_void) -> i32;
    fn GetCursorPos(point: *mut Point) -> i32;
    fn RegisterWindowMessageW(name: *const u16) -> u32;
    fn MessageBoxW(window: *mut c_void, text: *const u16, title: *const u16, kind: u32) -> i32;
    fn ShutdownBlockReasonCreate(window: *mut c_void, reason: *const u16) -> i32;
    fn ShutdownBlockReasonDestroy(window: *mut c_void) -> i32;
}

#[link(name = "shell32")]
unsafe extern "system" {
    fn Shell_NotifyIconW(message: u32, data: *const NotifyIconData) -> i32;
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetModuleHandleW(name: *const u16) -> *mut c_void;
}

/// Our own icon (resource 1 from build.rs), or the stock one if it is missing.
fn app_icon() -> *mut c_void {
    // SAFETY: null asks for this program's own module; ids stand in for names, as the API allows.
    unsafe {
        let module = GetModuleHandleW(std::ptr::null());
        let own = LoadIconW(module, std::ptr::without_provenance(1));
        if own.is_null() { LoadIconW(std::ptr::null_mut(), IDI_APPLICATION as *const u16) } else { own }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tray_items_start_with_open() {
        assert_eq!(ENGINE_MENU, ["Open One Click 24", "Open logs folder", "Stop all and exit"]);
    }

    #[test]
    fn structures_have_the_windows_sizes() {
        assert_eq!(size_of::<NotifyIconData>(), 976);
        assert_eq!(size_of::<WindowClass>(), 72);
        assert_eq!(size_of::<Message>(), 48);
    }
}

