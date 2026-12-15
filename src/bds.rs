//! Talks to the Bedrock server on this computer, over the plain HTTP of its signaling port.

use crate::error::{Error, Result};
use crate::json::Json;
use crate::win::crypto::random;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::time::{Duration, Instant};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(2);
const STATUS_TIMEOUT: Duration = Duration::from_secs(2);
const JOIN_TIMEOUT: Duration = Duration::from_secs(10);
const MAX_ANSWER: usize = 256 * 1024;

/// What the server says about itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Status {
    pub name: String,
    pub level: String,
    /// The game version players need, such as `1.26.70`.
    pub version: String,
    pub protocol: i64,
    pub players: i64,
    pub max_players: i64,
    pub game_type: i64,
}

pub struct Bds {
    pub addr: SocketAddr,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum JoinFailure {
    /// The server is not running, or is still starting.
    Unreachable,
    /// The server answered, but not with a connection.
    Refused(String),
}

impl Bds {
    pub fn status(&self) -> Result<Status> {
        let id = u64::from_le_bytes(random()?);
        let request = format!("GET /v1/join?id={id} HTTP/1.1\r\nHost: {}\r\nConnection: close\r\n\r\n", self.addr);
        let (status, body) = self.exchange(request.as_bytes(), STATUS_TIMEOUT)?;
        if status != 200 {
            return Err(Error::Http { status, code: String::new() });
        }
        let json = Json::parse(&body)?;
        let number = |key| json.get(key).and_then(Json::i64).ok_or_else(|| Error::Protocol(format!("no number at {key}")));
        Ok(Status {
            name: json.need_str(&["name"])?.to_string(),
            level: json.need_str(&["level"])?.to_string(),
            version: json.need_str(&["version"])?.to_string(),
            protocol: number("protocol")?,
            players: number("players")?,
            max_players: number("maxPlayers")?,
            game_type: number("gameType")?,
        })
    }

    /// Hands a player's offer to the server and returns the server's answer.
    pub fn join(&self, connection_id: &str, offer_sdp: &str) -> std::result::Result<String, JoinFailure> {
        // The id comes from a stranger and becomes part of the address.
        let plain = |b: u8| b.is_ascii_alphanumeric() || b"._-".contains(&b);
        if connection_id.trim_matches('.').is_empty() || !connection_id.bytes().all(plain) {
            return Err(JoinFailure::Refused("the connection id is not valid".into()));
        }
        let request = format!(
            "POST /v1/join/{connection_id} HTTP/1.1\r\nHost: {}\r\nContent-Type: application/sdp\r\nAccept: application/sdp\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{offer_sdp}",
            self.addr,
            offer_sdp.len()
        );
        match self.exchange(request.as_bytes(), JOIN_TIMEOUT) {
            Ok((200..=299, body)) if body.starts_with("v=") => Ok(body),
            Ok((status, _)) => Err(JoinFailure::Refused(format!("the server answered HTTP {status} without a connection"))),
            Err(Error::Net(_)) => Err(JoinFailure::Unreachable),
            Err(e) => Err(JoinFailure::Refused(e.to_string())),
        }
    }

    /// Returns the status and the body. `timeout` covers the whole answer.
    fn exchange(&self, request: &[u8], timeout: Duration) -> Result<(u16, String)> {
        let net = |e: std::io::Error| Error::Net(format!("the Minecraft server did not answer ({})", e.kind()));
        let mut stream = TcpStream::connect_timeout(&self.addr, CONNECT_TIMEOUT).map_err(net)?;
        let deadline = Instant::now() + timeout;
        stream.set_write_timeout(Some(timeout)).map_err(net)?;
        stream.write_all(request).map_err(net)?;
        let mut answer = Vec::new();
        let mut part = [0; 8192];
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(Error::Net("the Minecraft server did not answer in time".into()));
            }
            stream.set_read_timeout(Some(left)).map_err(net)?;
            let read = stream.read(&mut part).map_err(net)?;
            answer.extend_from_slice(&part[..read]);
            if answer.len() > MAX_ANSWER {
                return Err(Error::Protocol("the Minecraft server's answer is too big".into()));
            }
            if let Some(done) = parse_answer(&answer, read == 0)? {
                return Ok(done);
            }
            if read == 0 {
                return Err(Error::Net("the Minecraft server closed the connection early".into()));
            }
        }
    }
}

/// `None` while more bytes are needed. `ended` says that no more will come.
fn parse_answer(data: &[u8], ended: bool) -> Result<Option<(u16, String)>> {
    let bad = || Error::Protocol("not an HTTP answer".into());
    let Some(split) = data.windows(4).position(|w| w == b"\r\n\r\n") else { return Ok(None) };
    let head = std::str::from_utf8(&data[..split]).map_err(|_| bad())?;
    let body = &data[split + 4..];
    let mut lines = head.split("\r\n");
    let first = lines.next().and_then(|l| l.strip_prefix("HTTP/1.")).ok_or_else(bad)?;
    let status = first.split(' ').nth(1).and_then(|s| s.parse().ok()).ok_or_else(bad)?;
    let (mut length, mut chunked) = (None, false);
    for (name, value) in lines.filter_map(|l| l.split_once(':')) {
        if name.eq_ignore_ascii_case("content-length") {
            length = Some(value.trim().parse::<usize>().map_err(|_| bad())?);
        } else if name.eq_ignore_ascii_case("transfer-encoding") {
            chunked = value.trim().eq_ignore_ascii_case("chunked");
        }
    }
    let body = match length {
        _ if chunked => unchunk(body)?,
        Some(length) => body.get(..length).map(<[u8]>::to_vec),
        None => ended.then(|| body.to_vec()),
    };
    let text = |b| String::from_utf8(b).map_err(|_| Error::Protocol("the Minecraft server's answer is not text".into()));
    body.map(|b| Ok((status, text(b)?))).transpose()
}

/// `None` while the last chunk has not arrived.
fn unchunk(mut data: &[u8]) -> Result<Option<Vec<u8>>> {
    let bad = || Error::Protocol("damaged HTTP chunks".into());
    let mut out = Vec::new();
    loop {
        let Some(end) = data.windows(2).position(|w| w == b"\r\n") else { return Ok(None) };
        let size = std::str::from_utf8(&data[..end]).map_err(|_| bad())?;
        let size = usize::from_str_radix(size.split(';').next().unwrap_or("").trim(), 16).map_err(|_| bad())?;
        data = &data[end + 2..];
        if size == 0 {
            return Ok(Some(out));
        }
        if size > MAX_ANSWER {
            return Err(bad());
        }
        let Some(chunk) = data.get(..size + 2) else { return Ok(None) };
        if !chunk.ends_with(b"\r\n") {
            return Err(bad());
        }
        out.extend_from_slice(&chunk[..size]);
        data = &data[size + 2..];
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;
    use std::sync::mpsc::{Receiver, channel};
    use std::thread;

    const STATUS: &str = r#"{"name":"Dedicated Server","protocol":2259,"version":"1.26.70","level":"Mountainvalley","players":0,"maxPlayers":10,"gameType":0}"#;

    fn plain(status: &str, body: &str) -> String {
        format!("HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len())
    }

    /// Reads one request with its body.
    fn read_request(stream: &mut TcpStream) -> String {
        let mut text = Vec::new();
        let mut byte = [0];
        while !text.ends_with(b"\r\n\r\n") && stream.read(&mut byte).unwrap_or(0) == 1 {
            text.push(byte[0]);
        }
        let head = String::from_utf8(text).unwrap();
        let len = head.lines().find_map(|l| l.strip_prefix("Content-Length: ")).map_or(0, |v| v.parse().unwrap());
        let mut body = vec![0; len];
        stream.read_exact(&mut body).unwrap();
        head + std::str::from_utf8(&body).unwrap()
    }

    /// Answers one connection with `parts`, sent one by one. The receiver gets the request.
    fn serve(parts: Vec<String>) -> (Bds, Receiver<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let (tx, rx) = channel();
        thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            stream.set_nodelay(true).unwrap();
            let _ = tx.send(read_request(&mut stream));
            for part in parts {
                let _ = stream.write_all(part.as_bytes());
                thread::sleep(Duration::from_micros(200));
            }
        });
        (Bds { addr }, rx)
    }

    fn check(status: Status) {
        assert_eq!((status.level.as_str(), status.name.as_str()), ("Mountainvalley", "Dedicated Server"));
        assert_eq!((status.protocol, status.version.as_str()), (2259, "1.26.70"));
        assert_eq!((status.players, status.max_players, status.game_type), (0, 10, 0));
    }

    #[test]
    fn reads_the_real_status_answer() {
        let (bds, seen) = serve(vec![plain("200 OK", STATUS)]);
        check(bds.status().unwrap());
        assert!(seen.recv().unwrap().starts_with("GET /v1/join?id="));
    }

    #[test]
    fn reads_a_body_split_across_packets_and_chunked() {
        let (bds, _seen) = serve(plain("200 OK", STATUS).chars().map(String::from).collect());
        check(bds.status().unwrap());

        let (a, b) = STATUS.split_at(40);
        let chunks = format!("{:x}\r\n{a}\r\n{:X};ext=1\r\n{b}\r\n0\r\n\r\n", a.len(), b.len());
        let (bds, _seen) = serve(vec![format!("HTTP/1.1 200 OK\r\ntransfer-encoding: chunked\r\n\r\n{chunks}")]);
        check(bds.status().unwrap());
    }

    #[test]
    fn join_posts_the_offer_and_returns_the_answer() {
        let (bds, seen) = serve(vec![plain("200 OK", "v=0\r\nanswer\r\n")]);
        assert_eq!(bds.join("123", "v=0\r\noffer\r\n").unwrap(), "v=0\r\nanswer\r\n");
        let request = seen.recv().unwrap();
        assert!(request.starts_with("POST /v1/join/123 HTTP/1.1\r\n"));
        assert!(request.contains("\r\nContent-Type: application/sdp\r\n") && request.contains("\r\nAccept: application/sdp\r\n"));
        assert!(request.ends_with("\r\n\r\nv=0\r\noffer\r\n"));
    }

    #[test]
    fn anything_but_an_answer_is_a_refusal() {
        for answer in [plain("200 OK", "denied"), plain("403 Forbidden", "v=0"), "junk\r\n\r\n".to_string()] {
            let (bds, _seen) = serve(vec![answer]);
            assert!(matches!(bds.join("123", "v=0"), Err(JoinFailure::Refused(_))));
        }
    }

    #[test]
    fn damaged_lengths_do_not_crash() {
        for head in ["Content-Length: 99999999999999999999", "Content-Length: -1", "Content-Length: 500"] {
            let (bds, _seen) = serve(vec![format!("HTTP/1.1 200 OK\r\n{head}\r\n\r\n{STATUS}")]);
            assert!(bds.status().is_err(), "{head}");
        }
        for chunks in ["zz\r\n", "ffffffffffffffff\r\nab", "5\r\nab", "2\r\nabXX0\r\n\r\n"] {
            let (bds, _seen) = serve(vec![format!("HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n{chunks}")]);
            assert!(bds.status().is_err(), "{chunks:?}");
        }
    }

    #[test]
    fn closed_port_is_unreachable() {
        let addr = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap();
        let start = Instant::now();
        assert!(matches!(Bds { addr }.join("123", "v=0"), Err(JoinFailure::Unreachable)));
        assert!(start.elapsed() < Duration::from_secs(3));
    }

    #[test]
    fn silent_server_times_out() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let bds = Bds { addr: listener.local_addr().unwrap() };
        let start = Instant::now();
        assert!(bds.status().is_err());
        assert!(start.elapsed() < Duration::from_secs(3));
    }

    #[test]
    fn dripping_server_does_not_hold_the_bot() {
        let drip = std::iter::repeat_n("X-Wait: 1\r\n".to_string(), 100_000);
        let (bds, _seen) = serve(std::iter::once("HTTP/1.1 200 OK\r\n".to_string()).chain(drip).collect());
        let start = Instant::now();
        assert!(bds.status().is_err());
        assert!(start.elapsed() < Duration::from_secs(4));
    }

    #[test]
    fn strange_connection_id_never_reaches_the_server() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let bds = Bds { addr: listener.local_addr().unwrap() };
        for id in ["1/../x", "1 2", "", "a\r\nb", ".."] {
            assert!(matches!(bds.join(id, "v=0"), Err(JoinFailure::Refused(_))), "{id:?}");
        }
        assert!(listener.accept().is_err());
    }
}
