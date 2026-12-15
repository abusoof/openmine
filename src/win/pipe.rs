//! The named pipe between the engine and its clients. Only the user who runs the engine can
//! open it, only from this computer, and only one engine can own the name.

use super::wide;
use crate::error::{Error, Result};
use std::ffi::c_void;
use std::fs::File;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::windows::io::{FromRawHandle, OwnedHandle};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

const PIPE_ACCESS_DUPLEX: u32 = 0x3;
const FILE_FLAG_FIRST_PIPE_INSTANCE: u32 = 0x0008_0000;
const PIPE_REJECT_REMOTE_CLIENTS: u32 = 0x8;
const PIPE_UNLIMITED_INSTANCES: u32 = 255;
const BUFFER: u32 = 64 * 1024;
const ERROR_PIPE_CONNECTED: i32 = 535;
const ERROR_PIPE_BUSY: i32 = 231;
const GENERIC_READ: u32 = 0x8000_0000;
const GENERIC_WRITE: u32 = 0x4000_0000;
const OPEN_EXISTING: u32 = 3;
/// The server may learn who we are, but may not act as us.
const SECURITY_IDENTIFICATION: u32 = 0x0001_0000 | 0x0010_0000;
const TOKEN_QUERY: u32 = 0x8;
const TOKEN_USER: u32 = 1;
const INVALID_HANDLE_VALUE: *mut c_void = -1isize as *mut c_void;
/// A request line longer than this closes the connection.
pub const MAX_LINE: usize = 64 * 1024;
const MAX_CLIENTS: usize = 16;

fn last_error(call: &'static str) -> Error {
    Error::Os { call, code: std::io::Error::last_os_error().raw_os_error().unwrap_or(0) as u32 }
}

/// Frees memory that Windows allocated with LocalAlloc.
struct Local(*mut c_void);

impl Drop for Local {
    fn drop(&mut self) {
        // SAFETY: the pointer came from a Windows call that says to free it with LocalFree.
        unsafe { LocalFree(self.0) };
    }
}

/// The SID of the user running this process, as text like `S-1-5-21-...`.
pub fn user_sid() -> Result<String> {
    let mut token = std::ptr::null_mut();
    // SAFETY: the pseudo handle of this process needs no closing; `token` receives a new handle.
    if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) } == 0 {
        return Err(last_error("OpenProcessToken"));
    }
    // SAFETY: a valid handle we own from here on.
    let token = unsafe { OwnedHandle::from_raw_handle(token) };
    let raw = std::os::windows::io::AsRawHandle::as_raw_handle(&token);
    let mut buffer = vec![0u64; 64];
    let mut length = 0u32;
    // SAFETY: the buffer has 512 bytes, enough for TOKEN_USER and its SID.
    if unsafe { GetTokenInformation(raw, TOKEN_USER, buffer.as_mut_ptr().cast(), 512, &mut length) } == 0 {
        return Err(last_error("GetTokenInformation"));
    }
    // TOKEN_USER starts with the SID pointer.
    let sid = buffer[0] as *mut c_void;
    let mut text: *mut u16 = std::ptr::null_mut();
    // SAFETY: `sid` points into `buffer`, which lives for the call.
    if unsafe { ConvertSidToStringSidW(sid, &mut text) } == 0 {
        return Err(last_error("ConvertSidToStringSidW"));
    }
    let owned = Local(text.cast());
    // SAFETY: Windows returned a zero-terminated UTF-16 string.
    let length = (0..).take_while(|i| unsafe { *text.add(*i) } != 0).count();
    // SAFETY: `length` units were just read.
    let sid = String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(text, length) });
    drop(owned);
    Ok(sid)
}

/// `\\.\pipe\oc24-<SID>`: each Windows user has their own engine.
pub fn pipe_name() -> Result<String> {
    Ok(format!(r"\\.\pipe\oc24-{}", user_sid()?))
}

/// Answers one request line, writing reply lines to the client.
pub type Handler = Arc<dyn Fn(String, &mut dyn Write) + Send + Sync>;

pub struct PipeServer {
    name: String,
    sid: String,
    first: Option<OwnedHandle>,
}

impl PipeServer {
    /// Takes the name. Fails when another program owns it already.
    pub fn bind(name: &str) -> Result<PipeServer> {
        let sid = user_sid()?;
        let first = instance(name, &sid, true)?;
        Ok(PipeServer { name: name.to_string(), sid, first: Some(first) })
    }

    /// Serves clients, each on its own thread, until `stop` is set and `wake` is called.
    pub fn serve(mut self, handler: Handler, stop: Arc<AtomicBool>) -> Result<()> {
        let clients = Arc::new(AtomicUsize::new(0));
        let mut current = match self.first.take() {
            Some(first) => first,
            None => instance(&self.name, &self.sid, false)?,
        };
        loop {
            let raw = std::os::windows::io::AsRawHandle::as_raw_handle(&current);
            // SAFETY: the pipe handle is open; no overlapped structure.
            let connected = unsafe { ConnectNamedPipe(raw, std::ptr::null_mut()) } != 0
                || std::io::Error::last_os_error().raw_os_error() == Some(ERROR_PIPE_CONNECTED);
            if stop.load(Ordering::SeqCst) {
                return Ok(());
            }
            // The next instance exists before this one can close, so the name never vanishes,
            // not even when a client leaves before it was accepted.
            let pipe = std::mem::replace(&mut current, instance(&self.name, &self.sid, false)?);
            if !connected {
                continue;
            }
            let file = File::from(pipe);
            if clients.fetch_add(1, Ordering::SeqCst) >= MAX_CLIENTS {
                clients.fetch_sub(1, Ordering::SeqCst);
                let mut file = file;
                let _ = writeln!(file, r#"{{"ok":false,"message":"Too many clients are connected.","data":null,"warnings":[]}}"#);
                continue;
            }
            let (handler, clients) = (handler.clone(), clients.clone());
            std::thread::spawn(move || {
                talk(file, &handler);
                clients.fetch_sub(1, Ordering::SeqCst);
            });
        }
    }
}

/// Wakes a server that waits for a client, so it can see that it must stop.
pub fn wake(name: &str) {
    drop(connect(name));
}

/// One client: request lines in, reply lines out, until it hangs up or sends too much.
fn talk(file: File, handler: &Handler) {
    let Ok(mut out) = file.try_clone() else { return };
    let mut reader = BufReader::new(file);
    let mut line = Vec::new();
    loop {
        line.clear();
        let read = (&mut reader).take(MAX_LINE as u64 + 1).read_until(b'\n', &mut line);
        match read {
            Ok(0) | Err(_) => return,
            Ok(_) if line.len() > MAX_LINE || !line.ends_with(b"\n") => return,
            Ok(_) => {}
        }
        let text = String::from_utf8_lossy(&line).trim_end().to_string();
        handler(text, &mut out);
        if out.flush().is_err() {
            return;
        }
    }
}

fn instance(name: &str, sid: &str, first: bool) -> Result<OwnedHandle> {
    let sddl = wide(&format!("D:P(A;;GA;;;{sid})"));
    let mut descriptor = std::ptr::null_mut();
    // SAFETY: a zero-terminated SDDL string; `descriptor` receives LocalAlloc memory.
    if unsafe { ConvertStringSecurityDescriptorToSecurityDescriptorW(sddl.as_ptr(), 1, &mut descriptor, std::ptr::null_mut()) } == 0 {
        return Err(last_error("ConvertStringSecurityDescriptorToSecurityDescriptorW"));
    }
    let descriptor = Local(descriptor);
    let attributes = SecurityAttributes { length: size_of::<SecurityAttributes>() as u32, descriptor: descriptor.0, inherit: 0 };
    let open_mode = PIPE_ACCESS_DUPLEX | if first { FILE_FLAG_FIRST_PIPE_INSTANCE } else { 0 };
    let name = wide(name);
    // SAFETY: the name and the attributes live for the call; the result is checked.
    let pipe = unsafe { CreateNamedPipeW(name.as_ptr(), open_mode, PIPE_REJECT_REMOTE_CLIENTS, PIPE_UNLIMITED_INSTANCES, BUFFER, BUFFER, 0, &attributes) };
    if pipe == INVALID_HANDLE_VALUE {
        return Err(last_error("CreateNamedPipeW"));
    }
    // SAFETY: a valid handle we own from here on.
    Ok(unsafe { OwnedHandle::from_raw_handle(pipe) })
}

#[repr(C)]
struct SecurityAttributes {
    length: u32,
    descriptor: *mut c_void,
    inherit: i32,
}

/// A connection to the engine.
pub struct PipeClient {
    reader: BufReader<File>,
    writer: File,
}

/// Connects to the engine. `Err` with code 2 means no engine is running.
pub fn connect(name: &str) -> Result<PipeClient> {
    let wide_name = wide(name);
    for _ in 0..20 {
        // SAFETY: the name lives for the call; no security attributes or template.
        let handle = unsafe {
            CreateFileW(wide_name.as_ptr(), GENERIC_READ | GENERIC_WRITE, 0, std::ptr::null_mut(), OPEN_EXISTING, SECURITY_IDENTIFICATION, std::ptr::null_mut())
        };
        if handle != INVALID_HANDLE_VALUE {
            // SAFETY: a valid handle we own from here on.
            let file = File::from(unsafe { OwnedHandle::from_raw_handle(handle) });
            let writer = file.try_clone().map_err(|e| Error::io("opening the engine pipe", &e))?;
            return Ok(PipeClient { reader: BufReader::new(file), writer });
        }
        if std::io::Error::last_os_error().raw_os_error() != Some(ERROR_PIPE_BUSY) {
            return Err(last_error("CreateFileW"));
        }
        // SAFETY: the name lives for the call.
        unsafe { WaitNamedPipeW(wide_name.as_ptr(), 500) };
    }
    Err(Error::Invalid("The engine is busy. Try again.".into()))
}

impl PipeClient {
    pub fn send_line(&mut self, line: &str) -> Result<()> {
        writeln!(self.writer, "{line}").and_then(|()| self.writer.flush()).map_err(|e| Error::io("writing to the engine", &e))
    }

    /// The next line from the engine, or `None` when it hung up.
    pub fn read_line(&mut self) -> Result<Option<String>> {
        let mut line = String::new();
        match self.reader.read_line(&mut line) {
            Ok(0) => Ok(None),
            Ok(_) => Ok(Some(line.trim_end().to_string())),
            Err(e) => Err(Error::io("reading from the engine", &e)),
        }
    }
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetCurrentProcess() -> *mut c_void;
    fn LocalFree(memory: *mut c_void) -> *mut c_void;
    fn CreateNamedPipeW(name: *const u16, open_mode: u32, pipe_mode: u32, instances: u32, out_size: u32, in_size: u32, timeout: u32, security: *const SecurityAttributes) -> *mut c_void;
    fn ConnectNamedPipe(pipe: *mut c_void, overlapped: *mut c_void) -> i32;
    fn CreateFileW(name: *const u16, access: u32, share: u32, security: *mut c_void, disposition: u32, flags: u32, template: *mut c_void) -> *mut c_void;
    fn WaitNamedPipeW(name: *const u16, timeout: u32) -> i32;
}

#[link(name = "advapi32")]
unsafe extern "system" {
    fn OpenProcessToken(process: *mut c_void, access: u32, token: *mut *mut c_void) -> i32;
    fn GetTokenInformation(token: *mut c_void, class: u32, info: *mut c_void, length: u32, returned: *mut u32) -> i32;
    fn ConvertSidToStringSidW(sid: *mut c_void, text: *mut *mut u16) -> i32;
    fn ConvertStringSecurityDescriptorToSecurityDescriptorW(sddl: *const u16, revision: u32, descriptor: *mut *mut c_void, size: *mut u32) -> i32;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::api::{Reply, Request};

    fn name() -> String {
        format!(r"\\.\pipe\oc24-test-{}", crate::codec::hex(&crate::win::crypto::random::<8>().unwrap()))
    }

    /// A server that answers `status` with ok and anything unreadable with an error.
    fn server(name: &str) -> Arc<AtomicBool> {
        let stop = Arc::new(AtomicBool::new(false));
        let handler: Handler = Arc::new(|line: String, out: &mut dyn Write| {
            let reply = match Request::parse(&line) {
                Ok(_) => Reply::done("fine"),
                Err(e) => Reply::from(e),
            };
            let _ = writeln!(out, "{}", reply.to_json());
        });
        let server = PipeServer::bind(name).unwrap();
        let flag = stop.clone();
        std::thread::spawn(move || server.serve(handler, flag));
        stop
    }

    fn ask(client: &mut PipeClient, line: &str) -> Option<Reply> {
        client.send_line(line).ok()?;
        Reply::parse(&client.read_line().ok()??).ok()
    }

    #[test]
    fn the_name_carries_this_user() {
        assert!(pipe_name().unwrap().starts_with(r"\\.\pipe\oc24-S-1-5-"), "{}", pipe_name().unwrap());
    }

    #[test]
    fn client_and_server_talk() {
        let name = name();
        let stop = server(&name);
        let mut client = connect(&name).unwrap();
        assert!(ask(&mut client, &Request::Status.to_line()).unwrap().ok);
        assert!(ask(&mut client, &Request::AccountList.to_line()).unwrap().ok, "a second request on the same connection");
        stop.store(true, Ordering::SeqCst);
        wake(&name);
    }

    #[test]
    fn garbage_gets_an_error_reply_and_the_pipe_stays_open() {
        let name = name();
        let _stop = server(&name);
        let mut client = connect(&name).unwrap();
        let reply = ask(&mut client, "{\"request\":\"fly\"}").unwrap();
        assert!(!reply.ok && reply.message.contains("fly"), "{}", reply.message);
        assert!(!ask(&mut client, "not json").unwrap().ok);
        assert!(ask(&mut client, &Request::Status.to_line()).unwrap().ok);
    }

    #[test]
    fn second_server_with_the_same_name_is_refused() {
        let name = name();
        let _stop = server(&name);
        assert!(PipeServer::bind(&name).is_err());
    }

    #[test]
    fn a_client_that_disconnects_mid_line_does_not_hurt_the_server() {
        let name = name();
        let _stop = server(&name);
        let mut rude = connect(&name).unwrap();
        rude.writer.write_all(b"{\"requ").unwrap();
        drop(rude);
        let mut client = connect(&name).unwrap();
        assert!(ask(&mut client, &Request::Status.to_line()).unwrap().ok);
    }

    #[test]
    fn huge_line_closes_only_that_client() {
        let name = name();
        let _stop = server(&name);
        let mut greedy = connect(&name).unwrap();
        let _ = greedy.writer.write_all(&vec![b'x'; MAX_LINE + 10]);
        let _ = greedy.writer.write_all(b"\n");
        assert_eq!(greedy.read_line().ok().flatten(), None, "closed without an answer");
        let mut client = connect(&name).unwrap();
        assert!(ask(&mut client, &Request::Status.to_line()).unwrap().ok);
    }

    #[test]
    fn a_missing_engine_is_code_2() {
        assert!(matches!(connect(&name()), Err(Error::Os { code: 2, .. })));
    }
}
