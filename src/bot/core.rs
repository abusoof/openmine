//! Every decision of the bot, without any input or output: an event goes in, actions come out.

use super::friends::FriendReport;
use super::rpc::{Incoming, Rpc};
use super::rta::{self, RtaEvent};
use super::session::{Listing, sync_nonces};
use super::signal::{self, Offer, Offers, Player};
use crate::bds::{JoinFailure, Status};
use crate::error::{Error, Result};
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::time::{Duration, Instant};

const fn secs(n: u64) -> Duration {
    Duration::from_secs(n)
}

/// How soon a server that did not answer is asked again.
const SERVER_RETRY: Duration = secs(5);
const PUBLISH_RETRY: Duration = secs(20);
/// This many refused updates in a row mean that the link itself is bad.
const MAX_REFUSALS: u32 = 3;
/// Waits between connection attempts. The last one repeats.
const BACKOFF: [Duration; 4] = [secs(5), secs(15), secs(30), secs(60)];
/// After this long online, the next loss starts with the first wait again.
const STABLE: Duration = secs(120);
/// A link older than this may be replaced at once, without a wait.
const SETTLED: Duration = secs(60);
/// A link that dies sooner may have died because Xbox no longer accepts its tokens.
const YOUNG: Duration = secs(300);
const CONNECT_LIMIT: Duration = secs(120);
const FIRST_PING: Duration = secs(30);
const PING_EVERY: Duration = secs(50);
const PONG_LIMIT: Duration = secs(20);
/// The friends list channel can die without closing, and Xbox then drops the world from the
/// list while every update still succeeds. So it is asked something this often.
const RTA_PROBE_EVERY: Duration = secs(90);
const RTA_ANSWER_LIMIT: Duration = secs(30);
/// Probe numbers start here, above the numbers the first subscriptions use.
const FIRST_RTA_SEQ: i64 = 100;
const FRIENDS_EVERY: Duration = secs(60);
const RETRY_PRESENCE: Duration = secs(60);
const MIN_UPDATE_SECONDS: u64 = 20;
/// A session holds 30 members, and players stay in it for a while after they leave.
const ROTATE_AT: usize = 28;
const CLOSE_OLD_AFTER: Duration = secs(30);
const MAX_RELAYS: usize = 8;
const MAX_QUEUE: usize = 32;
/// Joins of one sender that may wait or run at once, so one player cannot crowd out the rest.
const PER_SENDER: usize = 4;

pub enum Event {
    Start,
    Tick,
    /// Connecting and the first publish have finished.
    Online { link: u64, result: Result<()> },
    /// One of the two sockets closed.
    LinkLost { link: u64 },
    SignalText { link: u64, text: String },
    RtaText { link: u64, text: String },
    /// The answer to `AskServer`.
    Status(Result<Status>),
    /// The accounts in the session after `Publish`.
    Published(Result<Vec<String>>),
    /// The answer to `FetchMembers`.
    Members(Result<Vec<String>>),
    /// The answer to `Relay`.
    Answered { sender: String, id: String, result: std::result::Result<String, JoinFailure> },
    FriendsDone(Result<FriendReport>),
    PresenceDone(Result<u64>),
    /// Xbox gave this device a new token, and wants a new connection with it.
    /// The device login was renewed while link `link` was in use.
    LoginRenewed { link: u64 },
    Settings(BotSettings),
    Stop,
}

pub enum Action {
    /// `fresh_login` means that the cached tokens must not be used again.
    Connect { link: u64, publish: Publish, fresh_login: bool },
    Disconnect,
    AskServer,
    Publish(Publish),
    FetchMembers { session_id: String },
    Relay(Offer),
    SendSignalText(String),
    SendRtaText(String),
    AcceptFriends,
    SetPresence,
    CloseSession { session_id: String, hide: bool },
    Log(String),
    /// The server answered this player's join. Whether it lets them in shows in its own log.
    Relayed { gamertag: String, xuid: String },
    Finish(Finish),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Publish {
    pub session_id: String,
    pub listing: Listing,
    pub nonces: BTreeMap<String, String>,
    pub nether_net_id: u64,
    /// Also make this session the account's activity.
    pub new_activity: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Finish {
    Stopped,
    SignInAgain,
}

/// What the user can change while the bot runs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BotSettings {
    /// `None` takes the name from the server.
    pub host_name: Option<String>,
    pub world_name: Option<String>,
    /// Never below 20: Xbox limits how often this may happen.
    pub update_seconds: u64,
    pub accept_friends: bool,
    pub allow_ipv6: bool,
    pub hide_old_sessions: bool,
}

impl Default for BotSettings {
    fn default() -> BotSettings {
        BotSettings {
            host_name: None,
            world_name: None,
            update_seconds: 60,
            accept_friends: true,
            allow_ipv6: false,
            hide_old_sessions: true,
        }
    }
}

impl BotSettings {
    fn checked(mut self) -> BotSettings {
        self.update_seconds = self.update_seconds.clamp(MIN_UPDATE_SECONDS, 3600);
        self
    }
}

pub struct CoreSeed {
    pub settings: BotSettings,
    pub own_xuid: String,
    pub gamertag: String,
    pub nether_net_id: u64,
    pub make_nonce: Box<dyn FnMut() -> String + Send>,
    pub make_uuid: Box<dyn FnMut() -> String + Send>,
}

#[derive(Clone, Copy)]
enum Phase {
    /// The server has never answered, so there is nothing to show.
    Waiting,
    Offline { retry_at: Instant },
    Connecting { since: Instant },
    Online { since: Instant },
    Finished,
}

/// The publish that is running.
struct Publishing {
    link: u64,
    session_id: String,
    new_activity: bool,
}

pub struct Core {
    settings: BotSettings,
    own_xuid: String,
    gamertag: String,
    nether_net_id: u64,
    make_nonce: Box<dyn FnMut() -> String + Send>,
    rpc: Rpc,

    phase: Phase,
    link: u64,
    failures: usize,
    distrust_login: bool,

    status: Option<Status>,
    asking: bool,
    ask_at: Option<Instant>,
    server_down: bool,

    session_id: String,
    nonces: BTreeMap<String, String>,
    /// The session has not been made the account's activity yet.
    activity_due: bool,
    publishing: Option<Publishing>,
    publish_again: bool,
    publish_failed: bool,
    /// Refused updates in a row on this link.
    refusals: u32,
    /// The session id of the member question that is open.
    fetching: Option<String>,
    fetch_again: bool,
    closing: Vec<(Instant, String)>,

    ping_at: Option<Instant>,
    pong_by: Option<Instant>,
    rta_seq: i64,
    /// The number of the probe that is not answered yet.
    rta_probe: Option<i64>,
    rta_probe_at: Option<Instant>,
    rta_answer_by: Option<Instant>,
    friends_at: Option<Instant>,
    friends_not_before: Option<Instant>,
    friends_busy: bool,
    friends_failed: bool,
    list_full: bool,
    /// Gamertags whose failed or refused friend request was already logged this run.
    friends_noted: HashSet<String>,
    presence_at: Option<Instant>,
    presence_busy: bool,

    offers: Offers,
    queue: VecDeque<Offer>,
    relaying: HashMap<(String, String), Option<Player>>,
}

impl Core {
    pub fn new(seed: CoreSeed) -> Core {
        let mut rpc = Rpc::new(seed.make_uuid);
        Core {
            settings: seed.settings.checked(),
            own_xuid: seed.own_xuid,
            gamertag: seed.gamertag,
            nether_net_id: seed.nether_net_id,
            make_nonce: seed.make_nonce,
            session_id: rpc.uuid(),
            rpc,
            phase: Phase::Waiting,
            link: 0,
            failures: 0,
            distrust_login: false,
            status: None,
            asking: false,
            ask_at: None,
            server_down: false,
            nonces: BTreeMap::new(),
            activity_due: true,
            publishing: None,
            publish_again: false,
            publish_failed: false,
            refusals: 0,
            fetching: None,
            fetch_again: false,
            closing: Vec::new(),
            ping_at: None,
            pong_by: None,
            rta_seq: FIRST_RTA_SEQ,
            rta_probe: None,
            rta_probe_at: None,
            rta_answer_by: None,
            friends_at: None,
            friends_not_before: None,
            friends_busy: false,
            friends_failed: false,
            list_full: false,
            friends_noted: HashSet::new(),
            presence_at: None,
            presence_busy: false,
            offers: Offers::default(),
            queue: VecDeque::new(),
            relaying: HashMap::new(),
        }
    }

    pub fn on(&mut self, now: Instant, event: Event) -> Vec<Action> {
        let mut out = Vec::new();
        if !matches!(self.phase, Phase::Finished) {
            self.handle(now, event, &mut out);
            self.run_timers(now, &mut out);
        }
        out
    }

    /// When `on` must be called again, with `Tick`, if nothing else happens.
    pub fn next_deadline(&self) -> Option<Instant> {
        let mut times = vec![self.ask_at.filter(|_| !self.asking), self.closing.iter().map(|(at, _)| *at).min()];
        match self.phase {
            Phase::Finished => return None,
            Phase::Waiting => {}
            Phase::Offline { retry_at } => times.push(Some(retry_at)),
            Phase::Connecting { since } => times.push(Some(since + CONNECT_LIMIT)),
            Phase::Online { .. } => times.extend([
                self.ping_at,
                self.pong_by,
                self.friends_due(),
                self.presence_at.filter(|_| !self.presence_busy),
                self.offers.next_deadline(),
            ]),
        }
        times.into_iter().flatten().min()
    }

    fn friends_due(&self) -> Option<Instant> {
        let at = self.friends_at.filter(|_| self.settings.accept_friends && !self.friends_busy)?;
        Some(self.friends_not_before.map_or(at, |limit| at.max(limit)))
    }

    /// Whether the world stands in the friends list now.
    pub fn is_online(&self) -> bool {
        matches!(self.phase, Phase::Online { .. })
    }

    fn handle(&mut self, now: Instant, event: Event, out: &mut Vec<Action>) {
        if let Some(reason) = revoked(&event) {
            out.push(Action::Log(format!("The account must sign in again: {reason}")));
            return self.finish(Finish::SignInAgain, out);
        }
        match event {
            Event::Start => self.ask_at = Some(now),
            Event::Tick => {}
            Event::Online { link, result } => {
                if link != self.link || !matches!(self.phase, Phase::Connecting { .. }) {
                    return;
                }
                match result {
                    Ok(()) => self.go_online(now, out),
                    Err(e) => {
                        self.distrust_login |= is_refusal(&e);
                        self.lose_link(now, &e.to_string(), out);
                    }
                }
            }
            Event::LinkLost { link } => {
                if link == self.link && self.is_online() {
                    self.lose_link(now, "the connection to Xbox was lost", out);
                }
            }
            Event::SignalText { link, text } => {
                if link == self.link && self.is_online() {
                    self.on_signal_text(now, &text, out);
                }
            }
            Event::RtaText { link, text } => {
                if link == self.link && self.is_online() {
                    match rta::parse(&text) {
                        RtaEvent::FriendRequest => self.friends_at = Some(now),
                        RtaEvent::SessionChanged => self.fetch_members(out),
                        RtaEvent::Answered { seq, sub } if Some(seq) == self.rta_probe => {
                            (self.rta_probe, self.rta_answer_by) = (None, None);
                            // The probe made a second friends subscription; it is not needed.
                            if let Some(sub) = sub {
                                self.rta_seq += 1;
                                out.push(Action::SendRtaText(rta::unsubscribe(self.rta_seq, sub)));
                            }
                        }
                        RtaEvent::ConnectionId(_) | RtaEvent::Answered { .. } | RtaEvent::Other => {}
                    }
                }
            }
            Event::Status(result) => self.on_status(now, result, out),
            Event::Published(result) => self.on_published(now, result, out),
            Event::Members(result) => {
                let asked = self.fetching.take();
                if let Ok(members) = result
                    && asked.as_ref() == Some(&self.session_id)
                {
                    self.on_members(now, &members, out);
                }
                if std::mem::take(&mut self.fetch_again) && self.is_online() {
                    self.fetch_members(out);
                }
            }
            Event::Answered { sender, id, result } => self.on_answered(sender, id, result, out),
            Event::FriendsDone(result) => self.on_friends(now, result, out),
            Event::PresenceDone(result) => {
                self.presence_busy = false;
                self.presence_at = Some(now + result.map_or(RETRY_PRESENCE, secs));
            }
            Event::LoginRenewed { link } => {
                if link == self.link && self.is_online() {
                    self.replace_link(now, "Xbox wants a new connection", out);
                }
            }
            Event::Settings(settings) => {
                let before = self.listing();
                self.settings = settings.checked();
                let soonest = now + secs(self.settings.update_seconds);
                self.ask_at = self.ask_at.map(|at| at.min(soonest));
                if self.listing() != before {
                    self.publish(out);
                }
            }
            Event::Stop => {
                if self.is_online() {
                    self.closing.push((now, self.session_id.clone()));
                }
                for (_, session_id) in self.closing.drain(..) {
                    out.push(Action::CloseSession { session_id, hide: true });
                }
                self.finish(Finish::Stopped, out);
            }
        }
    }

    fn finish(&mut self, how: Finish, out: &mut Vec<Action>) {
        self.phase = Phase::Finished;
        out.extend([Action::Disconnect, Action::Finish(how)]);
    }

    fn run_timers(&mut self, now: Instant, out: &mut Vec<Action>) {
        let due = |at: Option<Instant>| at.is_some_and(|at| at <= now);
        if matches!(self.phase, Phase::Finished) {
            return;
        }
        if !self.asking && due(self.ask_at) {
            self.asking = true;
            out.push(Action::AskServer);
        }
        let hide = self.settings.hide_old_sessions;
        for (_, session_id) in self.closing.extract_if(.., |(at, _)| *at <= now) {
            out.push(Action::CloseSession { session_id, hide });
        }
        match self.phase {
            Phase::Offline { retry_at } if retry_at <= now => self.connect(now, out),
            Phase::Connecting { since } if since + CONNECT_LIMIT <= now => {
                self.lose_link(now, "connecting to Xbox took too long", out);
            }
            Phase::Online { .. } => {
                if due(self.pong_by) {
                    return self.lose_link(now, "Xbox stopped answering", out);
                }
                if due(self.ping_at) {
                    out.push(Action::SendSignalText(self.rpc.ping()));
                    self.ping_at = Some(now + PING_EVERY);
                    self.pong_by = Some(now + PONG_LIMIT);
                }
                if due(self.rta_answer_by) {
                    return self.lose_link(now, "Xbox stopped answering on the friends list channel", out);
                }
                if due(self.rta_probe_at) {
                    self.rta_seq += 1;
                    self.rta_probe = Some(self.rta_seq);
                    out.push(Action::SendRtaText(rta::probe(self.rta_seq, &self.own_xuid)));
                    self.rta_probe_at = Some(now + RTA_PROBE_EVERY);
                    self.rta_answer_by = Some(now + RTA_ANSWER_LIMIT);
                }
                if due(self.friends_due()) {
                    self.friends_busy = true;
                    self.friends_at = None;
                    out.push(Action::AcceptFriends);
                }
                if !self.presence_busy && due(self.presence_at) {
                    self.presence_busy = true;
                    out.push(Action::SetPresence);
                }
                for offer in self.offers.due(now, self.settings.allow_ipv6) {
                    self.enqueue(offer);
                }
                self.relay_next(out);
            }
            _ => {}
        }
    }

    // ---- the connection to Xbox

    fn connect(&mut self, now: Instant, out: &mut Vec<Action>) {
        let Some(listing) = self.listing() else { return };
        self.link += 1;
        self.phase = Phase::Connecting { since: now };
        let publish = Publish {
            session_id: self.session_id.clone(),
            listing,
            nonces: self.nonces.clone(),
            nether_net_id: self.nether_net_id,
            new_activity: true,
        };
        let fresh_login = std::mem::take(&mut self.distrust_login);
        out.push(Action::Connect { link: self.link, publish, fresh_login });
    }

    fn go_online(&mut self, now: Instant, out: &mut Vec<Action>) {
        self.phase = Phase::Online { since: now };
        self.activity_due = false;
        self.publish_failed = false;
        self.refusals = 0;
        // A publish of the old connection may still arrive and must not be the last one.
        self.publish_again = self.publishing.is_some();
        self.ping_at = Some(now + FIRST_PING);
        self.pong_by = None;
        self.rta_probe_at = Some(now + RTA_PROBE_EVERY);
        (self.rta_probe, self.rta_answer_by) = (None, None);
        self.friends_at = Some(now);
        self.presence_at = Some(now);
        out.push(Action::Log(format!("The world is now in the friends list of {}.", self.gamertag)));
        self.fetch_members(out);
    }

    fn lose_link(&mut self, now: Instant, why: &str, out: &mut Vec<Action>) {
        self.drop_link(now);
        if matches!(self.phase, Phase::Online { since } if now.duration_since(since) >= STABLE) {
            self.failures = 0;
        }
        let wait = BACKOFF[self.failures.min(BACKOFF.len() - 1)];
        self.failures += 1;
        self.phase = Phase::Offline { retry_at: now + wait };
        out.push(Action::Log(format!("Not in the friends list: {why}. Trying again in {} seconds.", wait.as_secs())));
        out.push(Action::Disconnect);
    }

    /// Reconnects at once. A link that is this young would make a loop, so it waits like a lost one.
    fn replace_link(&mut self, now: Instant, why: &str, out: &mut Vec<Action>) {
        if matches!(self.phase, Phase::Online { since } if now.duration_since(since) < SETTLED) {
            return self.lose_link(now, why, out);
        }
        self.drop_link(now);
        out.push(Action::Log(format!("Connecting again: {why}.")));
        out.push(Action::Disconnect);
        self.connect(now, out);
    }

    fn drop_link(&mut self, now: Instant) {
        self.distrust_login |= matches!(self.phase, Phase::Online { since } if now.duration_since(since) < YOUNG);
        (self.ping_at, self.pong_by) = (None, None);
        (self.rta_probe, self.rta_probe_at, self.rta_answer_by) = (None, None, None);
        self.offers = Offers::default();
        self.queue.clear();
    }

    fn on_signal_text(&mut self, now: Instant, text: &str, out: &mut Vec<Action>) {
        let (replies, incoming) = self.rpc.on_text(text);
        out.extend(replies.into_iter().map(Action::SendSignalText));
        for message in incoming {
            match message {
                Incoming::Signal { from, raw } => {
                    if let Some(signal) = signal::parse(&raw) {
                        self.offers.on_signal(now, &from, signal);
                    }
                }
                Incoming::PingAnswered => self.pong_by = None,
                Incoming::TurnAnswered => {}
                Incoming::LoginExpired => return self.replace_link(now, "Xbox no longer knows this login", out),
            }
        }
    }

    // ---- joins

    /// Queues a finished offer. One sender gets at most `PER_SENDER` places, a repeated
    /// connection id replaces the waiting one, and one that is being relayed is dropped.
    fn enqueue(&mut self, offer: Offer) {
        let key = (offer.sender.clone(), offer.id.clone());
        if self.relaying.contains_key(&key) {
            return;
        }
        if let Some(same) = self.queue.iter_mut().find(|o| o.sender == key.0 && o.id == key.1) {
            *same = offer;
            return;
        }
        if self.queue.iter().filter(|o| o.sender == offer.sender).count() >= PER_SENDER
            && let Some(oldest) = self.queue.iter().position(|o| o.sender == offer.sender)
        {
            self.queue.remove(oldest);
        }
        self.queue.push_back(offer);
        while self.queue.len() > MAX_QUEUE {
            self.queue.pop_front();
        }
    }

    fn relay_next(&mut self, out: &mut Vec<Action>) {
        while self.relaying.len() < MAX_RELAYS {
            let busy = |sender: &str| self.relaying.keys().filter(|(s, _)| s == sender).count() >= PER_SENDER;
            let Some(next) = self.queue.iter().position(|o| !busy(&o.sender)) else { return };
            let Some(offer) = self.queue.remove(next) else { return };
            let player = signal::claimed_player(&offer.sdp);
            self.relaying.insert((offer.sender.clone(), offer.id.clone()), player);
            out.push(Action::Relay(offer));
        }
    }

    fn on_answered(&mut self, sender: String, id: String, result: std::result::Result<String, JoinFailure>, out: &mut Vec<Action>) {
        let key = (sender, id);
        let Some(player) = self.relaying.remove(&key) else { return };
        let (sender, id) = key;
        let who = player.as_ref().map_or_else(|| "a player".to_string(), |p| format!("{} ({})", p.gamertag, p.xuid));
        if result.is_ok()
            && let Some(p) = player
        {
            out.push(Action::Relayed { gamertag: p.gamertag, xuid: p.xuid });
        }
        let (raw, line) = match result {
            // The manager reads this line to learn who joined.
            Ok(sdp) => (signal::answer(&id, &sdp), format!("Relayed bedrock client {who} to target server.")),
            Err(JoinFailure::Unreachable) => {
                (signal::error(&id, signal::SERVER_UNREACHABLE), format!("{who} could not join: the Minecraft server is not running."))
            }
            Err(JoinFailure::Refused(why)) => (signal::error(&id, signal::SERVER_REFUSED), format!("{who} could not join: {why}.")),
        };
        if self.is_online() {
            out.push(Action::SendSignalText(self.rpc.send_signal(&sender, self.nether_net_id, &raw)));
        }
        out.push(Action::Log(line));
    }

    // ---- the listing

    fn listing(&self) -> Option<Listing> {
        let mut status = self.status.clone()?;
        if let Some(name) = &self.settings.host_name {
            status.level.clone_from(name);
        }
        if let Some(name) = &self.settings.world_name {
            status.name.clone_from(name);
        }
        Some(Listing::from_status(&status, &self.gamertag))
    }

    fn on_status(&mut self, now: Instant, result: Result<Status>, out: &mut Vec<Action>) {
        self.asking = false;
        match result {
            Ok(status) => {
                self.ask_at = Some(now + secs(self.settings.update_seconds));
                if std::mem::take(&mut self.server_down) {
                    out.push(Action::Log("The Minecraft server answers again.".into()));
                }
                self.status = Some(status);
                match self.phase {
                    Phase::Waiting => self.connect(now, out),
                    _ => self.publish(out),
                }
            }
            Err(e) => {
                self.ask_at = Some(now + SERVER_RETRY);
                if !std::mem::replace(&mut self.server_down, true) {
                    out.push(Action::Log(format!("The Minecraft server does not answer: {e}")));
                }
            }
        }
    }

    /// Publishes now, or after the publish that is already running.
    fn publish(&mut self, out: &mut Vec<Action>) {
        let Some(listing) = self.listing().filter(|_| self.is_online()) else { return };
        if self.publishing.is_some() {
            self.publish_again = true;
            return;
        }
        self.publishing = Some(Publishing { link: self.link, session_id: self.session_id.clone(), new_activity: self.activity_due });
        out.push(Action::Publish(Publish {
            session_id: self.session_id.clone(),
            listing,
            nonces: self.nonces.clone(),
            nether_net_id: self.nether_net_id,
            new_activity: self.activity_due,
        }));
    }

    fn on_published(&mut self, now: Instant, result: Result<Vec<String>>, out: &mut Vec<Action>) {
        let Some(asked) = self.publishing.take() else { return };
        let again = std::mem::take(&mut self.publish_again);
        match result {
            Ok(members) => {
                self.publish_failed = false;
                self.refusals = 0;
                if asked.session_id == self.session_id {
                    if asked.new_activity {
                        self.activity_due = false;
                    }
                    self.on_members(now, &members, out);
                }
            }
            // It says nothing about the link that is open now.
            Err(_) if asked.link != self.link => {}
            Err(e) => {
                self.ask_at = self.ask_at.map(|at| at.min(now + PUBLISH_RETRY));
                if !std::mem::replace(&mut self.publish_failed, true) {
                    out.push(Action::Log(format!("Updating the friends list entry failed: {e}")));
                }
                if is_refusal(&e) && self.is_online() {
                    self.refusals += 1;
                    let login_refused = matches!(e, Error::Http { status: 401 | 403, .. });
                    if login_refused || self.refusals >= MAX_REFUSALS {
                        self.distrust_login = true;
                        self.lose_link(now, "Xbox refuses the updates", out);
                    }
                }
                return;
            }
        }
        if again && self.publishing.is_none() {
            self.publish(out);
        }
    }

    fn fetch_members(&mut self, out: &mut Vec<Action>) {
        if self.fetching.is_some() {
            self.fetch_again = true;
            return;
        }
        self.fetching = Some(self.session_id.clone());
        out.push(Action::FetchMembers { session_id: self.session_id.clone() });
    }

    fn on_members(&mut self, now: Instant, members: &[String], out: &mut Vec<Action>) {
        if !self.is_online() {
            return;
        }
        if members.len() >= ROTATE_AT {
            let old = std::mem::replace(&mut self.session_id, self.rpc.uuid());
            self.closing.push((now + CLOSE_OLD_AFTER, old));
            self.nonces.clear();
            self.activity_due = true;
            out.push(Action::Log("The friends list entry is almost full, so a new one replaces it.".into()));
            self.publish(out);
        } else if sync_nonces(&mut self.nonces, members, &self.own_xuid, &mut *self.make_nonce) {
            self.publish(out);
        }
    }

    // ---- friends

    fn on_friends(&mut self, now: Instant, result: Result<FriendReport>, out: &mut Vec<Action>) {
        self.friends_busy = false;
        let next = now + FRIENDS_EVERY;
        // A request that arrived while this round ran must not wait a minute.
        self.friends_at = Some(self.friends_at.map_or(next, |at| at.min(next)));
        match result {
            Ok(report) => {
                self.friends_failed = false;
                for gamertag in &report.added {
                    out.push(Action::Log(format!("Added {gamertag} as a friend.")));
                }
                for (gamertag, status) in &report.failed {
                    if !self.friends_noted.insert(gamertag.clone()) {
                        continue;
                    }
                    out.push(Action::Log(format!("{gamertag} could not be added as a friend (HTTP {status}). Trying again in a minute.")));
                }
                for gamertag in &report.refused {
                    if !self.friends_noted.insert(gamertag.clone()) {
                        continue;
                    }
                    out.push(Action::Log(format!("{gamertag} cannot be a friend: the privacy settings of that account do not allow it.")));
                }
                if report.list_full && !self.list_full {
                    out.push(Action::Log("The friends list of this account is full.".into()));
                }
                self.list_full = report.list_full;
                self.friends_not_before = report.retry_after.map(|wait| now + secs(wait.min(3600)));
            }
            Err(e) => {
                if !std::mem::replace(&mut self.friends_failed, true) {
                    out.push(Action::Log(format!("Reading the friend requests failed: {e}")));
                }
            }
        }
    }
}

/// Xbox understood the request and said no. A busy or broken service does not count: there,
/// signing in again would only add to its work.
fn is_refusal(error: &Error) -> bool {
    match error {
        Error::Http { status, .. } => (400..500).contains(status) && *status != 429,
        Error::Protocol(_) => true,
        _ => false,
    }
}

/// Why the saved login no longer works, if this event says so.
fn revoked(event: &Event) -> Option<String> {
    fn of<T>(result: &Result<T>) -> Option<String> {
        match result {
            Err(Error::SignInAgain(why)) => Some(why.clone()),
            _ => None,
        }
    }
    match event {
        Event::Online { result, .. } => of(result),
        Event::Published(result) | Event::Members(result) => of(result),
        Event::FriendsDone(result) => of(result),
        Event::PresenceDone(result) => of(result),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::codec::{b64, b64url};
    use crate::json::{Json, obj, s};

    fn status(players: i64) -> Status {
        Status {
            name: "Server".into(),
            level: "World".into(),
            version: "1.26.70".into(),
            protocol: 2259,
            players,
            max_players: 10,
            game_type: 0,
        }
    }

    fn down<T>() -> Result<T> {
        Err(Error::Net("down".into()))
    }

    /// One word per action, so that a test can compare whole lists.
    fn name(action: &Action) -> String {
        match action {
            Action::Connect { link, .. } => format!("connect {link}"),
            Action::Disconnect => "disconnect".into(),
            Action::AskServer => "ask".into(),
            Action::Publish(p) => if p.new_activity { "publish new" } else { "publish" }.into(),
            Action::FetchMembers { .. } => "members".into(),
            Action::Relay(offer) => format!("relay {}", offer.id),
            Action::SendSignalText(_) => "send".into(),
            Action::SendRtaText(_) => "send rta".into(),
            Action::Relayed { .. } => "relayed".into(),
            Action::AcceptFriends => "friends".into(),
            Action::SetPresence => "presence".into(),
            Action::CloseSession { hide, .. } => format!("close {hide}"),
            Action::Log(_) => "log".into(),
            Action::Finish(Finish::Stopped) => "stopped".into(),
            Action::Finish(Finish::SignInAgain) => "sign in".into(),
        }
    }

    struct Bench {
        core: Core,
        now: Instant,
        logs: Vec<String>,
    }

    impl Bench {
        fn new() -> Bench {
            let (mut nonce, mut uuid) = (0, 0);
            let core = Core::new(CoreSeed {
                settings: BotSettings::default(),
                own_xuid: "own".into(),
                gamertag: "Bot".into(),
                nether_net_id: 77,
                make_nonce: Box::new(move || {
                    nonce += 1;
                    format!("n{nonce}")
                }),
                make_uuid: Box::new(move || {
                    uuid += 1;
                    format!("u{uuid}")
                }),
            });
            Bench { core, now: Instant::now(), logs: vec![] }
        }

        /// Online on link 1, with every first action answered.
        fn online() -> Bench {
            let mut b = Bench::new();
            b.on(Event::Start);
            b.on(Event::Status(Ok(status(0))));
            b.go_online(1);
            b
        }

        fn go_online(&mut self, link: u64) {
            self.on(Event::Online { link, result: Ok(()) });
            self.on(Event::Members(Ok(vec!["own".into()])));
            self.on(Event::FriendsDone(Ok(FriendReport::default())));
            self.on(Event::PresenceDone(Ok(3600)));
        }

        fn raw(&mut self, event: Event) -> Vec<Action> {
            let actions = self.core.on(self.now, event);
            self.logs.extend(actions.iter().filter_map(|a| if let Action::Log(text) = a { Some(text.clone()) } else { None }));
            actions
        }

        /// The names of all actions except `log`.
        fn on(&mut self, event: Event) -> Vec<String> {
            self.raw(event).iter().map(name).filter(|n| n != "log").collect()
        }

        fn wait(&mut self, ms: u64) -> Vec<String> {
            self.now += Duration::from_millis(ms);
            self.on(Event::Tick)
        }

        /// Seconds until the core wants to act.
        fn next(&self) -> u64 {
            self.core.next_deadline().unwrap().duration_since(self.now).as_secs()
        }

        /// Goes from deadline to deadline until `wanted` is asked for, and leaves that one open.
        /// Everything else is answered well. Returns the seconds that passed.
        fn until(&mut self, wanted: &str) -> u64 {
            let start = self.now;
            for _ in 0..1000 {
                self.now = self.now.max(self.core.next_deadline().unwrap());
                let mut found = false;
                for action in self.raw(Event::Tick) {
                    if name(&action).starts_with(wanted) {
                        found = true;
                    } else if let Action::SendSignalText(_) = action {
                        self.pong(self.core.link, &action);
                    } else {
                        self.answer_routine(&[name(&action)]);
                    }
                }
                if found {
                    return self.now.duration_since(start).as_secs();
                }
            }
            panic!("never: {wanted}");
        }

        fn answer_routine(&mut self, names: &[String]) {
            for name in names {
                match name.as_str() {
                    "ask" => {
                        let more = self.on(Event::Status(Ok(status(0))));
                        self.answer_routine(&more);
                    }
                    "publish" => drop(self.on(Event::Published(Ok(vec!["own".into()])))),
                    "friends" => drop(self.on(Event::FriendsDone(Ok(FriendReport::default())))),
                    "presence" => drop(self.on(Event::PresenceDone(Ok(3600)))),
                    _ => {}
                }
            }
        }

        fn signal(&mut self, link: u64, from: &str, raw: &str) -> Vec<String> {
            let inner = obj(vec![("method", s("Signaling_WebRtc_v1_0")), ("params", obj(vec![("message", s(raw))]))]);
            let message = obj(vec![("From", s(from)), ("Message", s(inner.to_string())), ("Id", s("m"))]);
            let text = obj(vec![("method", s("Signaling_ReceiveMessage_v1_0")), ("params", message)]).to_string();
            self.on(Event::SignalText { link, text })
        }

        fn pong(&mut self, link: u64, ping: &Action) {
            let Action::SendSignalText(text) = ping else { panic!("not a ping") };
            let id = Json::parse(text).unwrap().need_str(&["id"]).unwrap().to_string();
            assert!(text.contains("System_Ping"));
            self.on(Event::SignalText { link, text: format!(r#"{{"id":"{id}","result":{{}}}}"#) });
        }

        /// The raw signal of the last `SendSignalText` in `actions`.
        fn sent_signal(actions: &[Action]) -> (String, String) {
            let text = actions.iter().rev().find_map(|a| if let Action::SendSignalText(t) = a { Some(t) } else { None }).unwrap();
            let json = Json::parse(text).unwrap();
            let inner = Json::parse(json.need_str(&["params", "message"]).unwrap()).unwrap();
            assert_eq!(inner.need_str(&["params", "netherNetId"]).unwrap(), "77");
            (json.need_str(&["params", "toPlayerId"]).unwrap().into(), inner.need_str(&["params", "message"]).unwrap().into())
        }
    }

    fn identity_sdp() -> String {
        let token = format!("SECRETTOKEN.{}.s", b64url(br#"{"xid":"2535","xname":"Steve Miner"}"#));
        let outer = obj(vec![("assertion", s(obj(vec![("token", s(token))]).to_string()))]);
        format!("v=0\r\na=identity:{}\r\na=SECRETSDP\r\n", b64(outer.to_string().as_bytes()))
    }

    #[test]
    fn waits_for_the_server_before_listing() {
        let mut b = Bench::new();
        assert_eq!(b.on(Event::Start), ["ask"]);
        assert!(b.on(Event::Status(down())).is_empty());
        assert!(b.wait(4999).is_empty());
        assert_eq!(b.wait(1), ["ask"]);
        assert!(b.wait(60_000).is_empty(), "one question at a time");
        assert_eq!(b.on(Event::Status(Ok(status(0)))), ["connect 1"]);
        let online = b.on(Event::Online { link: 1, result: Ok(()) });
        assert_eq!(online, ["members", "friends", "presence"]);
    }

    #[test]
    fn unanswered_ping_reconnects() {
        let mut b = Bench::online();
        assert!(b.wait(29_999).is_empty());
        assert_eq!(b.wait(1), ["send"]);
        assert!(b.wait(19_999).is_empty());
        assert_eq!(b.wait(1), ["disconnect"]);
        assert!(b.wait(4_999).is_empty());
        assert_eq!(b.wait(1), ["connect 2"]);
    }

    #[test]
    fn answered_ping_keeps_the_link() {
        let mut b = Bench::online();
        b.now += Duration::from_secs(30);
        let ping = b.raw(Event::Tick);
        b.pong(1, &ping[0]);
        assert!(b.wait(29_000).is_empty());
        let start = b.now;
        let ping = loop {
            let actions = b.raw(Event::Tick);
            if let Some(ping) = actions.into_iter().find(|a| matches!(a, Action::SendSignalText(_))) {
                break ping;
            }
            b.answer_routine(&["ask".into(), "friends".into()]);
            b.now += Duration::from_secs(1);
        };
        assert_eq!(b.now.duration_since(start).as_secs(), 21);
        b.pong(1, &ping);
        assert!(!b.wait(20_000).contains(&"disconnect".to_string()));
    }

    #[test]
    fn two_minutes_without_internet_backs_off_then_recovers() {
        let mut b = Bench::online();
        assert_eq!(b.on(Event::LinkLost { link: 1 }), ["disconnect"]);
        for (link, delay) in (2..).zip([5, 15, 30, 60, 60]) {
            assert_eq!(b.until("connect"), delay);
            b.on(Event::Online { link, result: down() });
        }
        assert_eq!(b.until("connect"), 60);
        b.go_online(7);
        let end = b.now + Duration::from_secs(121);
        while b.now < end {
            b.now += Duration::from_secs(1);
            for action in b.raw(Event::Tick) {
                match action {
                    Action::SendSignalText(_) => b.pong(7, &action),
                    other => b.answer_routine(&[name(&other)]),
                }
            }
        }
        assert_eq!(b.on(Event::LinkLost { link: 7 }), ["disconnect"]);
        assert_eq!(b.until("connect"), 5);
    }

    #[test]
    fn a_link_that_dies_at_once_keeps_backing_off() {
        let mut b = Bench::online();
        b.on(Event::LinkLost { link: 1 });
        assert_eq!(b.until("connect 2"), 5);
        b.go_online(2);
        b.on(Event::LinkLost { link: 2 });
        assert_eq!(b.until("connect 3"), 15);
    }

    #[test]
    fn a_connection_attempt_that_never_ends_is_given_up() {
        let mut b = Bench::online();
        b.on(Event::LinkLost { link: 1 });
        b.until("connect 2");
        b.until("disconnect");
        b.until("connect 3");
        assert!(b.on(Event::Online { link: 2, result: Ok(()) }).is_empty());
    }

    #[test]
    fn events_of_an_old_link_are_ignored() {
        let mut b = Bench::online();
        b.on(Event::LinkLost { link: 1 });
        b.until("connect 2");
        b.go_online(2);
        assert!(b.on(Event::LinkLost { link: 1 }).is_empty());
        assert!(b.signal(1, "A", "CONNECTREQUEST 1 v=0").is_empty());
        assert!(b.on(Event::RtaText { link: 1, text: r#"[3,7,{"ncid":"x"}]"#.into() }).is_empty());
    }

    #[test]
    fn expired_login_reconnects_at_once_but_not_in_a_loop() {
        let expired = r#"{"id":"x","error":{"message":"Player not registered"}}"#;
        let mut b = Bench::online();
        b.now += Duration::from_secs(59);
        assert_eq!(b.on(Event::SignalText { link: 1, text: expired.into() })[0], "disconnect");
        assert_eq!(b.until("connect"), 5);
        b.go_online(2);
        b.now += Duration::from_secs(60);
        assert_eq!(b.on(Event::LoginRenewed { link: 2 })[..2], ["disconnect", "connect 3"]);
    }

    #[test]
    fn login_renewed_of_an_old_link_is_ignored() {
        let mut b = Bench::online();
        b.on(Event::LinkLost { link: 1 });
        b.until("connect 2");
        b.go_online(2);
        assert!(b.on(Event::LoginRenewed { link: 1 }).is_empty());
        b.now += Duration::from_secs(60);
        assert_eq!(b.on(Event::LoginRenewed { link: 2 })[..2], ["disconnect", "connect 3"]);
    }

    #[test]
    fn one_sender_cannot_push_out_another() {
        let mut b = Bench::online();
        let link = b.core.link;
        for id in 1..=32 {
            b.signal(link, "EVIL", &format!("CONNECTREQUEST {id} {}", identity_sdp()));
        }
        b.signal(link, "FRIEND", &format!("CONNECTREQUEST 99 {}", identity_sdp()));
        let relayed = b.wait(500);
        assert!(relayed.contains(&"relay 99".to_string()), "{relayed:?}");
        assert!(relayed.iter().filter(|a| a.starts_with("relay")).count() <= 5, "{relayed:?}");
    }

    #[test]
    fn repeated_id_does_not_pass_the_relay_limit() {
        let mut b = Bench::online();
        let link = b.core.link;
        let mut relays = 0;
        for _ in 0..20 {
            b.signal(link, "A", &format!("CONNECTREQUEST 1 {}", identity_sdp()));
            relays += b.wait(500).iter().filter(|a| *a == "relay 1").count();
        }
        assert_eq!(relays, 1);
    }

    #[test]
    fn an_unknown_friend_refusal_is_logged() {
        let mut b = Bench::online();
        let report = FriendReport { failed: vec![("A".into(), 400)], ..FriendReport::default() };
        let actions = b.raw(Event::FriendsDone(Ok(report)));
        assert!(actions.iter().any(|a| matches!(a, Action::Log(t) if t.contains("A") && t.contains("HTTP 400"))));
    }

    fn join(b: &mut Bench, from: &str, id: &str) -> Vec<String> {
        let sdp = identity_sdp();
        let received = b.signal(b.core.link, from, &format!("CONNECTREQUEST {id} {sdp}"));
        assert_eq!(received, ["send"]);
        b.wait(500)
    }

    #[test]
    fn server_down_during_a_join_answers_the_friend() {
        let mut b = Bench::online();
        assert_eq!(join(&mut b, "A", "1"), ["relay 1"]);
        let actions = b.raw(Event::Answered { sender: "A".into(), id: "1".into(), result: Err(JoinFailure::Unreachable) });
        assert_eq!(Bench::sent_signal(&actions), ("A".into(), "CONNECTERROR 1 1".into()));
        assert_eq!(join(&mut b, "A", "2"), ["relay 2"]);
    }

    #[test]
    fn refused_join_sends_code_6() {
        let mut b = Bench::online();
        join(&mut b, "A", "1");
        let actions = b.raw(Event::Answered { sender: "A".into(), id: "1".into(), result: Err(JoinFailure::Refused("no".into())) });
        assert_eq!(Bench::sent_signal(&actions), ("A".into(), "CONNECTERROR 1 6".into()));
    }

    #[test]
    fn successful_join_sends_the_answer_and_logs_the_player() {
        let mut b = Bench::online();
        join(&mut b, "A", "1");
        let actions = b.raw(Event::Answered { sender: "A".into(), id: "1".into(), result: Ok("v=0\r\n".into()) });
        assert_eq!(Bench::sent_signal(&actions), ("A".into(), "CONNECTRESPONSE 1 v=0\r\n".into()));
        assert_eq!(b.logs.last().unwrap(), "Relayed bedrock client Steve Miner (2535) to target server.");
    }

    #[test]
    fn relayed_is_reported_by_the_bot() {
        let mut b = Bench::online();
        join(&mut b, "A", "1");
        let actions = b.raw(Event::Answered { sender: "A".into(), id: "1".into(), result: Ok("v=0\r\n".into()) });
        assert!(actions.iter().any(|a| matches!(a, Action::Relayed { gamertag, xuid } if gamertag == "Steve Miner" && xuid == "2535")));
        join(&mut b, "A", "2");
        let actions = b.raw(Event::Answered { sender: "A".into(), id: "2".into(), result: Err(JoinFailure::Unreachable) });
        assert!(!actions.iter().any(|a| matches!(a, Action::Relayed { .. })), "only a relay the server answered");
    }

    #[test]
    fn ninth_join_waits_for_a_free_slot() {
        let mut b = Bench::online();
        for i in 1..=8 {
            let sender = if i <= 4 { "A" } else { "B" };
            assert_eq!(join(&mut b, sender, &i.to_string()), [format!("relay {i}")]);
        }
        assert!(join(&mut b, "C", "9").is_empty());
        let done = |id: &str| Event::Answered { sender: "A".into(), id: id.into(), result: Err(JoinFailure::Unreachable) };
        assert_eq!(b.on(done("3")), ["send", "relay 9"]);
        assert_eq!(b.on(done("4")), ["send"]);
    }

    #[test]
    fn server_outage_is_logged_once() {
        let mut b = Bench::online();
        let before = b.logs.len();
        assert_eq!(b.until("ask"), 60);
        for _ in 0..5 {
            assert!(b.on(Event::Status(down())).is_empty(), "the last listing stays");
            b.until("ask");
        }
        b.on(Event::Status(down()));
        assert_eq!(b.logs.len(), before + 1);
        assert_eq!(b.on(Event::Status(Ok(status(3)))), ["publish"]);
        assert_eq!(b.logs.len(), before + 2);
    }

    #[test]
    fn new_member_gets_a_nonce_and_one_publish() {
        let mut b = Bench::online();
        let changed = || Event::RtaText { link: 1, text: r#"[3,7,{"ncid":"x"}]"#.into() };
        let both = || Ok(vec!["own".to_string(), "A".to_string()]);
        assert_eq!(b.on(changed()), ["members"]);
        assert!(b.on(changed()).is_empty(), "one question at a time");
        let publish = b.raw(Event::Members(both()));
        let Action::Publish(p) = &publish[0] else { panic!() };
        assert_eq!(p.nonces, BTreeMap::from([("A".to_string(), "n1".to_string())]));
        assert_eq!(name(&publish[1]), "members", "the second change is not forgotten");
        assert!(b.on(Event::Members(both())).is_empty());
        assert!(b.on(Event::Published(both())).is_empty());
    }

    #[test]
    fn rotates_at_28_members_and_closes_the_old_session_later() {
        let mut b = Bench::online();
        let full: Vec<String> = (0..28).map(|i| i.to_string()).collect();
        b.on(Event::RtaText { link: 1, text: r#"[3,7,{"ncid":"x"}]"#.into() });
        let actions = b.raw(Event::Members(Ok(full.clone())));
        let Some(Action::Publish(p)) = actions.iter().find(|a| matches!(a, Action::Publish(_))) else { panic!() };
        assert!(p.new_activity && p.nonces.is_empty());
        let new_id = p.session_id.clone();
        assert!(b.on(Event::Published(Ok(vec!["own".into()]))).is_empty());
        assert!(!b.wait(29_999).iter().any(|n| n.starts_with("close")));
        let actions = b.raw(Event::Tick);
        assert!(actions.is_empty());
        b.now += Duration::from_millis(1);
        let actions = b.raw(Event::Tick);
        let old = actions.iter().find_map(|a| if let Action::CloseSession { session_id, hide: true } = a { Some(session_id) } else { None });
        assert!(old.is_some_and(|old| *old != new_id));
    }

    #[test]
    fn failed_publish_of_a_new_session_keeps_asking_for_the_activity() {
        let mut b = Bench::online();
        b.on(Event::RtaText { link: 1, text: r#"[3,7,{"ncid":"x"}]"#.into() });
        b.on(Event::Members(Ok((0..28).map(|i| i.to_string()).collect())));
        b.on(Event::Published(down()));
        assert_eq!(b.until("ask"), 20);
        assert_eq!(b.on(Event::Status(Ok(status(0)))), ["publish new"]);
    }

    fn http_error(status: u16) -> Error {
        Error::Http { status, code: String::new() }
    }

    /// One update of the listing that ends with `status`.
    fn refused_update(b: &mut Bench, status: u16) -> Vec<String> {
        let world_name = Some(format!("{:?}", b.now));
        assert_eq!(b.on(Event::Settings(BotSettings { world_name, ..BotSettings::default() }))[0], "publish");
        b.now += Duration::from_secs(1);
        b.on(Event::Published(Err(http_error(status)))).into_iter().filter(|n| n == "disconnect").collect()
    }

    /// Whether the next connection signs in from the start.
    fn next_login_is_fresh(b: &mut Bench) -> bool {
        loop {
            b.now = b.now.max(b.core.next_deadline().unwrap());
            let connect = b.raw(Event::Tick).into_iter().find_map(|a| if let Action::Connect { fresh_login, .. } = a { Some(fresh_login) } else { None });
            if let Some(fresh_login) = connect {
                return fresh_login;
            }
        }
    }

    #[test]
    fn refused_login_reconnects_with_a_fresh_login() {
        let mut b = Bench::online();
        b.now += Duration::from_secs(600);
        assert_eq!(refused_update(&mut b, 401), ["disconnect"]);
        assert!(next_login_is_fresh(&mut b));
    }

    #[test]
    fn three_refused_updates_reconnect() {
        let mut b = Bench::online();
        assert!(refused_update(&mut b, 400).is_empty());
        assert!(refused_update(&mut b, 400).is_empty());
        assert_eq!(refused_update(&mut b, 400), ["disconnect"]);
    }

    #[test]
    fn a_busy_service_keeps_the_link_and_the_login() {
        let mut b = Bench::online();
        for status in [503, 429, 500, 503, 429, 500] {
            assert!(refused_update(&mut b, status).is_empty());
        }
        b.on(Event::LinkLost { link: 1 });
        assert!(next_login_is_fresh(&mut b), "the link was young");
        b.on(Event::Online { link: 2, result: Err(http_error(503)) });
        assert!(!next_login_is_fresh(&mut b));
        b.on(Event::Online { link: 3, result: down() });
        assert!(!next_login_is_fresh(&mut b));
        b.on(Event::Online { link: 4, result: Err(http_error(403)) });
        assert!(next_login_is_fresh(&mut b));
    }

    #[test]
    fn a_refused_update_of_the_old_link_spares_the_new_one() {
        let mut b = Bench::online();
        b.on(Event::Settings(BotSettings { world_name: Some("x".into()), ..BotSettings::default() }));
        b.on(Event::LinkLost { link: 1 });
        b.until("connect 2");
        b.go_online(2);
        assert_eq!(b.on(Event::Published(Err(http_error(403)))), ["publish"]);
    }

    #[test]
    fn a_ping_answered_with_an_error_is_still_answered() {
        let mut b = Bench::online();
        b.now += Duration::from_secs(30);
        let Some(Action::SendSignalText(ping)) = b.raw(Event::Tick).into_iter().next() else { panic!() };
        let id = Json::parse(&ping).unwrap().need_str(&["id"]).unwrap().to_string();
        b.on(Event::SignalText { link: 1, text: format!(r#"{{"id":"{id}","error":{{"message":"unknown method"}}}}"#) });
        assert!(!b.wait(20_000).contains(&"disconnect".to_string()));
    }

    #[test]
    fn friend_rate_limit_is_respected() {
        let mut b = Bench::online();
        assert_eq!(b.on(Event::RtaText { link: 1, text: r#"[3,7,{"NotificationType":"IncomingFriendRequestCountChanged"}]"#.into() }), ["friends"]);
        b.on(Event::FriendsDone(Ok(FriendReport { retry_after: Some(90), ..Default::default() })));
        assert!(b.on(Event::RtaText { link: 1, text: r#"[3,7,{"NotificationType":"IncomingFriendRequestCountChanged"}]"#.into() }).is_empty());
        assert_eq!(b.until("friends"), 90);
    }

    #[test]
    fn revoked_login_finishes_without_retry() {
        let revoked = || Error::SignInAgain("revoked".into());
        for event in [
            Event::Online { link: 2, result: Err(revoked()) },
            Event::Published(Err(revoked())),
            Event::Members(Err(revoked())),
            Event::FriendsDone(Err(revoked())),
            Event::PresenceDone(Err(revoked())),
        ] {
            let mut b = Bench::online();
            b.on(Event::LinkLost { link: 1 });
            b.until("connect 2");
            assert_eq!(b.on(event), ["disconnect", "sign in"]);
            assert!(b.core.next_deadline().is_none() && b.wait(600_000).is_empty());
        }
    }

    #[test]
    fn changed_settings_apply_without_a_reconnect() {
        let mut b = Bench::online();
        let settings = BotSettings {
            host_name: Some("§aMy host".into()),
            world_name: Some("My world".into()),
            update_seconds: 1,
            accept_friends: false,
            ..BotSettings::default()
        };
        let actions = b.raw(Event::Settings(settings.clone()));
        let [Action::Publish(p)] = &actions[..] else { panic!("{:?}", actions.iter().map(name).collect::<Vec<_>>()) };
        assert_eq!((p.listing.host_name.as_str(), p.listing.world_name.as_str()), ("My host", "My world"));
        b.on(Event::Published(Ok(vec![])));
        assert_eq!(b.next(), 20);
        assert!(b.on(Event::Settings(settings)).is_empty(), "nothing changed");
        b.now += Duration::from_secs(600);
        assert!(!b.on(Event::Tick).contains(&"friends".to_string()));
        assert_eq!(b.core.settings.update_seconds, 20);
    }

    #[test]
    fn stop_closes_the_listing() {
        let mut b = Bench::online();
        assert_eq!(b.on(Event::Stop), ["close true", "disconnect", "stopped"]);
        assert!(b.on(Event::Stop).is_empty() && b.core.next_deadline().is_none());
        let mut b = Bench::new();
        b.on(Event::Start);
        assert_eq!(b.on(Event::Stop), ["disconnect", "stopped"]);
    }

    #[test]
    fn logs_never_contain_sdp_or_tokens() {
        let mut b = Bench::online();
        for (id, result) in [("1", Ok("v=0\r\na=SECRETANSWER\r\n".to_string())), ("2", Err(JoinFailure::Unreachable)), ("3", Err(JoinFailure::Refused("no".into())))] {
            join(&mut b, "SECRETSENDER", id);
            b.on(Event::Answered { sender: "SECRETSENDER".into(), id: id.into(), result });
        }
        b.on(Event::SignalText { link: 1, text: r#"{"junk":"SECRET"}"#.into() });
        b.on(Event::LinkLost { link: 1 });
        b.on(Event::Stop);
        assert!(b.logs.len() >= 4);
        assert!(b.logs.iter().all(|line| !line.contains("SECRET")), "{:?}", b.logs);
    }
}
