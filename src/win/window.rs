//! The main window: a Win32 window that Direct2D draws into, with its messages turned into `Input`.

use crate::error::{Error, Result};
use crate::ui::ctx::{Input, Key};
use crate::ui::draw::{Frame, Measure};
use crate::ui::geom::{Point, Size};
use crate::ui::theme::{BG, FIRST_WINDOW, MIN_WINDOW};
use crate::win::d2d::Renderer;
use crate::win::wide;
use std::ffi::c_void;
use std::ptr::null_mut;
use std::sync::atomic::{AtomicPtr, Ordering};
use std::time::Duration;

const CLASS: &str = "OC24Window";
const WM_DESTROY: u32 = 0x0002;
const WM_SIZE: u32 = 0x0005;
const WM_PAINT: u32 = 0x000F;
const WM_CLOSE: u32 = 0x0010;
const WM_ERASEBKGND: u32 = 0x0014;
const WM_SETCURSOR: u32 = 0x0020;
const WM_GETMINMAXINFO: u32 = 0x0024;
const WM_NCCREATE: u32 = 0x0081;
const WM_KEYDOWN: u32 = 0x0100;
const WM_CHAR: u32 = 0x0102;
const WM_TIMER: u32 = 0x0113;
const WM_MOUSEMOVE: u32 = 0x0200;
const WM_LBUTTONDOWN: u32 = 0x0201;
const WM_LBUTTONUP: u32 = 0x0202;
const WM_MOUSEWHEEL: u32 = 0x020A;
const WM_CAPTURECHANGED: u32 = 0x0215;
const WM_MOUSELEAVE: u32 = 0x02A3;
const WM_DPICHANGED: u32 = 0x02E0;
/// The link thread has news: a new status or a reply.
const WM_WAKE: u32 = 0x8000 + 3;
const WS_OVERLAPPEDWINDOW: u32 = 0x00CF_0000;
const CW_USEDEFAULT: i32 = 0x8000_0000_u32 as i32;
const SW_SHOW: i32 = 5;
const SW_RESTORE: i32 = 9;
const SWP_NOZORDER: u32 = 0x4;
const SWP_NOACTIVATE: u32 = 0x10;
const SIZE_MINIMIZED: usize = 1;
const HTCLIENT: isize = 1;
const IDC_ARROW: usize = 32512;
const IDC_IBEAM: usize = 32513;
const IDI_APPLICATION: usize = 32512;
const GWLP_USERDATA: i32 = -21;
const TME_LEAVE: u32 = 2;
const MONITOR_DEFAULTTONEAREST: u32 = 2;
const DWMWA_USE_IMMERSIVE_DARK_MODE: u32 = 20;
const PER_MONITOR_AWARE_V2: isize = -4;
const ERROR_CLASS_ALREADY_EXISTS: i32 = 1410;
const ANIMATE_TIMER: usize = 1;
const CLOSE_TIMER: usize = 2;
const ANIMATE_MS: u32 = 250;
const VK_BACK: usize = 0x08;
const VK_TAB: usize = 0x09;
const VK_RETURN: usize = 0x0D;
const VK_SHIFT: i32 = 0x10;
const VK_CONTROL: i32 = 0x11;
const VK_ESCAPE: usize = 0x1B;
const VK_SPACE: usize = 0x20;
const VK_PRIOR: usize = 0x21;
const VK_NEXT: usize = 0x22;
const VK_END: usize = 0x23;
const VK_HOME: usize = 0x24;
const VK_LEFT: usize = 0x25;
const VK_UP: usize = 0x26;
const VK_RIGHT: usize = 0x27;
const VK_DOWN: usize = 0x28;
const VK_DELETE: usize = 0x2E;
/// Where the mouse is when it is outside the window: nothing is under it.
const AWAY: Point = Point { x: -10_000.0, y: -10_000.0 };

/// Builds a frame for this input, at this size in DIP, measuring text with the real font.
pub type OnFrame = Box<dyn FnMut(&Input, Size, &dyn Measure) -> Frame>;

/// What the window asks of the interface.
pub struct WindowEvents {
    pub on_frame: OnFrame,
    /// The link thread woke the window. True when it should draw again.
    pub on_wake: Box<dyn FnMut() -> bool>,
    /// False keeps the window hidden (tests).
    pub show: bool,
    /// Closes the window after this long (tests).
    pub close_after: Option<Duration>,
}

/// The open window, for `wake_handle` on other threads.
static WINDOW: AtomicPtr<c_void> = AtomicPtr::new(null_mut());

struct State {
    events: WindowEvents,
    renderer: Option<Renderer>,
    dpi: f32,
    mouse: Point,
    down: bool,
    cursor_text: bool,
    animating: bool,
    tracking: bool,
    high_surrogate: Option<u16>,
}

impl State {
    fn scale(&self) -> f32 {
        self.dpi / 96.0
    }

    /// Builds and draws one frame for `input`.
    fn frame(&mut self, window: *mut c_void, mut input: Input) {
        input.mouse = self.mouse;
        input.down = self.down;
        input.shift = key_down(VK_SHIFT);
        let mut client = WinRect::default();
        // SAFETY: our own live window.
        unsafe { GetClientRect(window, &mut client) };
        let size = Size { w: (client.right - client.left) as f32 / self.scale(), h: (client.bottom - client.top) as f32 / self.scale() };
        let Some(renderer) = &mut self.renderer else { return };
        let frame = (self.events.on_frame)(&input, size, renderer.measure());
        // A failed draw shows on the next one; there is nothing better to do inside a paint.
        let _ = renderer.draw(&frame, BG);
        self.cursor_text = frame.cursor_text;
        if frame.animating != self.animating {
            self.animating = frame.animating;
            // SAFETY: a timer on our own window; killing a timer that is not set only fails.
            unsafe {
                if frame.animating {
                    SetTimer(window, ANIMATE_TIMER, ANIMATE_MS, null_mut());
                } else {
                    KillTimer(window, ANIMATE_TIMER);
                }
            }
        }
    }

    fn mouse_at(&mut self, lparam: isize) {
        let x = (lparam & 0xFFFF) as i16 as f32;
        let y = ((lparam >> 16) & 0xFFFF) as i16 as f32;
        self.mouse = Point { x: x / self.scale(), y: y / self.scale() };
    }
}

fn key_down(key: i32) -> bool {
    // SAFETY: plain call.
    unsafe { GetKeyState(key) < 0 }
}

fn invalidate(window: *mut c_void) {
    // SAFETY: our own window; null means all of it.
    unsafe { InvalidateRect(window, null_mut(), 0) };
}

fn os_error(call: &'static str) -> Error {
    Error::Os { call, code: std::io::Error::last_os_error().raw_os_error().unwrap_or(0) as u32 }
}

/// The key a WM_KEYDOWN means, if the interface uses it.
fn key_of(vk: usize, shift: bool, ctrl: bool) -> Option<Key> {
    Some(match vk {
        VK_TAB if shift => Key::ShiftTab,
        VK_TAB => Key::Tab,
        VK_RETURN => Key::Enter,
        VK_SPACE => Key::Space,
        VK_ESCAPE => Key::Escape,
        VK_UP => Key::Up,
        VK_DOWN => Key::Down,
        VK_PRIOR => Key::PageUp,
        VK_NEXT => Key::PageDown,
        VK_HOME => Key::Home,
        VK_END => Key::End,
        VK_LEFT => Key::Left,
        VK_RIGHT => Key::Right,
        VK_BACK => Key::Backspace,
        VK_DELETE => Key::Delete,
        0x43 if ctrl => Key::Copy,
        0x58 if ctrl => Key::Cut,
        0x56 if ctrl => Key::Paste,
        0x41 if ctrl => Key::SelectAll,
        _ => return None,
    })
}

thread_local! {
    /// True while a `Borrowed` is alive on this thread.
    static BORROWED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// The window's state, borrowed for one message. A second borrow while one is alive (a message
/// sent to the window from inside a handler) would alias `&mut State`; debug builds panic on it.
struct Borrowed<'a>(&'a mut State);

impl std::ops::Deref for Borrowed<'_> {
    type Target = State;
    fn deref(&self) -> &State {
        self.0
    }
}

impl std::ops::DerefMut for Borrowed<'_> {
    fn deref_mut(&mut self) -> &mut State {
        self.0
    }
}

impl Drop for Borrowed<'_> {
    fn drop(&mut self) {
        BORROWED.with(|b| b.set(false));
    }
}

/// The state of `window`, set at WM_NCCREATE. Use it briefly: never across a call that sends
/// this window a message.
///
/// # Safety
/// `window` must be a window of our class while `run_window` runs.
unsafe fn state<'a>(window: *mut c_void) -> Option<Borrowed<'a>> {
    // SAFETY: GWLP_USERDATA holds the Box pointer `run_window` made, or zero before WM_NCCREATE.
    let state = unsafe { (GetWindowLongPtrW(window, GWLP_USERDATA) as *mut State).as_mut() }?;
    let twice = BORROWED.with(|b| b.replace(true));
    debug_assert!(!twice, "the window state was borrowed twice");
    Some(Borrowed(state))
}

extern "system" fn window_proc(window: *mut c_void, message: u32, wparam: usize, lparam: isize) -> isize {
    if message == WM_NCCREATE {
        // SAFETY: for WM_NCCREATE `lparam` is a CREATESTRUCTW whose first field is our State.
        unsafe {
            let created = *(lparam as *const *mut c_void);
            SetWindowLongPtrW(window, GWLP_USERDATA, created as isize);
            return DefWindowProcW(window, message, wparam, lparam);
        }
    }
    // Calls that send this window a message run before the state is borrowed.
    match message {
        WM_LBUTTONUP => {
            // SAFETY: plain call; sends WM_CAPTURECHANGED, handled below on its own.
            unsafe { ReleaseCapture() };
        }
        WM_DPICHANGED => {
            // SAFETY: for WM_DPICHANGED `lparam` is the suggested window rect.
            let rect = unsafe { &*(lparam as *const WinRect) };
            // SAFETY: as in `state`; the borrow ends before SetWindowPos.
            if let Some(mut state) = unsafe { state(window) } {
                state.dpi = (wparam & 0xFFFF) as f32;
            }
            // SAFETY: our window; sends WM_SIZE, which resizes the target.
            unsafe { SetWindowPos(window, null_mut(), rect.left, rect.top, rect.right - rect.left, rect.bottom - rect.top, SWP_NOZORDER | SWP_NOACTIVATE) };
            resize(window);
            return 0;
        }
        WM_GETMINMAXINFO => {
            // SAFETY: plain call on our window.
            let dpi = unsafe { GetDpiForWindow(window) }.max(96);
            let mut rect = WinRect { left: 0, top: 0, right: (MIN_WINDOW.0 * dpi as f32 / 96.0) as i32, bottom: (MIN_WINDOW.1 * dpi as f32 / 96.0) as i32 };
            // SAFETY: `rect` is live; for WM_GETMINMAXINFO `lparam` is a MINMAXINFO.
            unsafe {
                AdjustWindowRectExForDpi(&mut rect, WS_OVERLAPPEDWINDOW, 0, 0, dpi);
                let info = &mut *(lparam as *mut MinMaxInfo);
                info.min_track = WinPoint { x: rect.right - rect.left, y: rect.bottom - rect.top };
            }
            return 0;
        }
        WM_DESTROY => {
            WINDOW.store(null_mut(), Ordering::SeqCst);
            // SAFETY: plain call.
            unsafe { PostQuitMessage(0) };
            return 0;
        }
        _ => {}
    }
    // Messages that call back into this window are answered before the state is borrowed.
    match message {
        WM_ERASEBKGND => return 1,
        WM_PAINT => {
            let mut paint = PaintStruct::default();
            // SAFETY: our window. BeginPaint may send WM_ERASEBKGND, answered above.
            unsafe { BeginPaint(window, &mut paint) };
            // SAFETY: as in `state`; the borrow ends before EndPaint.
            if let Some(mut state) = unsafe { state(window) } {
                state.frame(window, Input::default());
            }
            // SAFETY: pairs with BeginPaint.
            unsafe { EndPaint(window, &paint) };
            return 0;
        }
        WM_LBUTTONDOWN => {
            // SAFETY: our window; may send WM_CAPTURECHANGED to a window that held the capture.
            unsafe { SetCapture(window) };
        }
        _ => {}
    }
    // SAFETY: as in `state`. `handle` calls nothing that sends this window a message, and the
    // borrow ends before the default handling, which may.
    let handled = match unsafe { state(window) } {
        Some(mut state) => handle(&mut state, window, message, wparam, lparam),
        None => None,
    };
    // SAFETY: default handling for our window, with no borrow alive.
    handled.unwrap_or_else(|| unsafe { DefWindowProcW(window, message, wparam, lparam) })
}

/// The messages that use the state. `None` asks for the default handling.
fn handle(state: &mut State, window: *mut c_void, message: u32, wparam: usize, lparam: isize) -> Option<isize> {
    match message {
        WM_SIZE => {
            if wparam != SIZE_MINIMIZED {
                let (w, h) = ((lparam & 0xFFFF) as u32, ((lparam >> 16) & 0xFFFF) as u32);
                let dpi = state.dpi;
                if let Some(renderer) = &mut state.renderer {
                    let _ = renderer.resize(w, h, dpi);
                }
                invalidate(window);
            }
            Some(0)
        }
        WM_SETCURSOR if (lparam & 0xFFFF) == HTCLIENT => {
            let cursor = if state.cursor_text { IDC_IBEAM } else { IDC_ARROW };
            // SAFETY: a system cursor by its id.
            unsafe { SetCursor(LoadCursorW(null_mut(), cursor as *const u16)) };
            Some(1)
        }
        WM_MOUSEMOVE => {
            state.mouse_at(lparam);
            if !state.tracking {
                let track = TrackMouse { size: size_of::<TrackMouse>() as u32, flags: TME_LEAVE, window, hover_time: 0 };
                // SAFETY: `track` is filled for our window.
                unsafe { TrackMouseEvent(&track) };
                state.tracking = true;
            }
            invalidate(window);
            Some(0)
        }
        WM_MOUSELEAVE => {
            state.tracking = false;
            if !state.down {
                state.mouse = AWAY;
            }
            invalidate(window);
            Some(0)
        }
        WM_LBUTTONDOWN => {
            state.mouse_at(lparam);
            state.down = true;
            state.frame(window, Input { pressed: true, ..Input::default() });
            invalidate(window);
            Some(0)
        }
        WM_LBUTTONUP => {
            state.mouse_at(lparam);
            state.down = false;
            state.frame(window, Input { released: true, ..Input::default() });
            invalidate(window);
            Some(0)
        }
        WM_CAPTURECHANGED => {
            state.down = false;
            invalidate(window);
            Some(0)
        }
        WM_MOUSEWHEEL => {
            let notches = ((wparam >> 16) & 0xFFFF) as i16 as f32 / 120.0;
            state.frame(window, Input { wheel: notches, ..Input::default() });
            invalidate(window);
            Some(0)
        }
        WM_KEYDOWN => {
            let key = key_of(wparam, key_down(VK_SHIFT), key_down(VK_CONTROL))?;
            state.frame(window, Input { keys: vec![key], ..Input::default() });
            invalidate(window);
            Some(0)
        }
        WM_CHAR => {
            let unit = wparam as u16;
            let typed = match (state.high_surrogate.take(), unit) {
                (_, 0xD800..=0xDBFF) => {
                    state.high_surrogate = Some(unit);
                    None
                }
                (Some(high), 0xDC00..=0xDFFF) => char::decode_utf16([high, unit]).next().and_then(|c| c.ok()),
                (_, unit) => char::from_u32(unit as u32),
            };
            if let Some(c) = typed.filter(|c| !c.is_control()) {
                state.frame(window, Input { keys: vec![Key::Char(c)], ..Input::default() });
                invalidate(window);
            }
            Some(0)
        }
        WM_TIMER => {
            match wparam {
                ANIMATE_TIMER => invalidate(window),
                // SAFETY: posts (does not send) a close to our own window, as its close box would.
                CLOSE_TIMER => unsafe {
                    PostMessageW(window, WM_CLOSE, 0, 0);
                },
                _ => {}
            }
            Some(0)
        }
        WM_WAKE => {
            if (state.events.on_wake)() {
                invalidate(window);
            }
            Some(0)
        }
        _ => None,
    }
}

/// Makes the target match the client area and DPI.
fn resize(window: *mut c_void) {
    let mut client = WinRect::default();
    // SAFETY: our own live window.
    unsafe { GetClientRect(window, &mut client) };
    // SAFETY: as in `state`; nothing here sends a message.
    if let Some(mut state) = unsafe { state(window) } {
        let dpi = state.dpi;
        if let Some(renderer) = &mut state.renderer {
            let _ = renderer.resize((client.right - client.left) as u32, (client.bottom - client.top) as u32, dpi);
        }
    }
    invalidate(window);
}

/// Opens the window and runs it until it is closed. COM must be started on this thread.
pub fn run_window(title: &str, events: WindowEvents) -> Result<()> {
    // SAFETY: plain call; fails harmlessly when the awareness is already set.
    unsafe { SetProcessDpiAwarenessContext(PER_MONITOR_AWARE_V2) };
    let class_name = wide(CLASS);
    // SAFETY: null asks for this program's own module; icon 1 is ours (build.rs), and the
    // stock icon and cursor take a null instance and an id in place of a name.
    let (instance, cursor) = unsafe { (GetModuleHandleW(std::ptr::null()), LoadCursorW(null_mut(), IDC_ARROW as *const u16)) };
    let own = unsafe { LoadIconW(instance, std::ptr::without_provenance(1)) };
    let icon = if own.is_null() { unsafe { LoadIconW(null_mut(), IDI_APPLICATION as *const u16) } } else { own };
    let class = WindowClass {
        style: 0,
        proc_: window_proc,
        class_extra: 0,
        window_extra: 0,
        instance,
        icon,
        cursor,
        background: null_mut(),
        menu_name: std::ptr::null(),
        class_name: class_name.as_ptr(),
    };
    // SAFETY: `class` and its strings live for the call.
    if unsafe { RegisterClassW(&class) } == 0 && std::io::Error::last_os_error().raw_os_error() != Some(ERROR_CLASS_ALREADY_EXISTS) {
        return Err(os_error("RegisterClassW"));
    }
    let (show, close_after) = (events.show, events.close_after);
    let state = Box::into_raw(Box::new(State { events, renderer: None, dpi: 96.0, mouse: AWAY, down: false, cursor_text: false, animating: false, tracking: false, high_surrogate: None }));
    let title = wide(title);
    // SAFETY: the class is registered; `state` reaches WM_NCCREATE and lives until after the loop.
    let window = unsafe { CreateWindowExW(0, class_name.as_ptr(), title.as_ptr(), WS_OVERLAPPEDWINDOW, CW_USEDEFAULT, CW_USEDEFAULT, CW_USEDEFAULT, CW_USEDEFAULT, null_mut(), null_mut(), instance, state as *mut c_void) };
    if window.is_null() {
        // SAFETY: the window was not made, so nothing else holds `state`.
        drop(unsafe { Box::from_raw(state) });
        return Err(os_error("CreateWindowExW"));
    }
    let result = run_created(window, show, close_after);
    if result.is_err() {
        // SAFETY: our window; its WM_DESTROY posts WM_QUIT, which nobody reads now.
        unsafe { DestroyWindow(window) };
    }
    // SAFETY: the window is gone (the loop ended on WM_QUIT, or it was destroyed just above), so
    // no message can reach `state` any more.
    drop(unsafe { Box::from_raw(state) });
    result
}

fn run_created(window: *mut c_void, show: bool, close_after: Option<Duration>) -> Result<()> {
    let dark: i32 = 1;
    // SAFETY: our window; the attribute is a BOOL. Older Windows ignore it.
    unsafe { DwmSetWindowAttribute(window, DWMWA_USE_IMMERSIVE_DARK_MODE, &dark as *const i32 as *const c_void, 4) };
    // SAFETY: plain call on our window.
    let dpi = unsafe { GetDpiForWindow(window) }.max(96);
    place(window, dpi);
    let renderer = Renderer::for_window(window, dpi as f32)?;
    // SAFETY: as in `state`; nothing here sends a message.
    if let Some(mut state) = unsafe { state(window) } {
        state.dpi = dpi as f32;
        state.renderer = Some(renderer);
        state.frame(window, Input::default());
    }
    WINDOW.store(window, Ordering::SeqCst);
    if let Some(after) = close_after {
        // SAFETY: a timer on our own window.
        unsafe { SetTimer(window, CLOSE_TIMER, after.as_millis() as u32, null_mut()) };
    }
    if show {
        // SAFETY: our window.
        unsafe {
            ShowWindow(window, SW_SHOW);
            SetForegroundWindow(window);
        }
    }
    let mut message = Message::default();
    // SAFETY: `message` is a valid MSG; the loop ends on WM_QUIT (0) or an error (-1).
    unsafe {
        while GetMessageW(&mut message, null_mut(), 0, 0) > 0 {
            TranslateMessage(&message);
            DispatchMessageW(&message);
        }
    }
    Ok(())
}

/// 1280 x 800 DIP, smaller on a small screen, centred in the work area.
fn place(window: *mut c_void, dpi: u32) {
    let scale = dpi as f32 / 96.0;
    let mut info = MonitorInfo { size: size_of::<MonitorInfo>() as u32, ..MonitorInfo::default() };
    // SAFETY: our window; `info` has its size set.
    unsafe { GetMonitorInfoW(MonitorFromWindow(window, MONITOR_DEFAULTTONEAREST), &mut info) };
    let work = info.work;
    let mut rect = WinRect { left: 0, top: 0, right: (FIRST_WINDOW.0 * scale) as i32, bottom: (FIRST_WINDOW.1 * scale) as i32 };
    // SAFETY: `rect` is live.
    unsafe { AdjustWindowRectExForDpi(&mut rect, WS_OVERLAPPEDWINDOW, 0, 0, dpi) };
    let (work_w, work_h) = (work.right - work.left, work.bottom - work.top);
    let w = (rect.right - rect.left).min(work_w);
    let h = (rect.bottom - rect.top).min(work_h);
    let (x, y) = (work.left + (work_w - w) / 2, work.top + (work_h - h) / 2);
    // SAFETY: our window, not shown yet.
    unsafe { SetWindowPos(window, null_mut(), x, y, w, h, SWP_NOZORDER | SWP_NOACTIVATE) };
}

/// Brings an open One Click 24 window to the front. False when there is none.
pub fn show_existing() -> bool {
    let class_name = wide(CLASS);
    // SAFETY: a zero-terminated class name and no title.
    let window = unsafe { FindWindowW(class_name.as_ptr(), std::ptr::null()) };
    if window.is_null() {
        return false;
    }
    // SAFETY: a window of our class in another process; both calls only fail.
    unsafe {
        if IsIconic(window) != 0 {
            ShowWindow(window, SW_RESTORE);
        }
        SetForegroundWindow(window);
    }
    true
}

/// Wakes the window from another thread. Does nothing while no window is open.
/// The window, as a number another thread can carry, for owning a picker. 0 before it opens.
pub fn window_number() -> isize {
    WINDOW.load(Ordering::SeqCst) as isize
}

pub fn wake_handle() -> Box<dyn Fn() + Send + Sync> {
    Box::new(|| {
        let window = WINDOW.load(Ordering::SeqCst);
        if !window.is_null() {
            // SAFETY: posting to a window that may already be gone only fails.
            unsafe { PostMessageW(window, WM_WAKE, 0, 0) };
        }
    })
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct WinRect {
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct WinPoint {
    x: i32,
    y: i32,
}

#[repr(C)]
struct MinMaxInfo {
    reserved: WinPoint,
    max_size: WinPoint,
    max_position: WinPoint,
    min_track: WinPoint,
    max_track: WinPoint,
}

#[repr(C)]
#[derive(Default)]
struct MonitorInfo {
    size: u32,
    monitor: WinRect,
    work: WinRect,
    flags: u32,
}

#[repr(C)]
struct TrackMouse {
    size: u32,
    flags: u32,
    window: *mut c_void,
    hover_time: u32,
}

#[repr(C)]
struct PaintStruct {
    dc: *mut c_void,
    erase: i32,
    paint: WinRect,
    restore: i32,
    inc_update: i32,
    reserved: [u8; 32],
}

impl Default for PaintStruct {
    fn default() -> PaintStruct {
        PaintStruct { dc: null_mut(), erase: 0, paint: WinRect::default(), restore: 0, inc_update: 0, reserved: [0; 32] }
    }
}

#[repr(C)]
struct Message {
    window: *mut c_void,
    message: u32,
    wparam: usize,
    lparam: isize,
    time: u32,
    point: WinPoint,
    private: u32,
}

impl Default for Message {
    fn default() -> Message {
        Message { window: null_mut(), message: 0, wparam: 0, lparam: 0, time: 0, point: WinPoint::default(), private: 0 }
    }
}

#[repr(C)]
struct WindowClass {
    style: u32,
    proc_: extern "system" fn(*mut c_void, u32, usize, isize) -> isize,
    class_extra: i32,
    window_extra: i32,
    instance: *mut c_void,
    icon: *mut c_void,
    cursor: *mut c_void,
    background: *mut c_void,
    menu_name: *const u16,
    class_name: *const u16,
}

#[link(name = "user32")]
unsafe extern "system" {
    fn RegisterClassW(class: *const WindowClass) -> u16;
    fn CreateWindowExW(ex_style: u32, class: *const u16, title: *const u16, style: u32, x: i32, y: i32, width: i32, height: i32, parent: *mut c_void, menu: *mut c_void, instance: *mut c_void, param: *mut c_void) -> *mut c_void;
    fn DestroyWindow(window: *mut c_void) -> i32;
    fn DefWindowProcW(window: *mut c_void, message: u32, wparam: usize, lparam: isize) -> isize;
    fn GetMessageW(message: *mut Message, window: *mut c_void, min: u32, max: u32) -> i32;
    fn TranslateMessage(message: *const Message) -> i32;
    fn DispatchMessageW(message: *const Message) -> isize;
    fn PostMessageW(window: *mut c_void, message: u32, wparam: usize, lparam: isize) -> i32;
    fn PostQuitMessage(code: i32);
    fn ShowWindow(window: *mut c_void, command: i32) -> i32;
    fn SetWindowPos(window: *mut c_void, after: *mut c_void, x: i32, y: i32, w: i32, h: i32, flags: u32) -> i32;
    fn GetClientRect(window: *mut c_void, rect: *mut WinRect) -> i32;
    fn InvalidateRect(window: *mut c_void, rect: *const WinRect, erase: i32) -> i32;
    fn BeginPaint(window: *mut c_void, paint: *mut PaintStruct) -> *mut c_void;
    fn EndPaint(window: *mut c_void, paint: *const PaintStruct) -> i32;
    fn SetTimer(window: *mut c_void, id: usize, ms: u32, callback: *mut c_void) -> usize;
    fn KillTimer(window: *mut c_void, id: usize) -> i32;
    fn SetCapture(window: *mut c_void) -> *mut c_void;
    fn ReleaseCapture() -> i32;
    fn TrackMouseEvent(track: *const TrackMouse) -> i32;
    fn LoadCursorW(instance: *mut c_void, name: *const u16) -> *mut c_void;
    fn LoadIconW(instance: *mut c_void, name: *const u16) -> *mut c_void;
    fn SetCursor(cursor: *mut c_void) -> *mut c_void;
    fn GetKeyState(key: i32) -> i16;
    fn FindWindowW(class: *const u16, title: *const u16) -> *mut c_void;
    fn SetForegroundWindow(window: *mut c_void) -> i32;
    fn IsIconic(window: *mut c_void) -> i32;
    fn GetDpiForWindow(window: *mut c_void) -> u32;
    fn SetProcessDpiAwarenessContext(context: isize) -> i32;
    fn AdjustWindowRectExForDpi(rect: *mut WinRect, style: u32, menu: i32, ex_style: u32, dpi: u32) -> i32;
    fn MonitorFromWindow(window: *mut c_void, flags: u32) -> *mut c_void;
    fn GetMonitorInfoW(monitor: *mut c_void, info: *mut MonitorInfo) -> i32;
    fn SetWindowLongPtrW(window: *mut c_void, index: i32, value: isize) -> isize;
    fn GetWindowLongPtrW(window: *mut c_void, index: i32) -> isize;
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetModuleHandleW(name: *const u16) -> *mut c_void;
}

#[link(name = "dwmapi")]
unsafe extern "system" {
    fn DwmSetWindowAttribute(window: *mut c_void, attribute: u32, value: *const c_void, size: u32) -> i32;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::draw::{Shape, TextStyle};
    use crate::ui::geom::Rect;
    use crate::ui::theme::TEXT;
    use std::cell::Cell;
    use std::rc::Rc;

    #[test]
    fn window_opens_draws_and_closes() {
        let _com = crate::win::com::init();
        let frames = Rc::new(Cell::new(0));
        let counted = frames.clone();
        let events = WindowEvents {
            on_frame: Box::new(move |_input, size, measure| {
                counted.set(counted.get() + 1);
                assert!(size.w > 0.0 && size.h > 0.0);
                assert!(measure.text("Worlds", &TextStyle::new(16.0, TEXT)).w > 0.0);
                Frame { shapes: vec![Shape::Text { rect: Rect::new(10.0, 10.0, 200.0, 30.0), text: "Worlds".into(), style: TextStyle::new(16.0, TEXT) }], ..Frame::default() }
            }),
            on_wake: Box::new(|| false),
            show: false,
            close_after: Some(std::time::Duration::from_millis(300)),
        };
        run_window("One Click 24 test", events).unwrap();
        assert!(frames.get() >= 1, "at least one frame was built");
    }
}
