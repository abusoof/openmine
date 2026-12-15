//! What the rest of the program needs from the network. `win::http` does the real work.

use crate::error::{Error, Result};
use crate::json::Json;
use std::fmt;
use std::sync::Arc;

#[derive(Clone)]
pub struct Request {
    pub method: &'static str,
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
    pub timeout_ms: u32,
}

impl Request {
    pub fn new(method: &'static str, url: impl Into<String>) -> Request {
        Request { method, url: url.into(), headers: Vec::new(), body: Vec::new(), timeout_ms: 10_000 }
    }

    pub fn header(mut self, name: &str, value: impl Into<String>) -> Request {
        self.headers.push((name.to_string(), value.into()));
        self
    }

    pub fn json(mut self, body: &Json) -> Request {
        self.body = body.to_string().into_bytes();
        self.header("Content-Type", "application/json")
    }
}

/// Headers and bodies hold tokens, so they are never printed.
impl fmt::Debug for Request {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} {}", self.method, self.url)
    }
}

pub struct Response {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl fmt::Debug for Response {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "HTTP {}", self.status)
    }
}

impl Response {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.as_str())
    }

    pub fn json(&self) -> Result<Json> {
        let text = std::str::from_utf8(&self.body).map_err(|_| Error::Protocol("the answer is not text".into()))?;
        Json::parse(text)
    }

    /// Turns a refusal into an error that holds the short code and never the body.
    pub fn ok(self) -> Result<Response> {
        if (200..300).contains(&self.status) {
            return Ok(self);
        }
        let body = self.json().unwrap_or(Json::Null);
        let code = ["error", "XErr", "code", "errorCode", "Code"].iter().find_map(|key| match body.get(key)? {
            Json::Str(v) | Json::Num(v) => Some(v.clone()),
            _ => None,
        });
        let short = |c: &String| c.len() <= 64 && c.bytes().all(|b| b.is_ascii_alphanumeric() || b"_-.".contains(&b));
        Err(Error::Http { status: self.status, code: code.filter(short).unwrap_or_default() })
    }
}

pub trait Http: Send + Sync {
    fn send(&self, request: &Request) -> Result<Response>;
}

/// An open WebSocket. One thread may read while others write.
pub trait Socket: Send + Sync {
    fn send_text(&self, text: &str) -> Result<()>;
    /// Waits for the next message. `Error::Net` once either side has closed.
    fn recv_text(&self) -> Result<String>;
    /// Wakes a waiting `recv_text`. Safe to call twice.
    fn close(&self);
}

pub trait Connector: Send + Sync {
    fn connect(&self, url: &str, headers: &[(String, String)]) -> Result<Arc<dyn Socket>>;
}

pub struct Url {
    pub host: String,
    pub port: u16,
    pub path_and_query: String,
}

/// Accepts `https` and `wss` only: nothing leaves this computer unencrypted.
pub fn split_url(url: &str) -> Result<Url> {
    let read = || {
        let rest = url.strip_prefix("https://").or_else(|| url.strip_prefix("wss://"))?;
        let (place, path) = rest.split_at(rest.find(['/', '?']).unwrap_or(rest.len()));
        let (host, port) = match place.split_once(':') {
            Some((host, port)) => (host, port.parse().ok()?),
            None => (place, 443),
        };
        let valid = !host.is_empty() && host.bytes().all(|b| b.is_ascii_alphanumeric() || b"-._".contains(&b));
        let slash = if path.starts_with('/') { "" } else { "/" };
        valid.then(|| Url { host: host.to_string(), port, path_and_query: format!("{slash}{path}") })
    };
    read().ok_or_else(|| Error::Protocol("not a secure web address".into()))
}

#[cfg(test)]
pub(crate) mod fake {
    use super::*;
    use std::collections::VecDeque;
    use std::sync::{Condvar, Mutex};

    #[derive(Default)]
    struct Line {
        waiting: VecDeque<String>,
        sent: Vec<String>,
        closed: bool,
    }

    /// A socket whose other side is the test. `reply` answers what the bot sends.
    pub struct FakeSocket {
        pub url: String,
        pub headers: Vec<(String, String)>,
        line: Mutex<Line>,
        news: Condvar,
        reply: fn(&str) -> Option<String>,
    }

    impl FakeSocket {
        pub fn push(&self, text: &str) {
            self.line.lock().unwrap().waiting.push_back(text.into());
            self.news.notify_all();
        }

        pub fn sent(&self) -> Vec<String> {
            self.line.lock().unwrap().sent.clone()
        }

        pub fn is_closed(&self) -> bool {
            self.line.lock().unwrap().closed
        }
    }

    impl Socket for FakeSocket {
        fn send_text(&self, text: &str) -> Result<()> {
            if self.is_closed() {
                return Err(Error::Net("closed".into()));
            }
            self.line.lock().unwrap().sent.push(text.into());
            if let Some(answer) = (self.reply)(text) {
                self.push(&answer);
            }
            Ok(())
        }

        fn recv_text(&self) -> Result<String> {
            let mut line = self.news.wait_while(self.line.lock().unwrap(), |l| l.waiting.is_empty() && !l.closed).unwrap();
            if line.closed { Err(Error::Net("closed".into())) } else { Ok(line.waiting.pop_front().unwrap()) }
        }

        fn close(&self) {
            self.line.lock().unwrap().closed = true;
            self.news.notify_all();
        }
    }

    pub struct FakeConnector {
        pub reply: fn(&str) -> Option<String>,
        pub sockets: Mutex<Vec<Arc<FakeSocket>>>,
    }

    impl Connector for FakeConnector {
        fn connect(&self, url: &str, headers: &[(String, String)]) -> Result<Arc<dyn Socket>> {
            let socket = Arc::new(FakeSocket {
                url: url.into(),
                headers: headers.to_vec(),
                line: Mutex::default(),
                news: Condvar::new(),
                reply: self.reply,
            });
            self.sockets.lock().unwrap().push(socket.clone());
            Ok(socket)
        }
    }

    struct Route {
        start: String,
        status: u16,
        body: String,
        headers: Vec<(String, String)>,
        used: bool,
    }

    type Watcher = Box<dyn Fn(&Request) + Send + Sync>;

    /// Answers from a script. A route is `"POST https://start-of-url"`. Routes that fit the same
    /// request are used in order, and the last one repeats.
    #[derive(Default)]
    pub struct FakeHttp {
        routes: Mutex<Vec<Route>>,
        requests: Mutex<Vec<Request>>,
        watcher: Option<Watcher>,
    }

    impl FakeHttp {
        pub fn new(routes: Vec<(&'static str, u16, &str)>) -> FakeHttp {
            let fake = FakeHttp::default();
            for (start, status, body) in routes {
                fake.add(start, status, body, &[]);
            }
            fake
        }

        pub fn add(&self, start: &str, status: u16, body: &str, headers: &[(&str, &str)]) {
            let headers = headers.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
            self.routes.lock().unwrap().push(Route { start: start.into(), status, body: body.into(), headers, used: false });
        }

        /// Called with every request before it is answered.
        pub fn watch(mut self, watcher: impl Fn(&Request) + Send + Sync + 'static) -> FakeHttp {
            self.watcher = Some(Box::new(watcher));
            self
        }

        pub fn requests(&self) -> Vec<Request> {
            self.requests.lock().unwrap().clone()
        }

        pub fn sent_to(&self, url: &str) -> Vec<Request> {
            self.requests().into_iter().filter(|r| r.url.starts_with(url)).collect()
        }
    }

    impl Http for FakeHttp {
        fn send(&self, request: &Request) -> Result<Response> {
            if let Some(watcher) = &self.watcher {
                watcher(request);
            }
            self.requests.lock().unwrap().push(request.clone());
            let line = format!("{} {}", request.method, request.url);
            let mut routes = self.routes.lock().unwrap();
            let fits: Vec<usize> = (0..routes.len()).filter(|i| line.starts_with(&routes[*i].start)).collect();
            let pick = fits.iter().find(|i| !routes[**i].used).or(fits.last());
            let route = &mut routes[*pick.ok_or_else(|| Error::Net(format!("no fake answer for {line}")))?];
            route.used = true;
            Ok(Response { status: route.status, headers: route.headers.clone(), body: route.body.clone().into_bytes() })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_urls() {
        let u = split_url("https://a.example/x/y?z=1").unwrap();
        assert_eq!((u.host.as_str(), u.port, u.path_and_query.as_str()), ("a.example", 443, "/x/y?z=1"));
        assert_eq!(split_url("wss://a.example").unwrap().path_and_query, "/");
        assert_eq!(split_url("wss://a.example?x=1").unwrap().path_and_query, "/?x=1");
        assert_eq!(split_url("https://a.example:8443/").unwrap().port, 8443);
        for bad in ["http://a.example", "https://", "https://a b/", "https://user@a.example/", "https://a.example:x/"] {
            assert!(split_url(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn error_carries_the_code_and_not_the_body() {
        let answer = |body: &str| Response { status: 400, headers: vec![], body: body.into() }.ok().unwrap_err();
        let code = |c: &str| Error::Http { status: 400, code: c.into() };
        assert_eq!(answer(r#"{"error":"invalid_grant","error_description":"SECRET"}"#), code("invalid_grant"));
        assert_eq!(answer(r#"{"XErr":2148916233}"#), code("2148916233"));
        assert_eq!(answer(r#"{"error":"a long sentence with a SECRET"}"#), code(""));
        assert_eq!(answer("<html>SECRET"), code(""));
    }

    #[test]
    fn header_lookup_ignores_case() {
        let r = Response { status: 200, headers: vec![("Retry-After".into(), "7".into())], body: vec![] };
        assert_eq!(r.header("retry-after"), Some("7"));
    }

    #[test]
    fn debug_output_hides_secrets() {
        let r = Request::new("POST", "https://a.example/").header("Authorization", "SECRET").json(&crate::json::s("SECRET"));
        assert!(!format!("{r:?}").contains("SECRET"));
    }
}
