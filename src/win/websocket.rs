//! WebSocket over WinHTTP.

use super::http::{
    Call, Handle, Raw, WinHttp, WinHttpReceiveResponse, WinHttpSendRequest, WinHttpSetOption, check, close, net_error, open_on,
    open_session, set_option,
};
use crate::error::{Error, Result};
use crate::net::{Connector, Request, Socket};
use std::ffi::c_void;
use std::ptr::{null, null_mut};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};

const OPTION_RECEIVE_TIMEOUT: u32 = 6;
const OPTION_CONTEXT_VALUE: u32 = 45;
const OPTION_UPGRADE: u32 = 114;
const NEVER: u32 = u32::MAX;
const SWITCHING_PROTOCOLS: u16 = 101;
const FLAG_ASYNC: u32 = 0x1000_0000;

// What the status callback is told about.
const HANDLE_CLOSING: u32 = 0x0000_0800;
const HEADERS_AVAILABLE: u32 = 0x0002_0000;
const READ_COMPLETE: u32 = 0x0008_0000;
const WRITE_COMPLETE: u32 = 0x0010_0000;
const REQUEST_ERROR: u32 = 0x0020_0000;
const SENDREQUEST_COMPLETE: u32 = 0x0040_0000;
const ALL_COMPLETIONS: u32 = 0x017E_0000;
const HANDLES: u32 = 0x0000_0C00;
const INVALID_CALLBACK: isize = -1;
// The operation of a failed WebSocket call.
const SEND: u32 = 0;
const RECEIVE: u32 = 1;

// Kinds of received data. Text and binary are treated alike.
const BINARY_FRAGMENT: u32 = 1;
const TEXT_FRAGMENT: u32 = 3;
const CLOSE: u32 = 4;
const TEXT: u32 = 2;
const MAX_MESSAGE: usize = 1024 * 1024;

type Callback = extern "system" fn(Raw, usize, u32, *mut c_void, u32);

#[link(name = "winhttp")]
unsafe extern "system" {
    fn WinHttpSetStatusCallback(handle: Raw, callback: Option<Callback>, flags: u32, reserved: usize) -> isize;
    fn WinHttpWebSocketCompleteUpgrade(request: Raw, context: usize) -> Raw;
    fn WinHttpWebSocketSend(socket: Raw, kind: u32, data: *const c_void, len: u32) -> u32;
    fn WinHttpWebSocketReceive(socket: Raw, out: *mut c_void, len: u32, read: *mut u32, kind: *mut u32) -> u32;
}

/// `WINHTTP_WEB_SOCKET_STATUS`.
#[repr(C)]
struct SocketStatus {
    bytes: u32,
    kind: u32,
}

/// `WINHTTP_WEB_SOCKET_ASYNC_RESULT`. A plain request gets the same without `operation`, which
/// has the same size because of padding, so the two are told apart by `Shared::socket`.
#[repr(C)]
struct AsyncResult {
    api: usize,
    error: u32,
    operation: u32,
}

/// What WinHTTP has finished for one handle. Windows error codes on failure.
#[derive(Default)]
struct Inbox {
    request: Option<std::result::Result<(), u32>>,
    read: Option<std::result::Result<(u32, u32), u32>>,
    write: Option<std::result::Result<(), u32>>,
    /// The last news: WinHTTP no longer uses the handle or any buffer it was given.
    closed: bool,
}

/// Lives as long as the handle in WinHTTP, which holds one reference as its context value.
struct Shared {
    /// For a WebSocket handle, not the request that opened it.
    socket: bool,
    inbox: Mutex<Inbox>,
    news: Condvar,
}

impl Shared {
    fn new(socket: bool) -> Arc<Shared> {
        Arc::new(Shared { socket, inbox: Mutex::default(), news: Condvar::new() })
    }

    fn lock(&self) -> MutexGuard<'_, Inbox> {
        self.inbox.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Waits for `take` to find something. `None` once the handle is gone.
    fn wait<T>(&self, mut take: impl FnMut(&mut Inbox) -> Option<T>) -> Option<T> {
        let mut inbox = self.lock();
        loop {
            if let Some(found) = take(&mut inbox) {
                return Some(found);
            }
            if inbox.closed {
                return None;
            }
            inbox = self.news.wait(inbox).unwrap_or_else(PoisonError::into_inner);
        }
    }

    /// The context value for WinHTTP. `release` gives the reference back if WinHTTP never took it.
    fn context(this: &Arc<Shared>) -> usize {
        Arc::into_raw(this.clone()) as usize
    }

    fn release(context: usize) {
        // SAFETY: `context` came from `context` and WinHTTP does not hold it.
        drop(unsafe { Arc::from_raw(context as *const Shared) });
    }
}

/// Called by WinHTTP, on any thread, also inside our own calls to it.
extern "system" fn on_status(_handle: Raw, context: usize, status: u32, info: *mut c_void, len: u32) {
    if context == 0 {
        return;
    }
    // SAFETY: the context of our handles is a reference to `Shared`, which is given back below at
    // `HANDLE_CLOSING`, the last call for a handle.
    let shared = unsafe { &*(context as *const Shared) };
    let mut inbox = shared.lock();
    match status {
        SENDREQUEST_COMPLETE | HEADERS_AVAILABLE => inbox.request = Some(Ok(())),
        READ_COMPLETE if len as usize >= size_of::<SocketStatus>() => {
            // SAFETY: for a WebSocket handle, `info` points to this structure; the length was checked.
            let done = unsafe { &*info.cast::<SocketStatus>() };
            inbox.read = Some(Ok((done.bytes, done.kind)));
        }
        WRITE_COMPLETE => inbox.write = Some(Ok(())),
        REQUEST_ERROR if shared.socket && len as usize >= size_of::<AsyncResult>() => {
            // SAFETY: a WebSocket handle gets the whole structure; the length was checked.
            let failed = unsafe { &*info.cast::<AsyncResult>() };
            match failed.operation {
                SEND => inbox.write = Some(Err(failed.error)),
                RECEIVE => inbox.read = Some(Err(failed.error)),
                _ => {}
            }
        }
        REQUEST_ERROR if !shared.socket && len as usize >= size_of::<usize>() + 4 => {
            // SAFETY: a request handle gets the structure without its last field, which is not read.
            let error = unsafe { info.cast::<u8>().add(size_of::<usize>()).cast::<u32>().read_unaligned() };
            inbox.request = Some(Err(error));
        }
        HANDLE_CLOSING => inbox.closed = true,
        _ => {}
    }
    drop(inbox);
    shared.news.notify_all();
    if status == HANDLE_CLOSING {
        Shared::release(context);
    }
}

/// The session for WebSockets.
pub(super) fn session() -> Result<Handle> {
    let session = open_session(FLAG_ASYNC)?;
    // SAFETY: the session is open and the callback is a plain function that lives as long as the program.
    let old = unsafe { WinHttpSetStatusCallback(session.0, Some(on_status), ALL_COMPLETIONS | HANDLES, 0) };
    if old == INVALID_CALLBACK {
        return Err(net_error(std::io::Error::last_os_error().raw_os_error().unwrap_or(0) as u32));
    }
    Ok(session)
}

/// Puts a message back together from its parts.
#[derive(Default)]
struct Frames {
    data: Vec<u8>,
}

impl Frames {
    fn push(&mut self, kind: u32, data: &[u8]) -> Result<Option<String>> {
        if kind == CLOSE {
            return Err(Error::Net("the server closed the connection".into()));
        }
        if self.data.len() + data.len() > MAX_MESSAGE {
            return Err(Error::Protocol("the message is too big".into()));
        }
        self.data.extend_from_slice(data);
        if kind == TEXT_FRAGMENT || kind == BINARY_FRAGMENT {
            return Ok(None);
        }
        String::from_utf8(std::mem::take(&mut self.data))
            .map(Some)
            .map_err(|_| Error::Protocol("the message is not text".into()))
    }
}

fn closed() -> Error {
    Error::Net("the connection is closed".into())
}

struct WebSocket {
    /// `None` once closed. Every call into WinHTTP holds this lock, so the handle is never
    /// closed under a call that is starting. Calls return at once; their results come to `shared`.
    raw: Mutex<Option<Raw>>,
    shared: Arc<Shared>,
    reading: Mutex<()>,
    sending: Mutex<()>,
    _connection: Handle,
    _session: Arc<Handle>,
}

// SAFETY: the handle is only used under `raw`, and WinHTTP handles may be used from any thread.
unsafe impl Send for WebSocket {}
// SAFETY: as above.
unsafe impl Sync for WebSocket {}

impl WebSocket {
    /// Starts a call on the open handle. Its result comes through `shared`, unless it fails here.
    fn start(&self, call: impl FnOnce(Raw) -> u32) -> Result<()> {
        let raw = self.raw.lock().unwrap_or_else(PoisonError::into_inner);
        match call(raw.ok_or_else(closed)?) {
            0 => Ok(()),
            code => Err(net_error(code)),
        }
    }
}

impl Socket for WebSocket {
    fn send_text(&self, text: &str) -> Result<()> {
        let len = u32::try_from(text.len()).map_err(|_| Error::Protocol("the message is too big".into()))?;
        let _turn = self.sending.lock().unwrap_or_else(PoisonError::into_inner);
        self.shared.lock().write = None;
        // SAFETY: `text` stays alive until the wait below ends, which is after WinHTTP is done with it.
        self.start(|raw| unsafe { WinHttpWebSocketSend(raw, TEXT, text.as_ptr().cast(), len) })?;
        self.shared.wait(|inbox| inbox.write.take()).ok_or_else(closed)?.map_err(net_error)
    }

    fn recv_text(&self) -> Result<String> {
        let _turn = self.reading.lock().unwrap_or_else(PoisonError::into_inner);
        let mut frames = Frames::default();
        let mut part = vec![0u8; 16 * 1024];
        loop {
            let (mut read, mut kind) = (0u32, 0u32);
            self.shared.lock().read = None;
            // SAFETY: `part`, `read` and `kind` stay alive until the wait below ends, which is after
            // WinHTTP is done with them.
            self.start(|raw| unsafe {
                WinHttpWebSocketReceive(raw, part.as_mut_ptr().cast(), part.len() as u32, &mut read, &mut kind)
            })?;
            let (read, kind) = self.shared.wait(|inbox| inbox.read.take()).ok_or_else(closed)?.map_err(net_error)?;
            if let Some(text) = frames.push(kind, &part[..read as usize])? {
                return Ok(text);
            }
        }
    }

    /// Ends the calls that are waiting, on any thread, with an error.
    fn close(&self) {
        if let Some(raw) = self.raw.lock().unwrap_or_else(PoisonError::into_inner).take() {
            close(raw);
        }
    }
}

impl Drop for WebSocket {
    fn drop(&mut self) {
        self.close();
    }
}

/// Sends the upgrade request and waits for the answer.
fn upgrade(call: &Call) -> Result<u16> {
    let shared = Shared::new(false);
    let context = Shared::context(&shared);
    if let Err(e) = set_option_ptr(call.request.0, OPTION_CONTEXT_VALUE, context) {
        Shared::release(context);
        return Err(e);
    }
    // From here on, WinHTTP gives the reference back when the request handle closes.
    // SAFETY: this option takes no value.
    if unsafe { WinHttpSetOption(call.request.0, OPTION_UPGRADE, null(), 0) } == 0 {
        return Err(Error::Net("this Windows cannot open a WebSocket".into()));
    }
    // SAFETY: nothing is sent with the request.
    check(unsafe { WinHttpSendRequest(call.request.0, null(), 0, null(), 0, 0, context) })?;
    shared.wait(|inbox| inbox.request.take()).ok_or_else(closed)?.map_err(net_error)?;
    // SAFETY: the request was sent.
    check(unsafe { WinHttpReceiveResponse(call.request.0, null_mut()) })?;
    shared.wait(|inbox| inbox.request.take()).ok_or_else(closed)?.map_err(net_error)?;
    call.status()
}

fn set_option_ptr(handle: Raw, option: u32, value: usize) -> Result<()> {
    // SAFETY: the option is a pointer-sized value and `value` is live for the call.
    check(unsafe { WinHttpSetOption(handle, option, (&raw const value).cast(), size_of::<usize>() as u32) })
}

impl Connector for WinHttp {
    fn connect(&self, url: &str, headers: &[(String, String)]) -> Result<Arc<dyn Socket>> {
        let call = open_on(&self.sockets, &Request { headers: headers.to_vec(), ..Request::new("GET", url) })?;
        let status = upgrade(&call)?;
        if status != SWITCHING_PROTOCOLS {
            return Err(Error::Http { status, code: String::new() });
        }
        let Call { request, connection, session } = call;
        // A quiet connection is normal, and the bot's pings find a dead one. The socket itself
        // refuses this option, so it is set on the request.
        set_option(request.0, OPTION_RECEIVE_TIMEOUT, NEVER)?;
        let shared = Shared::new(true);
        let context = Shared::context(&shared);
        // SAFETY: the server accepted the upgrade on this request.
        let raw = unsafe { WinHttpWebSocketCompleteUpgrade(request.0, context) };
        if raw.is_null() {
            Shared::release(context);
            return Err(net_error(std::io::Error::last_os_error().raw_os_error().unwrap_or(0) as u32));
        }
        // The request handle closes here. The socket does not need it.
        drop(request);
        Ok(Arc::new(WebSocket {
            raw: Mutex::new(Some(raw)),
            shared,
            reading: Mutex::new(()),
            sending: Mutex::new(()),
            _connection: connection,
            _session: session,
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::{TcpListener, TcpStream};
    use std::sync::mpsc;
    use std::time::Duration;

    #[link(name = "bcrypt")]
    unsafe extern "system" {
        fn BCryptHash(algorithm: *mut c_void, secret: *const u8, secret_len: u32, data: *const u8, len: u32, out: *mut u8, out_len: u32) -> i32;
    }
    const SHA1: usize = 0x31;
    /// For each of 8 threads. With `STRESS=1` set while building, 20,000 closes as in the review.
    const STRESS_ROUNDS: u64 = match option_env!("STRESS") {
        Some(_) => 2500,
        None => 100,
    };

    fn accept_upgrade(stream: &mut TcpStream) -> Option<()> {
        let (mut request, mut byte) = (Vec::new(), [0]);
        while !request.ends_with(b"\r\n\r\n") {
            stream.read_exact(&mut byte).ok()?;
            request.push(byte[0]);
        }
        let request = String::from_utf8(request).ok()?;
        let key = request.lines().find_map(|l| l.strip_prefix("Sec-WebSocket-Key: "))?;
        let data = format!("{key}258EAFA5-E914-47DA-95CA-C5AB0DC85B11");
        let mut hash = [0u8; 20];
        // SAFETY: the lengths describe `data` and `hash`; the algorithm handle is a constant of Windows.
        assert!(unsafe { BCryptHash(SHA1 as _, null(), 0, data.as_ptr(), data.len() as u32, hash.as_mut_ptr(), 20) } >= 0);
        let accept = crate::codec::b64(&hash);
        write!(stream, "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: {accept}\r\n\r\n").ok()
    }

    /// A WebSocket server on this computer. Returns its address.
    fn server(talk: fn(TcpStream)) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("wss://{}/", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                std::thread::spawn(move || accept_upgrade(&mut stream).map(|()| talk(stream)));
            }
        });
        url
    }

    /// Says hello, then repeats the (short, masked) text that it receives.
    fn echo(mut stream: TcpStream) {
        let _ = stream.write_all(b"\x81\x05hello");
        loop {
            let mut head = [0; 6];
            if stream.read_exact(&mut head).is_err() || head[0] != 0x81 {
                return;
            }
            let mut text = vec![0; usize::from(head[1] & 0x7f)];
            stream.read_exact(&mut text).unwrap();
            for (i, b) in text.iter_mut().enumerate() {
                *b ^= head[2 + i % 4];
            }
            let _ = stream.write_all(&[&[0x81, text.len() as u8], &text[..]].concat());
        }
    }

    #[test]
    fn sends_receives_and_closes_while_a_reader_waits() {
        let socket = WinHttp::new().unwrap().connect(&server(echo), &[]).unwrap();
        assert_eq!(socket.recv_text().unwrap(), "hello");
        for text in ["one", "two"] {
            socket.send_text(text).unwrap();
            assert_eq!(socket.recv_text().unwrap(), text);
        }
        let (tx, rx) = mpsc::channel();
        let reader = socket.clone();
        std::thread::spawn(move || tx.send(reader.recv_text()));
        assert!(rx.recv_timeout(Duration::from_millis(300)).is_err());
        socket.send_text("while reading").unwrap();
        assert_eq!(rx.recv_timeout(Duration::from_secs(2)).unwrap().unwrap(), "while reading");
        let (tx, rx) = mpsc::channel();
        let reader = socket.clone();
        std::thread::spawn(move || tx.send(reader.recv_text()));
        std::thread::sleep(Duration::from_millis(100));
        socket.close();
        assert!(rx.recv_timeout(Duration::from_secs(2)).unwrap().is_err());
        assert!(socket.send_text("late").is_err() && socket.recv_text().is_err());
        socket.close();
    }

    #[test]
    fn a_server_that_hangs_up_or_refuses_is_an_error() {
        let http = WinHttp::new().unwrap();
        let socket = http.connect(&server(drop), &[]).unwrap();
        assert!(matches!(socket.recv_text(), Err(Error::Net(_))));
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("wss://{}/", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let _ = stream.read(&mut [0; 4096]);
            let _ = stream.write_all(b"HTTP/1.1 401 No\r\nContent-Length: 0\r\n\r\n");
        });
        assert!(matches!(http.connect(&url, &[]), Err(Error::Http { status: 401, .. })));
        assert!(matches!(http.connect(&url, &[]), Err(Error::Net(_))));
    }

    /// Closing from one thread while another is busy reading. Found by the review: the handle was
    /// closed under a call that was using it, and some readers never came back.
    #[test]
    fn close_never_strands_a_busy_reader() {
        let url = server(|mut stream| while stream.write_all(b"\x81\x05abcde").is_ok() {});
        let http = Arc::new(WinHttp::new().unwrap());
        let workers: Vec<_> = (0..8u64)
            .map(|worker| {
                let (http, url) = (http.clone(), url.clone());
                std::thread::spawn(move || {
                    let mut bad = Vec::new();
                    for round in 0..STRESS_ROUNDS {
                        let Ok(socket) = http.connect(&url, &[]) else { continue };
                        let (reader, (tx, rx)) = (socket.clone(), mpsc::channel());
                        std::thread::spawn(move || {
                            let _ = tx.send(loop {
                                if let Err(e) = reader.recv_text() {
                                    break e.to_string();
                                }
                            });
                        });
                        std::thread::sleep(Duration::from_micros((round * 37 + worker * 91) % 1500));
                        socket.close();
                        match rx.recv_timeout(Duration::from_secs(5)) {
                            Err(_) => bad.push("stuck".to_string()),
                            // 6 and 12018 mean that a closed or foreign handle was used.
                            Ok(e) if e.ends_with(" 6") || e.ends_with(" 12018") => bad.push(e),
                            Ok(_) => {}
                        }
                    }
                    bad
                })
            })
            .collect();
        let bad: Vec<_> = workers.into_iter().flat_map(|w| w.join().unwrap()).collect();
        assert!(bad.is_empty(), "{} bad ends: {:?}", bad.len(), &bad[..bad.len().min(5)]);
    }

    #[test]
    fn joins_fragments_split_inside_a_character() {
        let mut f = Frames::default();
        let b = "سلام".as_bytes();
        assert_eq!(f.push(3, &b[..3]).unwrap(), None);
        assert_eq!(f.push(2, &b[3..]).unwrap().as_deref(), Some("سلام"));
        assert_eq!(f.push(2, b"next").unwrap().as_deref(), Some("next"));
    }

    #[test]
    fn refuses_huge_messages_and_close() {
        let mut f = Frames::default();
        assert!((0..20).any(|_| f.push(3, &vec![b'a'; 65536]).is_err()));
        assert!(matches!(Frames::default().push(4, b""), Err(Error::Net(_))));
    }

    #[test]
    #[ignore = "uses the internet"]
    fn live_refused_upgrade_reports_the_status() {
        let e = WinHttp::new().unwrap().connect("wss://rta.xboxlive.com/connect", &[]).err().unwrap();
        assert!(matches!(e, Error::Http { .. }), "{e}");
    }

    #[test]
    #[ignore = "uses the internet"]
    fn live_quiet_socket_stays_open_and_close_unblocks_it() {
        let socket = WinHttp::new().unwrap().connect("wss://ws.postman-echo.com/raw", &[]).unwrap();
        socket.send_text("hi").unwrap();
        assert_eq!(socket.recv_text().unwrap(), "hi");
        let (tx, rx) = mpsc::channel();
        let reader = socket.clone();
        std::thread::spawn(move || tx.send(reader.recv_text()));
        // Longer than the 10 s timeout of the opening request.
        assert!(rx.recv_timeout(Duration::from_secs(13)).is_err(), "the quiet socket was closed");
        socket.close();
        assert!(rx.recv_timeout(Duration::from_secs(5)).unwrap().is_err());
        socket.close();
        assert!(socket.send_text("late").is_err() && socket.recv_text().is_err());
    }
}
