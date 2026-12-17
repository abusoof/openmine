//! The window's connection to the engine: a thread that asks for the status every second,
//! sends requests in order, and reconnects when the engine comes back.

use crate::engine::{Reply, Request, WorldAction};
use crate::error::Error;
use crate::ui::model::Status;
use crate::win::pipe::{PipeClient, connect};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

const EVERY: Duration = Duration::from_secs(1);
const RETRY: Duration = Duration::from_secs(2);

#[derive(Clone, Debug, PartialEq)]
pub enum LinkState {
    Connecting,
    NoEngine,
    Up(Status),
}

struct Shared {
    state: LinkState,
    replies: Vec<(u64, Reply)>,
}

pub struct Link {
    pipe: String,
    shared: Arc<Mutex<Shared>>,
    requests: Sender<(u64, Request)>,
    wake: Arc<dyn Fn() + Send + Sync>,
}

/// Requests that can take minutes. Each goes on a connection of its own, so the status keeps
/// coming while it runs.
pub fn is_long(request: &Request) -> bool {
    matches!(
        request,
        Request::Import { .. }
            | Request::ImportWorld { .. }
            // Quick on its own, but it waits for a clone or import that is copying.
            | Request::NewWorld { .. }
            // Wait for Xbox and Microsoft; a sign-in waits for the person.
            | Request::FindPlayer { .. }
            | Request::AccountAdd
            | Request::AccountWait { .. }
            // Downloads take minutes; export and a version change back up first.
            | Request::LibraryAdd { .. }
            | Request::ModpackFromWorld { .. }
            | Request::NetworkCheck
            | Request::StoreKey(_)
            | Request::StoreSearch { .. }
            | Request::StoreInstall { .. }
            | Request::CheckUpdate
            | Request::DownloadUpdate
            | Request::OpenPorts { .. }
            | Request::Diagnose { .. }
            | Request::ModpackApply { .. }
            | Request::ModpackExport { .. }
            | Request::ModpackImport { .. }
            | Request::World { action: WorldAction::AddPack { .. } | WorldAction::BetaApis | WorldAction::InstallMod(_) | WorldAction::InstallLibrary { .. } | WorldAction::UndoMod(_), .. }
            | Request::OnlineVersions
            | Request::InstallVersion { .. }
            | Request::World { action: WorldAction::Export(_) | WorldAction::SetVersion(_), .. }
            // A stopped world is backed up before its level.dat changes.
            | Request::World { action: WorldAction::SetGameRule { .. } | WorldAction::SetDefaultRole(_), .. }
            | Request::World { action: WorldAction::Clone(_) | WorldAction::Delete | WorldAction::Restore(_) | WorldAction::Backup, .. }
    )
}

fn lock(shared: &Mutex<Shared>) -> MutexGuard<'_, Shared> {
    shared.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Link {
    /// Starts the thread. `wake` runs after every change of state and every reply, from that thread.
    pub fn start(pipe: String, wake: Box<dyn Fn() + Send + Sync>) -> Link {
        let shared = Arc::new(Mutex::new(Shared { state: LinkState::Connecting, replies: Vec::new() }));
        let wake: Arc<dyn Fn() + Send + Sync> = Arc::from(wake);
        let (requests, rx) = channel();
        let (mine, waking, name) = (shared.clone(), wake.clone(), pipe.clone());
        std::thread::spawn(move || run(&name, &mine, &rx, &*waking));
        Link { pipe, shared, requests, wake }
    }

    pub fn state(&self) -> LinkState {
        lock(&self.shared).state.clone()
    }

    /// Sends a request; its reply comes through `replies` with the same `ticket`. Quick requests
    /// go in order on one connection; long ones each run on their own.
    pub fn send(&self, ticket: u64, request: Request) {
        if !is_long(&request) {
            let _ = self.requests.send((ticket, request));
            return;
        }
        let (pipe, shared, wake) = (self.pipe.clone(), self.shared.clone(), self.wake.clone());
        std::thread::spawn(move || {
            let reply = match connect(&pipe) {
                Ok(mut client) => ask(&mut client, &request).unwrap_or_else(|_| Reply::failed("The engine stopped before it answered.")),
                Err(_) => Reply::failed("The engine is not running."),
            };
            lock(&shared).replies.push((ticket, reply));
            wake();
        });
    }

    /// The replies that came since the last call, each with its ticket.
    pub fn replies(&self) -> Vec<(u64, Reply)> {
        std::mem::take(&mut lock(&self.shared).replies)
    }
}

fn set(shared: &Mutex<Shared>, state: LinkState, wake: &dyn Fn()) {
    let changed = {
        let mut s = lock(shared);
        let changed = s.state != state;
        s.state = state;
        changed
    };
    if changed {
        wake();
    }
}

fn ask(client: &mut PipeClient, request: &Request) -> crate::error::Result<Reply> {
    client.send_line(&request.to_line())?;
    let line = client.read_line()?.ok_or_else(|| Error::Protocol("the engine closed the connection".into()))?;
    Reply::parse(&line)
}

/// The thread: connect, then status every second and requests as they come. Ends when the
/// `Link` is dropped.
fn run(pipe: &str, shared: &Mutex<Shared>, rx: &Receiver<(u64, Request)>, wake: &dyn Fn()) {
    loop {
        let mut client = match connect(pipe) {
            Ok(client) => client,
            Err(_) => {
                set(shared, LinkState::NoEngine, wake);
                // Requests while there is no engine are answered here, so nobody waits for them.
                let end = Instant::now() + RETRY;
                while let Some(left) = end.checked_duration_since(Instant::now()) {
                    match rx.recv_timeout(left) {
                        Ok((ticket, _)) => {
                            lock(shared).replies.push((ticket, Reply::failed("The engine is not running.")));
                            wake();
                        }
                        Err(RecvTimeoutError::Timeout) => break,
                        Err(RecvTimeoutError::Disconnected) => return,
                    }
                }
                continue;
            }
        };
        let mut next_status = Instant::now();
        loop {
            let wait = next_status.saturating_duration_since(Instant::now());
            let (ticket, request) = match rx.recv_timeout(wait) {
                Ok(sent) => sent,
                Err(RecvTimeoutError::Timeout) => (0, Request::Status),
                Err(RecvTimeoutError::Disconnected) => return,
            };
            let is_status = request == Request::Status;
            let reply = match ask(&mut client, &request) {
                Ok(reply) => reply,
                Err(_) => {
                    if !is_status {
                        lock(shared).replies.push((ticket, Reply::failed("The engine stopped before it answered.")));
                        wake();
                    }
                    break;
                }
            };
            if is_status {
                next_status = Instant::now() + EVERY;
                if let Ok(status) = Status::from_json(&reply.data) {
                    set(shared, LinkState::Up(status), wake);
                }
            } else {
                lock(shared).replies.push((ticket, reply));
                wake();
                // Show the effect of a request at once.
                next_status = Instant::now();
            }
        }
    }
}

/// How many log lines a follower keeps.
const LOG_KEPT: usize = 5000;

/// Follows the log of one world on a connection of its own, for the Console. Reconnects when
/// the engine comes back, starting its lines over. Dropping it stops it (within a few seconds:
/// the engine sends an empty line every few seconds).
pub struct LogFollow {
    lines: Arc<Mutex<Vec<String>>>,
    stop: Arc<std::sync::atomic::AtomicBool>,
    changed: Arc<std::sync::atomic::AtomicBool>,
}

impl LogFollow {
    pub fn start(pipe: String, world: String, wake: Box<dyn Fn() + Send>) -> LogFollow {
        let lines = Arc::new(Mutex::new(Vec::new()));
        let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let changed = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let (kept, stopped, marked) = (lines.clone(), stop.clone(), changed.clone());
        let woke = move || {
            marked.store(true, std::sync::atomic::Ordering::SeqCst);
            wake();
        };
        std::thread::spawn(move || follow(&pipe, &world, &kept, &stopped, &woke));
        LogFollow { lines, stop, changed }
    }

    /// True once after the lines changed.
    pub fn take_changed(&self) -> bool {
        self.changed.swap(false, std::sync::atomic::Ordering::SeqCst)
    }

    pub fn lines(&self) -> Vec<String> {
        self.lines.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }
}

impl Drop for LogFollow {
    fn drop(&mut self) {
        self.stop.store(true, std::sync::atomic::Ordering::SeqCst);
    }
}

fn follow(pipe: &str, world: &str, lines: &Mutex<Vec<String>>, stop: &std::sync::atomic::AtomicBool, wake: &dyn Fn()) {
    let stopped = || stop.load(std::sync::atomic::Ordering::SeqCst);
    while !stopped() {
        if let Ok(mut client) = connect(pipe)
            && let Ok(reply) = ask(&mut client, &Request::Log { follow: true, world: Some(world.to_string()) })
        {
            let first: Vec<String> = match reply.data.get("lines") {
                Some(crate::json::Json::Arr(items)) => items.iter().filter_map(crate::json::Json::str).map(String::from).collect(),
                _ => Vec::new(),
            };
            *lines.lock().unwrap_or_else(PoisonError::into_inner) = first;
            wake();
            while let Ok(Some(line)) = client.read_line() {
                if stopped() {
                    return;
                }
                if line.is_empty() {
                    continue;
                }
                let mut kept = lines.lock().unwrap_or_else(PoisonError::into_inner);
                kept.push(line);
                if kept.len() > LOG_KEPT {
                    let extra = kept.len() - LOG_KEPT;
                    kept.drain(..extra);
                }
                drop(kept);
                wake();
            }
        }
        let end = Instant::now() + RETRY;
        while Instant::now() < end && !stopped() {
            std::thread::sleep(Duration::from_millis(100));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::Reply;
    use crate::json::{Json, obj};
    use crate::win::pipe::{Handler, PipeServer, wake};
    use std::io::Write;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};

    fn name() -> String {
        format!(r"\\.\pipe\oc24-test-{}", crate::codec::hex(&crate::win::crypto::random::<8>().unwrap()))
    }

    fn status_json() -> Json {
        obj(vec![("worlds", Json::Arr(vec![])), ("accounts", Json::Arr(vec![])), ("several_worlds", Json::Bool(true)), ("awake", Json::Bool(false))])
    }

    /// A fake engine. Every request it gets is noted. Once `gone` is set it drops its clients.
    fn engine(name: &str, noted: Arc<Mutex<Vec<String>>>, gone: Arc<AtomicBool>) -> Arc<AtomicBool> {
        let stop = Arc::new(AtomicBool::new(false));
        let handler: Handler = Arc::new(move |line: String, out: &mut dyn Write| {
            if gone.load(Ordering::SeqCst) {
                // Ends this client's thread, which closes its end of the pipe, like a dead engine.
                std::panic::resume_unwind(Box::new(()));
            }
            let request = Request::parse(&line).unwrap();
            noted.lock().unwrap().push(request.to_line());
            let reply = match request {
                Request::Status => Reply::done("Status").with(status_json()),
                Request::Import { .. } => {
                    std::thread::sleep(Duration::from_millis(1500));
                    Reply::done("Imported.")
                }
                _ => Reply::done("Done."),
            };
            let _ = writeln!(out, "{}", reply.to_json());
        });
        let server = PipeServer::bind(name).unwrap();
        let serving = stop.clone();
        std::thread::spawn(move || server.serve(handler, serving));
        stop
    }

    fn wait_until(limit: Duration, mut what: impl FnMut() -> bool) -> bool {
        let end = Instant::now() + limit;
        while Instant::now() < end {
            if what() {
                return true;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        false
    }

    #[test]
    fn link_gets_status_from_a_fake_engine() {
        let name = name();
        let _stop = engine(&name, Arc::default(), Arc::default());
        let woken = Arc::new(AtomicBool::new(false));
        let w = woken.clone();
        let link = Link::start(name, Box::new(move || w.store(true, Ordering::SeqCst)));
        assert!(wait_until(Duration::from_secs(3), || matches!(link.state(), LinkState::Up(_))));
        let LinkState::Up(status) = link.state() else { unreachable!() };
        assert!(status.several_worlds);
        assert!(woken.load(Ordering::SeqCst));
    }

    #[test]
    fn link_reports_no_engine_when_the_pipe_closes() {
        let name = name();
        let gone = Arc::new(AtomicBool::new(false));
        let stop = engine(&name, Arc::default(), gone.clone());
        let link = Link::start(name.clone(), Box::new(|| {}));
        assert!(wait_until(Duration::from_secs(3), || matches!(link.state(), LinkState::Up(_))));
        gone.store(true, Ordering::SeqCst);
        stop.store(true, Ordering::SeqCst);
        wake(&name);
        let began = Instant::now();
        assert!(wait_until(Duration::from_secs(4), || matches!(link.state(), LinkState::NoEngine)), "never noticed");
        assert!(began.elapsed() < Duration::from_secs(3), "{:?}", began.elapsed());
        link.send(4, Request::Shutdown);
        let mut replies = Vec::new();
        assert!(wait_until(Duration::from_secs(2), || {
            replies.extend(link.replies());
            !replies.is_empty()
        }), "a request without an engine still gets an answer");
        assert_eq!(replies[0].0, 4);
        assert!(!replies[0].1.ok);
    }

    #[test]
    fn link_sends_requests_in_order() {
        let name = name();
        let noted = Arc::new(Mutex::new(Vec::new()));
        let _stop = engine(&name, noted.clone(), Arc::default());
        let link = Link::start(name, Box::new(|| {}));
        assert!(wait_until(Duration::from_secs(3), || matches!(link.state(), LinkState::Up(_))));
        let wanted = [Request::World { id: "a1".into(), action: crate::engine::WorldAction::Stop }, Request::World { id: "b2".into(), action: crate::engine::WorldAction::StartAlone }, Request::SeveralWorlds(false)];
        for (ticket, request) in wanted.iter().enumerate() {
            link.send(ticket as u64, request.clone());
        }
        let mut replies = Vec::new();
        assert!(wait_until(Duration::from_secs(3), || {
            replies.extend(link.replies());
            replies.len() == 3
        }));
        let sent: Vec<String> = noted.lock().unwrap().iter().filter(|l| !l.contains("\"status\"")).cloned().collect();
        assert_eq!(sent, wanted.iter().map(Request::to_line).collect::<Vec<_>>());
        assert!(replies.iter().all(|(_, r)| r.ok));
        assert_eq!(replies.iter().map(|(t, _)| *t).collect::<Vec<_>>(), [0, 1, 2], "replies carry their tickets");
    }

    #[test]
    fn new_world_is_long_because_it_waits_for_a_clone_or_import() {
        assert!(is_long(&Request::NewWorld { name: "Mine".into(), version: "1.26.70.3".into() }));
    }

    #[test]
    fn xbox_look_ups_and_level_dat_changes_are_long() {
        assert!(is_long(&Request::FindPlayer { gamertag: "Steve Miner".into(), account: None }), "it waits for Xbox");
        assert!(is_long(&Request::World { id: "a1".into(), action: WorldAction::SetGameRule { name: "pvp".into(), value: "true".into() } }), "a backup first");
        assert!(is_long(&Request::World { id: "a1".into(), action: WorldAction::SetDefaultRole("member".into()) }), "a backup first");
        assert!(!is_long(&Request::World { id: "a1".into(), action: WorldAction::Players }));
    }

    #[test]
    fn a_long_request_does_not_hold_up_status() {
        let name = name();
        let noted = Arc::new(Mutex::new(Vec::new()));
        let _stop = engine(&name, noted.clone(), Arc::default());
        let link = Link::start(name, Box::new(|| {}));
        assert!(wait_until(Duration::from_secs(3), || matches!(link.state(), LinkState::Up(_))));
        assert!(is_long(&Request::Import { source: "x".into(), name: None, tunnel: None }));
        assert!(!is_long(&Request::Status));
        link.send(11, Request::Import { source: "x".into(), name: None, tunnel: None });
        link.send(12, Request::World { id: "a1".into(), action: crate::engine::WorldAction::Stop });
        let mut replies = Vec::new();
        assert!(wait_until(Duration::from_secs(1), || {
            replies.extend(link.replies());
            !replies.is_empty()
        }));
        assert_eq!(replies[0].0, 12, "a quick request is answered while the import runs");
        let statuses = || noted.lock().unwrap().iter().filter(|l| l.contains("\"status\"")).count();
        let before = statuses();
        assert!(wait_until(Duration::from_secs(3), || {
            replies.extend(link.replies());
            replies.iter().any(|(t, _)| *t == 11)
        }));
        assert!(statuses() > before, "status kept coming during the import");
        assert_eq!(replies.iter().find(|(t, _)| *t == 11).unwrap().1.message, "Imported.");
    }

    #[test]
    fn log_follow_keeps_lines_and_reconnects() {
        let name = name();
        let calls = Arc::new(std::sync::atomic::AtomicU32::new(0));
        let counted = calls.clone();
        let handler: Handler = Arc::new(move |line: String, out: &mut dyn Write| {
            let Ok(Request::Log { follow: true, world: Some(world) }) = Request::parse(&line) else { return };
            assert_eq!(world, "a1");
            let first = counted.fetch_add(1, Ordering::SeqCst) == 0;
            let lines = if first { vec!["a", "b"] } else { vec!["x", "y"] };
            let reply = Reply::done("Log").with(obj(vec![("lines", Json::Arr(lines.into_iter().map(crate::json::s).collect()))]));
            let _ = writeln!(out, "{}", reply.to_json());
            if first {
                let _ = writeln!(out, "c");
                let _ = writeln!(out);
                let _ = out.flush();
                std::thread::sleep(Duration::from_millis(300));
                // Ends this client, like an engine that stopped.
                std::panic::resume_unwind(Box::new(()));
            }
        });
        let server = PipeServer::bind(&name).unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let serving = stop.clone();
        std::thread::spawn(move || server.serve(handler, serving));
        let follow = LogFollow::start(name, "a1".into(), Box::new(|| {}));
        assert!(wait_until(Duration::from_secs(3), || follow.lines() == ["a", "b", "c"]), "{:?}", follow.lines());
        assert!(follow.take_changed() && !follow.take_changed(), "a change is reported once");
        assert!(wait_until(Duration::from_secs(5), || follow.lines() == ["x", "y"]), "after a reconnect the lines start over: {:?}", follow.lines());
        assert_eq!(calls.load(Ordering::SeqCst), 2);
    }
}
