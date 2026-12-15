//! HTTPS through WinHTTP. Certificate checks are always on.

use super::wide;
use crate::error::{Error, Result};
use crate::net::{Http, Request, Response, split_url};
use std::ffi::c_void;
use std::ptr::{null, null_mut};
use std::sync::Arc;

pub(super) type Raw = *mut c_void;

const AUTOMATIC_PROXY: u32 = 4;
const FLAG_SECURE: u32 = 0x0080_0000;
const ADD_OR_REPLACE: u32 = 0x2000_0000 | 0x8000_0000;
const QUERY_STATUS_AS_NUMBER: u32 = 19 | 0x2000_0000;
const QUERY_ALL_HEADERS: u32 = 22;
const OPTION_RECEIVE_RESPONSE_TIMEOUT: u32 = 7;
const OPTION_DISABLE_FEATURE: u32 = 63;
/// No cookies: two accounts must never share a web session.
/// No redirects: a token must never follow one to another host.
const DISABLE_COOKIES_AND_REDIRECTS: u32 = 1 | 2;
const MAX_BODY: usize = 8 * 1024 * 1024;
const ERROR_INSUFFICIENT_BUFFER: u32 = 122;

#[link(name = "winhttp")]
unsafe extern "system" {
    pub(super) fn WinHttpOpen(agent: *const u16, access: u32, proxy: *const u16, bypass: *const u16, flags: u32) -> Raw;
    fn WinHttpConnect(session: Raw, host: *const u16, port: u16, reserved: u32) -> Raw;
    fn WinHttpOpenRequest(connection: Raw, verb: *const u16, path: *const u16, version: *const u16, referrer: *const u16, accept: *const *const u16, flags: u32) -> Raw;
    fn WinHttpSetTimeouts(handle: Raw, resolve: i32, connect: i32, send: i32, receive: i32) -> i32;
    pub(super) fn WinHttpSetOption(handle: Raw, option: u32, value: *const c_void, len: u32) -> i32;
    fn WinHttpAddRequestHeaders(request: Raw, headers: *const u16, len: u32, modifiers: u32) -> i32;
    pub(super) fn WinHttpSendRequest(request: Raw, headers: *const u16, headers_len: u32, body: *const c_void, body_len: u32, total: u32, context: usize) -> i32;
    pub(super) fn WinHttpReceiveResponse(request: Raw, reserved: *mut c_void) -> i32;
    fn WinHttpQueryHeaders(request: Raw, what: u32, name: *const u16, out: *mut c_void, len: *mut u32, index: *mut u32) -> i32;
    fn WinHttpReadData(request: Raw, out: *mut c_void, len: u32, read: *mut u32) -> i32;
    fn WinHttpCloseHandle(handle: Raw) -> i32;
}

/// Owns one WinHTTP handle.
pub(super) struct Handle(pub(super) Raw);

// SAFETY: WinHTTP handles may be used and closed from any thread.
unsafe impl Send for Handle {}
// SAFETY: as above.
unsafe impl Sync for Handle {}

impl Handle {
    pub(super) fn new(raw: Raw) -> Result<Handle> {
        if raw.is_null() { Err(last_error()) } else { Ok(Handle(raw)) }
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        close(self.0);
    }
}

pub(super) fn close(raw: Raw) {
    // SAFETY: every caller owns `raw` and calls this once.
    unsafe { WinHttpCloseHandle(raw) };
}

fn last_error() -> Error {
    net_error(std::io::Error::last_os_error().raw_os_error().unwrap_or(0) as u32)
}

pub(super) fn net_error(code: u32) -> Error {
    Error::Net(match code {
        12002 => "the server did not answer in time".into(),
        12007 => "the server name was not found (DNS)".into(),
        12029 => "could not connect".into(),
        12030 => "the connection was cut".into(),
        12175 => "the server's certificate is not valid".into(),
        _ => format!("Windows network error {code}"),
    })
}

pub(super) fn check(result: i32) -> Result<()> {
    if result == 0 { Err(last_error()) } else { Ok(()) }
}

pub(super) fn set_option(handle: Raw, option: u32, value: u32) -> Result<()> {
    // SAFETY: the option is a DWORD and `value` is live for the call.
    check(unsafe { WinHttpSetOption(handle, option, (&raw const value).cast(), 4) })
}

pub struct WinHttp {
    session: Arc<Handle>,
    /// WebSockets use their own session, in the asynchronous mode of WinHTTP.
    pub(super) sockets: Arc<Handle>,
}

/// A request and the handles it depends on. Fields drop in this order.
pub(super) struct Call {
    pub(super) request: Handle,
    pub(super) connection: Handle,
    pub(super) session: Arc<Handle>,
}

impl WinHttp {
    pub fn new() -> Result<WinHttp> {
        let session = open_session(0)?;
        let sockets = super::websocket::session()?;
        Ok(WinHttp { session: Arc::new(session), sockets: Arc::new(sockets) })
    }

    fn open(&self, request: &Request) -> Result<Call> {
        open_on(&self.session, request)
    }
}

pub(super) fn open_session(flags: u32) -> Result<Handle> {
    let agent = wide(concat!("OneClick24/", env!("CARGO_PKG_VERSION")));
    // SAFETY: `agent` ends with zero; the proxy settings come from Windows.
    Handle::new(unsafe { WinHttpOpen(agent.as_ptr(), AUTOMATIC_PROXY, null(), null(), flags) })
}

/// Opens a request with its timeouts, options and headers. Nothing is sent yet.
pub(super) fn open_on(session: &Arc<Handle>, request: &Request) -> Result<Call> {
    {
        let url = split_url(&request.url)?;
        let (host, verb, path) = (wide(&url.host), wide(request.method), wide(&url.path_and_query));
        // SAFETY: `host` ends with zero and the session is open.
        let connection = Handle::new(unsafe { WinHttpConnect(session.0, host.as_ptr(), url.port, 0) })?;
        // Only in tests, for the small server that they start on this computer.
        let flags = if cfg!(test) && url.host == "127.0.0.1" { 0 } else { FLAG_SECURE };
        // SAFETY: the texts end with zero and the connection is open.
        let handle = Handle::new(unsafe {
            WinHttpOpenRequest(connection.0, verb.as_ptr(), path.as_ptr(), null(), null(), null(), flags)
        })?;
        let ms = i32::try_from(request.timeout_ms).unwrap_or(i32::MAX);
        // SAFETY: the request is open.
        check(unsafe { WinHttpSetTimeouts(handle.0, ms, ms, ms, ms) })?;
        set_option(handle.0, OPTION_RECEIVE_RESPONSE_TIMEOUT, request.timeout_ms)?;
        set_option(handle.0, OPTION_DISABLE_FEATURE, DISABLE_COOKIES_AND_REDIRECTS)?;
        for (name, value) in &request.headers {
            if name.chars().chain(value.chars()).any(char::is_control) {
                return Err(Error::Protocol(format!("bad characters in the header {name:?}")));
            }
            let line = wide(&format!("{name}: {value}"));
            // SAFETY: the length describes `line` without its closing zero.
            check(unsafe { WinHttpAddRequestHeaders(handle.0, line.as_ptr(), line.len() as u32 - 1, ADD_OR_REPLACE) })?;
        }
        Ok(Call { request: handle, connection, session: session.clone() })
    }
}

impl Call {
    /// Sends the request and waits for the first answer. Returns the status.
    pub(super) fn run(&self, body: &[u8]) -> Result<u16> {
        let len = u32::try_from(body.len()).map_err(|_| Error::Protocol("the request is too big".into()))?;
        // SAFETY: the length describes `body`, which lives until the answer has arrived.
        check(unsafe { WinHttpSendRequest(self.request.0, null(), 0, body.as_ptr().cast(), len, len, 0) })?;
        // SAFETY: the request was sent.
        check(unsafe { WinHttpReceiveResponse(self.request.0, null_mut()) })?;
        self.status()
    }

    /// The status of the answer, once it has arrived.
    pub(super) fn status(&self) -> Result<u16> {
        let (mut status, mut size) = (0u32, 4u32);
        // SAFETY: the query returns a DWORD and `size` is its length.
        check(unsafe {
            WinHttpQueryHeaders(self.request.0, QUERY_STATUS_AS_NUMBER, null(), (&raw mut status).cast(), &mut size, null_mut())
        })?;
        Ok(status as u16)
    }

    fn headers(&self) -> Result<Vec<(String, String)>> {
        let mut bytes = 0;
        // SAFETY: a null buffer asks for the size in bytes.
        let done = unsafe { WinHttpQueryHeaders(self.request.0, QUERY_ALL_HEADERS, null(), null_mut(), &mut bytes, null_mut()) };
        if done == 0 && std::io::Error::last_os_error().raw_os_error() != Some(ERROR_INSUFFICIENT_BUFFER as i32) {
            return Err(last_error());
        }
        let mut text = vec![0u16; bytes as usize / 2 + 1];
        // SAFETY: `bytes` is not more than the size of `text`.
        check(unsafe {
            WinHttpQueryHeaders(self.request.0, QUERY_ALL_HEADERS, null(), text.as_mut_ptr().cast(), &mut bytes, null_mut())
        })?;
        Ok(parse_headers(&String::from_utf16_lossy(&text[..bytes as usize / 2])))
    }

    fn body(&self) -> Result<Vec<u8>> {
        let mut body = Vec::new();
        let mut part = vec![0u8; 16 * 1024];
        loop {
            let mut read = 0;
            // SAFETY: the length describes `part`.
            check(unsafe { WinHttpReadData(self.request.0, part.as_mut_ptr().cast(), part.len() as u32, &mut read) })?;
            if read == 0 {
                return Ok(body);
            }
            body.extend_from_slice(&part[..read as usize]);
            if body.len() > MAX_BODY {
                return Err(Error::Protocol("the answer is too big".into()));
            }
        }
    }
}

impl WinHttp {
    /// Saves the answer to `url` in `to`, at most `limit` bytes, following up to 5 redirects to
    /// https addresses that `allowed` accepts. `progress` gets the bytes so far and the total.
    pub fn download_file(&self, url: &str, to: &std::path::Path, limit: u64, allowed: &dyn Fn(&str) -> bool, progress: &dyn Fn(u64, Option<u64>)) -> Result<u64> {
        use std::io::Write;
        let mut url = url.to_string();
        for _ in 0..6 {
            if !allowed(&url) {
                return Err(Error::Protocol(format!("downloads are not allowed from {url}")));
            }
            let mut request = Request::new("GET", url.clone());
            request.timeout_ms = 60_000;
            let call = self.open(&request)?;
            let status = call.run(&[])?;
            let headers = call.headers()?;
            let header = |name: &str| headers.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.clone());
            if (300..400).contains(&status) {
                url = header("Location").ok_or_else(|| Error::Protocol(format!("HTTP {status} without a new address")))?;
                continue;
            }
            if !(200..300).contains(&status) {
                return Err(Error::Http { status, code: String::new() });
            }
            let total = header("Content-Length").and_then(|v| v.parse::<u64>().ok());
            if total.is_some_and(|t| t > limit) {
                return Err(Error::Protocol("the download is bigger than allowed".into()));
            }
            let file = std::fs::File::create(to).map_err(|e| Error::Invalid(format!("{} cannot be written: {e}", to.display())))?;
            let mut file = std::io::BufWriter::new(file);
            let mut part = vec![0u8; 64 * 1024];
            let mut got: u64 = 0;
            loop {
                let mut read = 0;
                // SAFETY: the length describes `part`.
                check(unsafe { WinHttpReadData(call.request.0, part.as_mut_ptr().cast(), part.len() as u32, &mut read) })?;
                if read == 0 {
                    break;
                }
                got += read as u64;
                if got > limit {
                    return Err(Error::Protocol("the download is bigger than allowed".into()));
                }
                file.write_all(&part[..read as usize]).map_err(|e| Error::Invalid(format!("{} cannot be written: {e}", to.display())))?;
                progress(got, total);
            }
            file.flush().map_err(|e| Error::Invalid(format!("{} cannot be written: {e}", to.display())))?;
            if total.is_some_and(|t| t != got) {
                return Err(Error::Net("the download stopped before its end".into()));
            }
            return Ok(got);
        }
        Err(Error::Protocol("too many redirects".into()))
    }
}

impl Http for WinHttp {
    fn send(&self, request: &Request) -> Result<Response> {
        let call = self.open(request)?;
        let status = call.run(&request.body)?;
        Ok(Response { status, headers: call.headers()?, body: call.body()? })
    }
}

/// The first line is the status, so it is skipped.
fn parse_headers(raw: &str) -> Vec<(String, String)> {
    let pair = |line: &str| line.split_once(':').map(|(k, v)| (k.trim().to_string(), v.trim().to_string()));
    raw.split("\r\n").skip(1).filter_map(pair).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_raw_headers() {
        let raw = "HTTP/1.1 200 OK\r\nDate: Thu, 29 Feb 2024 12:00:00 GMT\r\nX-Empty:\r\n\r\n";
        let expected = [("Date", "Thu, 29 Feb 2024 12:00:00 GMT"), ("X-Empty", "")];
        assert_eq!(parse_headers(raw), expected.map(|(k, v)| (k.to_string(), v.to_string())));
    }

    #[test]
    fn refuses_a_header_that_would_add_another_one() {
        let r = Request::new("GET", "https://a.example/").header("X-A", "1\r\nX-B: 2");
        assert!(matches!(WinHttp::new().unwrap().send(&r), Err(Error::Protocol(_))));
    }

    #[test]
    #[ignore = "uses the internet"]
    fn live_https_and_bad_certificate() {
        let h = WinHttp::new().unwrap();
        let page = h.send(&Request::new("GET", "https://www.minecraft.net/")).unwrap();
        assert!(page.status < 500 && page.header("date").is_some());
        for bad in ["https://expired.badssl.com/", "https://wrong.host.badssl.com/", "https://self-signed.badssl.com/"] {
            assert!(matches!(h.send(&Request::new("GET", bad)), Err(Error::Net(_))), "{bad}");
        }
        assert!(matches!(h.send(&Request::new("GET", "https://no-such-host.invalid/")), Err(Error::Net(_))));
    }
}
