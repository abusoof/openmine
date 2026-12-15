//! The decisions about one world's server, with no I/O: when to start, stop, kill, restart,
//! and when its bot may run.

use crate::server::output::Line;
use std::time::{Duration, Instant};

const START_LIMIT: Duration = Duration::from_secs(300);
const STOP_LIMIT: Duration = Duration::from_secs(30);
const BACKOFF: [u64; 3] = [5, 15, 60];
const LONG_WAIT: Duration = Duration::from_secs(600);
/// A server that ran this long before it stopped starts its backoff again from 5 s.
const QUIET: Duration = Duration::from_secs(600);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WorldState {
    Stopped,
    Starting,
    Running { players: Vec<String> },
    Stopping,
    Waiting { retry_at: Instant, failures: u32 },
    Failed(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Input {
    Start,
    Stop,
    Restart,
    Exited(i32),
    Output(Line),
    Tick,
    TunnelChanged,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Do {
    Spawn,
    SendStdin(String),
    Kill,
    StartBot,
    StopBot,
    Log(String),
    Changed(WorldState),
}

/// What happens once the server, asked to stop, has ended.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Then {
    Rest,
    Start,
    Fail(String),
}

pub struct Supervisor {
    state: WorldState,
    /// When `Starting` gives up, or `Stopping` kills.
    deadline: Option<Instant>,
    then: Then,
    failures: u32,
    running_since: Option<Instant>,
    bot: bool,
    tunnel_changed: bool,
    port_in_use: Option<u16>,
}

impl Default for Supervisor {
    fn default() -> Supervisor {
        Supervisor::new()
    }
}

impl Supervisor {
    pub fn new() -> Supervisor {
        Supervisor { state: WorldState::Stopped, deadline: None, then: Then::Rest, failures: 0, running_since: None, bot: false, tunnel_changed: false, port_in_use: None }
    }

    pub fn state(&self) -> &WorldState {
        &self.state
    }

    pub fn next_deadline(&self) -> Option<Instant> {
        match &self.state {
            WorldState::Waiting { retry_at, .. } => Some(*retry_at),
            WorldState::Starting | WorldState::Stopping => self.deadline,
            _ => None,
        }
    }

    pub fn on(&mut self, now: Instant, input: Input) -> Vec<Do> {
        let before = self.state.clone();
        let mut out = Vec::new();
        match input {
            Input::Start => match self.state {
                WorldState::Stopped | WorldState::Waiting { .. } | WorldState::Failed(_) => {
                    self.failures = 0;
                    self.spawn(now, &mut out);
                }
                WorldState::Stopping => self.then = Then::Start,
                _ => {}
            },
            Input::Stop => match self.state {
                WorldState::Starting | WorldState::Running { .. } => self.stop(now, Then::Rest, &mut out),
                WorldState::Stopping => self.then = Then::Rest,
                WorldState::Waiting { .. } | WorldState::Failed(_) => self.state = WorldState::Stopped,
                WorldState::Stopped => {}
            },
            Input::Restart => match self.state {
                WorldState::Starting | WorldState::Running { .. } => self.stop(now, Then::Start, &mut out),
                WorldState::Stopping => self.then = Then::Start,
                _ => {
                    self.failures = 0;
                    self.spawn(now, &mut out);
                }
            },
            Input::Exited(code) => self.exited(now, code, &mut out),
            Input::Output(line) => self.output(now, line, &mut out),
            Input::Tick => self.tick(now, &mut out),
            Input::TunnelChanged => match &self.state {
                WorldState::Running { players } if players.is_empty() => {
                    out.push(Do::Log("The tunnel address changed. Restarting the world so friends can reach it.".into()));
                    self.stop(now, Then::Start, &mut out);
                }
                WorldState::Running { .. } | WorldState::Starting => {
                    self.tunnel_changed = true;
                    out.push(Do::Log("The tunnel address changed. The world restarts when the last player leaves.".into()));
                }
                _ => {}
            },
        }
        if self.state != before {
            out.push(Do::Changed(self.state.clone()));
        }
        out
    }

    fn spawn(&mut self, now: Instant, out: &mut Vec<Do>) {
        self.state = WorldState::Starting;
        self.deadline = Some(now + START_LIMIT);
        self.then = Then::Rest;
        self.tunnel_changed = false;
        self.port_in_use = None;
        out.push(Do::Spawn);
    }

    fn stop(&mut self, now: Instant, then: Then, out: &mut Vec<Do>) {
        self.stop_bot(out);
        out.push(Do::SendStdin("stop\n".into()));
        self.state = WorldState::Stopping;
        self.deadline = Some(now + STOP_LIMIT);
        self.then = then;
    }

    fn stop_bot(&mut self, out: &mut Vec<Do>) {
        if std::mem::replace(&mut self.bot, false) {
            out.push(Do::StopBot);
        }
    }

    fn exited(&mut self, now: Instant, code: i32, out: &mut Vec<Do>) {
        self.stop_bot(out);
        let ran_long = self.running_since.take().is_some_and(|since| now.duration_since(since) >= QUIET);
        match std::mem::replace(&mut self.state, WorldState::Stopped) {
            WorldState::Stopping => match std::mem::replace(&mut self.then, Then::Rest) {
                Then::Rest => out.push(Do::Log(format!("The server stopped (code {code})."))),
                Then::Start => self.spawn(now, out),
                Then::Fail(why) => self.fail(why, out),
            },
            WorldState::Starting | WorldState::Running { .. } => {
                if let Some(port) = self.port_in_use {
                    return self.fail(port_message(port), out);
                }
                if ran_long {
                    self.failures = 0;
                }
                self.failures += 1;
                let wait = BACKOFF.get(self.failures as usize - 1).map_or(LONG_WAIT, |s| Duration::from_secs(*s));
                if wait >= LONG_WAIT {
                    out.push(Do::Log(format!("The server keeps stopping ({} times in a row). Next try in 10 minutes. Check the log above for the reason.", self.failures)));
                } else {
                    out.push(Do::Log(format!("The server stopped unexpectedly (code {code}). Starting it again in {} s.", wait.as_secs())));
                }
                self.state = WorldState::Waiting { retry_at: now + wait, failures: self.failures };
            }
            other => self.state = other,
        }
    }

    fn fail(&mut self, why: String, out: &mut Vec<Do>) {
        out.push(Do::Log(why.clone()));
        self.state = WorldState::Failed(why);
    }

    fn output(&mut self, now: Instant, line: Line, out: &mut Vec<Do>) {
        match line {
            Line::Started if self.state == WorldState::Starting => {
                self.state = WorldState::Running { players: Vec::new() };
                self.running_since = Some(now);
                self.bot = true;
                out.push(Do::StartBot);
                if self.tunnel_changed {
                    self.tunnel_changed = false;
                    self.stop(now, Then::Start, out);
                }
            }
            // A clash can only happen while the server opens its ports.
            Line::PortInUse(port) if self.state == WorldState::Starting => {
                self.port_in_use = Some(port);
                self.stop(now, Then::Fail(port_message(port)), out);
            }
            Line::Connected { name, .. } => {
                if let WorldState::Running { players } = &mut self.state
                    && !players.contains(&name)
                {
                    players.push(name);
                }
            }
            Line::Disconnected { name, .. } => {
                if let WorldState::Running { players } = &mut self.state {
                    players.retain(|p| *p != name);
                    if players.is_empty() && std::mem::take(&mut self.tunnel_changed) {
                        out.push(Do::Log("The last player left. Restarting the world for the new tunnel address.".into()));
                        self.stop(now, Then::Start, out);
                    }
                }
            }
            _ => {}
        }
    }

    fn tick(&mut self, now: Instant, out: &mut Vec<Do>) {
        let due = self.next_deadline().is_some_and(|d| now >= d);
        if !due {
            return;
        }
        match self.state {
            WorldState::Waiting { .. } => self.spawn(now, out),
            WorldState::Starting => {
                out.push(Do::Log("The server did not start in 5 minutes. Ending it.".into()));
                out.push(Do::Kill);
                self.deadline = None;
            }
            WorldState::Stopping => {
                out.push(Do::Log("The server ignored stop for 30 s. Ending it.".into()));
                out.push(Do::Kill);
                self.deadline = None;
            }
            _ => {}
        }
    }
}

fn port_message(port: u16) -> String {
    if port == 0 {
        "The server's port is in use by another program. Stop the other server or change this world's port.".into()
    } else {
        format!("port {port} is in use by another program. Stop the other server or change this world's port.")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    fn secs(n: u64) -> Duration {
        Duration::from_secs(n)
    }

    fn has(actions: &[Do], wanted: &Do) -> bool {
        actions.contains(wanted)
    }

    fn logs(actions: &[Do]) -> String {
        actions.iter().filter_map(|a| if let Do::Log(t) = a { Some(t.as_str()) } else { None }).collect::<Vec<_>>().join(" | ")
    }

    /// A supervisor whose server has just printed `Server started.` at `t`.
    fn running(t: Instant) -> Supervisor {
        let mut s = Supervisor::new();
        s.on(t, Input::Start);
        s.on(t, Input::Output(Line::Started));
        s
    }

    #[test]
    fn bot_starts_only_after_server_started() {
        let t = Instant::now();
        let mut s = Supervisor::new();
        let start = s.on(t, Input::Start);
        assert!(has(&start, &Do::Spawn) && !has(&start, &Do::StartBot));
        assert!(has(&start, &Do::Changed(WorldState::Starting)));
        assert!(!has(&s.on(t, Input::Output(Line::Version("1.26.70.3".into()))), &Do::StartBot));
        let started = s.on(t, Input::Output(Line::Started));
        assert!(has(&started, &Do::StartBot));
        assert_eq!(s.state(), &WorldState::Running { players: vec![] });
        assert!(s.on(t, Input::Start).is_empty(), "starting a running world does nothing");
    }

    #[test]
    fn crash_restarts_after_5_15_60_then_every_10_min() {
        let mut t = Instant::now();
        let mut s = running(t);
        for (round, wait) in [5u64, 15, 60, 600, 600].into_iter().enumerate() {
            let crash = s.on(t, Input::Exited(3));
            assert!(has(&crash, &Do::StopBot), "round {round}");
            assert_eq!(s.state(), &WorldState::Waiting { retry_at: t + secs(wait), failures: round as u32 + 1 });
            assert_eq!(s.next_deadline(), Some(t + secs(wait)));
            if wait == 600 {
                assert!(logs(&crash).contains("10 minutes"), "{}", logs(&crash));
            }
            assert!(!has(&s.on(t + secs(wait) - Duration::from_millis(1), Input::Tick), &Do::Spawn));
            t += secs(wait);
            assert!(has(&s.on(t, Input::Tick), &Do::Spawn), "round {round}");
            s.on(t, Input::Output(Line::Started));
        }
    }

    #[test]
    fn ten_quiet_minutes_reset_the_backoff() {
        let mut t = Instant::now();
        let mut s = running(t);
        for wait in [5, 15] {
            s.on(t, Input::Exited(1));
            t += secs(wait);
            s.on(t, Input::Tick);
            s.on(t, Input::Output(Line::Started));
        }
        t += secs(600);
        s.on(t, Input::Exited(1));
        assert_eq!(s.state(), &WorldState::Waiting { retry_at: t + secs(5), failures: 1 });
    }

    #[test]
    fn a_port_line_while_running_is_ignored() {
        let t = Instant::now();
        let mut s = Supervisor::new();
        s.on(t, Input::Start);
        s.on(t, Input::Output(Line::Started));
        assert!(s.on(t, Input::Output(Line::PortInUse(19132))).iter().all(|d| !matches!(d, Do::SendStdin(_) | Do::Kill)));
        assert!(matches!(s.state(), WorldState::Running { .. }), "{:?}", s.state());
    }

    #[test]
    fn port_in_use_stops_without_a_loop() {
        let t = Instant::now();
        let mut s = Supervisor::new();
        s.on(t, Input::Start);
        let busy = s.on(t, Input::Output(Line::PortInUse(19132)));
        assert!(has(&busy, &Do::SendStdin("stop\n".into())));
        s.on(t, Input::Exited(1));
        let WorldState::Failed(why) = s.state() else { panic!("{:?}", s.state()) };
        assert!(why.contains("port 19132 is in use"), "{why}");
        assert_eq!(s.next_deadline(), None);
        assert!(s.on(t + secs(3600), Input::Tick).is_empty());
        assert!(has(&s.on(t + secs(3600), Input::Start), &Do::Spawn), "Start clears it");
    }

    #[test]
    fn start_that_never_finishes_is_restarted() {
        let t = Instant::now();
        let mut s = Supervisor::new();
        s.on(t, Input::Start);
        assert!(!has(&s.on(t + secs(299), Input::Tick), &Do::Kill));
        let late = s.on(t + secs(300), Input::Tick);
        assert!(has(&late, &Do::Kill) && logs(&late).contains("5 minutes"), "{late:?}");
        s.on(t + secs(300), Input::Exited(-1));
        assert_eq!(s.state(), &WorldState::Waiting { retry_at: t + secs(305), failures: 1 });
    }

    #[test]
    fn ignored_stop_is_forced_after_30_s() {
        let t = Instant::now();
        let mut s = running(t);
        let stop = s.on(t, Input::Stop);
        assert_eq!(stop[..2], [Do::StopBot, Do::SendStdin("stop\n".into())]);
        assert_eq!(s.state(), &WorldState::Stopping);
        assert!(!has(&s.on(t + secs(29), Input::Tick), &Do::Kill));
        let forced = s.on(t + secs(30), Input::Tick);
        assert!(has(&forced, &Do::Kill) && logs(&forced).contains("ignored stop for 30 s"), "{forced:?}");
        s.on(t + secs(30), Input::Exited(-1));
        assert_eq!(s.state(), &WorldState::Stopped);
        assert_eq!(s.next_deadline(), None);
    }

    #[test]
    fn bot_stops_before_bds_and_restarts_after() {
        let t = Instant::now();
        let mut s = running(t);
        let restart = s.on(t, Input::Restart);
        assert_eq!(restart[..2], [Do::StopBot, Do::SendStdin("stop\n".into())]);
        assert!(has(&s.on(t, Input::Exited(0)), &Do::Spawn));
        assert!(has(&s.on(t, Input::Output(Line::Started)), &Do::StartBot));
        // A stopped world has no bot to stop.
        let mut quiet = Supervisor::new();
        assert!(!has(&quiet.on(t, Input::Restart), &Do::StopBot));
    }

    #[test]
    fn tunnel_change_waits_for_an_empty_world() {
        let t = Instant::now();
        let mut s = running(t);
        s.on(t, Input::Output(Line::Connected { name: "Steve Miner".into(), xuid: "1".into() }));
        assert_eq!(s.state(), &WorldState::Running { players: vec!["Steve Miner".into()] });
        let changed = s.on(t, Input::TunnelChanged);
        assert!(!has(&changed, &Do::SendStdin("stop\n".into())) && logs(&changed).contains("last player"), "{changed:?}");
        let left = s.on(t, Input::Output(Line::Disconnected { name: "Steve Miner".into(), xuid: "1".into() }));
        let acts: Vec<&Do> = left.iter().filter(|a| !matches!(a, Do::Log(_))).collect();
        assert_eq!(acts[..2], [&Do::StopBot, &Do::SendStdin("stop\n".into())]);
        assert!(has(&s.on(t, Input::Exited(0)), &Do::Spawn));
        // An empty world restarts at once.
        let mut empty = running(t);
        assert!(has(&empty.on(t, Input::TunnelChanged), &Do::SendStdin("stop\n".into())));
    }
}
