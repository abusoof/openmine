//! Runs one world's server: the process, its stdin and stdout, and the supervisor's timers.

pub use crate::app::config::WorldConfig;
use crate::error::{Error, Result};
use crate::server::backup::{BackupRun, BackupStep, backup_dir, backup_offline, copy_truncated, make, prune};
use crate::server::chat::{self, Heard};
use crate::server::layout::world_dir;
use crate::server::output::{Line, parse_line};
pub use crate::server::supervisor::{Do, Input, Supervisor, WorldState};
use crate::server::ticks::{News, QUESTION, Step, TickMeter, Ticks, is_answer};
use crate::server::tunnel::{Tunnel, apply, current_ip, parse_tunnel, resolve_v4};
use crate::win::proc::Child;
use std::collections::VecDeque;
use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{RecvTimeoutError, Sender, channel};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// How long `backup_now` waits for a backup to finish.
const BACKUP_LIMIT: Duration = Duration::from_secs(30 * 60);
/// How long `quit` waits for a running server to stop before it gives up on it.
const QUIT_LIMIT: Duration = Duration::from_secs(35);

/// The program that is the server. Tests use a fake one.
/// What a backup request gets while another backup of the world is being made.
pub const BACKUP_BUSY: &str = "A backup is already being made.";

#[derive(Debug, Clone)]
pub struct Program {
    pub exe: PathBuf,
    pub dir: PathBuf,
    pub args: Vec<String>,
    pub env: Vec<(String, String)>,
    /// Looks up a tunnel's address. Tests replace DNS.
    pub resolve: fn(&Tunnel) -> Result<std::net::Ipv4Addr>,
}

impl Program {
    pub fn bds(world_dir: &Path) -> Program {
        Program { exe: world_dir.join("bedrock_server.exe"), dir: world_dir.to_path_buf(), args: Vec::new(), env: Vec::new(), resolve: resolve_v4 }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum WorldEvent {
    State(String, WorldState),
    Player { world: String, joined: bool, name: String, xuid: String },
    /// The world's bot should run (`true`) or stop (`false`).
    BotWanted(String, bool),
    /// The tunnel has a new address, now written to `server.properties`. Keep it in the config.
    TunnelIp(String, String),
    /// The server has been slow for over a minute, or fast again for as long.
    Speed(String, News),
    /// The chat script of this world told something.
    Chat(String, Heard),
}

enum Msg {
    Input(Input),
    /// A line of stdout of the server started as number `.0`.
    Line(u64, String),
    /// That server's stdout ended.
    Eof(u64),
    Command(String),
    Backup(Sender<Result<PathBuf>>),
    Update(WorldConfig),
    Quit,
}

pub struct WorldRunner {
    id: String,
    tx: Sender<Msg>,
    state: Arc<Mutex<WorldState>>,
    /// The running server's process id, or 0.
    pid: Arc<AtomicU32>,
    ticks: Arc<Mutex<Option<Ticks>>>,
    thread: Mutex<Option<JoinHandle<()>>>,
}

impl WorldRunner {
    pub fn start(world: WorldConfig, home: PathBuf, events: Sender<WorldEvent>) -> WorldRunner {
        let program = Program::bds(&world_dir(&home, &world.id));
        WorldRunner::start_with(world, program, events)
    }

    pub fn start_with(world: WorldConfig, program: Program, events: Sender<WorldEvent>) -> WorldRunner {
        let (tx, rx) = channel();
        let state = Arc::new(Mutex::new(WorldState::Stopped));
        let id = world.id.clone();
        let pid = Arc::new(AtomicU32::new(0));
        let ticks = Arc::new(Mutex::new(None));
        let mut run = Run { source: format!("BDS {id}"), world, program, tx: tx.clone(), events, state: state.clone(), pid: pid.clone(), child: None, number: 0, backup: None, waiting: None, running: false, meter: TickMeter::off(), ticks: ticks.clone() };
        let thread = std::thread::spawn(move || run.go(&rx));
        WorldRunner { id, tx, state, pid, ticks, thread: Mutex::new(Some(thread)) }
    }

    pub fn id(&self) -> &str {
        &self.id
    }

    /// The process id of the server while one runs.
    pub fn pid(&self) -> Option<u32> {
        Some(self.pid.load(Ordering::SeqCst)).filter(|pid| *pid != 0)
    }

    /// How fast the server runs, once it has been measured.
    pub fn ticks(&self) -> Option<Ticks> {
        *self.ticks.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn send(&self, input: Input) {
        let _ = self.tx.send(Msg::Input(input));
    }

    /// A console command for the running server, such as `allowlist reload`. One line only.
    pub fn send_command(&self, command: &str) -> Result<()> {
        if command.contains(['\r', '\n']) {
            return Err(Error::Invalid("A command must be one line.".into()));
        }
        if !matches!(self.state(), WorldState::Running { .. }) {
            return Err(Error::Invalid("The world is not running.".into()));
        }
        self.tx.send(Msg::Command(command.to_string())).map_err(|_| Error::Invalid("The world is not running.".into()))
    }

    /// Backs the world up now: with `save hold` while it runs, or as a plain copy while it does
    /// not. Returns the backup's folder.
    pub fn backup_now(&self) -> Result<PathBuf> {
        self.backup_once()
    }

    /// Like `backup_now`, but waits (up to `limit`) for a backup that is being made to end first.
    pub fn backup_after(&self, limit: std::time::Duration) -> Result<PathBuf> {
        let end = std::time::Instant::now() + limit;
        loop {
            match self.backup_once() {
                Err(Error::Invalid(why)) if why == BACKUP_BUSY && std::time::Instant::now() < end => std::thread::sleep(std::time::Duration::from_millis(500)),
                other => return other,
            }
        }
    }

    fn backup_once(&self) -> Result<PathBuf> {
        let (reply, answer) = channel();
        self.tx.send(Msg::Backup(reply)).map_err(|_| Error::Invalid("The world is shutting down.".into()))?;
        answer.recv_timeout(BACKUP_LIMIT).unwrap_or_else(|_| Err(Error::Invalid("The backup did not finish in 30 minutes.".into())))
    }

    pub fn state(&self) -> WorldState {
        self.state.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }

    /// New settings for the world (tunnel, backups). They apply from its next start.
    pub fn update(&self, world: WorldConfig) {
        let _ = self.tx.send(Msg::Update(world));
    }

    /// Stops the server (waiting up to 35 s) and ends the runner.
    pub fn quit(&self) {
        self.send(Input::Stop);
        let end = Instant::now() + QUIT_LIMIT;
        while Instant::now() < end && !matches!(self.state(), WorldState::Stopped | WorldState::Failed(_)) {
            std::thread::sleep(Duration::from_millis(20));
        }
        let _ = self.tx.send(Msg::Quit);
        if let Some(thread) = self.thread.lock().unwrap_or_else(PoisonError::into_inner).take() {
            let _ = thread.join();
        }
    }
}

/// The runner's thread.
struct Run {
    world: WorldConfig,
    source: String,
    program: Program,
    tx: Sender<Msg>,
    events: Sender<WorldEvent>,
    state: Arc<Mutex<WorldState>>,
    child: Option<(Child, std::process::ChildStdin)>,
    pid: Arc<AtomicU32>,
    /// Counts spawns, so lines of an old process are told apart.
    number: u64,
    backup: Option<(BackupRun, Sender<Result<PathBuf>>)>,
    /// A backup asked for while the world was starting or stopping; it runs once that is over.
    waiting: Option<Sender<Result<PathBuf>>>,
    /// The world is in the state `Running`.
    running: bool,
    meter: TickMeter,
    /// The meter's last result, for `WorldRunner::ticks`.
    ticks: Arc<Mutex<Option<Ticks>>>,
}

impl Run {
    fn go(&mut self, rx: &std::sync::mpsc::Receiver<Msg>) {
        let mut supervisor = Supervisor::new();
        loop {
            let deadline = [supervisor.next_deadline(), self.backup.as_ref().and_then(|(b, _)| b.next_deadline()), self.meter.next_deadline()].into_iter().flatten().min();
            let msg = match deadline {
                Some(deadline) => match rx.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
                    Ok(msg) => msg,
                    Err(RecvTimeoutError::Timeout) => Msg::Input(Input::Tick),
                    Err(RecvTimeoutError::Disconnected) => return,
                },
                None => match rx.recv() {
                    Ok(msg) => msg,
                    Err(_) => return,
                },
            };
            let input = match msg {
                Msg::Input(Input::Tick) => {
                    let steps = self.backup.as_mut().map(|(b, _)| b.tick(Instant::now())).unwrap_or_default();
                    self.backup_steps(steps);
                    if self.backup.is_some() {
                        self.meter.pause(Instant::now());
                    } else {
                        let step = self.meter.tick(Instant::now());
                        self.measure(step);
                    }
                    Input::Tick
                }
                Msg::Input(input) => input,
                Msg::Line(number, text) if is_answer(&text) => {
                    if number == self.number {
                        let step = self.meter.answered(Instant::now());
                        self.measure(step);
                    }
                    continue;
                }
                Msg::Line(number, text) if number == self.number => {
                    if let Some((heard, words)) = chat::heard(&text) {
                        crate::log::line(&self.source, &words);
                        self.event(WorldEvent::Chat(self.world.id.clone(), heard));
                        continue;
                    }
                    crate::log::line(&self.source, &text);
                    let line = match parse_line(&text) {
                        // BDS does not say which port; this world's is the one it opens first.
                        Line::PortInUse(0) => Line::PortInUse(self.world.port),
                        line => line,
                    };
                    if let Line::Connected { name, xuid } | Line::Disconnected { name, xuid } = &line {
                        let joined = matches!(line, Line::Connected { .. });
                        self.event(WorldEvent::Player { world: self.world.id.clone(), joined, name: name.clone(), xuid: xuid.clone() });
                    }
                    let steps = self.backup.as_mut().map(|(b, _)| b.on_line(&line)).unwrap_or_default();
                    self.backup_steps(steps);
                    Input::Output(line)
                }
                Msg::Eof(number) if number == self.number && self.child.is_some() => {
                    if let Some((_, reply)) = self.backup.take() {
                        let _ = reply.send(Err(Error::Invalid("The server stopped during the backup.".into())));
                    }
                    Input::Exited(self.reap())
                }
                Msg::Command(command) => {
                    self.write(&format!("{command}\n"));
                    continue;
                }
                Msg::Backup(reply) => {
                    self.begin_backup(supervisor.state(), reply);
                    continue;
                }
                Msg::Update(world) => {
                    self.world = world;
                    continue;
                }
                Msg::Quit => {
                    if let Some(reply) = self.waiting.take() {
                        let _ = reply.send(Err(Error::Invalid("The world was shut down before the backup.".into())));
                    }
                    return;
                }
                _ => continue,
            };
            let mut inputs = VecDeque::from([input]);
            while let Some(input) = inputs.pop_front() {
                let mut actions = supervisor.on(Instant::now(), input);
                // The new state goes out first: a start resolves the tunnel before it spawns,
                // which can take seconds, and the world should read "starting" meanwhile.
                actions.sort_by_key(|a| !matches!(a, Do::Changed(_)));
                for action in actions {
                    if let Some(next) = self.act(action) {
                        inputs.push_back(next);
                    }
                }
            }
            if !matches!(supervisor.state(), WorldState::Starting | WorldState::Stopping)
                && let Some(reply) = self.waiting.take()
            {
                self.begin_backup(&supervisor.state().clone(), reply);
            }
        }
    }

    fn world_dir(&self) -> PathBuf {
        self.program.dir.clone()
    }

    /// Where backups go: `<home>\backups\<id>` or the chosen folder. Logs a fallback.
    fn backup_root(&self) -> PathBuf {
        let home = self.program.dir.parent().and_then(Path::parent).unwrap_or(&self.program.dir);
        let (dir, warning) = backup_dir(home, &self.world);
        if let Some(warning) = warning {
            crate::log::line("BACKUP", &warning);
        }
        dir
    }

    fn target(&self) -> PathBuf {
        self.backup_root().join(crate::app::clock::local_now().stamp())
    }

    fn begin_backup(&mut self, state: &WorldState, reply: Sender<Result<PathBuf>>) {
        let refuse = |why: &str| {
            crate::log::line("BACKUP", &format!("{}: no backup now: {why}", self.world.id));
            let _ = reply.send(Err(Error::Invalid(why.into())));
        };
        if self.backup.is_some() {
            return refuse(BACKUP_BUSY);
        }
        match state {
            WorldState::Running { .. } if self.child.is_some() => {
                let (run, steps) = BackupRun::start(Instant::now());
                self.backup = Some((run, reply));
                // Copying the world holds this thread, which would look like a slow server.
                self.meter.pause(Instant::now());
                self.backup_steps(steps);
            }
            WorldState::Stopped | WorldState::Waiting { .. } | WorldState::Failed(_) if self.child.is_none() => {
                let level = crate::server::properties::Properties::load(&self.world_dir().join("server.properties"))
                    .ok()
                    .and_then(|p| p.get("level-name").map(String::from))
                    .unwrap_or_else(|| "Bedrock level".into());
                let target = self.target();
                let result = backup_offline(&self.world_dir(), &level, &target).map(|()| target);
                self.finish_backup(result, reply);
            }
            _ if self.waiting.is_some() => refuse("A backup is already waiting for the world to start or stop."),
            _ => self.waiting = Some(reply),
        }
    }

    fn measure(&mut self, step: Step) {
        if step.ask {
            self.write(QUESTION);
        }
        if let Some(news) = step.news {
            self.event(WorldEvent::Speed(self.world.id.clone(), news));
        }
        *self.ticks.lock().unwrap_or_else(PoisonError::into_inner) = self.meter.ticks();
    }

    fn backup_steps(&mut self, steps: Vec<BackupStep>) {
        let mut queue = VecDeque::from(steps);
        while let Some(step) = queue.pop_front() {
            match step {
                BackupStep::Hold => self.write("save hold\n"),
                BackupStep::Query => self.write("save query\n"),
                BackupStep::Resume => self.write("save resume\n"),
                BackupStep::Copy(files) => {
                    let (world_dir, target) = (self.world_dir(), self.target());
                    let backups = target.parent().unwrap_or(&target);
                    let level = files.first().and_then(|(name, _)| name.split(['/', '\\']).next()).map(String::from);
                    let result = make(&world_dir, &target, |staging| {
                        copy_truncated(&world_dir.join("worlds"), &files, &staging.join("worlds"))?;
                        match &level {
                            Some(level) => crate::server::backup::copy_world_packs(&world_dir.join("worlds").join(level), &staging.join("worlds").join(level), backups),
                            None => Ok(()),
                        }
                    })
                    .map(|()| target);
                    if let Some((run, _)) = &mut self.backup {
                        queue.extend(run.copied(result));
                    }
                }
                BackupStep::Done(result) => {
                    if let Some((_, reply)) = self.backup.take() {
                        self.finish_backup(result, reply);
                    }
                }
            }
        }
    }

    fn finish_backup(&self, result: Result<PathBuf>, reply: Sender<Result<PathBuf>>) {
        match &result {
            Ok(folder) => crate::log::line("BACKUP", &format!("{}: saved to {}", self.world.id, folder.display())),
            Err(e) => crate::log::line("BACKUP", &format!("{}: the backup failed: {e}", self.world.id)),
        }
        let root = result.as_ref().ok().and_then(|folder| folder.parent()).map(Path::to_path_buf);
        let _ = reply.send(result);
        // Whoever waits for the backup does not wait for the old ones to go, which takes seconds
        // for one with thousands of files.
        if let Some(root) = root
            && let Err(e) = prune(&root, self.world.backup.keep)
        {
            crate::log::line("BACKUP", &format!("Old backups could not be removed: {e}"));
        }
    }

    fn event(&self, event: WorldEvent) {
        let _ = self.events.send(event);
    }

    /// Performs one action. A failed spawn comes back as an exit.
    fn act(&mut self, action: Do) -> Option<Input> {
        match action {
            Do::Spawn => return self.spawn().err().map(|e| {
                crate::log::line(&self.source, &format!("The server could not be started: {e}"));
                Input::Exited(-1)
            }),
            Do::SendStdin(text) => self.write(&text),
            Do::Kill => {
                if let Some((child, _)) = &mut self.child
                    && let Err(e) = child.kill()
                {
                    crate::log::line(&self.source, &format!("The server could not be ended: {e}"));
                }
            }
            Do::StartBot => self.event(WorldEvent::BotWanted(self.world.id.clone(), true)),
            Do::StopBot => self.event(WorldEvent::BotWanted(self.world.id.clone(), false)),
            Do::Log(text) => crate::log::line(&self.source, &text),
            Do::Changed(state) => {
                let running = matches!(state, WorldState::Running { .. });
                if running != std::mem::replace(&mut self.running, running) {
                    self.meter = if running { TickMeter::started(Instant::now()) } else { TickMeter::off() };
                    *self.ticks.lock().unwrap_or_else(PoisonError::into_inner) = None;
                }
                *self.state.lock().unwrap_or_else(PoisonError::into_inner) = state.clone();
                self.event(WorldEvent::State(self.world.id.clone(), state));
            }
        }
        None
    }

    /// Writes the tunnel's current address into `server.properties` before each start.
    fn point_at_tunnel(&mut self) {
        let Some(text) = self.world.tunnel.clone() else { return };
        let tunnel = match parse_tunnel(&text) {
            Ok(tunnel) => tunnel,
            Err(e) => return crate::log::line("TUNNEL", &e.to_string()),
        };
        let resolved = current_ip(&tunnel, self.world.tunnel_ip.as_deref(), &self.program.resolve);
        if let Some(note) = &resolved.note {
            crate::log::line("TUNNEL", note);
        }
        let Some(ip) = resolved.ip else { return };
        let path = self.world_dir().join("server.properties");
        let written = crate::server::properties::Properties::load(&path).and_then(|mut props| {
            if apply(&mut props, ip, &tunnel, self.world.port) { props.save(&path) } else { Ok(()) }
        });
        if let Err(e) = written {
            crate::log::line("TUNNEL", &format!("server.properties could not be updated: {e}"));
        }
        let ip = ip.to_string();
        if self.world.tunnel_ip.as_deref() != Some(ip.as_str()) {
            self.world.tunnel_ip = Some(ip.clone());
            self.event(WorldEvent::TunnelIp(self.world.id.clone(), ip));
        }
    }

    fn spawn(&mut self) -> Result<()> {
        self.point_at_tunnel();
        // A restore cut off between its two renames leaves the world in `<level>.old`; starting
        // without it would make BDS create an empty world.
        let level = crate::server::properties::Properties::load(&self.world_dir().join("server.properties")).ok().and_then(|p| p.get("level-name").map(String::from));
        if let Some(level) = &level
            && crate::server::backup::recover_level(&self.world_dir(), level)?
        {
            crate::log::line(&self.source, "Put the world back from a restore that was cut off.");
        }
        // Mod changes made while the server ran: packs that left, Beta APIs to turn on.
        if let Some(level) = &level
            && let Err(e) = crate::server::packs::finish_at_start(&self.world_dir().join("worlds").join(level))
        {
            crate::log::line(&self.source, &format!("A mod change could not be finished before the start: {e}"));
        }
        if let Some(level) = &level
            && let Err(e) = chat::prepare(&self.world_dir(), &self.world_dir().join("worlds").join(level))
        {
            crate::log::line(&self.source, &format!("The chat could not be made ready: {e}"));
        }
        let args: Vec<&str> = self.program.args.iter().map(String::as_str).collect();
        let env: Vec<(&str, &str)> = self.program.env.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
        let (child, stdin, stdout) = Child::spawn(&self.program.exe, &self.program.dir, &args, &env)?;
        if let Err(e) = child.set_above_normal() {
            crate::log::line(&self.source, &format!("Could not raise the server's priority: {e}"));
        }
        self.number += 1;
        let (number, tx) = (self.number, self.tx.clone());
        std::thread::spawn(move || {
            let mut reader = std::io::BufReader::new(stdout);
            let mut bytes = Vec::new();
            loop {
                bytes.clear();
                match reader.read_until(b'\n', &mut bytes) {
                    Ok(0) | Err(_) => break,
                    Ok(_) => {
                        let text = String::from_utf8_lossy(&bytes).trim_end_matches(['\r', '\n']).to_string();
                        // Empty lines follow every line of a script.
                        if !text.trim().is_empty() && tx.send(Msg::Line(number, text)).is_err() {
                            return;
                        }
                    }
                }
            }
            let _ = tx.send(Msg::Eof(number));
        });
        self.pid.store(child.pid(), Ordering::SeqCst);
        self.child = Some((child, stdin));
        Ok(())
    }

    /// Writes to the server's stdin. A server that cannot take input is ended; its exit follows.
    fn write(&mut self, text: &str) {
        let Some((child, stdin)) = &mut self.child else { return };
        if let Err(e) = stdin.write_all(text.as_bytes()).and_then(|()| stdin.flush()) {
            crate::log::line(&self.source, &format!("The server stopped taking commands ({e}). Ending it."));
            let _ = child.kill();
        }
    }

    /// The exit code of the server whose stdout just ended.
    fn reap(&mut self) -> i32 {
        let Some((mut child, _)) = self.child.take() else { return -1 };
        self.pid.store(0, Ordering::SeqCst);
        let end = Instant::now() + Duration::from_secs(10);
        while Instant::now() < end {
            match child.try_exit() {
                Ok(Some(code)) => return code,
                Ok(None) => std::thread::sleep(Duration::from_millis(20)),
                Err(_) => break,
            }
        }
        // It closed its output but did not end: end it.
        let _ = child.kill();
        -1
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::io::BufRead;
    use std::sync::mpsc::{Receiver, channel};
    use std::time::Duration;

    /// Acts like `bedrock_server.exe` when the test binary runs with `OC24_FAKE_BDS=<mode>`.
    #[test]
    #[ignore = "a fake server for the other tests"]
    fn fake_bds() {
        let Ok(mode) = std::env::var("OC24_FAKE_BDS") else { return };
        println!("[2026-12-15 10:00:00:000 INFO] Version: 1.26.70.3");
        match mode.as_str() {
            "never_starts" => {}
            "port_in_use" => println!("[2026-12-15 10:00:00:000 ERROR] Network port occupied, can't start server."),
            "crash_after_start" => {
                println!("[2026-12-15 10:00:00:000 INFO] Server started.");
                std::thread::sleep(Duration::from_millis(200));
                std::process::exit(3);
            }
            _ => println!("[2026-12-15 10:00:00:000 INFO] Server started."),
        }
        for line in std::io::stdin().lock().lines() {
            let line = line.unwrap_or_default();
            if mode != "ignores_stop" && line.trim() == "stop" {
                println!("Quit correctly");
                std::process::exit(0);
            }
            fake_answer(&mode, line.trim());
        }
        std::process::exit(0);
    }

    /// Answers of the fake server to `save` commands, as BDS gives them. Every command is noted in
    /// `commands.txt` in its folder.
    fn fake_answer(_mode: &str, command: &str) {
        use std::io::Write;
        static QUERIES: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let mut noted = std::fs::OpenOptions::new().create(true).append(true).open("commands.txt").unwrap();
        writeln!(noted, "{command}").unwrap();
        match command {
            "save hold" => println!("Saving..."),
            "save query" if QUERIES.fetch_add(1, std::sync::atomic::Ordering::SeqCst) == 0 => println!("A previous save has not been completed."),
            "save query" => {
                println!("[2026-12-15 04:00:01:000 INFO] Data saved. Files are now ready to be copied.");
                println!("L/db/000005.ldb:4, L/level.dat:3");
            }
            "save resume" => println!("Changes to the level are resumed."),
            _ => {}
        }
    }

    /// The fake server as a `Program`.
    pub fn fake(mode: &str) -> Program {
        Program {
            exe: std::env::current_exe().unwrap(),
            dir: std::env::temp_dir(),
            args: ["--exact", "server::runner::tests::fake_bds", "--ignored", "--nocapture", "--test-threads=1"].map(String::from).to_vec(),
            env: vec![("OC24_FAKE_BDS".into(), mode.into())],
            resolve: crate::server::tunnel::resolve_v4,
        }
    }

    pub fn world(id: &str) -> WorldConfig {
        WorldConfig { id: id.into(), name: id.into(), ..WorldConfig::default() }
    }

    /// Waits for a state that `wanted` accepts, and returns every state seen until then.
    pub fn wait_for(events: &Receiver<WorldEvent>, limit: Duration, wanted: impl Fn(&WorldState) -> bool) -> Vec<WorldState> {
        let end = std::time::Instant::now() + limit;
        let mut seen = Vec::new();
        while let Some(left) = end.checked_duration_since(std::time::Instant::now()) {
            match events.recv_timeout(left) {
                Ok(WorldEvent::State(_, state)) => {
                    let done = wanted(&state);
                    seen.push(state);
                    if done {
                        return seen;
                    }
                }
                Ok(_) => {}
                Err(_) => break,
            }
        }
        panic!("not reached in {limit:?}; seen {seen:?}");
    }

    #[test]
    fn runs_and_stops_a_fake_bds() {
        let (tx, events) = channel();
        let runner = WorldRunner::start_with(world("w1"), fake("normal"), tx);
        runner.send(Input::Start);
        wait_for(&events, Duration::from_secs(10), |s| matches!(s, WorldState::Running { .. }));
        assert!(matches!(runner.state(), WorldState::Running { .. }));
        let stopped_at = std::time::Instant::now();
        runner.send(Input::Stop);
        let seen = wait_for(&events, Duration::from_secs(5), |s| *s == WorldState::Stopped);
        assert!(stopped_at.elapsed() < Duration::from_secs(2), "{:?}", stopped_at.elapsed());
        assert_eq!(seen, [WorldState::Stopping, WorldState::Stopped]);
        runner.quit();
    }

    #[test]
    fn restarts_a_crashed_fake_bds() {
        let (tx, events) = channel();
        let runner = WorldRunner::start_with(world("w2"), fake("crash_after_start"), tx);
        runner.send(Input::Start);
        let seen = wait_for(&events, Duration::from_secs(12), |s| matches!(s, WorldState::Waiting { failures: 1, .. }));
        assert!(seen.iter().any(|s| matches!(s, WorldState::Running { .. })), "{seen:?}");
        wait_for(&events, Duration::from_secs(7), |s| *s == WorldState::Starting);
        runner.send(Input::Stop);
        runner.quit();
    }

    #[test]
    fn bot_is_wanted_while_the_server_runs() {
        let (tx, events) = channel();
        let runner = WorldRunner::start_with(world("w3"), fake("normal"), tx);
        runner.send(Input::Start);
        let mut wants = Vec::new();
        let end = std::time::Instant::now() + Duration::from_secs(10);
        while wants.len() < 2 && std::time::Instant::now() < end {
            if let Ok(WorldEvent::BotWanted(id, on)) = events.recv_timeout(Duration::from_millis(100)) {
                assert_eq!(id, "w3");
                wants.push(on);
                if on {
                    runner.send(Input::Stop);
                }
            }
        }
        assert_eq!(wants, [true, false]);
        runner.quit();
    }

    #[test]
    fn a_taken_port_fails_once_and_waits() {
        let (tx, events) = channel();
        let runner = WorldRunner::start_with(WorldConfig { port: 19132, ..world("w5") }, fake("port_in_use"), tx);
        runner.send(Input::Start);
        let seen = wait_for(&events, Duration::from_secs(10), |s| matches!(s, WorldState::Failed(_)));
        assert!(!seen.iter().any(|s| matches!(s, WorldState::Running { .. })), "{seen:?}");
        let WorldState::Failed(why) = runner.state() else { panic!() };
        assert!(why.contains("port 19132 is in use"), "the message names the port: {why}");
        std::thread::sleep(Duration::from_secs(6));
        assert!(matches!(runner.state(), WorldState::Failed(_)), "no restart: {:?}", runner.state());
        assert!(events.try_iter().all(|e| !matches!(e, WorldEvent::State(_, WorldState::Starting))));
        runner.quit();
    }

    #[test]
    fn a_world_left_aside_by_a_cut_off_restore_is_put_back_before_it_starts() {
        let dir = crate::auth::fake::TempDir::new();
        let wdir = dir.0.join("worlds").join("w7");
        std::fs::create_dir_all(wdir.join("worlds/L.old/db")).unwrap();
        std::fs::write(wdir.join("worlds/L.old/level.dat"), "abcdef").unwrap();
        std::fs::write(wdir.join("server.properties"), "level-name=L\n").unwrap();
        let (tx, events) = channel();
        let runner = WorldRunner::start_with(world("w7"), Program { dir: wdir.clone(), ..fake("normal") }, tx);
        runner.send(Input::Start);
        wait_for(&events, Duration::from_secs(10), |s| matches!(s, WorldState::Running { .. }));
        assert_eq!(std::fs::read(wdir.join("worlds/L/level.dat")).unwrap(), b"abcdef");
        assert!(!wdir.join("worlds/L.old").exists());
        runner.quit();
    }

    #[test]
    fn backup_of_a_running_fake_bds() {
        let dir = crate::auth::fake::TempDir::new();
        let wdir = dir.0.join("worlds").join("w6");
        std::fs::create_dir_all(&wdir).unwrap();
        std::fs::write(wdir.join("server.properties"), "level-name=L\n").unwrap();
        let (tx, events) = channel();
        let runner = WorldRunner::start_with(world("w6"), Program { dir: wdir.clone(), ..fake("normal") }, tx);
        assert!(runner.backup_now().is_err(), "a stopped world with nothing to copy yet fails cleanly");
        std::fs::create_dir_all(wdir.join("worlds/L/db")).unwrap();
        std::fs::write(wdir.join("worlds/L/db/000005.ldb"), "0123456789").unwrap();
        std::fs::write(wdir.join("worlds/L/level.dat"), "abcdef").unwrap();
        runner.send(Input::Start);
        wait_for(&events, Duration::from_secs(10), |s| matches!(s, WorldState::Running { .. }));
        let folder = runner.backup_now().unwrap();
        assert!(folder.starts_with(dir.0.join("backups").join("w6")), "{}", folder.display());
        assert_eq!(std::fs::read_to_string(folder.join("worlds/L/db/000005.ldb")).unwrap(), "0123");
        assert_eq!(std::fs::read_to_string(folder.join("worlds/L/level.dat")).unwrap(), "abc");
        assert!(folder.join("server.properties").exists());
        let commands = std::fs::read_to_string(wdir.join("commands.txt")).unwrap();
        assert_eq!(commands.lines().collect::<Vec<_>>(), ["save hold", "save query", "save query", "save resume"]);
        assert!(matches!(runner.state(), WorldState::Running { .. }));
        runner.quit();
    }

    #[test]
    fn dns_failure_does_not_delay_the_start() {
        let dir = crate::auth::fake::TempDir::new();
        let wdir = dir.0.join("worlds").join("w7");
        std::fs::create_dir_all(&wdir).unwrap();
        std::fs::write(wdir.join("server.properties"), "server-port=19140\r\n").unwrap();
        let mut w = world("w7");
        (w.port, w.tunnel, w.tunnel_ip) = (19140, Some("h.ply.gg:40123".into()), Some("203.0.113.10".into()));
        fn down(_: &crate::server::tunnel::Tunnel) -> Result<std::net::Ipv4Addr> {
            Err(Error::Net("no DNS".into()))
        }
        let (tx, events) = channel();
        let runner = WorldRunner::start_with(w, Program { dir: wdir.clone(), resolve: down, ..fake("normal") }, tx);
        runner.send(Input::Start);
        wait_for(&events, Duration::from_secs(10), |s| matches!(s, WorldState::Running { .. }));
        let props = std::fs::read_to_string(wdir.join("server.properties")).unwrap();
        assert_eq!(props, "server-port=19140\r\nserver-public-ip=203.0.113.10\r\nserver-udp-ports=40123:19140\r\n");
        runner.quit();
    }

    #[test]
    fn a_new_tunnel_address_is_written_and_reported() {
        let dir = crate::auth::fake::TempDir::new();
        let wdir = dir.0.join("worlds").join("w8");
        std::fs::create_dir_all(&wdir).unwrap();
        std::fs::write(wdir.join("server.properties"), "server-public-ip=203.0.113.10\n").unwrap();
        let mut w = world("w8");
        (w.port, w.tunnel, w.tunnel_ip) = (19132, Some("h.ply.gg:40123".into()), Some("203.0.113.10".into()));
        fn moved(_: &crate::server::tunnel::Tunnel) -> Result<std::net::Ipv4Addr> {
            Ok(std::net::Ipv4Addr::new(203, 0, 113, 20))
        }
        let (tx, events) = channel();
        let runner = WorldRunner::start_with(w, Program { dir: wdir.clone(), resolve: moved, ..fake("normal") }, tx);
        runner.send(Input::Start);
        let mut reported = None;
        let end = std::time::Instant::now() + Duration::from_secs(10);
        while reported.is_none() && std::time::Instant::now() < end {
            if let Ok(WorldEvent::TunnelIp(id, ip)) = events.recv_timeout(Duration::from_millis(100)) {
                reported = Some((id, ip));
            }
        }
        assert_eq!(reported, Some(("w8".to_string(), "203.0.113.20".to_string())));
        assert!(std::fs::read_to_string(wdir.join("server.properties")).unwrap().contains("server-public-ip=203.0.113.20\n"));
        runner.quit();
    }

    #[test]
    fn commands_with_line_breaks_are_refused() {
        let (tx, _events) = channel();
        let runner = WorldRunner::start_with(world("w4"), fake("normal"), tx);
        assert!(runner.send_command("say hi").is_err(), "the world is not running");
        assert!(runner.send_command("say hi\nop Someone").is_err());
        assert!(runner.send_command("say hi\rop Someone").is_err());
        runner.quit();
    }
}
