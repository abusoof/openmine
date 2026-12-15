//! COM by hand: a counted pointer, GUIDs, and calling a method by its vtable slot.

use crate::error::{Error, Result};
use std::ffi::c_void;
use std::ptr::NonNull;

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Guid {
    pub data1: u32,
    pub data2: u16,
    pub data3: u16,
    pub data4: [u8; 8],
}

impl Guid {
    /// From the usual text form, such as "06152247-6f50-465a-9245-118bfd3b6007".
    pub const fn parse(text: &str) -> Guid {
        let b = text.as_bytes();
        const fn hex(c: u8) -> u64 {
            match c {
                b'0'..=b'9' => (c - b'0') as u64,
                b'a'..=b'f' => (c - b'a' + 10) as u64,
                b'A'..=b'F' => (c - b'A' + 10) as u64,
                _ => panic!("not a GUID"),
            }
        }
        const fn field(b: &[u8], from: usize, len: usize) -> u64 {
            let mut value = 0;
            let mut i = 0;
            while i < len {
                value = value << 4 | hex(b[from + i]);
                i += 1;
            }
            value
        }
        let mut data4 = [0u8; 8];
        data4[0] = field(b, 19, 2) as u8;
        data4[1] = field(b, 21, 2) as u8;
        let mut i = 0;
        while i < 6 {
            data4[2 + i] = field(b, 24 + 2 * i, 2) as u8;
            i += 1;
        }
        Guid { data1: field(b, 0, 8) as u32, data2: field(b, 9, 4) as u16, data3: field(b, 14, 4) as u16, data4 }
    }
}

/// A failed HRESULT as an error.
pub fn check(hr: i32, call: &'static str) -> Result<()> {
    if hr < 0 { Err(Error::Os { call, code: hr as u32 }) } else { Ok(()) }
}

/// An owned COM interface pointer: released when dropped.
pub struct Com(NonNull<c_void>);

impl Com {
    /// Takes ownership of a pointer a COM call returned. `None` for null.
    ///
    /// # Safety
    /// `raw` must be a live COM interface pointer whose reference we now own.
    pub unsafe fn from_raw(raw: *mut c_void) -> Option<Com> {
        NonNull::new(raw).map(Com)
    }

    pub fn as_raw(&self) -> *mut c_void {
        self.0.as_ptr()
    }

    /// The method in vtable slot `index` (0 is QueryInterface).
    ///
    /// # Safety
    /// The caller must turn it into the exact signature of that slot.
    pub unsafe fn slot(&self, index: usize) -> *const c_void {
        // SAFETY: a COM object starts with a pointer to its vtable of function pointers.
        unsafe { *(*(self.0.as_ptr() as *const *const *const c_void)).add(index) }
    }

    /// Asks the object for another of its interfaces.
    pub fn cast(&self, iid: &Guid) -> Result<Com> {
        let mut out = std::ptr::null_mut();
        // SAFETY: slot 0 is QueryInterface on every COM object.
        let hr = unsafe { call!(self, 0, fn(*const Guid, *mut *mut c_void) -> i32, iid, &mut out) };
        check(hr, "QueryInterface")?;
        // SAFETY: QueryInterface returned an owned reference.
        unsafe { Com::from_raw(out) }.ok_or(Error::Os { call: "QueryInterface", code: 0x8000_4002 })
    }
}

impl Clone for Com {
    fn clone(&self) -> Com {
        // SAFETY: slot 1 is AddRef.
        unsafe { call!(self, 1, fn() -> u32,) };
        Com(self.0)
    }
}

impl Drop for Com {
    fn drop(&mut self) {
        // SAFETY: slot 2 is Release; we own one reference.
        unsafe { call!(self, 2, fn() -> u32,) };
    }
}

/// Calls the method in vtable slot `$slot` of `$obj` with signature `fn($t...) -> $r`.
/// Use inside `unsafe`; the signature must match the interface's header exactly.
#[macro_export]
macro_rules! call {
    ($obj:expr, $slot:expr, fn($($t:ty),*) -> $r:ty, $($a:expr),*) => {{
        let object: &$crate::win::com::Com = &$obj;
        let method: unsafe extern "system" fn(*mut ::std::ffi::c_void $(, $t)*) -> $r = ::std::mem::transmute(object.slot($slot));
        method(object.as_raw() $(, $a)*)
    }};
}
pub use call;

/// COM for this thread, single-threaded apartment. Ends when dropped.
pub struct ComGuard {
    started: bool,
}

pub fn init() -> ComGuard {
    // SAFETY: plain call; the reserved argument is null.
    let hr = unsafe { CoInitializeEx(std::ptr::null_mut(), COINIT_APARTMENTTHREADED) };
    ComGuard { started: hr >= 0 }
}

impl Drop for ComGuard {
    fn drop(&mut self) {
        if self.started {
            // SAFETY: matches the successful CoInitializeEx on this thread.
            unsafe { CoUninitialize() };
        }
    }
}

const COINIT_APARTMENTTHREADED: u32 = 0x2;
pub const CLSCTX_INPROC_SERVER: u32 = 0x1;

/// Makes a COM object of class `clsid` and returns its `iid` interface.
pub fn create(clsid: &Guid, iid: &Guid) -> Result<Com> {
    let mut out = std::ptr::null_mut();
    // SAFETY: plain call with valid GUID pointers and an out pointer.
    let hr = unsafe { CoCreateInstance(clsid, std::ptr::null_mut(), CLSCTX_INPROC_SERVER, iid, &mut out) };
    check(hr, "CoCreateInstance")?;
    // SAFETY: an owned reference on success.
    unsafe { Com::from_raw(out) }.ok_or(Error::Os { call: "CoCreateInstance", code: 0 })
}

#[link(name = "ole32")]
unsafe extern "system" {
    fn CoInitializeEx(reserved: *mut c_void, flags: u32) -> i32;
    fn CoUninitialize();
    fn CoCreateInstance(clsid: *const Guid, outer: *mut c_void, context: u32, iid: *const Guid, out: *mut *mut c_void) -> i32;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn guids_parse() {
        let g = Guid::parse("06152247-6f50-465a-9245-118bfd3b6007");
        assert_eq!((g.data1, g.data2, g.data3), (0x06152247, 0x6f50, 0x465a));
        assert_eq!(g.data4, [0x92, 0x45, 0x11, 0x8b, 0xfd, 0x3b, 0x60, 0x07]);
    }
}
