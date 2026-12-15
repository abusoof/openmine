//! Encrypts data for the current Windows user, through DPAPI.

use crate::error::{Error, Result};
use std::ffi::c_void;
use std::ptr::{null, null_mut};

#[repr(C)]
struct Blob {
    len: u32,
    data: *mut u8,
}

/// Fail instead of showing a window.
const UI_FORBIDDEN: u32 = 1;

#[link(name = "crypt32")]
unsafe extern "system" {
    fn CryptProtectData(plain: *const Blob, name: *const u16, entropy: *const Blob, reserved: *const c_void, prompt: *const c_void, flags: u32, out: *mut Blob) -> i32;
    fn CryptUnprotectData(sealed: *const Blob, name: *mut *mut u16, entropy: *const Blob, reserved: *const c_void, prompt: *const c_void, flags: u32, out: *mut Blob) -> i32;
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn LocalFree(memory: *mut c_void) -> *mut c_void;
}

/// Only this Windows user can read the result back.
pub fn protect(plain: &[u8]) -> Result<Vec<u8>> {
    convert("CryptProtectData", plain, |input, out| {
        // SAFETY: both blobs are live for the call; the optional arguments are null.
        unsafe { CryptProtectData(input, null(), null(), null(), null(), UI_FORBIDDEN, out) }
    })
}

pub fn unprotect(sealed: &[u8]) -> Result<Vec<u8>> {
    convert("CryptUnprotectData", sealed, |input, out| {
        // SAFETY: both blobs are live for the call; the optional arguments are null.
        unsafe { CryptUnprotectData(input, null_mut(), null(), null(), null(), UI_FORBIDDEN, out) }
    })
}

fn convert(call: &'static str, input: &[u8], run: impl Fn(*const Blob, *mut Blob) -> i32) -> Result<Vec<u8>> {
    let len = u32::try_from(input.len()).map_err(|_| Error::Protocol("too much data to protect".into()))?;
    // Windows only reads the input, although its type has a mutable pointer.
    let input = Blob { len, data: input.as_ptr().cast_mut() };
    let mut out = Blob { len: 0, data: null_mut() };
    if run(&input, &mut out) == 0 {
        return Err(Error::Os { call, code: std::io::Error::last_os_error().raw_os_error().unwrap_or(0) as u32 });
    }
    // SAFETY: on success Windows returns `len` bytes at `data`, allocated with LocalAlloc.
    // They are copied, wiped because they can hold a token, and freed once.
    unsafe {
        let bytes = std::slice::from_raw_parts_mut(out.data, out.len as usize);
        let copy = bytes.to_vec();
        bytes.fill(0);
        LocalFree(out.data.cast());
        Ok(copy)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn protect_round_trip_hides_the_text() {
        let sealed = protect(b"refresh-token").unwrap();
        assert!(!sealed.windows(13).any(|w| w == b"refresh-token"));
        assert_eq!(unprotect(&sealed).unwrap(), b"refresh-token");
        assert!(unprotect(b"garbage").is_err());
    }
}
