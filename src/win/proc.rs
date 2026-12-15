//! Processes: finding running ones, and running the Bedrock server.

use crate::error::{Error, Result};
use std::ffi::c_void;
use std::os::windows::io::{FromRawHandle, OwnedHandle};
use std::path::{Path, PathBuf};

const TH32CS_SNAPPROCESS: u32 = 0x2;
const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;
const INVALID_HANDLE_VALUE: *mut c_void = -1isize as *mut c_void;

#[repr(C)]
struct ProcessEntry {
    size: u32,
    usage: u32,
    pid: u32,
    heap: usize,
    module: u32,
    threads: u32,
    parent: u32,
    priority: i32,
    flags: u32,
    exe: [u16; 260],
}

fn last_error(call: &'static str) -> Error {
    Error::Os { call, code: std::io::Error::last_os_error().raw_os_error().unwrap_or(0) as u32 }
}

/// Every running process whose file name is `name` (any case), with its full path when Windows
/// lets us read it. Processes of other users may have no readable path; they are left out.
pub fn running_exe_paths(name: &str) -> Result<Vec<(u32, PathBuf)>> {
    // SAFETY: plain call; the result is checked before use.
    let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
    if snapshot == INVALID_HANDLE_VALUE {
        return Err(last_error("CreateToolhelp32Snapshot"));
    }
    // SAFETY: a valid handle we own from here on.
    let snapshot = unsafe { OwnedHandle::from_raw_handle(snapshot) };
    let raw = std::os::windows::io::AsRawHandle::as_raw_handle(&snapshot);
    let mut entry = ProcessEntry { size: size_of::<ProcessEntry>() as u32, usage: 0, pid: 0, heap: 0, module: 0, threads: 0, parent: 0, priority: 0, flags: 0, exe: [0; 260] };
    let mut found = Vec::new();
    // SAFETY: `entry` is a PROCESSENTRY32W with its size set; the snapshot handle is open.
    let mut more = unsafe { Process32FirstW(raw, &mut entry) } != 0;
    while more {
        let end = entry.exe.iter().position(|c| *c == 0).unwrap_or(entry.exe.len());
        if String::from_utf16_lossy(&entry.exe[..end]).eq_ignore_ascii_case(name)
            && let Some(path) = image_path(entry.pid)
        {
            found.push((entry.pid, path));
        }
        // SAFETY: as above.
        more = unsafe { Process32NextW(raw, &mut entry) } != 0;
    }
    Ok(found)
}

fn image_path(pid: u32) -> Option<PathBuf> {
    // SAFETY: plain call; a null result is checked.
    let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if process.is_null() {
        return None;
    }
    // SAFETY: a valid handle we own from here on.
    let process = unsafe { OwnedHandle::from_raw_handle(process) };
    let mut buffer = vec![0u16; 32_768];
    let mut size = buffer.len() as u32;
    // SAFETY: the buffer holds `size` UTF-16 units; the handle is open.
    let ok = unsafe { QueryFullProcessImageNameW(std::os::windows::io::AsRawHandle::as_raw_handle(&process), 0, buffer.as_mut_ptr(), &mut size) };
    (ok != 0).then(|| PathBuf::from(String::from_utf16_lossy(&buffer[..size as usize])))
}

/// What a process uses: its working set, and the processor time it has had (kernel + user).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Usage {
    pub memory_bytes: u64,
    pub cpu_100ns: u64,
}

#[repr(C)]
#[derive(Default)]
struct MemoryCounters {
    size: u32,
    page_faults: u32,
    peak_working_set: usize,
    working_set: usize,
    quota_peak_paged: usize,
    quota_paged: usize,
    quota_peak_non_paged: usize,
    quota_non_paged: usize,
    pagefile: usize,
    peak_pagefile: usize,
}

pub fn usage(pid: u32) -> Result<Usage> {
    // SAFETY: plain call; a null result is checked.
    let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if process.is_null() {
        return Err(Error::Os { call: "OpenProcess", code: std::io::Error::last_os_error().raw_os_error().unwrap_or(0) as u32 });
    }
    // SAFETY: a valid handle we own from here on.
    let process = unsafe { OwnedHandle::from_raw_handle(process) };
    let raw = process.as_raw_handle();
    let mut counters = MemoryCounters { size: size_of::<MemoryCounters>() as u32, ..MemoryCounters::default() };
    // SAFETY: the struct is a PROCESS_MEMORY_COUNTERS with its size set; the handle is open.
    if unsafe { K32GetProcessMemoryInfo(raw, &mut counters, counters.size) } == 0 {
        return Err(Error::Os { call: "GetProcessMemoryInfo", code: std::io::Error::last_os_error().raw_os_error().unwrap_or(0) as u32 });
    }
    let (mut created, mut exited, mut kernel, mut user) = (0u64, 0u64, 0u64, 0u64);
    // SAFETY: four FILETIMEs, each read as one u64; the handle is open.
    if unsafe { GetProcessTimes(raw, &mut created, &mut exited, &mut kernel, &mut user) } == 0 {
        return Err(Error::Os { call: "GetProcessTimes", code: std::io::Error::last_os_error().raw_os_error().unwrap_or(0) as u32 });
    }
    Ok(Usage { memory_bytes: counters.working_set as u64, cpu_100ns: kernel + user })
}

const PROCESS_TERMINATE: u32 = 0x1;
const SYNCHRONIZE: u32 = 0x0010_0000;

/// Ends process `pid`, but only when its program is `expected_exe` (any case), so a reused pid
/// never ends another program. Waits up to 5 s for it to be gone.
pub fn kill_pid(pid: u32, expected_exe: &Path) -> Result<()> {
    // SAFETY: plain call; a null result is checked.
    let process = unsafe { OpenProcess(PROCESS_TERMINATE | PROCESS_QUERY_LIMITED_INFORMATION | SYNCHRONIZE, 0, pid) };
    if process.is_null() {
        return Err(last_error("OpenProcess"));
    }
    // SAFETY: a valid handle we own from here on.
    let process = unsafe { OwnedHandle::from_raw_handle(process) };
    let raw = process.as_raw_handle();
    let mut buffer = vec![0u16; 32_768];
    let mut size = buffer.len() as u32;
    // SAFETY: the buffer holds `size` UTF-16 units; the handle is open.
    if unsafe { QueryFullProcessImageNameW(raw, 0, buffer.as_mut_ptr(), &mut size) } == 0 {
        return Err(last_error("QueryFullProcessImageNameW"));
    }
    let actual = String::from_utf16_lossy(&buffer[..size as usize]);
    if actual.to_lowercase() != expected_exe.to_string_lossy().to_lowercase() {
        return Err(Error::Invalid(format!("Process {pid} is another program ({actual}).")));
    }
    // SAFETY: the handle is open with PROCESS_TERMINATE.
    if unsafe { TerminateProcess(raw, 1) } == 0 {
        return Err(last_error("TerminateProcess"));
    }
    // SAFETY: the handle is open with SYNCHRONIZE.
    unsafe { WaitForSingleObject(raw, 5000) };
    Ok(())
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn TerminateProcess(process: *mut c_void, code: u32) -> i32;
    fn WaitForSingleObject(handle: *mut c_void, millis: u32) -> u32;
    fn CreateToolhelp32Snapshot(flags: u32, pid: u32) -> *mut c_void;
    fn Process32FirstW(snapshot: *mut c_void, entry: *mut ProcessEntry) -> i32;
    fn Process32NextW(snapshot: *mut c_void, entry: *mut ProcessEntry) -> i32;
    fn OpenProcess(access: u32, inherit: i32, pid: u32) -> *mut c_void;
    fn QueryFullProcessImageNameW(process: *mut c_void, flags: u32, name: *mut u16, size: *mut u32) -> i32;
    fn K32GetProcessMemoryInfo(process: *mut c_void, counters: *mut MemoryCounters, size: u32) -> i32;
    fn GetProcessTimes(process: *mut c_void, created: *mut u64, exited: *mut u64, kernel: *mut u64, user: *mut u64) -> i32;
}

use std::os::windows::io::AsRawHandle;
use std::os::windows::process::CommandExt;

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const ABOVE_NORMAL_PRIORITY_CLASS: u32 = 0x8000;

/// A running program with no console window. Its stdout and stderr come through one pipe,
/// in the order they were written.
pub struct Child(std::process::Child);

impl Child {
    pub fn spawn(exe: &Path, dir: &Path, args: &[&str], env: &[(&str, &str)]) -> Result<(Child, std::process::ChildStdin, std::io::PipeReader)> {
        let (reader, writer) = std::io::pipe().map_err(|e| Error::io("creating a pipe", &e))?;
        let errors = writer.try_clone().map_err(|e| Error::io("creating a pipe", &e))?;
        let mut command = std::process::Command::new(exe);
        command
            .current_dir(dir)
            .args(args)
            .envs(env.iter().copied())
            .stdin(std::process::Stdio::piped())
            .stdout(writer)
            .stderr(errors)
            .creation_flags(CREATE_NO_WINDOW);
        let mut child = command.spawn().map_err(|e| Error::io("starting the server", &e))?;
        // The command holds our copies of the write end; reading ends only once they are gone.
        drop(command);
        let stdin = child.stdin.take().expect("stdin was piped");
        Ok((Child(child), stdin, reader))
    }

    pub fn set_above_normal(&self) -> Result<()> {
        // SAFETY: the process handle is open for as long as `self.0` lives.
        if unsafe { SetPriorityClass(self.0.as_raw_handle(), ABOVE_NORMAL_PRIORITY_CLASS) } == 0 {
            return Err(last_error("SetPriorityClass"));
        }
        Ok(())
    }

    /// The exit code, once it has ended.
    pub fn try_exit(&mut self) -> Result<Option<i32>> {
        let status = self.0.try_wait().map_err(|e| Error::io("checking the server", &e))?;
        Ok(status.map(|s| s.code().unwrap_or(-1)))
    }

    pub fn kill(&mut self) -> Result<()> {
        self.0.kill().map_err(|e| Error::io("ending the server", &e))?;
        let _ = self.0.wait();
        Ok(())
    }

    pub fn pid(&self) -> u32 {
        self.0.id()
    }
}

/// Physical processor cores (not threads), for BDS `max-threads`.
pub fn physical_cores() -> u32 {
    // SYSTEM_LOGICAL_PROCESSOR_INFORMATION: mask (8), relationship (4), padding, union (16) = 32 bytes.
    let mut length = 0u32;
    // SAFETY: a null buffer asks for the needed length.
    unsafe { GetLogicalProcessorInformation(std::ptr::null_mut(), &mut length) };
    let mut buffer = vec![[0u64; 4]; (length as usize).div_ceil(32)];
    // SAFETY: the buffer has at least `length` bytes.
    let ok = unsafe { GetLogicalProcessorInformation(buffer.as_mut_ptr().cast(), &mut length) };
    let cores = if ok == 0 { 0 } else { buffer[..length as usize / 32].iter().filter(|entry| entry[1] as u32 == 0).count() as u32 };
    if cores == 0 { std::thread::available_parallelism().map_or(1, |n| n.get() as u32) } else { cores }
}

/// Free physical memory in MiB.
pub fn available_memory_mb() -> u64 {
    // MEMORYSTATUSEX: length and load (2 x u32), then seven u64 values; free physical is the second.
    let mut status = [0u64; 8];
    status[0] = 64;
    // SAFETY: the buffer is a MEMORYSTATUSEX of 64 bytes with its length set.
    if unsafe { GlobalMemoryStatusEx(status.as_mut_ptr().cast()) } == 0 {
        return 0;
    }
    status[2] / (1024 * 1024)
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn SetPriorityClass(process: *mut c_void, class: u32) -> i32;
    fn GetLogicalProcessorInformation(buffer: *mut c_void, length: *mut u32) -> i32;
    fn GlobalMemoryStatusEx(status: *mut c_void) -> i32;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn usage_of_this_process() {
        let mut spin = 0u64;
        for i in 0..20_000_000u64 {
            spin = spin.wrapping_add(i * i);
        }
        assert!(spin > 0);
        let used = usage(std::process::id()).unwrap();
        assert!(used.memory_bytes > 1_000_000, "{}", used.memory_bytes);
        assert!(used.cpu_100ns > 0);
        assert!(usage(0).is_err(), "no such process");
    }

    #[test]
    fn running_paths_include_this_test() {
        let me = std::env::current_exe().unwrap();
        let name = me.file_name().unwrap().to_string_lossy().into_owned();
        let found = running_exe_paths(&name.to_uppercase()).unwrap();
        assert!(found.iter().any(|(pid, path)| *pid == std::process::id() && path.as_os_str().eq_ignore_ascii_case(me.as_os_str())), "{found:?}");
        assert!(running_exe_paths("oc24-no-such-program.exe").unwrap().is_empty());
    }
}

#[cfg(test)]
mod child_tests {
    use super::*;
    use std::io::BufRead;

    #[test]
    fn spawned_child_has_no_window_and_merged_output() {
        let (mut child, stdin, stdout) = Child::spawn(Path::new(r"C:\Windows\System32\cmd.exe"), &std::env::temp_dir(), &["/c", "echo a&echo b 1>&2"], &[("OC24_X", "1")]).unwrap();
        drop(stdin);
        let lines: Vec<String> = std::io::BufReader::new(stdout).lines().map(|l| l.unwrap()).collect();
        assert_eq!(lines, ["a", "b "]);
        child.set_above_normal().unwrap();
        let mut code = None;
        for _ in 0..100 {
            code = child.try_exit().unwrap();
            if code.is_some() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        assert_eq!(code, Some(0));
        assert!(child.pid() > 0);
    }

    #[test]
    fn cores_and_memory_are_sane() {
        let logical = std::thread::available_parallelism().unwrap().get() as u32;
        assert!((1..=logical).contains(&physical_cores()));
        assert!(available_memory_mb() > 0);
    }
}

#[cfg(test)]
mod kill_tests {
    use super::*;

    #[test]
    fn kill_pid_refuses_another_program() {
        let mut other = std::process::Command::new("cmd.exe").args(["/c", "pause"]).stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::null()).spawn().unwrap();
        let wrong = Path::new(r"C:\nowhere\bedrock_server.exe");
        assert!(kill_pid(other.id(), wrong).is_err());
        std::thread::sleep(std::time::Duration::from_millis(200));
        assert!(other.try_wait().unwrap().is_none(), "still alive");
        let cmd = image_path(other.id()).unwrap();
        let upper = PathBuf::from(cmd.to_string_lossy().to_uppercase());
        kill_pid(other.id(), &upper).unwrap();
        assert!(other.wait().is_ok());
    }
}
