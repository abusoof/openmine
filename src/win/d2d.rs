//! Draws a `Frame` with Direct2D into a window or, for tests and checks, into a bitmap.

use crate::call;
use crate::error::{Error, Result};
use crate::ui::draw::{Bevel, Frame, Measure, Shape};
use crate::ui::geom::Rect;
use crate::ui::theme::{Color, EDGE, PANEL, SHADOW_ALPHA, STONE_TILE, TILE_LIGHTEN};
use crate::win::com::{Com, Guid, check};
use crate::win::dwrite::{Fonts, FormatKey};
use crate::win::wic::{Wic, copy_pixels};
use std::collections::HashMap;
use std::ffi::c_void;
use std::path::PathBuf;

const IID_D2D_FACTORY: Guid = Guid::parse("06152247-6f50-465a-9245-118bfd3b6007");
const D2DERR_RECREATE_TARGET: u32 = 0x8899_000C;
const FORMAT_B8G8R8A8: u32 = 87;
const ALPHA_PREMULTIPLIED: u32 = 1;
const ALIASED: u32 = 1;
const TEXT_GRAYSCALE: u32 = 2;
const NEAREST: u32 = 0;
const WRAP: u32 = 1;
const DRAW_TEXT_CLIP: u32 = 2;
/// The stone pattern's pixels are this many DIP wide.
const TILE_PIXEL: f32 = 2.0;
/// Pictures kept; past this many the cache starts over.
const IMAGE_LIMIT: usize = 64;

#[repr(C)]
#[derive(Clone, Copy)]
struct ColorF {
    r: f32,
    g: f32,
    b: f32,
    a: f32,
}

impl ColorF {
    fn of(color: Color, alpha: f32) -> ColorF {
        let (r, g, b) = color.rgb();
        ColorF { r: r as f32 / 255.0, g: g as f32 / 255.0, b: b as f32 / 255.0, a: alpha }
    }
}

#[repr(C)]
#[derive(Clone, Copy)]
struct RectF {
    left: f32,
    top: f32,
    right: f32,
    bottom: f32,
}

impl RectF {
    fn of(r: Rect) -> RectF {
        RectF { left: r.x, top: r.y, right: r.x + r.w, bottom: r.y + r.h }
    }
}

#[repr(C)]
#[derive(Clone, Copy)]
struct PointF {
    x: f32,
    y: f32,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct SizeU {
    w: u32,
    h: u32,
}

#[repr(C)]
struct PixelFormat {
    format: u32,
    alpha: u32,
}

#[repr(C)]
struct TargetProperties {
    kind: u32,
    pixel: PixelFormat,
    dpi_x: f32,
    dpi_y: f32,
    usage: u32,
    min_level: u32,
}

#[repr(C)]
struct HwndProperties {
    hwnd: *mut c_void,
    size: SizeU,
    present: u32,
}

#[repr(C)]
struct BitmapProperties {
    pixel: PixelFormat,
    dpi_x: f32,
    dpi_y: f32,
}

#[repr(C)]
struct BitmapBrushProperties {
    extend_x: u32,
    extend_y: u32,
    interpolation: u32,
}

#[repr(C)]
#[derive(Default)]
struct WinRect {
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
}

fn owned(raw: *mut c_void, call: &'static str) -> Result<Com> {
    // SAFETY: every caller passes a pointer a successful COM call just returned to us.
    unsafe { Com::from_raw(raw) }.ok_or(Error::Os { call, code: 0 })
}

/// Moves each channel `amount` of the way to black.
fn darken(color: Color, amount: f32) -> Color {
    let (r, g, b) = color.rgb();
    let down = |c: u8| (c as f32 * (1.0 - amount)).round() as u32;
    Color(down(r) << 16 | down(g) << 8 | down(b))
}

enum Target {
    Window { hwnd: *mut c_void },
    Bitmap { wic: Com, w: u32, h: u32 },
}

/// What lives on the render target and must be made again with it.
struct Device {
    target: Com,
    brush: Com,
    tile: Com,
    images: HashMap<ImageKey, Option<Com>>,
}

/// Draws frames into a window or a bitmap.
pub struct Renderer {
    factory: Com,
    fonts: Fonts,
    kind: Target,
    dpi: f32,
    device: Option<Device>,
}

impl Renderer {
    fn new(kind: Target, dpi: f32) -> Result<Renderer> {
        let mut raw = std::ptr::null_mut();
        // SAFETY: plain call; single-threaded factory, no options.
        check(unsafe { D2D1CreateFactory(0, &IID_D2D_FACTORY, std::ptr::null(), &mut raw) }, "D2D1CreateFactory")?;
        let factory = owned(raw, "D2D1CreateFactory")?;
        let mut renderer = Renderer { factory, fonts: Fonts::new()?, kind, dpi, device: None };
        renderer.device = Some(renderer.make_device()?);
        Ok(renderer)
    }

    /// Draws into the client area of `hwnd`. `dpi` is the window's (96 at 100 %).
    pub fn for_window(hwnd: *mut c_void, dpi: f32) -> Result<Renderer> {
        Renderer::new(Target::Window { hwnd }, dpi)
    }

    /// Draws into a `w` x `h` bitmap at 96 DPI, for tests and checks.
    pub fn for_bitmap(w: u32, h: u32) -> Result<Renderer> {
        let wic = Wic::new()?.bitmap(w, h)?;
        Renderer::new(Target::Bitmap { wic, w, h }, 96.0)
    }

    pub fn fonts(&self) -> &Fonts {
        &self.fonts
    }

    pub fn measure(&self) -> &dyn Measure {
        &self.fonts
    }

    fn make_device(&self) -> Result<Device> {
        let pixel = PixelFormat { format: FORMAT_B8G8R8A8, alpha: ALPHA_PREMULTIPLIED };
        let props = TargetProperties { kind: 0, pixel, dpi_x: self.dpi, dpi_y: self.dpi, usage: 0, min_level: 0 };
        let mut raw = std::ptr::null_mut();
        match &self.kind {
            Target::Window { hwnd } => {
                let mut client = WinRect::default();
                // SAFETY: `hwnd` is the live window the caller gave us.
                unsafe { GetClientRect(*hwnd, &mut client) };
                let size = SizeU { w: (client.right - client.left).max(1) as u32, h: (client.bottom - client.top).max(1) as u32 };
                let window = HwndProperties { hwnd: *hwnd, size, present: 0 };
                // SAFETY: ID2D1Factory::CreateHwndRenderTarget, slot 14.
                check(unsafe { call!(self.factory, 14, fn(*const TargetProperties, *const HwndProperties, *mut *mut c_void) -> i32, &props, &window, &mut raw) }, "CreateHwndRenderTarget")?;
            }
            Target::Bitmap { wic, .. } => {
                // SAFETY: ID2D1Factory::CreateWicBitmapRenderTarget, slot 13.
                check(unsafe { call!(self.factory, 13, fn(*mut c_void, *const TargetProperties, *mut *mut c_void) -> i32, wic.as_raw(), &props, &mut raw) }, "CreateWicBitmapRenderTarget")?;
            }
        }
        let target = owned(raw, "CreateRenderTarget")?;
        // SAFETY: ID2D1RenderTarget::SetAntialiasMode (32) and SetTextAntialiasMode (34).
        unsafe {
            call!(target, 32, fn(u32) -> (), ALIASED);
            call!(target, 34, fn(u32) -> (), TEXT_GRAYSCALE);
        }
        let mut raw = std::ptr::null_mut();
        let black = ColorF::of(Color(0), 1.0);
        // SAFETY: ID2D1RenderTarget::CreateSolidColorBrush, slot 8.
        check(unsafe { call!(target, 8, fn(*const ColorF, *const c_void, *mut *mut c_void) -> i32, &black, std::ptr::null(), &mut raw) }, "CreateSolidColorBrush")?;
        let brush = owned(raw, "CreateSolidColorBrush")?;
        let tile = stone_brush(&target)?;
        Ok(Device { target, brush, tile, images: HashMap::new() })
    }

    /// The window changed size or DPI.
    pub fn resize(&mut self, px_w: u32, px_h: u32, dpi: f32) -> Result<()> {
        self.dpi = dpi;
        let Some(device) = &self.device else { return Ok(()) };
        if let Target::Window { .. } = self.kind {
            let size = SizeU { w: px_w.max(1), h: px_h.max(1) };
            // SAFETY: ID2D1HwndRenderTarget::Resize (58) and ID2D1RenderTarget::SetDpi (51).
            unsafe {
                check(call!(device.target, 58, fn(*const SizeU) -> i32, &size), "Resize")?;
                call!(device.target, 51, fn(f32, f32) -> (), dpi, dpi);
            }
        }
        Ok(())
    }

    /// Draws `frame` over `clear`. A lost device is made again once.
    pub fn draw(&mut self, frame: &Frame, clear: Color) -> Result<()> {
        if self.device.is_none() {
            self.device = Some(self.make_device()?);
        }
        match self.draw_once(frame, clear) {
            Err(Error::Os { code: D2DERR_RECREATE_TARGET, .. }) => {
                self.device = None;
                self.device = Some(self.make_device()?);
                self.draw_once(frame, clear)
            }
            other => other,
        }
    }

    fn draw_once(&mut self, frame: &Frame, clear: Color) -> Result<()> {
        let device = self.device.as_mut().expect("made in draw");
        let t = device.target.clone();
        let painter = Painter { target: &t, brush: &device.brush, tile: &device.tile, fonts: &self.fonts };
        // SAFETY: ID2D1RenderTarget::BeginDraw (48) and Clear (47).
        unsafe {
            call!(t, 48, fn() -> (),);
            call!(t, 47, fn(*const ColorF) -> (), &ColorF::of(clear, 1.0));
        }
        let mut clips = 0;
        for shape in &frame.shapes {
            match shape {
                Shape::Clip { rect } => {
                    // SAFETY: ID2D1RenderTarget::PushAxisAlignedClip, slot 45.
                    unsafe { call!(t, 45, fn(*const RectF, u32) -> (), &RectF::of(*rect), ALIASED) };
                    clips += 1;
                }
                Shape::Unclip if clips > 0 => {
                    // SAFETY: ID2D1RenderTarget::PopAxisAlignedClip, slot 46; a clip is pushed.
                    unsafe { call!(t, 46, fn() -> (),) };
                    clips -= 1;
                }
                Shape::Unclip => {}
                Shape::Image { rect, path } => {
                    if let Some(bitmap) = image(&t, &mut device.images, path) {
                        // SAFETY: ID2D1RenderTarget::DrawBitmap, slot 26.
                        unsafe { call!(t, 26, fn(*mut c_void, *const RectF, f32, u32, *const RectF) -> (), bitmap.as_raw(), &RectF::of(*rect), 1.0, NEAREST, std::ptr::null()) };
                    }
                }
                other => painter.paint(other),
            }
        }
        for _ in 0..clips {
            // SAFETY: ID2D1RenderTarget::PopAxisAlignedClip; one per clip still pushed.
            unsafe { call!(t, 46, fn() -> (),) };
        }
        // SAFETY: ID2D1RenderTarget::EndDraw, slot 49; the tags are not wanted.
        let hr = unsafe { call!(t, 49, fn(*mut u64, *mut u64) -> i32, std::ptr::null_mut(), std::ptr::null_mut()) };
        check(hr, "EndDraw")
    }

    /// The pixels of a bitmap target, as 0xAARRGGBB, row by row.
    pub fn pixels(&self) -> Result<Vec<u32>> {
        match &self.kind {
            Target::Bitmap { wic, w, h } => copy_pixels(wic, *w, *h),
            Target::Window { .. } => Err(Error::Invalid("A window has no pixels to read.".into())),
        }
    }
}

/// The stone pattern as a repeating brush.
fn stone_brush(target: &Com) -> Result<Com> {
    let light = PANEL.lighten(TILE_LIGHTEN);
    let pixels: Vec<u32> = STONE_TILE.iter().flatten().map(|v| 0xFF00_0000 | if *v == 1 { light.0 } else { PANEL.0 }).collect();
    let props = BitmapProperties { pixel: PixelFormat { format: FORMAT_B8G8R8A8, alpha: ALPHA_PREMULTIPLIED }, dpi_x: 96.0 / TILE_PIXEL, dpi_y: 96.0 / TILE_PIXEL };
    let mut raw = std::ptr::null_mut();
    // SAFETY: ID2D1RenderTarget::CreateBitmap, slot 4: 8 x 8 pixels, 32 bytes a row.
    check(unsafe { call!(target, 4, fn(SizeU, *const u32, u32, *const BitmapProperties, *mut *mut c_void) -> i32, SizeU { w: 8, h: 8 }, pixels.as_ptr(), 32, &props, &mut raw) }, "CreateBitmap")?;
    let bitmap = owned(raw, "CreateBitmap")?;
    let brush_props = BitmapBrushProperties { extend_x: WRAP, extend_y: WRAP, interpolation: NEAREST };
    let mut raw = std::ptr::null_mut();
    // SAFETY: ID2D1RenderTarget::CreateBitmapBrush, slot 7.
    check(unsafe { call!(target, 7, fn(*mut c_void, *const BitmapBrushProperties, *const c_void, *mut *mut c_void) -> i32, bitmap.as_raw(), &brush_props, std::ptr::null(), &mut raw) }, "CreateBitmapBrush")?;
    owned(raw, "CreateBitmapBrush")
}

/// A picture's cache key: its path and when it last changed, so a new picture written over
/// the old file (Change picture, Restore) is read again.
type ImageKey = (PathBuf, Option<std::time::SystemTime>);

fn image_key(path: &std::path::Path) -> ImageKey {
    (path.to_path_buf(), std::fs::metadata(path).and_then(|m| m.modified()).ok())
}

/// A picture file as a Direct2D bitmap, read once per version of the file. `None` when it
/// cannot be read.
fn image<'a>(target: &Com, images: &'a mut HashMap<ImageKey, Option<Com>>, path: &std::path::Path) -> Option<&'a Com> {
    let key = image_key(path);
    if !images.contains_key(&key) {
        if images.len() >= IMAGE_LIMIT {
            images.clear();
        }
        let loaded = Wic::new().and_then(|wic| wic.load(path)).and_then(|source| {
            let mut raw = std::ptr::null_mut();
            // SAFETY: ID2D1RenderTarget::CreateBitmapFromWicBitmap, slot 5.
            check(unsafe { call!(target, 5, fn(*mut c_void, *const c_void, *mut *mut c_void) -> i32, source.as_raw(), std::ptr::null(), &mut raw) }, "CreateBitmapFromWicBitmap")?;
            owned(raw, "CreateBitmapFromWicBitmap")
        });
        images.insert(key.clone(), loaded.ok());
    }
    images.get(&key).and_then(Option::as_ref)
}

/// Draws the plain shapes.
struct Painter<'a> {
    target: &'a Com,
    brush: &'a Com,
    tile: &'a Com,
    fonts: &'a Fonts,
}

impl Painter<'_> {
    fn fill(&self, rect: Rect, color: Color, alpha: f32) {
        if rect.w <= 0.0 || rect.h <= 0.0 {
            return;
        }
        // SAFETY: ID2D1SolidColorBrush::SetColor (8); ID2D1RenderTarget::FillRectangle (17).
        unsafe {
            call!(self.brush, 8, fn(*const ColorF) -> (), &ColorF::of(color, alpha));
            call!(self.target, 17, fn(*const RectF, *mut c_void) -> (), &RectF::of(rect), self.brush.as_raw());
        }
    }

    fn paint(&self, shape: &Shape) {
        match shape {
            Shape::Fill { rect, color, alpha } => self.fill(*rect, *color, *alpha),
            Shape::Panel { rect } => {
                self.fill(*rect, EDGE, 1.0);
                let inner = rect.inset(3.0);
                // SAFETY: ID2D1RenderTarget::FillRectangle (17) with the stone brush.
                unsafe { call!(self.target, 17, fn(*const RectF, *mut c_void) -> (), &RectF::of(inner), self.tile.as_raw()) };
                self.bevel(inner, PANEL, false, 1.0, 2.0);
            }
            Shape::Button { rect, face, bevel, alpha } => {
                self.fill(*rect, EDGE, *alpha);
                let inner = rect.inset(2.0);
                self.fill(inner, *face, *alpha);
                self.bevel(inner, *face, *bevel == Bevel::Pressed, *alpha, 2.0);
            }
            Shape::Outline { rect, color, width } => {
                let w = *width;
                self.fill(Rect::new(rect.x, rect.y, rect.w, w), *color, 1.0);
                self.fill(Rect::new(rect.x, rect.bottom() - w, rect.w, w), *color, 1.0);
                self.fill(Rect::new(rect.x, rect.y + w, w, rect.h - 2.0 * w), *color, 1.0);
                self.fill(Rect::new(rect.right() - w, rect.y + w, w, rect.h - 2.0 * w), *color, 1.0);
            }
            Shape::Text { rect, text, style } | Shape::Paragraph { rect, text, style } => {
                let wrap = matches!(shape, Shape::Paragraph { .. });
                let Ok(layout) = self.fonts.layout(text, FormatKey::of(style, wrap), rect.w, rect.h) else { return };
                if style.shadow {
                    self.text(&layout, rect.x + 2.0, rect.y + 2.0, EDGE, SHADOW_ALPHA * style.alpha);
                }
                self.text(&layout, rect.x, rect.y, style.color, style.alpha);
            }
            Shape::Pixels { rect, art, alpha } => {
                let (w, h) = (art.width().max(1) as f32, art.height().max(1) as f32);
                let (cw, ch) = (rect.w / w, rect.h / h);
                for (y, row) in art.rows.iter().enumerate() {
                    for (x, c) in row.chars().enumerate() {
                        if let Some((_, color)) = art.colors.iter().find(|(k, _)| *k == c) {
                            let cell = Rect::new(rect.x + x as f32 * cw, rect.y + y as f32 * ch, cw, ch);
                            self.fill(cell, *color, *alpha);
                        }
                    }
                }
            }
            Shape::Image { .. } | Shape::Clip { .. } | Shape::Unclip => {}
        }
    }

    /// Light lines on the top and left, dark on the bottom and right (swapped when `pressed`).
    fn bevel(&self, inner: Rect, face: Color, pressed: bool, alpha: f32, line: f32) {
        let (light, dark) = (face.lighten(0.18), darken(face, 0.35));
        let (top_left, bottom_right) = if pressed { (dark, light) } else { (light, dark) };
        self.fill(Rect::new(inner.x, inner.y, inner.w, line), top_left, alpha);
        self.fill(Rect::new(inner.x, inner.y + line, line, inner.h - line), top_left, alpha);
        self.fill(Rect::new(inner.x + line, inner.bottom() - line, inner.w - line, line), bottom_right, alpha);
        self.fill(Rect::new(inner.right() - line, inner.y + line, line, inner.h - 2.0 * line), bottom_right, alpha);
    }

    fn text(&self, layout: &Com, x: f32, y: f32, color: Color, alpha: f32) {
        // SAFETY: SetColor (8); ID2D1RenderTarget::DrawTextLayout (28), origin by value.
        unsafe {
            call!(self.brush, 8, fn(*const ColorF) -> (), &ColorF::of(color, alpha));
            call!(self.target, 28, fn(PointF, *mut c_void, *mut c_void, u32) -> (), PointF { x, y }, layout.as_raw(), self.brush.as_raw(), DRAW_TEXT_CLIP);
        }
    }
}

#[link(name = "d2d1")]
unsafe extern "system" {
    fn D2D1CreateFactory(kind: u32, iid: *const Guid, options: *const c_void, factory: *mut *mut c_void) -> i32;
}

#[link(name = "user32")]
unsafe extern "system" {
    fn GetClientRect(hwnd: *mut c_void, rect: *mut WinRect) -> i32;
}

#[cfg(test)]
mod tests {

    #[test]
    fn a_rewritten_picture_gets_a_new_cache_key() {
        let dir = crate::auth::fake::TempDir::new();
        std::fs::create_dir_all(&dir.0).unwrap();
        let path = dir.0.join("world_icon.jpeg");
        std::fs::write(&path, "one").unwrap();
        let first = image_key(&path);
        std::thread::sleep(std::time::Duration::from_millis(30));
        std::fs::write(&path, "two").unwrap();
        assert_ne!(image_key(&path), first, "a changed file must be read again");
        assert_eq!(image_key(&path), image_key(&path));
    }
    use super::*;
    use crate::ui::draw::{Align, Bevel, Frame, Shape, TextStyle};
    use crate::ui::geom::Rect;
    use crate::ui::theme::{BG, GOLD, STONE, TEXT};

    fn draw(shapes: Vec<Shape>) -> (Renderer, Vec<u32>) {
        let mut r = Renderer::for_bitmap(200, 100).unwrap();
        r.draw(&Frame { shapes, ..Frame::default() }, BG).unwrap();
        let px = r.pixels().unwrap();
        (r, px)
    }

    fn at(px: &[u32], x: usize, y: usize) -> u32 {
        px[y * 200 + x]
    }

    const BG_PIXEL: u32 = 0xFF1B1A18;

    /// Pixels that are not the background, as (x, y).
    fn inked(px: &[u32]) -> Vec<(usize, usize)> {
        px.iter().enumerate().filter(|(_, p)| **p != BG_PIXEL).map(|(i, _)| (i % 200, i / 200)).collect()
    }

    #[test]
    fn fills_and_bevels_land_on_their_pixels() {
        let _com = crate::win::com::init();
        let (_, px) = draw(vec![
            Shape::Fill { rect: Rect::new(10.0, 10.0, 20.0, 20.0), color: GOLD, alpha: 1.0 },
            Shape::Button { rect: Rect::new(100.0, 10.0, 60.0, 40.0), face: STONE, bevel: Bevel::Raised, alpha: 1.0 },
        ]);
        assert_eq!(at(&px, 15, 15), 0xFFE0A43A);
        assert_eq!(at(&px, 5, 5), BG_PIXEL);
        assert_eq!(at(&px, 130, 30), 0xFF4D4840, "the face");
        assert_eq!(at(&px, 100, 30), 0xFF0C0B0A, "the dark edge");
        assert_ne!(at(&px, 103, 30), at(&px, 156, 30), "light on the left, dark on the right");
    }

    #[test]
    fn pixel_font_draws_text() {
        let _com = crate::win::com::init();
        let r = Renderer::for_bitmap(200, 100).unwrap();
        assert!(r.fonts().has_family("Pixelify Sans"), "the embedded font is loaded");
        let rect = Rect::new(10.0, 10.0, 180.0, 40.0);
        let (_, px) = draw(vec![Shape::Text { rect, text: "Worlds".into(), style: TextStyle::new(24.0, TEXT) }]);
        let ink = inked(&px);
        assert!(ink.len() > 30, "{}", ink.len());
        assert!(ink.iter().all(|(x, y)| *x >= 8 && *x <= 192 && *y >= 8 && *y <= 52), "text stays in its rect");
    }

    #[test]
    fn arabic_falls_back_to_a_system_font() {
        let _com = crate::win::com::init();
        let (_, px) = draw(vec![Shape::Text { rect: Rect::new(10.0, 10.0, 180.0, 40.0), text: "عالم الأصدقاء".into(), style: TextStyle::new(20.0, TEXT) }]);
        assert!(inked(&px).len() > 30);
    }

    #[test]
    fn long_text_is_cut_to_its_rect() {
        let _com = crate::win::com::init();
        let text = "Mountainvalley ".repeat(14);
        let (_, px) = draw(vec![Shape::Text { rect: Rect::new(0.0, 0.0, 60.0, 30.0), text, style: TextStyle::new(16.0, TEXT).aligned(Align::Start) }]);
        let ink = inked(&px);
        assert!(!ink.is_empty());
        assert!(ink.iter().all(|(x, _)| *x <= 61), "{:?}", ink.iter().max());
    }

    #[test]
    fn measure_grows_with_text() {
        let _com = crate::win::com::init();
        let r = Renderer::for_bitmap(10, 10).unwrap();
        let m = r.measure();
        let small = TextStyle::new(16.0, TEXT);
        let big = TextStyle::new(32.0, TEXT);
        assert!(m.text("WW", &small).w > m.text("W", &small).w);
        assert!(m.text("W", &big).h > m.text("W", &small).h);
        let long = "word ".repeat(40);
        assert!(m.wrapped_height(&long, &small, 100.0) > 3.0 * m.text("word", &small).h);
    }

    #[test]
    fn mono_text_is_fixed_width() {
        let _com = crate::win::com::init();
        let r = Renderer::for_bitmap(10, 10).unwrap();
        let m = r.measure();
        let mono = TextStyle::new(14.0, TEXT).mono();
        let (thin, wide) = (m.text("iiii", &mono).w, m.text("WWWW", &mono).w);
        assert!(thin > 0.0 && (thin - wide).abs() < 0.5, "{thin} {wide}");
        let pixel = TextStyle::new(14.0, TEXT);
        assert!(m.text("iiii", &pixel).w < m.text("WWWW", &pixel).w, "the pixel font is not fixed width");
    }

    #[test]
    fn caret_moves_right_for_latin_and_left_for_arabic() {
        let _com = crate::win::com::init();
        let r = Renderer::for_bitmap(10, 10).unwrap();
        let m = r.measure();
        let style = TextStyle::new(16.0, TEXT);
        assert_eq!(m.caret_x("abc", &style, 0), 0.0);
        assert!(m.caret_x("abc", &style, 3) > m.caret_x("abc", &style, 1));
        assert!((m.caret_x("abc", &style, 3) - m.text("abc", &style).w).abs() < 1.0);
        let arabic = "عالم";
        assert!(m.caret_x(arabic, &style, 3) < m.caret_x(arabic, &style, 1), "right to left");
        let mixed = "😀a";
        assert!(m.caret_x(mixed, &style, 2) > m.caret_x(mixed, &style, 1), "indexes count characters, not UTF-16 units");
    }

    #[test]
    fn hit_index_finds_the_nearest_gap() {
        let _com = crate::win::com::init();
        let r = Renderer::for_bitmap(10, 10).unwrap();
        let m = r.measure();
        let style = TextStyle::new(16.0, TEXT);
        let text = "abcdef";
        for i in 0..=6 {
            assert_eq!(m.hit_index(text, &style, m.caret_x(text, &style, i) + 0.5), i, "gap {i}");
        }
        assert_eq!(m.hit_index(text, &style, -50.0), 0);
        assert_eq!(m.hit_index(text, &style, 5000.0), 6);
        assert_eq!(m.hit_index("", &style, 10.0), 0);
        assert_eq!(m.hit_index("😀😀", &style, 5000.0), 2);
    }

    #[test]
    fn a_missing_picture_is_skipped() {
        let _com = crate::win::com::init();
        let (_, px) = draw(vec![Shape::Image { rect: Rect::new(0.0, 0.0, 50.0, 50.0), path: "C:\\nowhere\\world_icon.jpeg".into() }]);
        assert!(inked(&px).is_empty());
    }

    #[test]
    fn a_jpeg_picture_is_drawn() {
        let _com = crate::win::com::init();
        let dir = crate::auth::fake::TempDir::new();
        std::fs::create_dir_all(&dir.0).unwrap();
        let path = dir.0.join("world_icon.jpeg");
        let red = vec![0xFFE53935_u32; 16 * 16];
        crate::win::wic::save(&path, 16, 16, &red, crate::win::wic::Format::Jpeg).unwrap();
        let (_, px) = draw(vec![Shape::Image { rect: Rect::new(0.0, 0.0, 32.0, 32.0), path }]);
        let p = at(&px, 8, 8);
        let (r, g) = ((p >> 16) & 0xFF, (p >> 8) & 0xFF);
        assert!(r > 180 && g < 90, "{p:08X}");
    }
}
