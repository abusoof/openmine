//! Windows Imaging Component: read a picture file, write a bitmap to PNG or JPEG.

use crate::call;
use crate::error::{Error, Result};
use crate::win::com::{Com, Guid, check, create};
use std::ffi::c_void;
use std::path::Path;

const CLSID_WIC_FACTORY: Guid = Guid::parse("cacaf262-9370-4615-a13b-9f5539da4c0a");
const IID_WIC_FACTORY: Guid = Guid::parse("ec5ec8a9-c395-4314-9c77-54d7a935ff70");
pub const PBGRA: Guid = Guid::parse("6fddc324-4e03-4bfe-b185-3d77768dc910");
const BGRA: Guid = Guid::parse("6fddc324-4e03-4bfe-b185-3d77768dc90f");
const BGR24: Guid = Guid::parse("6fddc324-4e03-4bfe-b185-3d77768dc90c");
const PNG: Guid = Guid::parse("1b7cfaf4-713f-473c-bbcd-6137425faeaf");
const JPEG: Guid = Guid::parse("19e4a5aa-5662-4fc5-a0c0-1758028e1057");
const GENERIC_READ: u32 = 0x8000_0000;
const GENERIC_WRITE: u32 = 0x4000_0000;
const CACHE_ON_LOAD: u32 = 2;
const ENCODER_NO_CACHE: u32 = 2;
const LINEAR: u32 = 1;
const FANT: u32 = 3;

pub enum Format {
    Png,
    Jpeg,
}

fn out(raw: *mut c_void, call: &'static str) -> Result<Com> {
    // SAFETY: every caller passes a pointer a successful COM call just returned to us.
    unsafe { Com::from_raw(raw) }.ok_or(Error::Os { call, code: 0 })
}

fn wide(path: &Path) -> Vec<u16> {
    crate::win::wide(&path.to_string_lossy())
}

/// The imaging factory.
pub struct Wic(Com);

impl Wic {
    pub fn new() -> Result<Wic> {
        Ok(Wic(create(&CLSID_WIC_FACTORY, &IID_WIC_FACTORY)?))
    }

    /// An empty premultiplied BGRA bitmap in memory (`IWICBitmap`).
    pub fn bitmap(&self, w: u32, h: u32) -> Result<Com> {
        let mut raw = std::ptr::null_mut();
        // SAFETY: IWICImagingFactory::CreateBitmap, slot 17.
        let hr = unsafe { call!(self.0, 17, fn(u32, u32, *const Guid, u32, *mut *mut c_void) -> i32, w, h, &PBGRA, CACHE_ON_LOAD, &mut raw) };
        check(hr, "CreateBitmap")?;
        out(raw, "CreateBitmap")
    }

    /// The first frame of a picture file, converted to premultiplied BGRA (`IWICBitmapSource`).
    pub fn load(&self, path: &Path) -> Result<Com> {
        let name = wide(path);
        let mut raw = std::ptr::null_mut();
        // SAFETY: IWICImagingFactory::CreateDecoderFromFilename, slot 3.
        let hr = unsafe { call!(self.0, 3, fn(*const u16, *const Guid, u32, u32, *mut *mut c_void) -> i32, name.as_ptr(), std::ptr::null(), GENERIC_READ, 0, &mut raw) };
        check(hr, "CreateDecoderFromFilename")?;
        let decoder = out(raw, "CreateDecoderFromFilename")?;
        let mut raw = std::ptr::null_mut();
        // SAFETY: IWICBitmapDecoder::GetFrame, slot 13.
        let hr = unsafe { call!(decoder, 13, fn(u32, *mut *mut c_void) -> i32, 0, &mut raw) };
        check(hr, "GetFrame")?;
        let frame = out(raw, "GetFrame")?;
        let mut raw = std::ptr::null_mut();
        // SAFETY: IWICImagingFactory::CreateFormatConverter, slot 10.
        let hr = unsafe { call!(self.0, 10, fn(*mut *mut c_void) -> i32, &mut raw) };
        check(hr, "CreateFormatConverter")?;
        let converter = out(raw, "CreateFormatConverter")?;
        // SAFETY: IWICFormatConverter::Initialize, slot 8: source, format, no dither, no palette.
        let hr = unsafe { call!(converter, 8, fn(*mut c_void, *const Guid, u32, *mut c_void, f64, u32) -> i32, frame.as_raw(), &PBGRA, 0, std::ptr::null_mut(), 0.0, 0) };
        check(hr, "FormatConverter.Initialize")?;
        Ok(converter)
    }
}

/// The width and height of an `IWICBitmapSource`.
pub fn size(source: &Com) -> Result<(u32, u32)> {
    let (mut w, mut h) = (0u32, 0u32);
    // SAFETY: IWICBitmapSource::GetSize, slot 3.
    check(unsafe { call!(source, 3, fn(*mut u32, *mut u32) -> i32, &mut w, &mut h) }, "GetSize")?;
    Ok((w, h))
}

/// Reads any picture Windows can read, scales it down so its longer side is at most `max_side`,
/// lays it on `background` where it is see-through, and writes it as a JPEG.
pub fn save_jpeg_from(source: &Path, target: &Path, max_side: u32, background: u32) -> Result<()> {
    let wic = Wic::new()?;
    let picture = wic.load(source)?;
    let (w, h) = size(&picture)?;
    if w == 0 || h == 0 {
        return Err(Error::Invalid("The picture is empty.".into()));
    }
    let scale = (max_side as f64 / w.max(h) as f64).min(1.0);
    let (nw, nh) = (((w as f64 * scale).round() as u32).max(1), ((h as f64 * scale).round() as u32).max(1));
    let mut raw = std::ptr::null_mut();
    // SAFETY: IWICImagingFactory::CreateBitmapScaler, slot 11.
    check(unsafe { call!(wic.0, 11, fn(*mut *mut c_void) -> i32, &mut raw) }, "CreateBitmapScaler")?;
    let scaler = out(raw, "CreateBitmapScaler")?;
    // SAFETY: IWICBitmapScaler::Initialize, slot 8: source, size, Fant interpolation.
    check(unsafe { call!(scaler, 8, fn(*mut c_void, u32, u32, u32) -> i32, picture.as_raw(), nw, nh, FANT) }, "Scaler.Initialize")?;
    let pixels = copy_pixels(&scaler, nw, nh)?;
    let solid: Vec<u32> = pixels.iter().map(|p| over(*p, background)).collect();
    let mut name = target.as_os_str().to_owned();
    name.push(".tmp");
    let staging = std::path::PathBuf::from(name);
    let written = save(&staging, nw, nh, &solid, Format::Jpeg).and_then(|()| std::fs::rename(&staging, target).map_err(|e| Error::io("saving the picture", &e)));
    if written.is_err() {
        let _ = std::fs::remove_file(&staging);
    }
    written
}

/// The middle square of a picture file, `side` pixels wide, as premultiplied 0xAARRGGBB.
pub fn square(path: &Path, side: u32) -> Result<Vec<u32>> {
    let wic = Wic::new()?;
    let picture = wic.load(path)?;
    let (w, h) = size(&picture)?;
    if w == 0 || h == 0 || side == 0 {
        return Err(Error::Invalid("The picture is empty.".into()));
    }
    let scale = side as f64 / w.min(h) as f64;
    let (nw, nh) = (((w as f64 * scale).round() as u32).max(side), ((h as f64 * scale).round() as u32).max(side));
    let mut raw = std::ptr::null_mut();
    // SAFETY: IWICImagingFactory::CreateBitmapScaler, slot 11.
    check(unsafe { call!(wic.0, 11, fn(*mut *mut c_void) -> i32, &mut raw) }, "CreateBitmapScaler")?;
    let scaler = out(raw, "CreateBitmapScaler")?;
    let way = if scale < 1.0 { FANT } else { LINEAR };
    // SAFETY: IWICBitmapScaler::Initialize, slot 8: source, size, interpolation.
    check(unsafe { call!(scaler, 8, fn(*mut c_void, u32, u32, u32) -> i32, picture.as_raw(), nw, nh, way) }, "Scaler.Initialize")?;
    let middle = [((nw - side) / 2) as i32, ((nh - side) / 2) as i32, side as i32, side as i32];
    let mut bytes = vec![0u8; (side * side * 4) as usize];
    // SAFETY: IWICBitmapSource::CopyPixels, slot 7; a WICRect inside the picture, and a buffer of
    // `side` rows of `side * 4` bytes.
    let hr = unsafe { call!(scaler, 7, fn(*const [i32; 4], u32, u32, *mut u8) -> i32, &middle, side * 4, bytes.len() as u32, bytes.as_mut_ptr()) };
    check(hr, "CopyPixels")?;
    Ok(bytes.as_chunks::<4>().0.iter().map(|p| u32::from_le_bytes(*p)).collect())
}

/// A premultiplied 0xAARRGGBB pixel laid on an opaque background.
fn over(pixel: u32, background: u32) -> u32 {
    let a = pixel >> 24;
    let channel = |shift: u32| {
        let c = (pixel >> shift) & 0xFF;
        let b = (background >> shift) & 0xFF;
        (c + b * (255 - a) / 255).min(255) << shift
    };
    0xFF00_0000 | channel(16) | channel(8) | channel(0)
}

/// The pixels of an `IWICBitmapSource` of `w` x `h`, as 0xAARRGGBB.
pub fn copy_pixels(source: &Com, w: u32, h: u32) -> Result<Vec<u32>> {
    let mut bytes = vec![0u8; (w * h * 4) as usize];
    // SAFETY: IWICBitmapSource::CopyPixels, slot 7; the buffer holds `h` rows of `w * 4` bytes.
    let hr = unsafe { call!(source, 7, fn(*const c_void, u32, u32, *mut u8) -> i32, std::ptr::null(), w * 4, bytes.len() as u32, bytes.as_mut_ptr()) };
    check(hr, "CopyPixels")?;
    Ok(bytes.as_chunks::<4>().0.iter().map(|p| u32::from_le_bytes(*p)).collect())
}

/// Writes 0xAARRGGBB pixels to a picture file. For tests and window checks.
pub fn save(path: &Path, w: u32, h: u32, pixels: &[u32], format: Format) -> Result<()> {
    let wic = Wic::new()?;
    let (container, pixel, bytes_per) = match format {
        Format::Png => (PNG, BGRA, 4usize),
        Format::Jpeg => (JPEG, BGR24, 3usize),
    };
    let mut raw = std::ptr::null_mut();
    // SAFETY: IWICImagingFactory::CreateStream, slot 14.
    check(unsafe { call!(wic.0, 14, fn(*mut *mut c_void) -> i32, &mut raw) }, "CreateStream")?;
    let stream = out(raw, "CreateStream")?;
    let name = wide(path);
    // SAFETY: IWICStream::InitializeFromFilename, slot 15.
    check(unsafe { call!(stream, 15, fn(*const u16, u32) -> i32, name.as_ptr(), GENERIC_WRITE) }, "InitializeFromFilename")?;
    let mut raw = std::ptr::null_mut();
    // SAFETY: IWICImagingFactory::CreateEncoder, slot 8.
    check(unsafe { call!(wic.0, 8, fn(*const Guid, *const Guid, *mut *mut c_void) -> i32, &container, std::ptr::null(), &mut raw) }, "CreateEncoder")?;
    let encoder = out(raw, "CreateEncoder")?;
    // SAFETY: IWICBitmapEncoder::Initialize, slot 3.
    check(unsafe { call!(encoder, 3, fn(*mut c_void, u32) -> i32, stream.as_raw(), ENCODER_NO_CACHE) }, "Encoder.Initialize")?;
    let (mut raw, mut bag) = (std::ptr::null_mut(), std::ptr::null_mut());
    // SAFETY: IWICBitmapEncoder::CreateNewFrame, slot 10.
    check(unsafe { call!(encoder, 10, fn(*mut *mut c_void, *mut *mut c_void) -> i32, &mut raw, &mut bag) }, "CreateNewFrame")?;
    let frame = out(raw, "CreateNewFrame")?;
    // SAFETY: the property bag came back owned with the frame.
    let bag = unsafe { Com::from_raw(bag) };
    // SAFETY: IWICBitmapFrameEncode::Initialize (3), SetSize (4), SetPixelFormat (6).
    check(unsafe { call!(frame, 3, fn(*mut c_void) -> i32, bag.as_ref().map_or(std::ptr::null_mut(), Com::as_raw)) }, "Frame.Initialize")?;
    check(unsafe { call!(frame, 4, fn(u32, u32) -> i32, w, h) }, "SetSize")?;
    let mut chosen = pixel;
    check(unsafe { call!(frame, 6, fn(*mut Guid) -> i32, &mut chosen) }, "SetPixelFormat")?;
    if chosen != pixel {
        return Err(Error::Invalid("The encoder wants another pixel format.".into()));
    }
    let mut data: Vec<u8> = Vec::with_capacity(pixels.len() * bytes_per);
    for p in pixels {
        let [b, g, r, a] = p.to_le_bytes();
        let all = [b, g, r, a];
        data.extend_from_slice(&all[..bytes_per]);
    }
    let stride = w * bytes_per as u32;
    // SAFETY: IWICBitmapFrameEncode::WritePixels (10), Commit (12); IWICBitmapEncoder::Commit (11).
    check(unsafe { call!(frame, 10, fn(u32, u32, u32, *mut u8) -> i32, h, stride, data.len() as u32, data.as_mut_ptr()) }, "WritePixels")?;
    check(unsafe { call!(frame, 12, fn() -> i32,) }, "Frame.Commit")?;
    check(unsafe { call!(encoder, 11, fn() -> i32,) }, "Encoder.Commit")?;
    Ok(())
}
