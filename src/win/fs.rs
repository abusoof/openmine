//! File system calls that `std` does not have.

use super::wide;
use crate::error::{Error, Result};
use std::ffi::c_void;
use std::os::windows::io::AsRawHandle;
use std::path::Path;

/// Makes `to` a second name of the file `from`. Both must be on the same NTFS volume.
pub fn hard_link(from: &Path, to: &Path) -> Result<()> {
    let (from, to) = (wide(&from.to_string_lossy()), wide(&to.to_string_lossy()));
    // SAFETY: both names are zero-terminated UTF-16 that live for the call; no security attributes.
    let ok = unsafe { CreateHardLinkW(to.as_ptr(), from.as_ptr(), std::ptr::null_mut()) };
    if ok == 0 {
        return Err(Error::Os { call: "CreateHardLinkW", code: std::io::Error::last_os_error().raw_os_error().unwrap_or(0) as u32 });
    }
    Ok(())
}

/// How many names the file has.
pub fn link_count(path: &Path) -> Result<u32> {
    let file = std::fs::File::open(path).map_err(|e| Error::io("opening a file", &e))?;
    let mut info = [0u32; 13];
    // SAFETY: BY_HANDLE_FILE_INFORMATION is 13 DWORDs; the handle is open for the call.
    let ok = unsafe { GetFileInformationByHandle(file.as_raw_handle(), info.as_mut_ptr()) };
    if ok == 0 {
        return Err(Error::Os { call: "GetFileInformationByHandle", code: std::io::Error::last_os_error().raw_os_error().unwrap_or(0) as u32 });
    }
    // dwFileAttributes, 3 FILETIMEs (6), dwVolumeSerialNumber, nFileSizeHigh, nFileSizeLow, then nNumberOfLinks.
    Ok(info[10])
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn CreateHardLinkW(new_name: *const u16, existing: *const u16, security: *mut c_void) -> i32;
    fn GetFileInformationByHandle(file: *mut c_void, info: *mut u32) -> i32;
}
