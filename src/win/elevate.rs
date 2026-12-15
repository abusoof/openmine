//! Runs a program as administrator through the UAC prompt and waits for it.

use super::wide;
use crate::error::{Error, Result};
use std::ffi::c_void;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::Path;

const SEE_MASK_NOCLOSEPROCESS: u32 = 0x40;
const SEE_MASK_NOASYNC: u32 = 0x100;
const SW_HIDE: i32 = 0;
const SW_SHOWNORMAL: i32 = 1;
/// The user has answered the prompt by then; the jobs themselves take seconds.
const WAIT_MS: u32 = 120_000;
const WAIT_TIMEOUT: u32 = 0x102;
const ERROR_CANCELLED: i32 = 1223;

#[repr(C)]
struct ShellExecuteInfo {
    size: u32,
    mask: u32,
    window: *mut c_void,
    verb: *const u16,
    file: *const u16,
    parameters: *const u16,
    directory: *const u16,
    show: i32,
    instance: *mut c_void,
    id_list: *mut c_void,
    class: *const u16,
    class_key: *mut c_void,
    hot_key: u32,
    icon_or_monitor: *mut c_void,
    process: *mut c_void,
}

/// One command line from separate arguments, quoted the way programs split them again.
pub fn join_args(args: &[String]) -> String {
    let mut line = String::new();
    for arg in args {
        if !line.is_empty() {
            line.push(' ');
        }
        if !arg.is_empty() && !arg.contains([' ', '\t', '"']) {
            line.push_str(arg);
            continue;
        }
        line.push('"');
        let mut slashes = 0;
        for c in arg.chars() {
            match c {
                '\\' => slashes += 1,
                '"' => {
                    line.push_str(&"\\".repeat(slashes * 2 + 1));
                    slashes = 0;
                }
                _ => {
                    line.push_str(&"\\".repeat(slashes));
                    slashes = 0;
                }
            }
            if c != '\\' {
                line.push(c);
            }
        }
        line.push_str(&"\\".repeat(slashes * 2));
        line.push('"');
    }
    line
}

/// Opens an https address in the default browser, without waiting for it.
pub fn open_url(url: &str) -> Result<()> {
    if !url.starts_with("https://") || url.chars().any(|c| c.is_whitespace() || c == '"') {
        return Err(Error::Invalid("Only https addresses are opened.".into()));
    }
    let verb = wide("open");
    let file = wide(url);
    let mut info = ShellExecuteInfo {
        size: size_of::<ShellExecuteInfo>() as u32,
        mask: 0,
        window: std::ptr::null_mut(),
        verb: verb.as_ptr(),
        file: file.as_ptr(),
        parameters: std::ptr::null(),
        directory: std::ptr::null(),
        show: SW_SHOWNORMAL,
        instance: std::ptr::null_mut(),
        id_list: std::ptr::null_mut(),
        class: std::ptr::null(),
        class_key: std::ptr::null_mut(),
        hot_key: 0,
        icon_or_monitor: std::ptr::null_mut(),
        process: std::ptr::null_mut(),
    };
    // SAFETY: the strings live for the call; `info` is a valid SHELLEXECUTEINFOW.
    if unsafe { ShellExecuteExW(&mut info) } == 0 {
        let error = std::io::Error::last_os_error();
        return Err(Error::Os { call: "ShellExecuteExW", code: error.raw_os_error().unwrap_or(0) as u32 });
    }
    Ok(())
}

/// Starts `exe` as administrator (the user sees the UAC prompt), waits, and returns its exit code.
pub fn run_as_admin(exe: &Path, args: &[String]) -> Result<u32> {
    let verb = wide("runas");
    let file = wide(&exe.to_string_lossy());
    let parameters = wide(&join_args(args));
    let mut info = ShellExecuteInfo {
        size: size_of::<ShellExecuteInfo>() as u32,
        mask: SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC,
        window: std::ptr::null_mut(),
        verb: verb.as_ptr(),
        file: file.as_ptr(),
        parameters: parameters.as_ptr(),
        directory: std::ptr::null(),
        show: SW_HIDE,
        instance: std::ptr::null_mut(),
        id_list: std::ptr::null_mut(),
        class: std::ptr::null(),
        class_key: std::ptr::null_mut(),
        hot_key: 0,
        icon_or_monitor: std::ptr::null_mut(),
        process: std::ptr::null_mut(),
    };
    // SAFETY: the strings live for the call; `info` is a valid SHELLEXECUTEINFOW.
    if unsafe { ShellExecuteExW(&mut info) } == 0 {
        let error = std::io::Error::last_os_error();
        if error.raw_os_error() == Some(ERROR_CANCELLED) {
            return Err(Error::Invalid("The administrator prompt was refused.".into()));
        }
        return Err(Error::Os { call: "ShellExecuteExW", code: error.raw_os_error().unwrap_or(0) as u32 });
    }
    if info.process.is_null() {
        return Err(Error::Invalid("Windows started the helper but gave no handle to wait for it.".into()));
    }
    // SAFETY: SEE_MASK_NOCLOSEPROCESS hands us the process handle to close.
    let process = unsafe { OwnedHandle::from_raw_handle(info.process) };
    let mut code = 0u32;
    // SAFETY: the handle is open for the whole block.
    unsafe {
        if WaitForSingleObject(process.as_raw_handle(), WAIT_MS) == WAIT_TIMEOUT {
            return Err(Error::Invalid("The administrator helper did not finish within 2 minutes.".into()));
        }
        if GetExitCodeProcess(process.as_raw_handle(), &mut code) == 0 {
            return Err(Error::Os { call: "GetExitCodeProcess", code: std::io::Error::last_os_error().raw_os_error().unwrap_or(0) as u32 });
        }
    }
    Ok(code)
}

#[link(name = "shell32")]
unsafe extern "system" {
    fn ShellExecuteExW(info: *mut ShellExecuteInfo) -> i32;
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn WaitForSingleObject(handle: *mut c_void, milliseconds: u32) -> u32;
    fn GetExitCodeProcess(process: *mut c_void, code: *mut u32) -> i32;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arguments_survive_the_command_line() {
        let args: Vec<String> = ["firewall", r"C:\Minecraft Server\worlds\a1\bedrock_server.exe", "", r#"say "hi""#, r"C:\dir with space\"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        let line = join_args(&args);
        assert_eq!(line, r#"firewall "C:\Minecraft Server\worlds\a1\bedrock_server.exe" "" "say \"hi\"" "C:\dir with space\\""#);
    }
}
