//! DirectWrite: the embedded pixel font, text formats, text layouts, and measuring.

use crate::call;
use crate::error::{Error, Result};
use crate::ui::draw::{Align, Measure, TextStyle, Weight};
use crate::ui::geom::Size;
use crate::ui::theme::{FONT, FONT_FAMILY};
use crate::win::com::{Com, Guid, check};
use crate::win::wide;
use std::cell::RefCell;
use std::collections::HashMap;
use std::ffi::c_void;

const IID_DWRITE_FACTORY5: Guid = Guid::parse("958db99a-be2a-4f09-af7d-65189803d1d3");
const SHARED: u32 = 0;
const STYLE_NORMAL: u32 = 0;
const STRETCH_NORMAL: u32 = 5;
const TRIM_CHARACTER: u32 = 1;
/// Cached text layouts and sizes; past this many the cache starts over.
const CACHE_LIMIT: usize = 2000;

#[repr(C)]
struct Trimming {
    granularity: u32,
    delimiter: u32,
    delimiter_count: u32,
}

#[repr(C)]
#[derive(Default)]
struct TextMetrics {
    left: f32,
    top: f32,
    width: f32,
    width_with_trailing: f32,
    height: f32,
    layout_width: f32,
    layout_height: f32,
    max_bidi_depth: u32,
    line_count: u32,
}

/// What a text format depends on.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct FormatKey {
    size: u32,
    weight: Weight,
    align: Align,
    /// Wrapped paragraph; otherwise one line cut with an ellipsis and centred in its height.
    wrap: bool,
    mono: bool,
}

impl FormatKey {
    pub fn of(style: &TextStyle, wrap: bool) -> FormatKey {
        FormatKey { size: style.size.to_bits(), weight: style.weight, align: style.align, wrap, mono: style.mono }
    }
}

/// Fixed-width fonts for log lines, best first. Consolas comes with every Windows.
const MONO_FAMILIES: [&str; 2] = ["Cascadia Mono", "Consolas"];

#[repr(C)]
#[derive(Default)]
struct HitTestMetrics {
    position: u32,
    length: u32,
    left: f32,
    top: f32,
    width: f32,
    height: f32,
    bidi_level: u32,
    is_text: i32,
    is_trimmed: i32,
}

/// The UTF-16 offset of character `index` of `text`.
fn utf16_at(text: &str, index: usize) -> u32 {
    text.chars().take(index).map(char::len_utf16).sum::<usize>() as u32
}

/// The character index at UTF-16 offset `units` of `text`.
fn char_at(text: &str, units: u32) -> usize {
    let mut seen = 0u32;
    for (i, c) in text.chars().enumerate() {
        if seen >= units {
            return i;
        }
        seen += c.len_utf16() as u32;
    }
    text.chars().count()
}

fn owned(raw: *mut c_void, call: &'static str) -> Result<Com> {
    // SAFETY: every caller passes a pointer a successful COM call just returned to us.
    unsafe { Com::from_raw(raw) }.ok_or(Error::Os { call, code: 0 })
}

/// The DirectWrite factory with the embedded pixel font.
pub struct Fonts {
    factory: Com,
    loader: Com,
    collection: Com,
    /// The first of `MONO_FAMILIES` this PC has, in the system collection.
    mono_family: &'static str,
    /// Each format with its ellipsis sign, which must live as long as the format.
    formats: RefCell<HashMap<FormatKey, (Com, Option<Com>)>>,
    layouts: RefCell<HashMap<(String, FormatKey, u32, u32), Com>>,
    sizes: RefCell<HashMap<(String, FormatKey), Size>>,
}

impl Fonts {
    pub fn new() -> Result<Fonts> {
        let mut raw = std::ptr::null_mut();
        // SAFETY: plain call with a valid IID and out pointer.
        check(unsafe { DWriteCreateFactory(SHARED, &IID_DWRITE_FACTORY5, &mut raw) }, "DWriteCreateFactory")?;
        let factory = owned(raw, "DWriteCreateFactory")?;
        let mut raw = std::ptr::null_mut();
        // SAFETY: IDWriteFactory5::CreateInMemoryFontFileLoader, slot 44.
        check(unsafe { call!(factory, 44, fn(*mut *mut c_void) -> i32, &mut raw) }, "CreateInMemoryFontFileLoader")?;
        let loader = owned(raw, "CreateInMemoryFontFileLoader")?;
        // SAFETY: IDWriteFactory::RegisterFontFileLoader, slot 13. Unregistered in Drop.
        check(unsafe { call!(factory, 13, fn(*mut c_void) -> i32, loader.as_raw()) }, "RegisterFontFileLoader")?;
        let collection = Fonts::collection(&factory, &loader);
        let collection = match collection {
            Ok(c) => c,
            Err(e) => {
                // SAFETY: IDWriteFactory::UnregisterFontFileLoader, slot 14.
                unsafe { call!(factory, 14, fn(*mut c_void) -> i32, loader.as_raw()) };
                return Err(e);
            }
        };
        let mono_family = Fonts::mono_family(&factory);
        Ok(Fonts { factory, loader, collection, mono_family, formats: RefCell::default(), layouts: RefCell::default(), sizes: RefCell::default() })
    }

    fn mono_family(factory: &Com) -> &'static str {
        let mut raw = std::ptr::null_mut();
        // SAFETY: IDWriteFactory::GetSystemFontCollection, slot 3.
        let hr = unsafe { call!(factory, 3, fn(*mut *mut c_void, i32) -> i32, &mut raw, 0) };
        let Ok(system) = check(hr, "GetSystemFontCollection").and_then(|()| owned(raw, "GetSystemFontCollection")) else { return MONO_FAMILIES[1] };
        let found = MONO_FAMILIES.into_iter().find(|family| {
            let name = wide(family);
            let (mut index, mut exists) = (0u32, 0i32);
            // SAFETY: IDWriteFontCollection::FindFamilyName, slot 5.
            let hr = unsafe { call!(system, 5, fn(*const u16, *mut u32, *mut i32) -> i32, name.as_ptr(), &mut index, &mut exists) };
            hr >= 0 && exists != 0
        });
        found.unwrap_or(MONO_FAMILIES[1])
    }

    /// A font collection that holds only the embedded font.
    fn collection(factory: &Com, loader: &Com) -> Result<Com> {
        let mut raw = std::ptr::null_mut();
        // SAFETY: IDWriteInMemoryFontFileLoader::CreateInMemoryFontFileReference, slot 4. With no
        // owner the loader keeps its own copy of the bytes.
        let hr = unsafe { call!(loader, 4, fn(*mut c_void, *const u8, u32, *mut c_void, *mut *mut c_void) -> i32, factory.as_raw(), FONT.as_ptr(), FONT.len() as u32, std::ptr::null_mut(), &mut raw) };
        check(hr, "CreateInMemoryFontFileReference")?;
        let file = owned(raw, "CreateInMemoryFontFileReference")?;
        let mut raw = std::ptr::null_mut();
        // SAFETY: IDWriteFactory5::CreateFontSetBuilder, slot 43, gives an IDWriteFontSetBuilder1.
        check(unsafe { call!(factory, 43, fn(*mut *mut c_void) -> i32, &mut raw) }, "CreateFontSetBuilder")?;
        let builder = owned(raw, "CreateFontSetBuilder")?;
        // SAFETY: IDWriteFontSetBuilder1::AddFontFile, slot 7.
        check(unsafe { call!(builder, 7, fn(*mut c_void) -> i32, file.as_raw()) }, "AddFontFile")?;
        let mut raw = std::ptr::null_mut();
        // SAFETY: IDWriteFontSetBuilder::CreateFontSet, slot 6.
        check(unsafe { call!(builder, 6, fn(*mut *mut c_void) -> i32, &mut raw) }, "CreateFontSet")?;
        let set = owned(raw, "CreateFontSet")?;
        let mut raw = std::ptr::null_mut();
        // SAFETY: IDWriteFactory3::CreateFontCollectionFromFontSet, slot 37.
        check(unsafe { call!(factory, 37, fn(*mut c_void, *mut *mut c_void) -> i32, set.as_raw(), &mut raw) }, "CreateFontCollectionFromFontSet")?;
        owned(raw, "CreateFontCollectionFromFontSet")
    }

    /// True when the embedded collection has this family.
    pub fn has_family(&self, name: &str) -> bool {
        let name = wide(name);
        let (mut index, mut exists) = (0u32, 0i32);
        // SAFETY: IDWriteFontCollection::FindFamilyName, slot 5.
        let hr = unsafe { call!(self.collection, 5, fn(*const u16, *mut u32, *mut i32) -> i32, name.as_ptr(), &mut index, &mut exists) };
        hr >= 0 && exists != 0
    }

    fn format(&self, key: FormatKey) -> Result<Com> {
        if let Some((format, _)) = self.formats.borrow().get(&key) {
            return Ok(format.clone());
        }
        let family = wide(if key.mono { self.mono_family } else { FONT_FAMILY });
        // The system collection for the fixed-width font, the embedded one for the pixel font.
        let collection = if key.mono { std::ptr::null_mut() } else { self.collection.as_raw() };
        let locale = wide("en-us");
        let weight = match key.weight {
            Weight::Regular => 400,
            Weight::SemiBold => 600,
        };
        let mut raw = std::ptr::null_mut();
        // SAFETY: IDWriteFactory::CreateTextFormat, slot 15.
        let hr = unsafe {
            call!(self.factory, 15, fn(*const u16, *mut c_void, u32, u32, u32, f32, *const u16, *mut *mut c_void) -> i32,
                family.as_ptr(), collection, weight, STYLE_NORMAL, STRETCH_NORMAL, f32::from_bits(key.size), locale.as_ptr(), &mut raw)
        };
        check(hr, "CreateTextFormat")?;
        let format = owned(raw, "CreateTextFormat")?;
        let align = match key.align {
            Align::Start => 0,
            Align::End => 1,
            Align::Center => 2,
        };
        // SAFETY: IDWriteTextFormat::SetTextAlignment (3), SetParagraphAlignment (4), SetWordWrapping (5).
        unsafe {
            check(call!(format, 3, fn(u32) -> i32, align), "SetTextAlignment")?;
            check(call!(format, 4, fn(u32) -> i32, if key.wrap { 0 } else { 2 }), "SetParagraphAlignment")?;
            check(call!(format, 5, fn(u32) -> i32, if key.wrap { 0 } else { 1 }), "SetWordWrapping")?;
        }
        let mut sign = None;
        if !key.wrap {
            let mut raw = std::ptr::null_mut();
            // SAFETY: IDWriteFactory::CreateEllipsisTrimmingSign (20), IDWriteTextFormat::SetTrimming (9).
            unsafe {
                check(call!(self.factory, 20, fn(*mut c_void, *mut *mut c_void) -> i32, format.as_raw(), &mut raw), "CreateEllipsisTrimmingSign")?;
                let made = owned(raw, "CreateEllipsisTrimmingSign")?;
                let trimming = Trimming { granularity: TRIM_CHARACTER, delimiter: 0, delimiter_count: 0 };
                check(call!(format, 9, fn(*const Trimming, *mut c_void) -> i32, &trimming, made.as_raw()), "SetTrimming")?;
                sign = Some(made);
            }
        }
        self.formats.borrow_mut().insert(key, (format.clone(), sign));
        Ok(format)
    }

    /// A text layout for `text` in a box of `w` x `h`, cached.
    pub fn layout(&self, text: &str, key: FormatKey, w: f32, h: f32) -> Result<Com> {
        let cache_key = (text.to_string(), key, w.to_bits(), h.to_bits());
        if let Some(layout) = self.layouts.borrow().get(&cache_key) {
            return Ok(layout.clone());
        }
        let format = self.format(key)?;
        let units: Vec<u16> = text.encode_utf16().collect();
        let mut raw = std::ptr::null_mut();
        // SAFETY: IDWriteFactory::CreateTextLayout, slot 18; `units` lives through the call.
        let hr = unsafe { call!(self.factory, 18, fn(*const u16, u32, *mut c_void, f32, f32, *mut *mut c_void) -> i32, units.as_ptr(), units.len() as u32, format.as_raw(), w.max(0.0), h.max(0.0), &mut raw) };
        check(hr, "CreateTextLayout")?;
        let layout = owned(raw, "CreateTextLayout")?;
        let mut layouts = self.layouts.borrow_mut();
        if layouts.len() >= CACHE_LIMIT {
            layouts.clear();
        }
        layouts.insert(cache_key, layout.clone());
        Ok(layout)
    }

    fn metrics(&self, text: &str, key: FormatKey, w: f32) -> TextMetrics {
        let mut metrics = TextMetrics::default();
        if let Ok(layout) = self.layout(text, key, w, 100_000.0) {
            // SAFETY: IDWriteTextLayout::GetMetrics, slot 60.
            unsafe { call!(layout, 60, fn(*mut TextMetrics) -> i32, &mut metrics) };
        }
        metrics
    }
}

impl Fonts {
    /// The layout of one line of `text` with `style`, starting at the left.
    fn line(&self, text: &str, style: &TextStyle) -> Option<Com> {
        let key = FormatKey::of(&TextStyle { align: Align::Start, ..*style }, false);
        self.layout(text, key, 100_000.0, 100_000.0).ok()
    }
}

impl Measure for Fonts {
    fn caret_x(&self, text: &str, style: &TextStyle, index: usize) -> f32 {
        let Some(layout) = self.line(text, style) else { return 0.0 };
        let (mut x, mut y, mut metrics) = (0f32, 0f32, HitTestMetrics::default());
        // SAFETY: IDWriteTextLayout::HitTestTextPosition, slot 65.
        let hr = unsafe { call!(layout, 65, fn(u32, i32, *mut f32, *mut f32, *mut HitTestMetrics) -> i32, utf16_at(text, index), 0, &mut x, &mut y, &mut metrics) };
        if hr < 0 { 0.0 } else { x }
    }

    fn hit_index(&self, text: &str, style: &TextStyle, x: f32) -> usize {
        let Some(layout) = self.line(text, style) else { return 0 };
        let (mut trailing, mut inside, mut metrics) = (0i32, 0i32, HitTestMetrics::default());
        // SAFETY: IDWriteTextLayout::HitTestPoint, slot 64.
        let hr = unsafe { call!(layout, 64, fn(f32, f32, *mut i32, *mut i32, *mut HitTestMetrics) -> i32, x, style.size / 2.0, &mut trailing, &mut inside, &mut metrics) };
        if hr < 0 {
            return 0;
        }
        char_at(text, metrics.position + if trailing != 0 { metrics.length } else { 0 })
    }

    fn text(&self, text: &str, style: &TextStyle) -> Size {
        let key = FormatKey::of(&TextStyle { align: Align::Start, ..*style }, false);
        if let Some(size) = self.sizes.borrow().get(&(text.to_string(), key)) {
            return *size;
        }
        let m = self.metrics(text, key, 100_000.0);
        let size = Size { w: m.width_with_trailing, h: m.height };
        let mut sizes = self.sizes.borrow_mut();
        if sizes.len() >= CACHE_LIMIT {
            sizes.clear();
        }
        sizes.insert((text.to_string(), key), size);
        size
    }

    fn wrapped_height(&self, text: &str, style: &TextStyle, width: f32) -> f32 {
        self.metrics(text, FormatKey::of(style, true), width).height
    }
}

impl Drop for Fonts {
    fn drop(&mut self) {
        self.layouts.get_mut().clear();
        self.formats.get_mut().clear();
        // SAFETY: IDWriteFactory::UnregisterFontFileLoader, slot 14; registered in `new`.
        unsafe { call!(self.factory, 14, fn(*mut c_void) -> i32, self.loader.as_raw()) };
    }
}

#[link(name = "dwrite")]
unsafe extern "system" {
    fn DWriteCreateFactory(kind: u32, iid: *const Guid, factory: *mut *mut c_void) -> i32;
}
