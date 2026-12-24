//! Carries out what `core` decides. Slow work runs on its own threads and comes back as events.

use super::core::{Action, BotSettings, Core, CoreSeed, Event, Finish, Publish};
use super::friends::accept_requests;
use super::rpc::{Incoming, Rpc};
use super::rta::{self, RtaEvent};
use super::session::{self, Identity};
use crate::auth::{Auth, Profile};
use crate::bds::Bds;
use crate::codec::{hex, uuid_v4};
use crate::error::{Error, Result};
use crate::log;
use crate::net::{Connector, Http, Socket};
use crate::win::crypto::random;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

const SIGNALING_URL: &str = "wss://signal.franchise.minecraft-services.net/ws/v1.0/messaging/connect";
const ANSWER_LIMIT: Duration = Duration::from_secs(10);
/// How long stopping may wait for Xbox to take the world out of the list.
const CLOSE_LIMIT: Duration = Duration::from_secs(4);
const START_RETRY: Duration = Duration::from_secs(15);

fn note(text: &str) {
    log::line("BOT", text);
}

enum Message {
    Event(Event),
    SignedIn(Result<Profile>),
    Connected { number: u64, result: Result<(Link, Vec<String>)> },
}

/// The two sockets to Xbox, and who the bot is on them.
#[derive(Clone)]
struct Link {
    rta: Arc<dyn Socket>,
    signaling: Arc<dyn Socket>,
    identity: Identity,
    device_generation: u64,
}

impl Link {
    fn close(&self) {
        self.rta.close();
        self.signaling.close();
    }
}

/// What the worker threads need.
#[derive(Clone)]
struct Tools {
    auth: Arc<Auth>,
    http: Arc<dyn Http>,
    connector: Arc<dyn Connector>,
    server: SocketAddr,
    inbox: Sender<Message>,
}

/// Controls a running bot from another thread.
#[derive(Clone)]
pub struct BotHandle {
    inbox: Sender<Message>,
    online: Arc<AtomicBool>,
}

impl BotHandle {
    pub fn stop(&self) {
        // An error means that the bot has already ended.
        let _ = self.inbox.send(Message::Event(Event::Stop));
    }

    pub fn change_settings(&self, settings: BotSettings) {
        let _ = self.inbox.send(Message::Event(Event::Settings(settings)));
    }

    /// Whether the world stands in the friends list now.
    pub fn is_online(&self) -> bool {
        self.online.load(Ordering::Relaxed)
    }
}

/// One Xbox account that shows one Minecraft server to its friends.
pub struct Bot {
    tools: Tools,
    messages: Receiver<Message>,
    settings: BotSettings,
    link: Option<(Link, Sender<String>)>,
    /// The number of the link that `core` wants.
    wanted: Option<u64>,
    xuid: String,
    relayed: Option<Relayed>,
    /// Whether the world stands in the friends list now, for the handles.
    online: Arc<AtomicBool>,
}

/// Told the gamertag and xuid of each player the bot relayed to the server.
pub type Relayed = Box<dyn Fn(&str, &str) + Send>;

impl Bot {
    pub fn new(auth: Arc<Auth>, server: SocketAddr, settings: BotSettings, http: Arc<dyn Http>, connector: Arc<dyn Connector>) -> Bot {
        let (inbox, messages) = channel();
        let tools = Tools { auth, http, connector, server, inbox };
        Bot { tools, messages, settings, link: None, wanted: None, xuid: String::new(), relayed: None, online: Arc::default() }
    }

    /// Calls `relayed` for each player the bot relays.
    pub fn on_relayed(&mut self, relayed: Relayed) {
        self.relayed = Some(relayed);
    }

    pub fn handle(&self) -> BotHandle {
        BotHandle { inbox: self.tools.inbox.clone(), online: self.online.clone() }
    }

    /// Runs until `stop`, or until the account must sign in again.
    pub fn run(mut self) -> Result<Finish> {
        let profile = match self.sign_in() {
            Ok(profile) => profile,
            Err(finish) => return Ok(finish),
        };
        note(&format!("Signed in as {} ({}).", profile.gamertag, profile.xuid));
        self.xuid.clone_from(&profile.xuid);
        self.check_privacy();
        let mut core = Core::new(CoreSeed {
            settings: self.settings.clone(),
            own_xuid: profile.xuid,
            gamertag: profile.gamertag,
            nether_net_id: u64::from_le_bytes(random()?) % i64::MAX as u64 + 1,
            make_nonce: nonce_maker()?,
            make_uuid: uuid_maker()?,
        });
        let mut event = Event::Start;
        loop {
            let mut actions = core.on(Instant::now(), event);
            self.online.store(core.is_online(), Ordering::Relaxed);
            if let Some(Action::Finish(finish)) = actions.pop_if(|a| matches!(a, Action::Finish(_))) {
                self.end(actions);
                return Ok(finish);
            }
            for action in actions {
                self.perform(action);
            }
            event = self.next_event(core.next_deadline());
        }
    }

    /// Waits for the first answer of Xbox, also when the internet comes back much later.
    fn sign_in(&mut self) -> std::result::Result<Profile, Finish> {
        let mut last = None;
        loop {
            match self.ask_profile()? {
                Ok(profile) => return Ok(profile),
                Err(Error::SignInAgain(why)) => {
                    note(&format!("The account must sign in again: {why}"));
                    return Err(Finish::SignInAgain);
                }
                Err(e) => {
                    if let Some(text) = sign_in_note(&mut last, &e) {
                        note(&text);
                    }
                }
            }
            let retry_at = Instant::now() + START_RETRY;
            loop {
                match self.next_event(Some(retry_at)) {
                    Event::Stop => return Err(Finish::Stopped),
                    Event::Settings(settings) => self.settings = settings,
                    _ => break,
                }
            }
        }
    }

    /// Asks on another thread, because a silent network must not delay a stop.
    fn ask_profile(&mut self) -> std::result::Result<Result<Profile>, Finish> {
        let tools = self.tools.clone();
        thread::spawn(move || {
            let _ = tools.inbox.send(Message::SignedIn(tools.auth.profile()));
        });
        loop {
            match self.messages.recv() {
                Ok(Message::SignedIn(result)) => return Ok(result),
                Ok(Message::Event(Event::Settings(settings))) => self.settings = settings,
                Ok(Message::Event(Event::Stop)) | Err(_) => return Err(Finish::Stopped),
                Ok(_) => {}
            }
        }
    }

    fn next_event(&mut self, deadline: Option<Instant>) -> Event {
        // `tools` holds a sender, so the channel never closes and only a timeout can fail.
        let wait = deadline.map_or(Duration::from_secs(3600), |at| at.saturating_duration_since(Instant::now()));
        match self.messages.recv_timeout(wait) {
            Ok(Message::Event(event)) => event,
            Ok(Message::Connected { number, result }) => self.on_connected(number, result),
            Ok(Message::SignedIn(_)) | Err(RecvTimeoutError::Timeout | RecvTimeoutError::Disconnected) => Event::Tick,
        }
    }

    fn on_connected(&mut self, number: u64, result: Result<(Link, Vec<String>)>) -> Event {
        let result = match result {
            Ok((link, _)) if self.wanted != Some(number) => {
                link.close();
                Ok(())
            }
            Ok((link, early)) => {
                // These are read after this event, because they go through the same channel.
                for text in early {
                    self.tools.event(Event::SignalText { link: number, text });
                }
                let outgoing = self.tools.start_link_threads(number, &link);
                self.link = Some((link, outgoing));
                Ok(())
            }
            Err(e) => Err(e),
        };
        Event::Online { link: number, result }
    }

    fn perform(&mut self, action: Action) {
        let tools = self.tools.clone();
        match action {
            Action::Log(text) => note(&text),
            Action::Relayed { gamertag, xuid } => {
                if let Some(relayed) = &self.relayed {
                    relayed(&gamertag, &xuid);
                }
            }
            Action::Connect { link, publish, fresh_login } => {
                self.wanted = Some(link);
                let xuid = self.xuid.clone();
                thread::spawn(move || {
                    if fresh_login {
                        tools.auth.forget_tokens();
                    }
                    let result = tools.connect(&xuid, &publish);
                    let _ = tools.inbox.send(Message::Connected { number: link, result });
                });
            }
            Action::Disconnect => {
                self.wanted = None;
                if let Some((link, _)) = self.link.take() {
                    link.close();
                }
            }
            Action::SendSignalText(text) => {
                if let Some((_, outgoing)) = &self.link {
                    // An error means that the link is closing, which the reader reports.
                    let _ = outgoing.send(text);
                }
            }
            Action::SendRtaText(text) => {
                if let Some((link, _)) = &self.link {
                    let (rta, number) = (link.rta.clone(), self.wanted.unwrap_or(0));
                    thread::spawn(move || {
                        // A send that fails means the channel is dead even if it never closed.
                        if rta.send_text(&text).is_err() {
                            tools.event(Event::LinkLost { link: number });
                        }
                    });
                }
            }
            Action::AskServer => {
                thread::spawn(move || tools.event(Event::Status(Bds { addr: tools.server }.status())));
            }
            Action::Relay(offer) => {
                thread::spawn(move || {
                    let result = Bds { addr: tools.server }.join(&offer.id, &offer.sdp);
                    tools.event(Event::Answered { sender: offer.sender, id: offer.id, result });
                });
            }
            Action::Publish(publish) => {
                let link = self.link.as_ref().map(|(link, ..)| link.clone());
                let number = self.wanted.unwrap_or(0);
                thread::spawn(move || {
                    let Some(link) = link else {
                        return tools.event(Event::Published(Err(Error::Net("not connected".into()))));
                    };
                    tools.event(Event::Published(tools.publish(&publish, &link.identity)));
                    if tools.auth.device_generation() != link.device_generation {
                        tools.event(Event::LoginRenewed { link: number });
                    }
                });
            }
            Action::FetchMembers { session_id } => {
                thread::spawn(move || {
                    let members = tools.xbox(|http, auth| session::get_members(http, auth, &session_id));
                    tools.event(Event::Members(members));
                });
            }
            Action::AcceptFriends => {
                thread::spawn(move || tools.event(Event::FriendsDone(tools.xbox(accept_requests))));
            }
            Action::SetPresence => {
                let xuid = self.xuid.clone();
                thread::spawn(move || {
                    let next = tools.xbox(|http, auth| session::set_presence(http, auth, &xuid));
                    tools.event(Event::PresenceDone(next));
                });
            }
            Action::CloseSession { session_id, hide } => {
                thread::spawn(move || tools.close_session(&session_id, hide));
            }
            // `run` takes this one out before.
            Action::Finish(_) => {}
        }
    }

    /// The last actions. Closing the listing gets a moment to finish before the sockets go.
    fn end(&mut self, actions: Vec<Action>) {
        let (done, finished) = channel::<()>();
        let mut rest = Vec::new();
        for action in actions {
            if let Action::CloseSession { session_id, hide } = action {
                let (tools, done) = (self.tools.clone(), done.clone());
                thread::spawn(move || {
                    tools.close_session(&session_id, hide);
                    drop(done);
                });
            } else {
                rest.push(action);
            }
        }
        drop(done);
        // Nothing is ever sent: the wait ends when the last thread drops its sender.
        let _ = finished.recv_timeout(CLOSE_LIMIT);
        for action in rest {
            self.perform(action);
        }
    }

    fn check_privacy(&self) {
        let tools = self.tools.clone();
        thread::spawn(move || {
            if tools.xbox(session::online_status_hidden).unwrap_or(false) {
                note("Friends cannot see this account online, so they will not see the world. Change \"Others can see if you're online\" at https://www.xbox.com/user/settings/privacy-and-safety");
            }
        });
    }
}

impl Tools {
    fn event(&self, event: Event) {
        // An error means that the bot has ended.
        let _ = self.inbox.send(Message::Event(event));
    }

    fn xbox<T>(&self, call: impl FnOnce(&dyn Http, &str) -> Result<T>) -> Result<T> {
        let auth = self.auth.xbox_header()?;
        call(&*self.http, &auth)
    }

    fn publish(&self, publish: &Publish, me: &Identity) -> Result<Vec<String>> {
        self.xbox(|http, auth| {
            let body = session::session_body(&publish.listing, me, &publish.nonces);
            let members = session::put_session(http, auth, &publish.session_id, &body)?;
            if publish.new_activity {
                session::create_activity(http, auth, &publish.session_id)?;
            }
            Ok(members)
        })
    }

    fn close_session(&self, session_id: &str, hide: bool) {
        if let Err(e) = self.xbox(|http, auth| session::close_session(http, auth, session_id, hide)) {
            note(&format!("Closing the old friends list entry failed: {e}"));
        }
    }

    /// Opens both sockets and publishes. Also returns the signaling messages that came meanwhile.
    fn connect(&self, xuid: &str, publish: &Publish) -> Result<(Link, Vec<String>)> {
        let auth = self.auth.xbox_header()?;
        let rta = self.connector.connect(rta::URL, &[("Authorization".into(), auth)])?;
        rta.send_text(&rta::subscribe_connection())?;
        let connection_id = limited(&rta, ANSWER_LIMIT, || {
            loop {
                if let RtaEvent::ConnectionId(id) = rta::parse(&rta.recv_text()?) {
                    return Ok(id);
                }
            }
        })?;
        rta.send_text(&rta::subscribe_friends(xuid))?;

        let token = self.auth.minecraft(&publish.listing.version)?;
        let headers = [
            ("Authorization".to_string(), token.header),
            ("User-Agent".to_string(), "libHttpClient/1.0.0.0".to_string()),
            ("session-id".to_string(), uuid_v4(random()?)),
            ("request-id".to_string(), uuid_v4(random()?)),
        ];
        let signaling = self.connector.connect(SIGNALING_URL, &headers)?;
        let mut rpc = Rpc::new(uuid_maker()?);
        signaling.send_text(&rpc.turn_auth())?;
        let early = limited(&signaling, ANSWER_LIMIT, || {
            let mut early = Vec::new();
            loop {
                let text = signaling.recv_text()?;
                let (_, incoming) = rpc.on_text(&text);
                if incoming.contains(&Incoming::LoginExpired) {
                    return Err(Error::Protocol("the signaling service does not accept this login".into()));
                }
                if incoming.contains(&Incoming::TurnAnswered) {
                    return Ok(early);
                }
                early.push(text);
            }
        })?;

        let identity = Identity {
            xuid: xuid.to_string(),
            connection_id,
            nether_net_id: publish.nether_net_id,
            pmsg_id: token.pmsg_id,
            subscription_id: uuid_v4(random()?),
        };
        self.publish(publish, &identity)?;
        Ok((Link { rta, signaling, identity, device_generation: self.auth.device_generation() }, early))
    }

    /// Two threads read the sockets and one writes. They end when the sockets close.
    fn start_link_threads(&self, number: u64, link: &Link) -> Sender<String> {
        type Wrap = fn(u64, String) -> Event;
        let readers: [(&Arc<dyn Socket>, Wrap); 2] = [
            (&link.rta, |link, text| Event::RtaText { link, text }),
            (&link.signaling, |link, text| Event::SignalText { link, text }),
        ];
        for (socket, wrap) in readers {
            let (tools, socket) = (self.clone(), socket.clone());
            thread::spawn(move || {
                while let Ok(text) = socket.recv_text() {
                    tools.event(wrap(number, text));
                }
                tools.event(Event::LinkLost { link: number });
            });
        }
        let (outgoing, texts) = channel::<String>();
        let (tools, socket) = (self.clone(), link.signaling.clone());
        thread::spawn(move || {
            for text in texts {
                if socket.send_text(&text).is_err() {
                    return tools.event(Event::LinkLost { link: number });
                }
            }
        });
        outgoing
    }
}

/// Runs `work`, and closes `socket` to end it when it takes longer than `limit`.
fn limited<T>(socket: &Arc<dyn Socket>, limit: Duration, work: impl FnOnce() -> Result<T>) -> Result<T> {
    let (done, finished) = channel::<()>();
    let watched = socket.clone();
    thread::spawn(move || {
        if finished.recv_timeout(limit) == Err(RecvTimeoutError::Timeout) {
            watched.close();
        }
    });
    let result = work();
    drop(done);
    result
}

/// Ids and nonces need random numbers. The first one is drawn here, so a broken system fails early.
fn random_maker(shape: fn([u8; 16]) -> String) -> Result<Box<dyn FnMut() -> String + Send>> {
    let mut last = random::<16>()?;
    Ok(Box::new(move || {
        if let Ok(new) = random() {
            last = new;
        } else {
            // Never seen on Windows 10 and later. A changed number is still better than a repeated one.
            last = u128::from_le_bytes(last).wrapping_add(1).to_le_bytes();
        }
        shape(last)
    }))
}

fn uuid_maker() -> Result<Box<dyn FnMut() -> String + Send>> {
    random_maker(uuid_v4)
}

fn nonce_maker() -> Result<Box<dyn FnMut() -> String + Send>> {
    random_maker(|bytes| hex(&bytes[..8]))
}

/// The line to log for a failed sign-in: each different error once, then quiet until it changes.
fn sign_in_note(last: &mut Option<String>, error: &Error) -> Option<String> {
    let text = error.to_string();
    if last.as_deref() == Some(text.as_str()) {
        return None;
    }
    *last = Some(text.clone());
    Some(format!("Signing in failed: {text}. Trying again every {} seconds.", START_RETRY.as_secs()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;
    use crate::auth::fake::{TempDir, login, services};
    use crate::json::{Json, obj, s};
    use crate::net::Request;
    use crate::net::fake::{FakeConnector, FakeHttp, FakeSocket};
    use std::io::{Read, Write};
    use std::net::TcpListener;

    const MEMBERS: &str = r#"{"members":{"0":{"constants":{"system":{"xuid":"2535"}}}}}"#;
    const SESSIONS: &str = "https://sessiondirectory.xboxlive.com/serviceconfigs/";

    fn reply(text: &str) -> Option<String> {
        if text.contains("/connections/") {
            return Some(r#"[1,1,0,7,{"ConnectionId":"CONN"}]"#.into());
        }
        let json = Json::parse(text).ok()?;
        let wanted = ["Signaling_TurnAuth_v1_0", "System_Ping_v1_0"].contains(&json.get("method")?.str()?);
        wanted.then(|| format!(r#"{{"id":"{}","result":{{}}}}"#, json.get("id").unwrap().str().unwrap()))
    }

    /// A Minecraft server that is named "World" and accepts every join.
    fn minecraft_server() -> SocketAddr {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        thread::spawn(move || {
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                let mut part = [0; 65536];
                let read = stream.read(&mut part).unwrap_or(0);
                let body = if part[..read].starts_with(b"POST") {
                    "v=0 answer"
                } else {
                    r#"{"name":"Server","protocol":2259,"version":"1.26.70","level":"World","players":0,"maxPlayers":10,"gameType":0}"#
                };
                let _ = write!(stream, "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{body}", body.len());
            }
        });
        addr
    }

    struct Bench {
        http: Arc<FakeHttp>,
        connector: Arc<FakeConnector>,
        handle: BotHandle,
        result: Receiver<Result<Finish>>,
        _dir: TempDir,
    }

    fn start(http: FakeHttp) -> Bench {
        let (http, dir) = (Arc::new(http), TempDir::new());
        let auth = Arc::new(Auth::new(http.clone(), login(), dir.0.clone()).unwrap());
        let connector = Arc::new(FakeConnector { reply, sockets: Mutex::default() });
        let bot = Bot::new(auth, minecraft_server(), BotSettings::default(), http.clone(), connector.clone());
        let handle = bot.handle();
        let (tx, result) = channel();
        thread::spawn(move || tx.send(bot.run()));
        Bench { http, connector, handle, result, _dir: dir }
    }

    fn xbox() -> FakeHttp {
        let http = services();
        for (route, body) in [
            ("PUT https://sessiondirectory.xboxlive.com/", MEMBERS),
            ("GET https://sessiondirectory.xboxlive.com/", MEMBERS),
            ("POST https://sessiondirectory.xboxlive.com/handles", "{}"),
            ("POST https://userpresence.xboxlive.com/", ""),
            ("GET https://privacy.xboxlive.com/", r#"{"settings":[]}"#),
            ("GET https://peoplehub.xboxlive.com/", ""),
        ] {
            http.add(route, 200, body, &[]);
        }
        http
    }

    fn eventually<T>(what: &str, limit: u64, mut check: impl FnMut() -> Option<T>) -> T {
        let start = Instant::now();
        loop {
            if let Some(found) = check() {
                return found;
            }
            assert!(start.elapsed() < Duration::from_secs(limit), "never: {what}");
            thread::sleep(Duration::from_millis(5));
        }
    }

    impl Bench {
        fn socket(&self, start: &str, index: usize) -> Arc<FakeSocket> {
            eventually(start, 9, || {
                self.connector.sockets.lock().unwrap().iter().filter(|s| s.url.starts_with(start)).nth(index).cloned()
            })
        }

        /// Waits until the bot asks who is in the session, which it does right after it goes online.
        fn wait_online(&self) {
            eventually("online", 5, || self.http.sent_to(SESSIONS).iter().any(|r| r.method == "GET").then_some(()));
        }

        fn put_with(&self, text: &str) -> Option<Request> {
            self.http.sent_to(SESSIONS).into_iter().find(|r| std::str::from_utf8(&r.body).unwrap().contains(text))
        }
    }

    #[test]
    fn a_join_travels_end_to_end() {
        let b = start(xbox());
        b.wait_online();
        assert!(b.socket("wss://rta.", 0).headers.contains(&("Authorization".into(), "XBL3.0 x=UHS;XBLTOKEN".into())));
        let first = b.put_with(r#""hostName":"World""#).unwrap();
        let body = String::from_utf8(first.body).unwrap();
        assert!(body.contains(r#""connection":"CONN""#) && body.contains(r#""PmsgId":"PM""#) && body.contains(r#""ownerId":"2535""#));

        let inner = obj(vec![("method", s("Signaling_WebRtc_v1_0")), ("params", obj(vec![("message", s("CONNECTREQUEST 42 v=0\r\n"))]))]);
        let message = obj(vec![("From", s("FRIEND")), ("Message", s(inner.to_string())), ("Id", s("m"))]);
        let frame = obj(vec![("method", s("Signaling_ReceiveMessage_v1_0")), ("id", s("r")), ("params", message)]);
        let signaling = b.socket("wss://signal.", 0);
        signaling.push(&frame.to_string());
        let answer = eventually("an answer", 3, || signaling.sent().into_iter().find(|t| t.contains("CONNECTRESPONSE 42 v=0 answer")));
        assert_eq!(Json::parse(&answer).unwrap().need_str(&["params", "toPlayerId"]).unwrap(), "FRIEND");
        b.handle.stop();
    }

    #[test]
    fn a_lost_socket_closes_the_other_and_reconnects() {
        let b = start(xbox());
        b.wait_online();
        let (rta, signaling) = (b.socket("wss://rta.", 0), b.socket("wss://signal.", 0));
        signaling.close();
        eventually("both closed", 2, || rta.is_closed().then_some(()));
        assert!(b.socket("wss://rta.", 1).url.contains("xboxlive"));
        assert!(b.socket("wss://signal.", 1).url.contains("minecraft-services"));
        b.handle.stop();
    }

    #[test]
    fn stop_closes_the_session_and_returns() {
        let b = start(xbox());
        b.wait_online();
        let start = Instant::now();
        b.handle.stop();
        assert_eq!(b.result.recv_timeout(Duration::from_secs(6)).unwrap().unwrap(), Finish::Stopped);
        assert!(start.elapsed() < Duration::from_secs(5));
        assert!(b.put_with(r#""closed":true"#).is_some());
        assert!(b.socket("wss://rta.", 0).is_closed() && b.socket("wss://signal.", 0).is_closed());
    }

    #[test]
    fn new_settings_reach_the_listing() {
        let b = start(xbox());
        b.wait_online();
        b.handle.change_settings(BotSettings { host_name: Some("New name".into()), ..BotSettings::default() });
        eventually("new name", 3, || b.put_with(r#""hostName":"New name""#));
        assert_eq!(b.connector.sockets.lock().unwrap().len(), 2);
        b.handle.stop();
    }

    #[test]
    fn revoked_login_ends_the_bot() {
        let http = FakeHttp::new(vec![("POST https://login.live.com/", 400, r#"{"error":"invalid_grant"}"#), ("GET ", 200, "")]);
        let b = start(http);
        assert_eq!(b.result.recv_timeout(Duration::from_secs(3)).unwrap().unwrap(), Finish::SignInAgain);
    }

    #[test]
    fn changed_sign_in_error_is_logged_again() {
        let mut last = None;
        let net = Error::Net("no DNS".into());
        assert!(sign_in_note(&mut last, &net).unwrap().contains("no DNS"));
        assert_eq!(sign_in_note(&mut last, &net), None, "the same error once only");
        assert!(sign_in_note(&mut last, &Error::Http { status: 503, code: String::new() }).unwrap().contains("503"));
        assert!(sign_in_note(&mut last, &net).is_some(), "a change back is news too");
    }

    #[test]
    fn stop_does_not_wait_for_a_silent_network() {
        struct Silent;
        impl Http for Silent {
            fn send(&self, _: &Request) -> Result<crate::net::Response> {
                thread::sleep(Duration::from_secs(8));
                Err(Error::Net("the server did not answer in time".into()))
            }
        }
        let (http, dir) = (Arc::new(Silent), TempDir::new());
        let auth = Arc::new(Auth::new(http.clone(), login(), dir.0.clone()).unwrap());
        let connector = Arc::new(FakeConnector { reply, sockets: Mutex::default() });
        let bot = Bot::new(auth, minecraft_server(), BotSettings::default(), http, connector);
        let handle = bot.handle();
        let (tx, result) = channel();
        thread::spawn(move || tx.send(bot.run()));
        thread::sleep(Duration::from_millis(100));
        handle.stop();
        assert_eq!(result.recv_timeout(Duration::from_secs(2)).unwrap().unwrap(), Finish::Stopped);
    }

    #[test]
    fn stop_works_while_the_internet_is_down() {
        let b = start(FakeHttp::default());
        thread::sleep(Duration::from_millis(100));
        b.handle.stop();
        assert_eq!(b.result.recv_timeout(Duration::from_secs(1)).unwrap().unwrap(), Finish::Stopped);
    }

    #[test]
    fn a_silent_service_does_not_block_connecting_forever() {
        let connector = FakeConnector { reply: |_| None, sockets: Mutex::default() };
        let socket = connector.connect("wss://silent.example/", &[]).unwrap();
        let start = Instant::now();
        assert!(limited(&socket, Duration::from_millis(50), || socket.recv_text()).is_err());
        assert!(start.elapsed() < Duration::from_secs(2));
    }
}
