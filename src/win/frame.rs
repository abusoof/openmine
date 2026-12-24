//! Where the app's own window opens on the screen.

use std::ffi::c_void;

const SPI_GETWORKAREA: u32 = 0x30;
const WS_OVERLAPPEDWINDOW: u32 = 0x00CF_0000;
const USUAL_DOTS: u32 = 96;

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Rect {
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
}

/// The place of a window, in pixels of the screen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Place {
    /// The corner of its frame.
    pub x: i32,
    pub y: i32,
    /// The room inside the frame.
    pub width: u32,
    pub height: u32,
}

/// The dots per inch of the main screen: 96, or more when everything on it is shown larger.
pub fn dots() -> u32 {
    // SAFETY: plain call.
    unsafe { GetDpiForSystem() }.max(USUAL_DOTS)
}

/// The middle of the main screen for a window with this much room inside (in pixels at 96 dots per
/// inch), smaller when the screen has less. `None` when Windows does not tell.
pub fn centered(width: u32, height: u32) -> Option<Place> {
    let dots = dots();
    let (mut area, mut edges) = (Rect::default(), Rect::default());
    // SAFETY: plain calls; each writes one RECT.
    let told = unsafe {
        SystemParametersInfoW(SPI_GETWORKAREA, 0, (&raw mut area).cast(), 0) != 0
            && AdjustWindowRectExForDpi(&mut edges, WS_OVERLAPPEDWINDOW, 0, 0, dots) != 0
    };
    if !told {
        return None;
    }
    let (across, down) = (edges.right - edges.left, edges.bottom - edges.top);
    let grown = |length: u32| (length * dots / USUAL_DOTS) as i32;
    let width = grown(width).min(area.right - area.left - across).max(1);
    let height = grown(height).min(area.bottom - area.top - down).max(1);
    Some(Place {
        x: area.left + (area.right - area.left - width - across) / 2,
        y: area.top + (area.bottom - area.top - height - down) / 2,
        width: width as u32,
        height: height as u32,
    })
}

#[link(name = "user32")]
unsafe extern "system" {
    fn SystemParametersInfoW(action: u32, parameter: u32, data: *mut c_void, flags: u32) -> i32;
    fn GetDpiForSystem() -> u32;
    fn AdjustWindowRectExForDpi(rect: *mut Rect, style: u32, menu: i32, extended: u32, dpi: u32) -> i32;
}
