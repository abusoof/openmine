//! Installing on Windows: known folders, `.lnk` shortcuts, the Apps & features entry, and a
//! Yes/No question box.

use crate::error::{Error, Result};
use crate::win::com::{Guid, call, check, create};
use std::ffi::c_void;
use std::path::{Path, PathBuf};

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(Some(0)).collect()
}

fn wide_path(path: &Path) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    path.as_os_str().encode_wide().chain(Some(0)).collect()
}

const FOLDERID_DESKTOP: Guid = Guid::parse("b4bfcc3a-db2c-424c-b029-7fe99a87c641");
const FOLDERID_PROGRAMS: Guid = Guid::parse("a77f5d77-2e2b-44c3-a6a2-aba601054a51");
const CLSID_SHELL_LINK: Guid = Guid::parse("00021401-0000-0000-c000-000000000046");
const IID_SHELL_LINK_W: Guid = Guid::parse("000214f9-0000-0000-c000-000000000046");
const IID_PERSIST_FILE: Guid = Guid::parse("0000010b-0000-0000-c000-000000000046");

fn known_folder(id: &Guid) -> Result<PathBuf> {
    let mut out: *mut u16 = std::ptr::null_mut();
    // SAFETY: a valid GUID and an out pointer; the result is freed with CoTaskMemFree below.
    let hr = unsafe { SHGetKnownFolderPath(id, 0, std::ptr::null_mut(), &mut out) };
    if hr < 0 || out.is_null() {
        return Err(Error::Os { call: "SHGetKnownFolderPath", code: hr as u32 });
    }
    // SAFETY: the shell returned a zero-terminated string.
    let len = (0..).take_while(|&i| unsafe { *out.add(i) } != 0).count();
    // SAFETY: `len` characters are readable.
    let text = String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(out, len) });
    // SAFETY: allocated by the shell with CoTaskMemAlloc.
    unsafe { CoTaskMemFree(out.cast()) };
    Ok(PathBuf::from(text))
}

pub fn desktop() -> Result<PathBuf> {
    known_folder(&FOLDERID_DESKTOP)
}

/// The Start menu's Programs folder of this user.
pub fn start_menu() -> Result<PathBuf> {
    known_folder(&FOLDERID_PROGRAMS)
}

/// Writes a shortcut at `link` that starts `target`.
pub fn shortcut(link: &Path, target: &Path, description: &str) -> Result<()> {
    let _com = crate::win::com::init();
    let shell_link = create(&CLSID_SHELL_LINK, &IID_SHELL_LINK_W)?;
    let (target_w, desc_w) = (wide_path(target), wide(description));
    let dir_w = wide_path(target.parent().unwrap_or(target));
    // SAFETY: IShellLinkW slots: SetDescription 7, SetWorkingDirectory 9, SetIconLocation 17,
    // SetPath 20. The strings live through the calls.
    unsafe {
        check(call!(shell_link, 20, fn(*const u16) -> i32, target_w.as_ptr()), "SetPath")?;
        check(call!(shell_link, 9, fn(*const u16) -> i32, dir_w.as_ptr()), "SetWorkingDirectory")?;
        check(call!(shell_link, 7, fn(*const u16) -> i32, desc_w.as_ptr()), "SetDescription")?;
        check(call!(shell_link, 17, fn(*const u16, i32) -> i32, target_w.as_ptr(), 0), "SetIconLocation")?;
    }
    let file = shell_link.cast(&IID_PERSIST_FILE)?;
    let link_w = wide_path(link);
    // SAFETY: IPersistFile::Save is slot 6.
    unsafe { check(call!(file, 6, fn(*const u16, i32) -> i32, link_w.as_ptr(), 1), "IPersistFile::Save") }
}

const HKEY_CURRENT_USER: isize = 0x8000_0001_u32 as i32 as isize;
const KEY_WRITE: u32 = 0x20006;
const REG_SZ: u32 = 1;
const REG_DWORD: u32 = 4;
const UNINSTALL_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\OneClick24";

/// The entry in Settings > Apps for this user, with the uninstall command.
pub fn register_uninstall(exe: &Path, version: &str, folder: &Path) -> Result<()> {
    let key_w = wide(UNINSTALL_KEY);
    let mut key: isize = 0;
    // SAFETY: a zero-terminated key name and an out handle, closed below.
    let status = unsafe { RegCreateKeyExW(HKEY_CURRENT_USER, key_w.as_ptr(), 0, std::ptr::null(), 0, KEY_WRITE, std::ptr::null(), &mut key, std::ptr::null_mut()) };
    if status != 0 {
        return Err(Error::Os { call: "RegCreateKeyExW", code: status as u32 });
    }
    let exe_text = exe.display().to_string();
    let strings = [
        ("DisplayName", "One Click 24".to_string()),
        ("DisplayVersion", version.to_string()),
        ("Publisher", "One Click 24".to_string()),
        ("DisplayIcon", exe_text.clone()),
        ("InstallLocation", folder.display().to_string()),
        ("UninstallString", format!("\"{exe_text}\" --uninstall")),
    ];
    let mut result = Ok(());
    for (name, value) in strings {
        let (name_w, value_w) = (wide(name), wide(&value));
        // SAFETY: the value is a zero-terminated UTF-16 string of the given byte length.
        let status = unsafe { RegSetValueExW(key, name_w.as_ptr(), 0, REG_SZ, value_w.as_ptr().cast(), (value_w.len() * 2) as u32) };
        if status != 0 {
            result = Err(Error::Os { call: "RegSetValueExW", code: status as u32 });
        }
    }
    for name in ["NoModify", "NoRepair"] {
        let name_w = wide(name);
        let one: u32 = 1;
        // SAFETY: a 4-byte DWORD value.
        unsafe { RegSetValueExW(key, name_w.as_ptr(), 0, REG_DWORD, (&one as *const u32).cast(), 4) };
    }
    // SAFETY: the key was opened above.
    unsafe { RegCloseKey(key) };
    result
}

pub fn unregister_uninstall() {
    let key_w = wide(UNINSTALL_KEY);
    // SAFETY: a zero-terminated key name under HKCU.
    unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, key_w.as_ptr()) };
}

const MB_YESNO: u32 = 0x4;
const MB_ICONQUESTION: u32 = 0x20;
const IDYES: i32 = 6;

/// A Yes/No question with no owner window. True for Yes.
pub fn ask(title: &str, text: &str) -> bool {
    let (text, title) = (wide(text), wide(title));
    // SAFETY: zero-terminated strings; no owner window.
    unsafe { MessageBoxW(std::ptr::null_mut(), text.as_ptr(), title.as_ptr(), MB_YESNO | MB_ICONQUESTION) == IDYES }
}

/// A plain message with no owner window.
pub fn tell(title: &str, text: &str) {
    let (text, title) = (wide(text), wide(title));
    // SAFETY: zero-terminated strings; no owner window.
    unsafe { MessageBoxW(std::ptr::null_mut(), text.as_ptr(), title.as_ptr(), 0x40) };
}

#[link(name = "shell32")]
unsafe extern "system" {
    fn SHGetKnownFolderPath(id: *const Guid, flags: u32, token: *mut c_void, path: *mut *mut u16) -> i32;
}

#[link(name = "ole32")]
unsafe extern "system" {
    fn CoTaskMemFree(memory: *mut c_void);
}

#[link(name = "advapi32")]
unsafe extern "system" {
    fn RegCreateKeyExW(key: isize, sub: *const u16, reserved: u32, class: *const u16, options: u32, access: u32, security: *const c_void, result: *mut isize, disposition: *mut u32) -> i32;
    fn RegSetValueExW(key: isize, name: *const u16, reserved: u32, kind: u32, data: *const u8, size: u32) -> i32;
    fn RegCloseKey(key: isize) -> i32;
    fn RegDeleteTreeW(key: isize, sub: *const u16) -> i32;
}

#[link(name = "user32")]
unsafe extern "system" {
    fn MessageBoxW(window: *mut c_void, text: *const u16, title: *const u16, kind: u32) -> i32;
}
