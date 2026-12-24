//! The engine: every world and every account's bot, run and watched with no human.

pub mod api;
mod chat;
pub mod helper;
mod worlds;
mod settings;
mod players;
mod versions;
mod packs;
mod mods;
mod store;
mod setup;
mod network;
mod update;

use crate::app::clock::{LocalTime, local_now};
use crate::app::config::{AccountConfig, Config, WorldConfig};
use crate::auth::{Auth, Profile, SavedLogin, request_code, wait_for_code};
use crate::bot::core::{BotSettings, Finish};
use crate::bot::runner::{Bot, BotHandle};
use crate::error::{Error, Result};
use crate::json::{Json, n, obj, s};
use crate::net::{Connector, Http};
use crate::server::backup::{backup_dir, newest};
use crate::server::layout::{link_world, version_dir, world_dir};
use crate::server::names::{check_world_name, level_name};
use crate::server::properties::new_world_properties;
use crate::server::runner::{Input, Program, WorldEvent, WorldRunner, WorldState};
use crate::server::ticks::{News, SLOW_TPS, processor_is_stuck};
use crate::server::tunnel::{PLAYIT_SERVICE, parse_tunnel, resolve_v4};
use crate::win::service::{ServiceState, service_state};
pub use api::{Reply, Request, WorldAction};
pub use helper::AdminJob;
use std::collections::{HashMap, HashSet};
use std::net::{Ipv4Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

const LOG: &str = "ENGINE";
const PERIOD: Duration = Duration::from_secs(30);
const TUNNEL_EVERY: Duration = Duration::from_secs(300);
/// Below this much free memory, starting one more world gets a warning.
const LOW_MEMORY_MB: u64 = 1500;
const LOGIN_LIMIT: Duration = Duration::from_secs(16 * 60);

/// A running bot, as the engine sees it.
pub trait RunningBot: Send + Sync {
    fn stop(&self);
    fn change_settings(&self, settings: BotSettings);
    /// Whether its world stands in the friends list now.
    fn is_online(&self) -> bool {
        true
    }
}

/// Starts bots. Tests replace Xbox with a notebook.
pub trait BotLauncher: Send + Sync {
    /// Starts the bot of the account whose files are in `dir`. `done` runs when it ends;
    /// `relayed` for each player it relays to the server.
    fn launch(&self, dir: &Path, server: SocketAddr, settings: BotSettings, done: Box<dyn FnOnce(Result<Finish>) + Send>, relayed: crate::bot::runner::Relayed) -> Result<Box<dyn RunningBot>>;
}

impl RunningBot for BotHandle {
    fn stop(&self) {
        BotHandle::stop(self);
    }
    fn change_settings(&self, settings: BotSettings) {
        BotHandle::change_settings(self, settings);
    }
    fn is_online(&self) -> bool {
        BotHandle::is_online(self)
    }
}

/// The real bots: Xbox through WinHTTP.
pub struct XboxBots {
    pub http: Arc<dyn Http>,
    pub connector: Arc<dyn Connector>,
}

impl BotLauncher for XboxBots {
    fn launch(&self, dir: &Path, server: SocketAddr, settings: BotSettings, done: Box<dyn FnOnce(Result<Finish>) + Send>, relayed: crate::bot::runner::Relayed) -> Result<Box<dyn RunningBot>> {
        let saved = SavedLogin::load(dir)?.ok_or_else(|| Error::SignInAgain("nobody has signed in with this account yet".into()))?;
        let auth = Arc::new(Auth::new(self.http.clone(), saved, dir.to_path_buf())?);
        let mut bot = Bot::new(auth, server, settings, self.http.clone(), self.connector.clone());
        bot.on_relayed(relayed);
        let handle = bot.handle();
        std::thread::spawn(move || done(bot.run()));
        Ok(Box::new(handle))
    }
}

/// Which program is a world's server.
pub type ProgramFor = Arc<dyn Fn(&Path, &WorldConfig) -> Program + Send + Sync>;

/// Everything the engine asks of the outside world. Tests replace each part.
pub struct Probes {
    pub program: ProgramFor,
    pub memory_mb: fn() -> u64,
    pub now: fn() -> LocalTime,
    pub standby: fn() -> bool,
    pub cores: fn() -> u32,
    pub bots: Arc<dyn BotLauncher>,
    /// Every running `bedrock_server.exe`, with its path.
    pub running_servers: fn() -> Result<Vec<(u32, PathBuf)>>,
}

impl Probes {
    pub fn real(http: Arc<dyn Http>, connector: Arc<dyn Connector>) -> Probes {
        Probes {
            program: Arc::new(|home: &Path, world: &WorldConfig| Program::bds(&world_dir(home, &world.id))),
            memory_mb: crate::win::proc::available_memory_mb,
            now: local_now,
            standby: crate::win::power::modern_standby_available,
            cores: crate::win::proc::physical_cores,
            bots: Arc::new(XboxBots { http, connector }),
            running_servers: || crate::win::proc::running_exe_paths("bedrock_server.exe"),
        }
    }
}

enum Msg {
    World(WorldEvent),
    BotDone { account: String, number: u64, result: Result<Finish> },
    /// A bot relayed this player to this world's server.
    Relayed { world: String, name: String, xuid: String },
    /// Something changed that the loop should look at now (accounts, logins).
    Wake,
    Quit,
}

struct Running {
    number: u64,
    world: String,
    bot: Box<dyn RunningBot>,
}

struct Inner {
    home: PathBuf,
    http: Arc<dyn Http>,
    probes: Probes,
    config: Mutex<Config>,
    /// Held while a world folder is made (import, new world), so two never take the same id or
    /// ports, while `config` stays free for everything else during the copy.
    building: Mutex<()>,
    worlds: Mutex<Vec<Arc<WorldRunner>>>,
    bots: Mutex<HashMap<String, Running>>,
    needs_login: Mutex<HashSet<String>>,
    /// Worlds whose server an earlier engine left running: world id -> pid.
    outside: Mutex<HashMap<String, u32>>,
    /// Whether this PC can use Modern Standby, asked once at start: asking runs powercfg.
    standby: bool,
    logins: Mutex<HashMap<String, Receiver<Result<AccountConfig>>>>,
    world_events: Sender<WorldEvent>,
    msgs: Sender<Msg>,
    bot_numbers: AtomicU64,
    exit: AtomicBool,
    /// Worlds busy with a long job (restore, clone, delete, back up): world id -> what it does.
    long: Mutex<HashMap<String, String>>,
    /// The last backup made for a change of mods, until the world starts: world id -> its folder
    /// and when it was made.
    mods_backup: Mutex<HashMap<String, (PathBuf, Instant)>>,
    /// Worlds that have run slowly for over a minute: world id -> what to do about it.
    slow: Mutex<HashMap<String, String>>,
    /// Memory and processor use of each world's server, the last hour.
    metrics: Mutex<HashMap<String, worlds::Metrics>>,
    /// Settings changed while the world ran, which BDS reads only at its next start: world id -> keys.
    pending: Mutex<HashMap<String, Vec<String>>>,
    /// Game rules changed with `gamerule` while the world runs; BDS saves them in level.dat
    /// later: world id -> rules.
    noted_rules: Mutex<HashMap<String, Vec<(String, crate::server::nbt::Rule)>>>,
    /// Players the bots relayed, and who of them the servers turned away.
    joins: Mutex<crate::server::players::Joins>,
    /// Each account's sign-in for finding players by gamertag, kept so tokens are reused.
    finders: Mutex<HashMap<String, Arc<Auth>>>,
    /// The xuid of each player who joined since the engine started, by gamertag.
    xuids: Mutex<HashMap<String, String>>,
    /// Takes the gamertag and xuid of each player who joins, to get their picture.
    joined: Mutex<Sender<(String, String)>>,
    /// Running worlds whose chat script runs.
    chatting: Mutex<HashSet<String>>,
    /// Held while a chat file changes.
    chat_file: Mutex<()>,
}

pub struct Engine {
    inner: Arc<Inner>,
    thread: Mutex<Option<JoinHandle<()>>>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn state_name(state: &WorldState) -> &'static str {
    match state {
        WorldState::Stopped => "stopped",
        WorldState::Starting => "starting",
        WorldState::Running { .. } => "running",
        WorldState::Stopping => "stopping",
        WorldState::Waiting { .. } => "waiting",
        WorldState::Failed(_) => "failed",
    }
}

fn same_path(a: &Path, b: &Path) -> bool {
    a.to_string_lossy().to_lowercase() == b.to_string_lossy().to_lowercase()
}

/// True when the world's owner shows it.
fn shown(config: &Config, world: &WorldConfig) -> bool {
    let Some(owner) = &world.account else { return false };
    config.accounts.iter().any(|a| &a.id == owner && a.active_world.as_deref() == Some(world.id.as_str()))
}

/// The game mode and the world's own picture, read from the world folder.
fn look(dir: &Path) -> (&'static str, Option<PathBuf>) {
    let Ok(props) = crate::server::properties::Properties::load(&dir.join("server.properties")) else { return ("unknown", None) };
    let mode = match props.get("gamemode").map(str::trim) {
        None | Some("0" | "survival") => "survival",
        Some("1" | "creative") => "creative",
        Some("2" | "adventure") => "adventure",
        Some(_) => "unknown",
    };
    let picture = props.get("level-name").map(|level| dir.join("worlds").join(level).join("world_icon.jpeg")).filter(|p| p.is_file());
    (mode, picture)
}

/// The next enabled daily backup after `now`: later today, else the first one tomorrow.
fn next_backup(config: &Config, now: (u8, u8)) -> Option<(u8, u8)> {
    let times: Vec<(u8, u8)> = config.worlds.iter().filter(|w| w.backup.enabled).map(|w| (w.backup.hour, w.backup.minute)).collect();
    times.iter().filter(|t| **t > now).min().or_else(|| times.iter().min()).copied()
}

/// Holds the PC's one world slot: running, about to, stopping (it may be restarting), or due to
/// restart.
fn is_busy(state: &WorldState) -> bool {
    matches!(state, WorldState::Starting | WorldState::Running { .. } | WorldState::Stopping | WorldState::Waiting { .. })
}

fn is_active(state: &WorldState) -> bool {
    matches!(state, WorldState::Starting | WorldState::Running { .. })
}

/// No server runs the world: what waits for its next start can be done now.
fn is_stopped(state: &WorldState) -> bool {
    matches!(state, WorldState::Stopped | WorldState::Failed(_))
}

impl Engine {
    /// The real engine: loads `config.json` and starts the worlds marked to run.
    pub fn start(home: PathBuf, http: Arc<dyn Http>, connector: Arc<dyn Connector>) -> Result<Engine> {
        let probes = Probes::real(http.clone(), connector);
        crate::server::seen::keep_in(home.join("cache").join("packs.json"));
        Engine::start_with(home, http, probes)
    }

    pub fn start_with(home: PathBuf, http: Arc<dyn Http>, probes: Probes) -> Result<Engine> {
        let config = Config::load(&home)?;
        let (msgs, rx) = channel();
        let (world_events, world_rx) = channel::<WorldEvent>();
        let forward = msgs.clone();
        std::thread::spawn(move || {
            for event in world_rx {
                if forward.send(Msg::World(event)).is_err() {
                    return;
                }
            }
        });
        let standby = (probes.standby)();
        if standby {
            crate::log::line(LOG, "This PC can use Modern Standby (S0). A short power cut with the screen off can freeze the server.");
        }
        let (joined, joins) = channel();
        let inner = Arc::new(Inner {
            home,
            http,
            probes,
            config: Mutex::new(config.clone()),
            building: Mutex::new(()),
            worlds: Mutex::new(Vec::new()),
            bots: Mutex::new(HashMap::new()),
            needs_login: Mutex::new(HashSet::new()),
            outside: Mutex::new(HashMap::new()),
            standby,
            logins: Mutex::new(HashMap::new()),
            world_events,
            msgs,
            bot_numbers: AtomicU64::new(0),
            exit: AtomicBool::new(false),
            long: Mutex::new(HashMap::new()),
            mods_backup: Mutex::new(HashMap::new()),
            slow: Mutex::new(HashMap::new()),
            metrics: Mutex::new(HashMap::new()),
            pending: Mutex::new(HashMap::new()),
            noted_rules: Mutex::new(HashMap::new()),
            joins: Mutex::new(crate::server::players::Joins::default()),
            finders: Mutex::new(HashMap::new()),
            xuids: Mutex::new(HashMap::new()),
            joined: Mutex::new(joined),
            chatting: Mutex::new(HashSet::new()),
            chat_file: Mutex::new(()),
        });
        let left = (inner.probes.running_servers)().unwrap_or_else(|e| {
            crate::log::line(LOG, &format!("Could not look for servers left running: {e}"));
            Vec::new()
        });
        // Every server left running is known before any world starts: it holds the one world slot.
        for world in &config.worlds {
            let exe = world_dir(&inner.home, &world.id).join("bedrock_server.exe");
            if let Some((pid, _)) = left.iter().find(|(_, path)| same_path(path, &exe)) {
                crate::log::line(LOG, &format!("{} was left running by an earlier engine. It is not started again.", world.name));
                lock(&inner.outside).insert(world.id.clone(), *pid);
            }
        }
        let mut started = !lock(&inner.outside).is_empty();
        for world in &config.worlds {
            let runner = inner.add_runner(world.clone());
            if lock(&inner.outside).contains_key(&world.id) {
                continue;
            } else if world.run && started && !config.several_worlds {
                crate::log::line(LOG, &format!("{} waits: only one world runs at a time.", world.name));
            } else if world.run {
                runner.send(Input::Start);
                started = true;
            }
        }
        crate::log::line(LOG, &format!("Started with {} worlds and {} accounts.", config.worlds.len(), config.accounts.len()));
        let looping = inner.clone();
        let thread = std::thread::spawn(move || looping.run(&rx));
        worlds::start_sampling(Arc::downgrade(&inner));
        players::start_pictures(Arc::downgrade(&inner), joins);
        Ok(Engine { inner, thread: Mutex::new(Some(thread)) })
    }

    pub fn handle(&self, request: Request) -> Reply {
        let reply = Inner::handle(&self.inner, request).unwrap_or_else(Reply::from);
        // What it read inside the packs, for the next time.
        crate::server::seen::save();
        reply
    }

    /// Answers one line from the pipe. `log` with `follow` keeps sending new log lines until the
    /// client hangs up or the engine ends.
    pub fn answer(&self, line: &str, out: &mut dyn std::io::Write) {
        let request = match Request::parse(line) {
            Ok(request) => request,
            Err(e) => return drop(writeln!(out, "{}", Reply::from(e).to_json())),
        };
        let reply = match request {
            Request::Log { follow, world } => {
                let follow = follow.then(crate::log::subscribe);
                let today = (self.inner.probes.now)().date();
                let text = worlds::read_tail(&self.inner.home.join("logs").join(format!("oc24-{today}.log")), worlds::LOG_TAIL_BYTES);
                let mark = world.as_ref().map(|id| format!("[BDS {id}]"));
                let wanted = |line: &str| mark.as_ref().is_none_or(|m| line.contains(m.as_str()));
                let lines: Vec<&str> = text.lines().filter(|l| wanted(l)).collect();
                let keep = if mark.is_some() { worlds::WORLD_LOG_LINES } else { 200 };
                let last = lines[lines.len().saturating_sub(keep)..].iter().map(|l| s(*l)).collect();
                if writeln!(out, "{}", Reply::done("Log").with(obj(vec![("lines", Json::Arr(last))])).to_json()).is_err() {
                    return;
                }
                let Some(lines) = follow else { return };
                let mut quiet_since = Instant::now();
                while !self.wants_exit() {
                    if quiet_since.elapsed() >= worlds::KEEP_ALIVE {
                        quiet_since = Instant::now();
                        if writeln!(out).and_then(|()| out.flush()).is_err() {
                            return;
                        }
                    }
                    match lines.recv_timeout(Duration::from_secs(1)) {
                        Ok(line) if !wanted(&line) => {}
                        Ok(line) => {
                            quiet_since = Instant::now();
                            if writeln!(out, "{line}").and_then(|()| out.flush()).is_err() {
                                return;
                            }
                        }
                        Err(RecvTimeoutError::Timeout) => {}
                        Err(RecvTimeoutError::Disconnected) => return,
                    }
                }
                return;
            }
            other => self.handle(other),
        };
        let _ = writeln!(out, "{}", reply.to_json());
    }

    /// True once a client asked the engine to end.
    pub fn wants_exit(&self) -> bool {
        self.inner.exit.load(Ordering::SeqCst)
    }

    /// Stops every bot, then every world (each with `stop`, up to 35 s, all at once).
    pub fn shutdown(&self) {
        self.inner.exit.store(true, Ordering::SeqCst);
        let bots: Vec<Running> = lock(&self.inner.bots).drain().map(|(_, r)| r).collect();
        for running in &bots {
            running.bot.stop();
        }
        let runners = lock(&self.inner.worlds).clone();
        let stopping: Vec<_> = runners.into_iter().map(|r| std::thread::spawn(move || r.quit())).collect();
        for thread in stopping {
            let _ = thread.join();
        }
        let _ = self.inner.msgs.send(Msg::Quit);
        if let Some(thread) = lock(&self.thread).take() {
            let _ = thread.join();
        }
        crate::log::line(LOG, "Stopped.");
    }
}

impl Inner {
    fn add_runner(&self, world: WorldConfig) -> Arc<WorldRunner> {
        let program = (self.probes.program)(&self.home, &world);
        let runner = Arc::new(WorldRunner::start_with(world, program, self.world_events.clone()));
        lock(&self.worlds).push(runner.clone());
        runner
    }

    fn runner(&self, id: &str) -> Result<Arc<WorldRunner>> {
        lock(&self.worlds).iter().find(|r| r.id() == id).cloned().ok_or_else(|| Error::Invalid(format!("There is no world {id}.")))
    }

    fn save(&self, config: &Config) -> Result<()> {
        config.save(&self.home)
    }

    fn wake(&self) {
        let _ = self.msgs.send(Msg::Wake);
    }

    // ---- the loop: world events, bots, timers

    fn run(&self, rx: &Receiver<Msg>) {
        let mut awake = None;
        let mut tunnel_at = Instant::now();
        let mut playit = None;
        let mut tried = HashSet::new();
        self.backups(&mut tried);
        loop {
            match rx.recv_timeout(PERIOD) {
                Ok(Msg::Quit) | Err(RecvTimeoutError::Disconnected) => return,
                Ok(Msg::World(event)) => self.on_world(event),
                Ok(Msg::BotDone { account, number, result }) => self.on_bot_done(&account, number, result),
                Ok(Msg::Relayed { world, name, xuid }) => self.on_relayed(&world, &name, &xuid, Instant::now()),
                Ok(Msg::Wake) | Err(RecvTimeoutError::Timeout) => {}
            }
            if self.exit.load(Ordering::SeqCst) {
                continue;
            }
            // Timed work runs by the clock, not only when the loop has been idle for a while.
            if tunnel_at.elapsed() >= TUNNEL_EVERY {
                tunnel_at = Instant::now();
                self.check_tunnels(&mut playit);
            }
            self.backups(&mut tried);
            self.check_outside();
            let active = !lock(&self.outside).is_empty() || lock(&self.worlds).iter().any(|r| is_active(&r.state()));
            match (active, awake.is_some()) {
                (true, false) => awake = Some(crate::win::power::keep_awake()),
                (false, true) => awake = None,
                _ => {}
            }
            self.sync_bots();
        }
    }

    fn on_world(&self, event: WorldEvent) {
        if let WorldEvent::Player { world, joined, name, xuid } = &event {
            self.chat_player(world, *joined, name, xuid);
        }
        if let WorldEvent::Chat(world, heard) = &event {
            self.chat_heard(world, heard);
        }
        if let WorldEvent::Player { world, joined: true, name, xuid } = &event {
            lock(&self.joins).connected(world, xuid);
            lock(&self.xuids).insert(name.clone(), xuid.clone());
            let _ = lock(&self.joined).send((name.clone(), xuid.clone()));
            let when = (self.probes.now)().minute();
            if let Err(e) = crate::server::players::note_seen(&world_dir(&self.home, world), name, xuid, &when) {
                crate::log::line(LOG, &format!("players-seen.json could not be written: {e}"));
            }
        }
        if let WorldEvent::State(id, WorldState::Starting) = &event {
            // BDS reads server.properties as it starts.
            lock(&self.pending).remove(id);
            // The mods in the world now run in it: the next change of them needs its own backup.
            lock(&self.mods_backup).remove(id);
        }
        if let WorldEvent::State(id, WorldState::Starting | WorldState::Stopped) = &event {
            // Stopping saved the rules; a start reads them from the file.
            lock(&self.noted_rules).remove(id);
        }
        if let WorldEvent::State(id, state) = &event
            && !matches!(state, WorldState::Running { .. })
        {
            lock(&self.slow).remove(id);
        }
        if let WorldEvent::State(id, WorldState::Starting) = &event {
            // The chat script tells again that it runs.
            lock(&self.chatting).remove(id);
        }
        if let WorldEvent::Speed(id, news) = &event {
            self.on_speed(id, *news);
        }
        if let WorldEvent::TunnelIp(id, ip) = event {
            let mut config = lock(&self.config);
            if let Some(world) = config.worlds.iter_mut().find(|w| w.id == id) {
                world.tunnel_ip = Some(ip);
            }
            if let Err(e) = self.save(&config) {
                crate::log::line(LOG, &format!("config.json could not be saved: {e}"));
            }
        }
    }

    /// Tells the owner that a world has been slow for over a minute, and why if that is clear.
    fn on_speed(&self, id: &str, news: News) {
        let name = lock(&self.config).worlds.iter().find(|w| w.id == id).map_or_else(|| id.to_string(), |w| w.name.clone());
        match news {
            News::Slow(tps) => {
                let advice = if processor_is_stuck() {
                    format!("It runs at {tps:.1} of 20 ticks a second because the processor is stuck at its lowest speed. Unplug the charger for 15 seconds, then plug it back in.")
                } else {
                    format!("For over a minute it has run below {SLOW_TPS:.0} of 20 ticks a second. Players feel this as lag.")
                };
                crate::log::line(LOG, &format!("{name} is slow. {advice}"));
                crate::win::tray::notify(&format!("{name} is slow"), &advice);
                lock(&self.slow).insert(id.to_string(), format!("This world is slow. {advice}"));
            }
            News::Fine(tps) => {
                crate::log::line(LOG, &format!("{name} runs at full speed again ({tps:.1} of 20 ticks a second)."));
                lock(&self.slow).remove(id);
            }
        }
    }

    /// Each account's bot runs exactly while its active world is running.
    fn sync_bots(&self) {
        let config = lock(&self.config).clone();
        let states: HashMap<String, WorldState> = lock(&self.worlds).iter().map(|r| (r.id().to_string(), r.state())).collect();
        let needs_login = lock(&self.needs_login).clone();
        let mut bots = lock(&self.bots);
        for account in &config.accounts {
            let world = account.active_world.as_ref().and_then(|w| config.worlds.iter().find(|c| &c.id == w));
            let wanted = world.filter(|w| matches!(states.get(&w.id), Some(WorldState::Running { .. })) && !needs_login.contains(&account.id));
            let current = bots.get(&account.id).map(|r| r.world.clone());
            if current.is_some()
                && current.as_deref() != wanted.map(|w| w.id.as_str())
                && let Some(running) = bots.remove(&account.id)
            {
                running.bot.stop();
            }
            let Some(world) = wanted else { continue };
            if bots.contains_key(&account.id) {
                continue;
            }
            let number = self.bot_numbers.fetch_add(1, Ordering::SeqCst) + 1;
            let (msgs, id) = (self.msgs.clone(), account.id.clone());
            let done = Box::new(move |result| drop(msgs.send(Msg::BotDone { account: id, number, result })));
            let server = SocketAddr::from((Ipv4Addr::LOCALHOST, world.port));
            let dir = self.home.join("accounts").join(&account.id);
            let (msgs, shown) = (Mutex::new(self.msgs.clone()), world.id.clone());
            let relayed = Box::new(move |name: &str, xuid: &str| {
                let _ = lock(&msgs).send(Msg::Relayed { world: shown.clone(), name: name.into(), xuid: xuid.into() });
            });
            match self.probes.bots.launch(&dir, server, account.bot.clone(), done, relayed) {
                Ok(bot) => {
                    crate::log::line(LOG, &format!("The bot of {} shows {}.", account.gamertag, world.name));
                    bots.insert(account.id.clone(), Running { number, world: world.id.clone(), bot });
                }
                Err(e) => {
                    crate::log::line(LOG, &format!("The bot of {} cannot start: {e}", account.gamertag));
                    if matches!(e, Error::SignInAgain(_)) {
                        lock(&self.needs_login).insert(account.id.clone());
                    }
                }
            }
        }
    }

    fn on_bot_done(&self, account: &str, number: u64, result: Result<Finish>) {
        let mut bots = lock(&self.bots);
        if bots.get(account).is_none_or(|r| r.number != number) {
            return;
        }
        bots.remove(account);
        drop(bots);
        match result {
            Ok(Finish::Stopped) => {}
            Ok(Finish::SignInAgain) => {
                lock(&self.needs_login).insert(account.to_string());
                crate::log::line(LOG, "A bot account must sign in again: run oc24cli account add with that account.");
            }
            // The next pass of the loop starts it again.
            Err(e) => crate::log::line(LOG, &format!("A bot ended: {e}. Starting it again.")),
        }
    }

    /// One backup per world per day, at its time or at the first chance after it.
    fn backups(&self, tried: &mut HashSet<(String, String)>) {
        let now = (self.probes.now)();
        let today = now.date();
        let config = lock(&self.config).clone();
        for world in config.worlds.iter().filter(|w| w.backup.enabled) {
            if (now.hour, now.minute) < (world.backup.hour, world.backup.minute) {
                continue;
            }
            // A server the engine does not run cannot be held for a safe copy.
            if lock(&self.outside).contains_key(&world.id) {
                continue;
            }
            let Ok(runner) = self.runner(&world.id) else { continue };
            // A world that is starting or stopping cannot be backed up yet: try again on the next
            // pass, without using up today's attempt.
            if matches!(runner.state(), WorldState::Starting | WorldState::Stopping) || tried.contains(&(world.id.clone(), today.clone())) {
                continue;
            }
            let (dir, _) = backup_dir(&self.home, world);
            if newest(&dir).is_some_and(|stamp| stamp.starts_with(&today)) {
                continue;
            }
            tried.insert((world.id.clone(), today.clone()));
            // The runner logs the result, good or bad.
            std::thread::spawn(move || drop(runner.backup_now()));
        }
    }

    fn check_tunnels(&self, playit: &mut Option<ServiceState>) {
        let config = lock(&self.config).clone();
        let with_tunnel: Vec<&WorldConfig> = config.worlds.iter().filter(|w| w.tunnel.is_some()).collect();
        if with_tunnel.is_empty() {
            return;
        }
        let state = service_state(PLAYIT_SERVICE);
        if *playit != Some(state) {
            if state != ServiceState::Running {
                crate::log::line("TUNNEL", &format!("The playit service is not running ({state:?}). Friends outside cannot join until it runs."));
            } else if playit.is_some() {
                crate::log::line("TUNNEL", "The playit service is running again.");
            }
            *playit = Some(state);
        }
        for world in with_tunnel {
            let Ok(runner) = self.runner(&world.id) else { continue };
            if !matches!(runner.state(), WorldState::Running { .. }) {
                continue;
            }
            let Ok(tunnel) = parse_tunnel(world.tunnel.as_deref().unwrap_or_default()) else { continue };
            if let Ok(ip) = resolve_v4(&tunnel)
                && world.tunnel_ip.as_deref() != Some(ip.to_string().as_str())
            {
                runner.send(Input::TunnelChanged);
            }
        }
    }

    // ---- requests

    fn handle(me: &Arc<Inner>, request: Request) -> Result<Reply> {
        if me.exit.load(Ordering::SeqCst) && !matches!(request, Request::Status | Request::Log { .. }) {
            return Err(Error::Invalid("The engine is stopping.".into()));
        }
        match request {
            Request::Status => Ok(me.status()),
            Request::Log { .. } => Ok(Reply::done("Use the pipe to follow the log.")),
            Request::Import { source, name, tunnel } => me.import(&source, name.as_deref(), tunnel.as_deref()),
            Request::NewWorld { name, version } => me.new_world(&name, &version),
            Request::ImportWorld { source, name, version } => me.import_world(&source, name.as_deref(), &version),
            Request::World { id, action } => me.world(&id, action),
            Request::AccountAdd => Inner::account_add(me),
            Request::AccountWait { login } => me.account_wait(&login),
            Request::AccountList => Ok(Reply::done("Accounts").with(me.accounts_json())),
            Request::AccountRemove { id } => me.account_remove(&id),
            Request::AccountUse { id, world } => me.account_use(&id, &world),
            Request::BotSettings { id, settings } => me.bot_settings(&id, settings),
            Request::Autostart(on) => me.autostart(on),
            Request::SeveralWorlds(on) => me.several_worlds(on),
            Request::Versions => Ok(me.versions()),
            Request::OnlineVersions => me.online_versions(),
            Request::Library => me.library(),
            Request::StoreKey(key) => me.store_set_key(key.as_deref()),
            Request::StoreSearch { section, query, page, sort } => me.store_search(&section, &query, page, &sort),
            Request::StoreInstall { kind, id, world } => me.store_install(&kind, &id, &world),
            Request::WorldSetup => me.world_setup(),
            Request::NetworkCheck => me.network_check(),
            Request::CheckUpdate => me.check_update(),
            Request::DownloadUpdate => me.download_update(),
            Request::OpenPorts { world } => me.open_ports(&world),
            Request::Diagnose { world } => me.diagnose(&world),
            Request::SetWorldSetup(changes) => me.set_world_setup(&changes),
            Request::BackupFolder(dir) => me.backup_folder(dir.as_deref()),
            Request::Modpacks => me.modpacks(),
            Request::ModpackFromWorld { name, world } => me.modpack_from_world(&name, &world),
            Request::ModpackDelete { name } => me.modpack_delete(&name),
            Request::ModpackApply { name, world } => me.runner(&world).and_then(|runner| me.modpack_apply(&name, &world, &runner)),
            Request::ModpackExport { name, path } => me.modpack_export(&name, &path),
            Request::ModpackImport { path } => me.modpack_import(&path),
            Request::LibraryAdd { path } => me.library_add(&path),
            Request::LibraryRemove { kind, uuid, version } => me.library_remove(&kind, &uuid, &version),
            Request::LibraryDefault { kind, uuid, version, on } => me.library_default(&kind, &uuid, &version, on),
            Request::InstallVersion { version } => me.install_version(&version),
            Request::FindPlayer { gamertag, account } => me.find_player(&gamertag, account.as_deref()),
            Request::Shutdown => {
                me.exit.store(true, Ordering::SeqCst);
                Ok(Reply::done("Stopping every world, then the engine."))
            }
        }
    }

    fn status(&self) -> Reply {
        let config = lock(&self.config).clone();
        let outside = lock(&self.outside).clone();
        let runners = lock(&self.worlds).clone();
        let slow = lock(&self.slow).clone();
        let visible: HashSet<String> = lock(&self.bots).values().filter(|r| r.bot.is_online()).map(|r| r.world.clone()).collect();
        let worlds = config
            .worlds
            .iter()
            .map(|w| {
                let state = runners.iter().find(|r| r.id() == w.id).map_or(WorldState::Stopped, |r| r.state());
                let players = if let WorldState::Running { players } = &state { players.clone() } else { Vec::new() };
                let (mode, picture) = look(&world_dir(&self.home, &w.id));
                let pid = outside.get(&w.id).copied();
                let mut fields = vec![
                    ("id", s(&w.id)),
                    ("name", s(&w.name)),
                    ("version", s(&w.version)),
                    ("port", n(w.port)),
                    ("state", s(if pid.is_some() { "outside" } else { state_name(&state) })),
                    ("players", Json::Arr(players.iter().map(s).collect())),
                    ("online", Json::Arr(players.iter().map(|name| self.online_player(name)).collect())),
                    ("run", Json::Bool(w.run)),
                    ("account", w.account.as_ref().map_or(Json::Null, s)),
                    ("tunnel", w.tunnel.as_ref().map_or(Json::Null, s)),
                    ("tunnel_ip", w.tunnel_ip.as_ref().map_or(Json::Null, s)),
                    ("shown", Json::Bool(shown(&config, w))),
                    ("visible", Json::Bool(visible.contains(&w.id))),
                    ("mode", s(mode)),
                    ("picture", picture.map_or(Json::Null, |p| s(p.to_string_lossy()))),
                    ("pending", Json::Arr(self.pending_of(&w.id).iter().map(s).collect())),
                    ("tps", runners.iter().find(|r| r.id() == w.id).and_then(|r| r.ticks()).map_or(Json::Null, |t| n(format!("{:.1}", t.per_second)))),
                    ("slow", slow.get(&w.id).map_or(Json::Null, s)),
                ];
                if let WorldState::Failed(why) = &state {
                    fields.push(("problem", s(why)));
                }
                if let Some(pid) = pid {
                    fields.push(("pid", n(pid)));
                }
                obj(fields)
            })
            .collect();
        let home = s(self.home.to_string_lossy());
        let awake = !outside.is_empty() || runners.iter().any(|r| is_active(&r.state()));
        let now = (self.probes.now)();
        let next = next_backup(&config, (now.hour, now.minute)).map_or(Json::Null, |(h, m)| s(format!("{h:02}:{m:02}")));
        Reply::done("Status").with(obj(vec![
            ("home", home),
            ("worlds", Json::Arr(worlds)),
            ("accounts", self.accounts_json()),
            ("autostart", Json::Bool(config.autostart)),
            ("several_worlds", Json::Bool(config.several_worlds)),
            ("backup_folder", crate::server::backup::default_root(&self.home).map_or(Json::Null, |d| s(d.to_string_lossy()))),
            ("awake", Json::Bool(awake)),
            ("standby_warning", Json::Bool(self.standby)),
            ("next_backup", next),
        ]))
    }

    fn accounts_json(&self) -> Json {
        let config = lock(&self.config).clone();
        let running: HashSet<String> = lock(&self.bots).keys().cloned().collect();
        let needs_login = lock(&self.needs_login).clone();
        Json::Arr(
            config
                .accounts
                .iter()
                .map(|a| {
                    obj(vec![
                        ("id", s(&a.id)),
                        ("gamertag", s(&a.gamertag)),
                        ("xuid", s(&a.xuid)),
                        ("active_world", a.active_world.as_ref().map_or(Json::Null, s)),
                        ("bot", s(if running.contains(&a.id) { "running" } else { "stopped" })),
                        ("needs_login", Json::Bool(needs_login.contains(&a.id))),
                        ("settings", a.bot.to_json()),
                    ])
                })
                .collect(),
        )
    }

    /// The firewall rule a new world needs, for the client to run elevated: the engine runs in
    /// the background, where Windows would not show the prompt. Without it only the LAN can join.
    fn firewall_job(&self, id: &str) -> Json {
        let job = AdminJob::FirewallAllow { exe: world_dir(&self.home, id).join("bedrock_server.exe"), name: id.to_string() };
        Json::Arr(helper::admin_args(&job, &self.home).into_iter().map(s).collect())
    }

    fn import(&self, source: &str, name: Option<&str>, tunnel: Option<&str>) -> Result<Reply> {
        let name = name.map(check_world_name).transpose()?;
        let name = name.as_deref();
        if let Some(tunnel) = tunnel {
            parse_tunnel(tunnel)?;
        }
        let building = lock(&self.building);
        let mut draft = lock(&self.config).clone();
        let report = crate::server::import::import(&self.home, &mut draft, Path::new(source), name, tunnel)?;
        {
            // The draft was saved by the import; save again with what changed meanwhile.
            let mut config = lock(&self.config);
            config.worlds.push(report.world.clone());
            self.save(&config)?;
        }
        drop(building);
        self.add_runner(report.world.clone());
        crate::log::line(LOG, &format!("Imported {} from {source} as world {}.", report.world.name, report.world.id));
        let data = obj(vec![("id", s(&report.world.id)), ("admin", self.firewall_job(&report.world.id))]);
        Ok(Reply::done(format!("Imported {} as world {}.", report.world.name, report.world.id)).with(data).warn(report.warnings))
    }

    fn new_world(&self, name: &str, version: &str) -> Result<Reply> {
        let name = &check_world_name(name)?;
        let vdir = version_dir(&self.home, version);
        if !vdir.join("bedrock_server.exe").exists() {
            return Err(Error::Invalid(format!("Version {version} is not installed. Import a server of that version first.")));
        }
        let building = lock(&self.building);
        let world = {
            let config = lock(&self.config);
            let (port, port_v6) = config.free_ports();
            WorldConfig { id: config.new_id(), name: name.to_string(), version: version.to_string(), port, port_v6, ..WorldConfig::default() }
        };
        let wdir = world_dir(&self.home, &world.id);
        link_world(&vdir, &wdir)?;
        let mut props = new_world_properties(name, &level_name(name, &world.id), world.port, world.port_v6, (self.probes.cores)());
        setup::apply_setup(&self.home, &mut props);
        props.save(&wdir.join("server.properties"))?;
        // The library's Default packs go into every new world.
        self.put_defaults(&wdir.join("worlds").join(level_name(name, &world.id)));
        {
            let mut config = lock(&self.config);
            config.worlds.push(world.clone());
            self.save(&config)?;
        }
        drop(building);
        self.add_runner(world.clone());
        let data = obj(vec![("id", s(&world.id)), ("admin", self.firewall_job(&world.id))]);
        Ok(Reply::done(format!("Made world {} ({}) on port {}.", world.name, world.id, world.port)).with(data))
    }

    fn world(&self, id: &str, action: WorldAction) -> Result<Reply> {
        let runner = self.runner(id)?;
        let outside = lock(&self.outside).get(id).copied();
        match (&action, outside) {
            (WorldAction::Start | WorldAction::StartAlone | WorldAction::Restart | WorldAction::Backup | WorldAction::Clone(_) | WorldAction::Restore(_), Some(_)) => {
                let name = lock(&self.config).worlds.iter().find(|w| w.id == id).map_or_else(|| id.to_string(), |w| w.name.clone());
                return Err(Error::Invalid(format!("{name} is already running outside One Click 24. End it first.")));
            }
            (WorldAction::End, None) => return Err(Error::Invalid("This world's server is not running outside One Click 24.".into())),
            (WorldAction::End, Some(pid)) => {
                crate::win::proc::kill_pid(pid, &world_dir(&self.home, id).join("bedrock_server.exe"))?;
                lock(&self.outside).remove(id);
                crate::log::line(LOG, &format!("Ended the server of world {id} that was left running (pid {pid})."));
                self.wake();
                return Ok(Reply::done("Ended."));
            }
            _ => {}
        }
        if matches!(action, WorldAction::Start | WorldAction::StartAlone | WorldAction::Restart)
            && let Some(doing) = lock(&self.long).get(id).cloned()
        {
            return Err(Error::Invalid(format!("{} is busy {doing}. Wait for it to finish.", self.world_name(id))));
        }
        let starts = match action {
            WorldAction::Start => true,
            WorldAction::Restart => !is_busy(&runner.state()),
            _ => false,
        };
        if starts
            && !lock(&self.config).several_worlds
            && let Some((busy, name)) = self.busy_other(id)
        {
            return Ok(Reply::failed(format!("{name} is running. Only one world runs at a time.")).with(obj(vec![("busy", s(busy))])));
        }
        match action {
            WorldAction::Start => {
                let others = lock(&self.worlds).iter().any(|r| r.id() != id && is_active(&r.state()));
                let free = (self.probes.memory_mb)();
                let mut warnings = Vec::new();
                if others && free < LOW_MEMORY_MB {
                    warnings.push(format!("Only {free} MB of memory is free while another world runs. This world may be slow."));
                }
                runner.send(Input::Start);
                Ok(Reply::done("Starting.").warn(warnings))
            }
            WorldAction::Stop => {
                runner.send(Input::Stop);
                Ok(Reply::done("Stopping."))
            }
            WorldAction::Restart => {
                runner.send(Input::Restart);
                Ok(Reply::done("Restarting."))
            }
            WorldAction::Backup => {
                let _busy = self.begin_long(id, "backing up")?;
                let folder = runner.backup_now()?;
                Ok(Reply::done(format!("Backed up to {}.", folder.display())))
            }
            WorldAction::Command(text) => {
                worlds::check_command(&text)?;
                runner.send_command(&text)?;
                Ok(Reply::done("Sent."))
            }
            WorldAction::SetRun(on) => {
                self.change_world(id, |w| w.run = on)?;
                Ok(Reply::done(if on { "The world now starts with the engine." } else { "The world no longer starts with the engine." }))
            }
            WorldAction::End => unreachable!("answered above"),
            WorldAction::Rename(name) => self.rename(id, &runner, &name),
            WorldAction::SetPicture(path) => self.set_picture(id, &path),
            WorldAction::Clone(name) => self.clone_world(id, &runner, &name),
            WorldAction::Delete => self.delete(id, &runner),
            WorldAction::Backups => self.backups_of(id),
            WorldAction::Metrics => Ok(self.metrics_of(id)),
            WorldAction::Chat => self.chat_of(id, &runner),
            WorldAction::Say(text) => self.say(id, &runner, &text),
            WorldAction::TurnOnChat => self.turn_on_chat(id, &runner),
            WorldAction::Settings => self.settings(id),
            WorldAction::SetSettings(changes) => self.set_settings(id, &runner, &changes),
            WorldAction::GameRules => self.game_rules(id),
            WorldAction::SetGameRule { name, value } => self.set_game_rule(id, &runner, &name, &value),
            WorldAction::SetDefaultRole(role) => self.set_default_role(id, &runner, &role),
            WorldAction::Players => self.players(id, &runner),
            WorldAction::SetPlayer { xuid, name, allowed, ignores_limit, role } => self.set_player(id, &runner, &xuid, &name, allowed, ignores_limit, role.as_deref()),
            WorldAction::RemovePlayer(xuid) => self.remove_player(id, &runner, &xuid),
            WorldAction::Extras => self.extras(id),
            WorldAction::SetLimits(limits) => self.set_extra(id, &runner, crate::server::extras::LIMITS_FILE, |w| crate::server::extras::write_limits(w, &limits)),
            WorldAction::SetWords(words) => self.set_extra(id, &runner, crate::server::extras::WORDS_FILE, |w| crate::server::extras::write_words(w, &words).map(drop)),
            WorldAction::SetModules(modules) => self.set_extra(id, &runner, "script modules", |w| crate::server::extras::write_modules(w, &modules)),
            WorldAction::Restore(backup) => self.restore(id, &runner, &backup),
            WorldAction::SetVersion(version) => self.set_version(id, &runner, &version),
            WorldAction::Packs => self.packs_of(id),
            WorldAction::Mods => self.mods_of(id),
            WorldAction::InstallMod(path) => self.install_mod(id, &runner, mods::Source::File { path: Path::new(&path), texture: false }, None),
            WorldAction::InstallLibrary { kind, uuid, version } => self.install_library(id, &runner, &kind, &uuid, &version),
            WorldAction::SetMod { card, on } => self.set_mod(id, &runner, &card, on),
            WorldAction::UndoMod(card) => self.undo_mod(id, &runner, &card),
            WorldAction::CheckMod(card) => self.check_mod(id, &card),
            WorldAction::ModSettings(card) => self.mod_settings(id, &card),
            WorldAction::SetModSettings { card, looks, values } => self.set_mod_settings(id, &runner, &card, &looks, &values),
            WorldAction::SetPackOrder(cards) => self.set_pack_order(id, &runner, &cards),
            WorldAction::AddPack { kind, uuid, version } => self.add_pack(id, &runner, &kind, &uuid, &version),
            WorldAction::SetPack { kind, uuid, on } => self.change_pack(id, &runner, &kind, &uuid, |level, pack| crate::server::packs::set_on(level, pack, on)),
            WorldAction::MovePack { kind, uuid, up } => self.change_pack(id, &runner, &kind, &uuid, |level, pack| crate::server::packs::move_pack(level, pack, up)),
            WorldAction::RemovePack { kind, uuid } => self.change_pack(id, &runner, &kind, &uuid, crate::server::packs::remove_from_world),
            WorldAction::BetaApis => self.beta_apis(id, &runner),
            WorldAction::Export(path) => self.export(id, &runner, &path),
            WorldAction::SetBackup { enabled, hour, minute, keep, dir } => self.set_backup(id, &runner, enabled, (hour, minute), keep, dir),
            WorldAction::StartAlone => {
                if let Some(other) = lock(&self.outside).keys().find(|w| *w != id).cloned() {
                    let name = lock(&self.config).worlds.iter().find(|w| w.id == other).map_or(other.clone(), |w| w.name.clone());
                    return Err(Error::Invalid(format!("{name} is running outside One Click 24. End it first.")));
                }
                let others: Vec<Arc<WorldRunner>> = lock(&self.worlds).iter().filter(|r| r.id() != id && is_busy(&r.state())).cloned().collect();
                for other in &others {
                    other.send(Input::Stop);
                }
                if others.is_empty() {
                    runner.send(Input::Start);
                    return Ok(Reply::done("Starting."));
                }
                // Started once the others have let go of memory and ports, or after 60 s anyway.
                std::thread::spawn(move || {
                    let end = Instant::now() + Duration::from_secs(60);
                    while Instant::now() < end && others.iter().any(|o| is_busy(&o.state())) {
                        std::thread::sleep(Duration::from_millis(100));
                    }
                    runner.send(Input::Start);
                });
                Ok(Reply::done("Stopping the other world, then starting this one."))
            }
            WorldAction::SetAccount(account) => {
                if !matches!(runner.state(), WorldState::Stopped | WorldState::Failed(_)) {
                    return Err(Error::Invalid("Stop the world first.".into()));
                }
                let mut config = lock(&self.config);
                if let Some(account) = &account
                    && !config.accounts.iter().any(|a| &a.id == account)
                {
                    return Err(Error::Invalid(format!("There is no account {account}.")));
                }
                let world = config.worlds.iter_mut().find(|w| w.id == id).ok_or_else(|| Error::Invalid(format!("There is no world {id}.")))?;
                world.account.clone_from(&account);
                let name = world.name.clone();
                for a in &mut config.accounts {
                    if a.active_world.as_deref() == Some(id) && account.as_deref() != Some(a.id.as_str()) {
                        a.active_world = None;
                    }
                }
                self.save(&config)?;
                drop(config);
                self.wake();
                Ok(Reply::done(match account {
                    Some(_) => format!("{name} moved."),
                    None => format!("{name} is now Local only."),
                }))
            }
            WorldAction::SetTunnel(tunnel) => {
                if let Some(tunnel) = &tunnel {
                    parse_tunnel(tunnel)?;
                }
                let mut had_tunnel = false;
                let world = self.change_world(id, |w| {
                    had_tunnel = w.tunnel.is_some();
                    w.tunnel_ip = None;
                    w.tunnel = tunnel.clone();
                })?;
                if tunnel.is_none() && had_tunnel {
                    // Otherwise BDS keeps telling friends the old tunnel address.
                    let file = world_dir(&self.home, id).join("server.properties");
                    let mut props = crate::server::properties::Properties::load(&file)?;
                    props.remove("server-public-ip");
                    props.remove("server-udp-ports");
                    props.save(&file)?;
                }
                runner.update(world);
                Ok(Reply::done("Saved. It is used from the next start of the world."))
            }
        }
    }

    /// Another world that is starting, running, or waiting to restart, with its name.
    fn busy_other(&self, id: &str) -> Option<(String, String)> {
        let outside = lock(&self.outside).keys().find(|w| *w != id).cloned();
        let busy = match outside {
            Some(busy) => busy,
            None => lock(&self.worlds).iter().find(|r| r.id() != id && is_busy(&r.state()))?.id().to_string(),
        };
        let name = lock(&self.config).worlds.iter().find(|w| w.id == busy).map_or_else(|| busy.clone(), |w| w.name.clone());
        Some((busy, name))
    }

    /// Forgets outside servers that have ended by themselves.
    fn check_outside(&self) {
        if lock(&self.outside).is_empty() {
            return;
        }
        let Ok(running) = (self.probes.running_servers)() else { return };
        lock(&self.outside).retain(|_, pid| running.iter().any(|(p, _)| p == pid));
    }

    fn several_worlds(&self, on: bool) -> Result<Reply> {
        let mut config = lock(&self.config);
        config.several_worlds = on;
        self.save(&config)?;
        Ok(Reply::done(if on { "Several worlds may run at once." } else { "Only one world runs at a time." }))
    }

    fn change_world(&self, id: &str, change: impl FnOnce(&mut WorldConfig)) -> Result<WorldConfig> {
        let mut config = lock(&self.config);
        let world = config.worlds.iter_mut().find(|w| w.id == id).ok_or_else(|| Error::Invalid(format!("There is no world {id}.")))?;
        change(world);
        let world = world.clone();
        self.save(&config)?;
        Ok(world)
    }

    /// Starts a device-code sign-in. Its result waits for `AccountWait`.
    fn account_add(me: &Arc<Inner>) -> Result<Reply> {
        let code = request_code(&*me.http)?;
        let login = lock(&me.config).new_id();
        let (tx, rx) = channel();
        lock(&me.logins).insert(login.clone(), rx);
        let (user_code, uri) = (code.user_code.clone(), code.verification_uri.clone());
        let (inner, staging) = (me.clone(), me.home.join("accounts").join(format!("{login}.tmp")));
        std::thread::spawn(move || {
            let signed_in = || -> Result<(SavedLogin, Profile)> {
                let saved = wait_for_code(&*inner.http, &code, &|ms| std::thread::sleep(Duration::from_millis(ms)))?;
                let _ = std::fs::remove_dir_all(&staging);
                saved.save(&staging)?;
                let profile = Auth::new(inner.http.clone(), saved, staging.clone())?.profile()?;
                // Asking for the profile may have renewed the refresh token: keep the newest one.
                let saved = SavedLogin::load(&staging)?.ok_or_else(|| Error::Protocol("the new login was not saved".into()))?;
                Ok((saved, profile))
            };
            let result = signed_in().and_then(|(saved, profile)| inner.keep_account(saved, &profile));
            let _ = std::fs::remove_dir_all(&staging);
            let _ = tx.send(result);
        });
        Ok(Reply::done(format!("Open {uri} and enter the code {user_code}. Sign in with the Xbox account of the bot, not the one you play with."))
            .with(obj(vec![("login", s(&login)), ("code", s(&user_code)), ("uri", s(&uri))])))
    }

    /// Saves a finished sign-in. The same Xbox account replaces its old login.
    fn keep_account(&self, saved: SavedLogin, profile: &Profile) -> Result<AccountConfig> {
        let mut config = lock(&self.config);
        let existing = config.accounts.iter().position(|a| a.xuid == profile.xuid);
        let id = existing.map_or_else(|| config.new_id(), |i| config.accounts[i].id.clone());
        saved.save(&self.home.join("accounts").join(&id))?;
        let account = match existing {
            Some(i) => {
                config.accounts[i].gamertag = profile.gamertag.clone();
                config.accounts[i].clone()
            }
            None => {
                let account = AccountConfig { id: id.clone(), gamertag: profile.gamertag.clone(), xuid: profile.xuid.clone(), ..AccountConfig::default() };
                config.accounts.push(account.clone());
                account
            }
        };
        self.save(&config)?;
        drop(config);
        lock(&self.needs_login).remove(&id);
        // A running bot keeps the old login; the next pass starts it with the new one.
        if let Some(running) = lock(&self.bots).remove(&id) {
            running.bot.stop();
        }
        self.wake();
        crate::log::line(LOG, &format!("Signed in {} ({}).", account.gamertag, account.xuid));
        Ok(account)
    }

    fn account_wait(&self, login: &str) -> Result<Reply> {
        let rx = lock(&self.logins).remove(login).ok_or_else(|| Error::Invalid("That sign-in is unknown or already finished.".into()))?;
        let account = rx.recv_timeout(LOGIN_LIMIT).map_err(|_| Error::Invalid("The sign-in did not finish in time. Start it again.".into()))??;
        Ok(Reply::done(format!("Signed in as {} ({}).", account.gamertag, account.xuid)).with(obj(vec![("id", s(&account.id))])))
    }

    fn account_remove(&self, id: &str) -> Result<Reply> {
        {
            let mut config = lock(&self.config);
            let before = config.accounts.len();
            config.accounts.retain(|a| a.id != id);
            if config.accounts.len() == before {
                return Err(Error::Invalid(format!("There is no account {id}.")));
            }
            for world in config.worlds.iter_mut().filter(|w| w.account.as_deref() == Some(id)) {
                world.account = None;
            }
            self.save(&config)?;
        }
        if let Some(running) = lock(&self.bots).remove(id) {
            running.bot.stop();
        }
        let _ = std::fs::remove_dir_all(self.home.join("accounts").join(id));
        Ok(Reply::done("Removed the account and its saved login."))
    }

    /// Makes `world` the one the account's bot shows. A world nobody owns becomes the account's.
    fn account_use(&self, id: &str, world: &str) -> Result<Reply> {
        {
            let mut config = lock(&self.config);
            let Some(target) = config.worlds.iter().find(|w| w.id == world) else {
                return Err(Error::Invalid(format!("There is no world {world}.")));
            };
            if !config.accounts.iter().any(|a| a.id == id) {
                return Err(Error::Invalid(format!("There is no account {id}.")));
            }
            if let Some(owner) = target.account.as_deref().filter(|owner| *owner != id) {
                let owner = config.accounts.iter().find(|a| a.id == owner).map_or(owner, |a| a.gamertag.as_str());
                return Err(Error::Invalid(format!("{} belongs to {owner}. Move it first.", target.name)));
            }
            for w in config.worlds.iter_mut().filter(|w| w.id == world) {
                w.account = Some(id.to_string());
            }
            for a in config.accounts.iter_mut().filter(|a| a.id == id) {
                a.active_world = Some(world.to_string());
            }
            self.save(&config)?;
        }
        self.wake();
        Ok(Reply::done("The bot now shows that world."))
    }

    fn bot_settings(&self, id: &str, settings: BotSettings) -> Result<Reply> {
        {
            let mut config = lock(&self.config);
            let account = config.accounts.iter_mut().find(|a| a.id == id).ok_or_else(|| Error::Invalid(format!("There is no account {id}.")))?;
            account.bot = settings.clone();
            self.save(&config)?;
        }
        if let Some(running) = lock(&self.bots).get(id) {
            running.bot.change_settings(settings);
        }
        Ok(Reply::done("Saved."))
    }

    /// Records the choice. The client has already made or removed the logon task, elevated.
    fn autostart(&self, on: bool) -> Result<Reply> {
        let mut config = lock(&self.config);
        config.autostart = on;
        self.save(&config)?;
        Ok(Reply::done(if on { "The engine now starts when you sign in to Windows." } else { "The engine no longer starts with Windows." }))
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::auth::fake::{TempDir, services};
    use crate::net::fake::FakeHttp;
    use crate::server::runner::tests::fake;
    use std::collections::HashMap;
    use std::time::{Duration, Instant};

    /// Bots that only write down what happens to them.
    #[derive(Default)]
    struct Notebook(Mutex<Vec<String>>);

    struct NotedBot(Arc<Notebook>);

    impl RunningBot for NotedBot {
        fn stop(&self) {
            self.0.0.lock().unwrap().push("stop".into());
        }
        fn change_settings(&self, settings: BotSettings) {
            self.0.0.lock().unwrap().push(format!("settings {}", settings.update_seconds));
        }
    }

    impl BotLauncher for Arc<Notebook> {
        fn launch(&self, dir: &Path, server: SocketAddr, _settings: BotSettings, _done: Box<dyn FnOnce(Result<Finish>) + Send>, _relayed: crate::bot::runner::Relayed) -> Result<Box<dyn RunningBot>> {
            let account = dir.file_name().unwrap().to_string_lossy();
            self.0.lock().unwrap().push(format!("start {account} {}", server.port()));
            Ok(Box::new(NotedBot(self.clone())))
        }
    }

    pub(crate) struct Bench {
        dir: TempDir,
        notes: Arc<Notebook>,
        pub(crate) engine: Engine,
    }

    impl Bench {
        pub(crate) fn home(&self) -> PathBuf {
            self.dir.0.clone()
        }

        fn notes(&self) -> Vec<String> {
            self.notes.0.lock().unwrap().clone()
        }

        pub(crate) fn state(&self, id: &str) -> String {
            let reply = self.engine.handle(Request::Status);
            let Json::Arr(worlds) = reply.data.get("worlds").unwrap().clone() else { panic!() };
            let world = worlds.into_iter().find(|w| w.get("id").and_then(Json::str) == Some(id)).unwrap();
            world.get("state").and_then(Json::str).unwrap().to_string()
        }

        pub(crate) fn wait_state(&self, id: &str, wanted: &str, limit: u64) {
            let end = Instant::now() + Duration::from_secs(limit);
            while Instant::now() < end {
                if self.state(id) == wanted {
                    return;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            panic!("{id} never {wanted}; it is {}", self.state(id));
        }

        fn wait_notes(&self, wanted: &[&str], limit: u64) {
            let end = Instant::now() + Duration::from_secs(limit);
            while Instant::now() < end {
                if self.notes() == wanted {
                    return;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            assert_eq!(self.notes(), wanted);
        }
    }

    pub(crate) fn world(id: &str, port: u16, run: bool) -> WorldConfig {
        WorldConfig { id: id.into(), name: format!("World {id}"), version: "1.26.70.3".into(), port, port_v6: port + 1, run, ..WorldConfig::default() }
    }

    pub(crate) fn account(id: &str, active: Option<&str>) -> AccountConfig {
        AccountConfig { id: id.into(), gamertag: format!("Bot {id}"), xuid: "25".into(), active_world: active.map(String::from), ..AccountConfig::default() }
    }

    /// An engine over a temporary home whose worlds run the fake server in `modes`.
    pub(crate) fn bench(config: Config, modes: &[(&str, &str)], memory: fn() -> u64, http: FakeHttp) -> Bench {
        bench_in(TempDir::new(), config, modes, memory, http, || Ok(Vec::new()))
    }

    fn bench_in(dir: TempDir, config: Config, modes: &[(&str, &str)], memory: fn() -> u64, http: FakeHttp, running_servers: fn() -> Result<Vec<(u32, PathBuf)>>) -> Bench {
        bench_full(dir, config, modes, memory, http, running_servers, || false)
    }

    #[allow(clippy::too_many_arguments)]
    fn bench_full(dir: TempDir, config: Config, modes: &[(&str, &str)], memory: fn() -> u64, http: FakeHttp, running_servers: fn() -> Result<Vec<(u32, PathBuf)>>, standby: fn() -> bool) -> Bench {
        for w in &config.worlds {
            let wdir = dir.0.join("worlds").join(&w.id);
            // The files the fake server names in its `save query` answer.
            std::fs::create_dir_all(wdir.join("worlds/L/db")).unwrap();
            std::fs::write(wdir.join("server.properties"), "level-name=L\n").unwrap();
            std::fs::write(wdir.join("worlds/L/level.dat"), "abcdef").unwrap();
            std::fs::write(wdir.join("worlds/L/db/000005.ldb"), "0123456789").unwrap();
        }
        config.save(&dir.0).unwrap();
        let modes: HashMap<String, String> = modes.iter().map(|(w, m)| (w.to_string(), m.to_string())).collect();
        let notes = Arc::new(Notebook::default());
        let probes = Probes {
            program: Arc::new(move |home: &Path, world: &WorldConfig| Program {
                dir: home.join("worlds").join(&world.id),
                ..fake(modes.get(&world.id).map_or("normal", String::as_str))
            }),
            memory_mb: memory,
            now: || LocalTime { year: 2026, month: 12, day: 15, hour: 10, minute: 0, second: 0 },
            standby,
            cores: || 6,
            bots: Arc::new(notes.clone()),
            running_servers,
        };
        let engine = Engine::start_with(dir.0.clone(), Arc::new(http), probes).unwrap();
        Bench { dir, notes, engine }
    }

    pub(crate) fn plenty() -> u64 {
        8000
    }

    #[test]
    fn world_with_run_true_starts_with_the_engine() {
        let config = Config { worlds: vec![world("a1", 19132, true), world("b2", 19134, false)], ..Config::default() };
        let b = bench(config, &[], plenty, FakeHttp::default());
        b.wait_state("a1", "running", 10);
        assert_eq!(b.state("b2"), "stopped");
        b.engine.shutdown();
    }

    #[test]
    fn bot_follows_the_world() {
        let config = Config { worlds: vec![world("a1", 19132, true)], accounts: vec![account("c3", Some("a1"))], ..Config::default() };
        let b = bench(config, &[("a1", "crash_after_start")], plenty, FakeHttp::default());
        b.wait_notes(&["start c3 19132", "stop", "start c3 19132"], 12);
        b.engine.shutdown();
    }

    #[test]
    fn changing_the_active_world_moves_the_bot() {
        let config = Config { worlds: vec![world("a1", 19132, true), world("b2", 19134, true)], accounts: vec![account("c3", Some("a1"))], several_worlds: true, ..Config::default() };
        let b = bench(config, &[], plenty, FakeHttp::default());
        b.wait_state("b2", "running", 10);
        b.wait_notes(&["start c3 19132"], 10);
        assert!(b.engine.handle(Request::AccountUse { id: "c3".into(), world: "b2".into() }).ok);
        b.wait_notes(&["start c3 19132", "stop", "start c3 19134"], 5);
        let saved = Config::load(&b.home()).unwrap();
        assert_eq!(saved.accounts[0].active_world.as_deref(), Some("b2"));
        assert!(!b.engine.handle(Request::AccountUse { id: "c3".into(), world: "nope".into() }).ok);
        b.engine.shutdown();
    }

    fn owned(id: &str, port: u16, run: bool, owner: &str) -> WorldConfig {
        WorldConfig { account: Some(owner.into()), ..world(id, port, run) }
    }

    fn status_world(b: &Bench, id: &str) -> Json {
        let reply = b.engine.handle(Request::Status);
        let Json::Arr(worlds) = reply.data.get("worlds").unwrap().clone() else { panic!() };
        worlds.into_iter().find(|w| w.get("id").and_then(Json::str) == Some(id)).unwrap()
    }

    #[test]
    fn an_account_keeps_its_other_worlds_when_it_shows_one() {
        let config = Config { worlds: vec![owned("a1", 19132, false, "c3"), owned("b2", 19134, false, "c3")], accounts: vec![account("c3", Some("a1"))], ..Config::default() };
        let b = bench(config, &[], plenty, FakeHttp::default());
        let reply = b.engine.handle(Request::AccountUse { id: "c3".into(), world: "b2".into() });
        assert!(reply.ok, "{}", reply.message);
        let saved = Config::load(&b.home()).unwrap();
        assert_eq!(saved.worlds.iter().map(|w| w.account.as_deref()).collect::<Vec<_>>(), [Some("c3"), Some("c3")]);
        assert_eq!(saved.accounts[0].active_world.as_deref(), Some("b2"));
        b.engine.shutdown();
    }

    #[test]
    fn a_world_of_another_account_is_not_taken() {
        let config = Config { worlds: vec![owned("a1", 19132, false, "d4")], accounts: vec![account("c3", None), account("d4", None)], ..Config::default() };
        let b = bench(config, &[], plenty, FakeHttp::default());
        let reply = b.engine.handle(Request::AccountUse { id: "c3".into(), world: "a1".into() });
        assert!(!reply.ok);
        assert_eq!(reply.message, "World a1 belongs to Bot d4. Move it first.");
        assert_eq!(Config::load(&b.home()).unwrap().worlds[0].account.as_deref(), Some("d4"));
        b.engine.shutdown();
    }

    #[test]
    fn moving_a_running_world_is_refused() {
        let config = Config { worlds: vec![world("a1", 19132, true)], accounts: vec![account("c3", None)], ..Config::default() };
        let b = bench(config, &[], plenty, FakeHttp::default());
        b.wait_state("a1", "running", 10);
        let reply = b.engine.handle(Request::World { id: "a1".into(), action: WorldAction::SetAccount(Some("c3".into())) });
        assert!(!reply.ok);
        assert_eq!(reply.message, "Stop the world first.");
        assert_eq!(Config::load(&b.home()).unwrap().worlds[0].account, None);
        b.engine.shutdown();
    }

    #[test]
    fn moving_a_shown_world_clears_it_from_the_old_account() {
        let config = Config { worlds: vec![owned("a1", 19132, false, "c3")], accounts: vec![account("c3", Some("a1")), account("d4", None)], ..Config::default() };
        let b = bench(config, &[], plenty, FakeHttp::default());
        let reply = b.engine.handle(Request::World { id: "a1".into(), action: WorldAction::SetAccount(Some("d4".into())) });
        assert!(reply.ok, "{}", reply.message);
        let saved = Config::load(&b.home()).unwrap();
        assert_eq!(saved.worlds[0].account.as_deref(), Some("d4"));
        assert_eq!((saved.accounts[0].active_world.as_deref(), saved.accounts[1].active_world.as_deref()), (None, None));
        assert!(!b.engine.handle(Request::World { id: "a1".into(), action: WorldAction::SetAccount(Some("nope".into())) }).ok);
        assert!(b.engine.handle(Request::World { id: "a1".into(), action: WorldAction::SetAccount(None) }).ok);
        assert_eq!(Config::load(&b.home()).unwrap().worlds[0].account, None);
        b.engine.shutdown();
    }

    #[test]
    fn status_has_shown_mode_and_picture() {
        let config = Config { worlds: vec![owned("a1", 19132, false, "c3"), owned("b2", 19134, false, "c3")], accounts: vec![account("c3", Some("a1"))], ..Config::default() };
        let b = bench(config, &[], plenty, FakeHttp::default());
        std::fs::write(b.home().join("worlds/a1/server.properties"), "level-name=L\ngamemode=creative\n").unwrap();
        let icon = b.home().join("worlds").join("a1").join("worlds").join("L").join("world_icon.jpeg");
        std::fs::write(&icon, [0xFF, 0xD8, 0xFF]).unwrap();
        std::fs::write(b.home().join("worlds/b2/server.properties"), "level-name=L\ngamemode=2\n").unwrap();
        let a1 = status_world(&b, "a1");
        assert_eq!(a1.get("shown").and_then(Json::bool), Some(true));
        assert_eq!(a1.get("mode").and_then(Json::str), Some("creative"));
        assert_eq!(a1.get("picture").and_then(Json::str), Some(icon.to_string_lossy().as_ref()));
        let b2 = status_world(&b, "b2");
        assert_eq!(b2.get("shown").and_then(Json::bool), Some(false));
        assert_eq!(b2.get("mode").and_then(Json::str), Some("adventure"));
        assert_eq!(b2.get("picture"), Some(&Json::Null));
        std::fs::write(b.home().join("worlds/b2/server.properties"), "level-name=L\n").unwrap();
        assert_eq!(status_world(&b, "b2").get("mode").and_then(Json::str), Some("survival"), "BDS plays survival when gamemode is missing");
        std::fs::remove_file(b.home().join("worlds/b2/server.properties")).unwrap();
        assert_eq!(status_world(&b, "b2").get("mode").and_then(Json::str), Some("unknown"));
        b.engine.shutdown();
    }

    #[test]
    fn status_has_awake_and_next_backup() {
        let mut later = world("b2", 19134, false);
        later.backup.hour = 22;
        later.backup.minute = 30;
        let config = Config { worlds: vec![world("a1", 19132, false), later], ..Config::default() };
        let b = bench(config, &[], plenty, FakeHttp::default());
        let status = b.engine.handle(Request::Status).data;
        assert_eq!(status.get("awake").and_then(Json::bool), Some(false));
        assert_eq!(status.get("standby_warning").and_then(Json::bool), Some(false));
        assert_eq!(status.get("next_backup").and_then(Json::str), Some("22:30"), "the clock says 10:00, so 04:00 has passed today");
        assert!(b.engine.handle(Request::World { id: "a1".into(), action: WorldAction::Start }).ok);
        b.wait_state("a1", "running", 10);
        assert_eq!(b.engine.handle(Request::Status).data.get("awake").and_then(Json::bool), Some(true));
        b.engine.shutdown();
        let none = bench(Config { worlds: vec![WorldConfig { backup: crate::app::config::BackupConfig { enabled: false, ..Default::default() }, ..world("a1", 19132, false) }], ..Config::default() }, &[], plenty, FakeHttp::default());
        assert_eq!(none.engine.handle(Request::Status).data.get("next_backup"), Some(&Json::Null));
        none.engine.shutdown();
    }

    #[test]
    fn a_second_start_is_refused_with_the_busy_world() {
        let config = Config { worlds: vec![world("a1", 19132, true), world("b2", 19134, false)], ..Config::default() };
        let b = bench(config, &[], plenty, FakeHttp::default());
        b.wait_state("a1", "running", 10);
        let reply = b.engine.handle(Request::World { id: "b2".into(), action: WorldAction::Start });
        assert!(!reply.ok);
        assert_eq!(reply.message, "World a1 is running. Only one world runs at a time.");
        assert_eq!(reply.data.get("busy").and_then(Json::str), Some("a1"));
        assert_eq!(b.state("b2"), "stopped");
        assert_eq!(b.engine.handle(Request::Status).data.get("several_worlds").and_then(Json::bool), Some(false));
        b.engine.shutdown();
    }

    #[test]
    fn start_alone_stops_the_other_world_first() {
        let config = Config { worlds: vec![world("a1", 19132, true), world("b2", 19134, false)], ..Config::default() };
        let b = bench(config, &[], plenty, FakeHttp::default());
        b.wait_state("a1", "running", 10);
        let reply = b.engine.handle(Request::World { id: "b2".into(), action: WorldAction::StartAlone });
        assert!(reply.ok, "{}", reply.message);
        b.wait_state("b2", "running", 15);
        assert_eq!(b.state("a1"), "stopped");
        b.engine.shutdown();
    }

    #[test]
    fn several_worlds_on_lets_both_run() {
        let config = Config { worlds: vec![world("a1", 19132, true), world("b2", 19134, false)], ..Config::default() };
        let b = bench(config, &[], plenty, FakeHttp::default());
        b.wait_state("a1", "running", 10);
        assert!(b.engine.handle(Request::SeveralWorlds(true)).ok);
        assert!(Config::load(&b.home()).unwrap().several_worlds);
        let reply = b.engine.handle(Request::World { id: "b2".into(), action: WorldAction::Start });
        assert!(reply.ok, "{}", reply.message);
        b.wait_state("b2", "running", 10);
        assert_eq!(b.state("a1"), "running");
        b.engine.shutdown();
    }

    #[test]
    fn only_the_first_run_world_starts_with_the_engine() {
        let config = Config { worlds: vec![world("a1", 19132, true), world("b2", 19134, true)], ..Config::default() };
        let b = bench(config, &[], plenty, FakeHttp::default());
        b.wait_state("a1", "running", 10);
        std::thread::sleep(Duration::from_millis(500));
        assert_eq!(b.state("b2"), "stopped");
        b.engine.shutdown();
    }

    /// Pretends that the server of world a1, in the folder the test's home will have, still runs.
    fn a1_left_running() -> Result<Vec<(u32, PathBuf)>> {
        let home = LEFT_HOME.lock().unwrap().clone().unwrap();
        Ok(vec![(4242, home.join("worlds").join("a1").join("BEDROCK_SERVER.EXE")), (77, PathBuf::from(r"C:\elsewhere\bedrock_server.exe"))])
    }

    static LEFT_HOME: Mutex<Option<PathBuf>> = Mutex::new(None);
    /// Tests that use `a1_left_running` share LEFT_HOME, so they take turns.
    static LEFT_TURN: Mutex<()> = Mutex::new(());

    /// A bench whose world a1 was left running by an earlier engine.
    fn bench_left(config: Config) -> (std::sync::MutexGuard<'static, ()>, Bench) {
        let turn = LEFT_TURN.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let dir = TempDir::new();
        *LEFT_HOME.lock().unwrap() = Some(dir.0.clone());
        (turn, bench_in(dir, config, &[], plenty, FakeHttp::default(), a1_left_running))
    }

    #[test]
    fn start_alone_refuses_while_another_world_is_outside() {
        let config = Config { worlds: vec![world("a1", 19132, true), world("b2", 19134, false)], ..Config::default() };
        let (_turn, b) = bench_left(config);
        assert_eq!(b.state("a1"), "outside");
        let reply = b.engine.handle(Request::World { id: "b2".into(), action: WorldAction::StartAlone });
        assert!(!reply.ok);
        assert_eq!(reply.message, "World a1 is running outside One Click 24. End it first.");
        std::thread::sleep(Duration::from_millis(500));
        assert_eq!(b.state("b2"), "stopped");
        b.engine.shutdown();
    }

    #[test]
    fn outside_worlds_are_found_before_any_world_starts() {
        let config = Config { worlds: vec![world("b2", 19134, true), world("a1", 19132, true)], ..Config::default() };
        let (_turn, b) = bench_left(config);
        std::thread::sleep(Duration::from_millis(500));
        assert_eq!(b.state("a1"), "outside");
        assert_eq!(b.state("b2"), "stopped", "the outside server holds the one world slot");
        b.engine.shutdown();
    }

    #[test]
    fn outside_worlds_are_not_backed_up() {
        let config = Config { worlds: vec![world("a1", 19132, true)], ..Config::default() };
        let (_turn, b) = bench_left(config.clone());
        let reply = b.engine.handle(Request::World { id: "a1".into(), action: WorldAction::Backup });
        assert!(!reply.ok);
        assert_eq!(reply.message, "World a1 is already running outside One Click 24. End it first.");
        std::thread::sleep(Duration::from_millis(1500));
        let (dir, _) = crate::server::backup::backup_dir(&b.home(), &config.worlds[0]);
        assert_eq!(crate::server::backup::newest(&dir), None, "the daily backup skips a server it does not run");
        b.engine.shutdown();
    }

    #[test]
    fn restart_of_a_stopped_world_keeps_the_one_world_rule() {
        let config = Config { worlds: vec![world("a1", 19132, true), world("b2", 19134, false)], ..Config::default() };
        let b = bench(config, &[], plenty, FakeHttp::default());
        b.wait_state("a1", "running", 10);
        let reply = b.engine.handle(Request::World { id: "b2".into(), action: WorldAction::Restart });
        assert!(!reply.ok, "{}", reply.message);
        assert_eq!(reply.data.get("busy").and_then(Json::str), Some("a1"));
        std::thread::sleep(Duration::from_millis(500));
        assert_eq!(b.state("b2"), "stopped");
        b.engine.shutdown();
    }

    #[test]
    fn a_stopping_world_still_holds_the_slot() {
        let config = Config { worlds: vec![world("a1", 19132, true), world("b2", 19134, false)], ..Config::default() };
        let b = bench(config, &[("a1", "ignores_stop")], plenty, FakeHttp::default());
        b.wait_state("a1", "running", 10);
        assert!(b.engine.handle(Request::World { id: "a1".into(), action: WorldAction::Restart }).ok);
        b.wait_state("a1", "stopping", 5);
        let reply = b.engine.handle(Request::World { id: "b2".into(), action: WorldAction::Start });
        assert!(!reply.ok, "a world that is stopping to restart still holds the slot");
        b.engine.shutdown();
    }

    static STANDBY_ASKED: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

    #[test]
    fn status_does_not_ask_windows_about_standby_each_time() {
        let counted = || {
            STANDBY_ASKED.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            true
        };
        let b = bench_full(TempDir::new(), Config { worlds: vec![world("a1", 19132, false)], ..Config::default() }, &[], plenty, FakeHttp::default(), || Ok(Vec::new()), counted);
        for _ in 0..5 {
            assert_eq!(b.engine.handle(Request::Status).data.get("standby_warning").and_then(Json::bool), Some(true));
        }
        assert_eq!(STANDBY_ASKED.load(std::sync::atomic::Ordering::SeqCst), 1, "asked once, at start");
        b.engine.shutdown();
    }

    #[test]
    fn a_server_left_running_is_not_started_twice() {
        let _turn = LEFT_TURN.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let dir = TempDir::new();
        *LEFT_HOME.lock().unwrap() = Some(dir.0.clone());
        let config = Config { worlds: vec![world("a1", 19132, true), world("b2", 19134, true)], accounts: vec![account("c3", Some("a1"))], ..Config::default() };
        let b = bench_in(dir, config, &[], plenty, FakeHttp::default(), a1_left_running);
        b.wait_state("b2", "stopped", 1);
        std::thread::sleep(Duration::from_millis(500));
        assert_eq!(b.state("a1"), "outside");
        assert_eq!(b.state("b2"), "stopped", "the outside server holds the one world slot");
        assert_eq!(status_world(&b, "a1").get("pid").and_then(Json::i64), Some(4242));
        let reply = b.engine.handle(Request::World { id: "a1".into(), action: WorldAction::Start });
        assert!(!reply.ok);
        assert_eq!(reply.message, "World a1 is already running outside One Click 24. End it first.");
        assert!(!b.engine.handle(Request::World { id: "a1".into(), action: WorldAction::StartAlone }).ok);
        assert!(!b.engine.handle(Request::World { id: "b2".into(), action: WorldAction::End }).ok, "End is only for outside servers");
        assert!(b.notes().is_empty(), "no bot for a server the engine does not run: {:?}", b.notes());
        assert!(b.engine.handle(Request::Status).data.get("awake").and_then(Json::bool) == Some(true));
        b.engine.shutdown();
    }

    #[test]
    fn end_kills_only_the_outside_server() {
        let dir = TempDir::new();
        let wdir = dir.0.join("worlds").join("a1");
        std::fs::create_dir_all(&wdir).unwrap();
        let exe = wdir.join("bedrock_server.exe");
        std::fs::copy(std::env::current_exe().unwrap(), &exe).unwrap();
        let fake = fake("normal");
        let mut left = std::process::Command::new(&exe).args(&fake.args).envs(fake.env.iter().map(|(k, v)| (k, v))).current_dir(&wdir).stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::null()).spawn().unwrap();
        let config = Config { worlds: vec![world("a1", 19132, true)], ..Config::default() };
        let b = bench_in(dir, config, &[], plenty, FakeHttp::default(), || crate::win::proc::running_exe_paths("bedrock_server.exe"));
        assert_eq!(b.state("a1"), "outside");
        let reply = b.engine.handle(Request::World { id: "a1".into(), action: WorldAction::End });
        assert!(reply.ok, "{}", reply.message);
        let end = Instant::now() + Duration::from_secs(5);
        while left.try_wait().unwrap().is_none() && Instant::now() < end {
            std::thread::sleep(Duration::from_millis(50));
        }
        assert!(left.try_wait().unwrap().is_some(), "the left server was ended");
        assert_eq!(b.state("a1"), "stopped");
        b.engine.shutdown();
    }

    #[test]
    fn low_memory_is_a_warning_not_a_refusal() {
        let config = Config { worlds: vec![world("a1", 19132, true), world("b2", 19134, false)], several_worlds: true, ..Config::default() };
        let b = bench(config, &[], || 800, FakeHttp::default());
        b.wait_state("a1", "running", 10);
        let reply = b.engine.handle(Request::World { id: "b2".into(), action: WorldAction::Start });
        assert!(reply.ok, "{}", reply.message);
        assert!(reply.warnings.iter().any(|w| w.contains("800 MB")), "{:?}", reply.warnings);
        b.wait_state("b2", "running", 10);
        b.engine.shutdown();
    }

    #[test]
    fn missed_backup_runs_at_start() {
        let config = Config { worlds: vec![world("a1", 19132, false)], ..Config::default() };
        let b = bench(config, &[], plenty, FakeHttp::default());
        let backups = b.home().join("backups").join("a1");
        let end = Instant::now() + Duration::from_secs(10);
        while crate::server::backup::newest(&backups).is_none() && Instant::now() < end {
            std::thread::sleep(Duration::from_millis(50));
        }
        let newest = crate::server::backup::newest(&backups).expect("a backup at start");
        assert!(backups.join(newest).join("worlds/L/level.dat").exists());
        b.engine.shutdown();
    }

    #[test]
    fn missed_backup_of_a_world_that_starts_with_the_engine() {
        let config = Config { worlds: vec![world("a1", 19132, true)], ..Config::default() };
        let b = bench(config, &[], plenty, FakeHttp::default());
        let backups = b.home().join("backups").join("a1");
        let end = Instant::now() + Duration::from_secs(10);
        while crate::server::backup::newest(&backups).is_none() && Instant::now() < end {
            std::thread::sleep(Duration::from_millis(50));
        }
        assert!(crate::server::backup::newest(&backups).is_some(), "the backup waits for the start instead of being dropped");
        b.engine.shutdown();
    }

    #[test]
    fn status_answers_during_an_import() {
        let b = bench(Config::default(), &[], plenty, FakeHttp::default());
        let source = b.home().join("source server");
        crate::server::layout::tests::fake_version(&source);
        std::fs::write(source.join("server.properties"), "level-name=L\n").unwrap();
        let db = source.join("worlds/L/db");
        std::fs::create_dir_all(&db).unwrap();
        for i in 0..3000 {
            std::fs::write(db.join(format!("{i:06}.ldb")), [7u8; 512]).unwrap();
        }
        let began = Instant::now();
        let slowest = std::thread::scope(|scope| {
            let import = scope.spawn(|| b.engine.handle(Request::Import { source: source.to_string_lossy().into_owned(), name: None, tunnel: None }));
            let mut slowest = Duration::ZERO;
            while !import.is_finished() {
                let asked_at = Instant::now();
                assert!(b.engine.handle(Request::Status).ok);
                slowest = slowest.max(asked_at.elapsed());
                std::thread::sleep(Duration::from_millis(5));
            }
            let reply = import.join().unwrap();
            assert!(reply.ok, "{}", reply.message);
            slowest
        });
        assert!(slowest < Duration::from_millis(300), "status waited {slowest:?} for the import");
        assert!(began.elapsed() > Duration::from_millis(600), "the import was too quick to tell: {:?}", began.elapsed());
        b.engine.shutdown();
    }

    #[test]
    fn removing_the_tunnel_stops_advertising_it() {
        let config = Config { worlds: vec![WorldConfig { tunnel: Some("h.ply.gg:5".into()), tunnel_ip: Some("1.2.3.4".into()), ..world("a1", 19132, false) }], ..Config::default() };
        let b = bench(config, &[], plenty, FakeHttp::default());
        let file = b.home().join("worlds/a1/server.properties");
        std::fs::write(&file, "level-name=L\nserver-public-ip=1.2.3.4\nserver-udp-ports=5:19132\n").unwrap();
        assert!(b.engine.handle(Request::World { id: "a1".into(), action: WorldAction::SetTunnel(None) }).ok);
        let props = crate::server::properties::Properties::load(&file).unwrap();
        assert_eq!((props.get("server-public-ip"), props.get("server-udp-ports"), props.get("level-name")), (None, None, Some("L")));
        b.engine.shutdown();
    }

    #[test]
    fn shutdown_stops_every_world() {
        let config = Config { worlds: vec![world("a1", 19132, true), world("b2", 19134, true)], accounts: vec![account("c3", Some("a1"))], several_worlds: true, ..Config::default() };
        let b = bench(config, &[], plenty, FakeHttp::default());
        b.wait_state("a1", "running", 10);
        b.wait_state("b2", "running", 10);
        let started = Instant::now();
        b.engine.shutdown();
        assert!(started.elapsed() < Duration::from_secs(3), "{:?}", started.elapsed());
        assert_eq!(b.notes().last().map(String::as_str), Some("stop"), "the bot stops too");
        assert!(b.engine.wants_exit());
    }

    #[test]
    fn account_login_saves_xuid_from_xbox() {
        let http = services();
        http.add("POST https://login.live.com/oauth20_connect.srf", 200, r#"{"user_code":"AB12","device_code":"DC","verification_uri":"https://www.microsoft.com/link","interval":1,"expires_in":900}"#, &[]);
        let b = bench(Config::default(), &[], plenty, http);
        let started = b.engine.handle(Request::AccountAdd);
        assert!(started.ok, "{}", started.message);
        assert_eq!(started.data.get("code").and_then(Json::str), Some("AB12"));
        let login = started.data.get("login").and_then(Json::str).unwrap().to_string();
        let done = b.engine.handle(Request::AccountWait { login });
        assert!(done.ok, "{}", done.message);
        let config = Config::load(&b.home()).unwrap();
        assert_eq!((config.accounts[0].gamertag.as_str(), config.accounts[0].xuid.as_str()), ("Bot Name", "2535"));
        assert!(b.home().join("accounts").join(&config.accounts[0].id).join("login.dat").exists());
        let again = b.engine.handle(Request::AccountAdd);
        let login = again.data.get("login").and_then(Json::str).unwrap().to_string();
        assert!(b.engine.handle(Request::AccountWait { login }).ok);
        assert_eq!(Config::load(&b.home()).unwrap().accounts.len(), 1, "the same xuid replaces the old login");
        b.engine.shutdown();
    }

    #[test]
    fn answers_lines_from_the_pipe() {
        let b = bench(Config::default(), &[], plenty, FakeHttp::default());
        let mut out = Vec::new();
        b.engine.answer("nonsense", &mut out);
        b.engine.answer(&Request::Status.to_line(), &mut out);
        b.engine.answer(&Request::Log { follow: false, world: None }.to_line(), &mut out);
        let replies: Vec<Reply> = String::from_utf8(out).unwrap().lines().map(|l| Reply::parse(l).unwrap()).collect();
        assert_eq!(replies.iter().map(|r| r.ok).collect::<Vec<_>>(), [false, true, true]);
        assert!(replies[1].data.get("worlds").is_some());
        assert!(!b.engine.wants_exit());
        b.engine.answer(&Request::Shutdown.to_line(), &mut Vec::new());
        assert!(b.engine.wants_exit());
        b.engine.shutdown();
    }

    #[test]
    fn new_world_from_a_version() {
        let b = bench(Config::default(), &[], plenty, FakeHttp::default());
        let missing = b.engine.handle(Request::NewWorld { name: "Test".into(), version: "1.26.70.3".into() });
        assert!(!missing.ok && missing.message.contains("1.26.70.3"), "{}", missing.message);
        crate::server::layout::tests::fake_version(&b.home().join("versions/1.26.70.3"));
        let made = b.engine.handle(Request::NewWorld { name: "Test".into(), version: "1.26.70.3".into() });
        assert!(made.ok, "{}", made.message);
        let id = made.data.get("id").and_then(Json::str).unwrap().to_string();
        let wdir = b.home().join("worlds").join(&id);
        let props = crate::server::properties::Properties::load(&wdir.join("server.properties")).unwrap();
        assert_eq!((props.get("level-name"), props.get("server-port"), props.get("max-threads")), (Some("Test"), Some("19132"), Some("6")));
        assert_eq!(crate::win::fs::link_count(&wdir.join("bedrock_server.exe")).unwrap(), 2);
        assert_eq!(b.state(&id), "stopped");
        let arabic = b.engine.handle(Request::NewWorld { name: "عالم".into(), version: "1.26.70.3".into() });
        let arabic_id = arabic.data.get("id").and_then(Json::str).unwrap().to_string();
        let props = crate::server::properties::Properties::load(&b.home().join("worlds").join(&arabic_id).join("server.properties")).unwrap();
        assert_eq!((props.get("level-name"), props.get("server-name")), (Some(format!("world-{arabic_id}").as_str()), Some("عالم")));
        let admin: Vec<&str> = match made.data.get("admin") {
            Some(Json::Arr(words)) => words.iter().filter_map(Json::str).collect(),
            other => panic!("the reply names the firewall job for the CLI: {other:?}"),
        };
        let home = b.home().to_string_lossy().into_owned();
        let exe = wdir.join("bedrock_server.exe").to_string_lossy().into_owned();
        assert_eq!(admin, ["--admin", home.as_str(), "firewall", exe.as_str(), id.as_str()]);
        assert!(made.warnings.is_empty(), "the engine itself asks for nothing: {:?}", made.warnings);
        let status = b.engine.handle(Request::Status);
        assert_eq!(status.data.get("home").and_then(Json::str), Some(home.as_str()));
        b.engine.shutdown();
    }
}
