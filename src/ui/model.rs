//! The engine's status as the window shows it: worlds grouped by account, and the words for them.

use crate::error::{Error, Result};
use crate::json::Json;
use crate::ui::draw::Art;
use crate::ui::icons::{GRASS, HEART, SWORD};
use std::path::PathBuf;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Stopped,
    Starting,
    Running,
    Stopping,
    Waiting,
    Failed,
    /// An earlier engine left its server running.
    Outside,
}

impl State {
    fn parse(word: &str) -> State {
        match word {
            "starting" => State::Starting,
            "running" => State::Running,
            "stopping" => State::Stopping,
            "waiting" => State::Waiting,
            "failed" => State::Failed,
            "outside" => State::Outside,
            _ => State::Stopped,
        }
    }

    /// Holds the PC's one world slot. A stopping world may be restarting, so it holds it too.
    pub fn busy(self) -> bool {
        matches!(self, State::Starting | State::Running | State::Stopping | State::Waiting | State::Outside)
    }

    /// Changing by itself: the window redraws the dot.
    pub fn moving(self) -> bool {
        matches!(self, State::Starting | State::Stopping | State::Waiting)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Survival,
    Creative,
    Adventure,
    Unknown,
}

impl Mode {
    pub fn word(self) -> &'static str {
        match self {
            Mode::Survival => "Survival",
            Mode::Creative => "Creative",
            Mode::Adventure => "Adventure",
            Mode::Unknown => "Unknown mode",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct World {
    pub id: String,
    pub name: String,
    pub version: String,
    pub state: State,
    pub players: Vec<String>,
    /// The owner; `None` is Local only.
    pub account: Option<String>,
    /// The owner's bot shows it.
    pub shown: bool,
    pub mode: Mode,
    pub picture: Option<PathBuf>,
    pub problem: Option<String>,
    /// The server's process when it runs outside the engine.
    pub pid: Option<u32>,
    pub port: u16,
    /// `host:port` of its playit tunnel, and that host's last IPv4.
    pub tunnel: Option<String>,
    pub tunnel_ip: Option<String>,
    /// Keys and files changed while it runs, which wait for a restart.
    pub pending: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Account {
    pub id: String,
    pub gamertag: String,
    pub xuid: String,
    pub settings: crate::bot::core::BotSettings,
    pub active_world: Option<String>,
    pub bot_running: bool,
    pub needs_login: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Status {
    pub worlds: Vec<World>,
    pub accounts: Vec<Account>,
    pub several_worlds: bool,
    pub autostart: bool,
    /// The engine's folder, where every world lives.
    pub home: Option<String>,
    /// The default backup folder, when one is chosen.
    pub backup_folder: Option<String>,
    pub awake: bool,
    pub standby_warning: bool,
    pub next_backup: Option<String>,
}

fn text(json: &Json, key: &str) -> String {
    json.get(key).and_then(Json::str).unwrap_or_default().to_string()
}

fn maybe(json: &Json, key: &str) -> Option<String> {
    json.get(key).and_then(Json::str).map(String::from)
}

fn flag(json: &Json, key: &str) -> bool {
    json.get(key).and_then(Json::bool).unwrap_or(false)
}

fn list<'a>(json: &'a Json, key: &str) -> &'a [Json] {
    match json.get(key) {
        Some(Json::Arr(items)) => items,
        _ => &[],
    }
}

impl Status {
    pub fn from_json(data: &Json) -> Result<Status> {
        if !matches!(data.get("worlds"), Some(Json::Arr(_))) {
            return Err(Error::Protocol("the status has no worlds".into()));
        }
        let worlds = list(data, "worlds")
            .iter()
            .map(|w| World {
                id: text(w, "id"),
                name: text(w, "name"),
                version: text(w, "version"),
                state: State::parse(&text(w, "state")),
                players: list(w, "players").iter().filter_map(Json::str).map(String::from).collect(),
                account: maybe(w, "account"),
                shown: flag(w, "shown"),
                mode: match text(w, "mode").as_str() {
                    "survival" => Mode::Survival,
                    "creative" => Mode::Creative,
                    "adventure" => Mode::Adventure,
                    _ => Mode::Unknown,
                },
                picture: maybe(w, "picture").map(PathBuf::from),
                problem: maybe(w, "problem"),
                pid: w.get("pid").and_then(Json::i64).and_then(|p| u32::try_from(p).ok()),
                port: w.get("port").and_then(Json::i64).and_then(|p| u16::try_from(p).ok()).unwrap_or(0),
                tunnel: maybe(w, "tunnel"),
                tunnel_ip: maybe(w, "tunnel_ip"),
                pending: list(w, "pending").iter().filter_map(Json::str).map(String::from).collect(),
            })
            .collect();
        let accounts = list(data, "accounts")
            .iter()
            .map(|a| Account {
                id: text(a, "id"),
                gamertag: text(a, "gamertag"),
                xuid: text(a, "xuid"),
                settings: a.get("settings").map(crate::bot::core::BotSettings::from_json).unwrap_or_default(),
                active_world: maybe(a, "active_world"),
                bot_running: text(a, "bot") == "running",
                needs_login: flag(a, "needs_login"),
            })
            .collect();
        Ok(Status {
            worlds,
            accounts,
            several_worlds: flag(data, "several_worlds"),
            autostart: flag(data, "autostart"),
            home: maybe(data, "home"),
            backup_folder: maybe(data, "backup_folder"),
            awake: flag(data, "awake"),
            standby_warning: flag(data, "standby_warning"),
            next_backup: maybe(data, "next_backup"),
        })
    }

    pub fn world(&self, id: &str) -> Option<&World> {
        self.worlds.iter().find(|w| w.id == id)
    }
}

/// One account and its worlds, or the worlds nobody owns.
pub struct Section<'a> {
    pub title: String,
    pub account: Option<&'a Account>,
    pub worlds: Vec<&'a World>,
}

/// Accounts in their saved order, then "Local only" when some world has no (existing) owner.
pub fn sections(status: &Status) -> Vec<Section<'_>> {
    let mut sections: Vec<Section> = status
        .accounts
        .iter()
        .map(|a| Section { title: a.gamertag.clone(), account: Some(a), worlds: status.worlds.iter().filter(|w| w.account.as_deref() == Some(a.id.as_str())).collect() })
        .collect();
    let local: Vec<&World> = status.worlds.iter().filter(|w| !w.account.as_ref().is_some_and(|id| status.accounts.iter().any(|a| &a.id == id))).collect();
    if !local.is_empty() {
        sections.push(Section { title: "Local only".into(), account: None, worlds: local });
    }
    sections
}

pub fn state_word(state: &State) -> String {
    match state {
        State::Running => "Running",
        State::Starting => "Starting…",
        State::Stopping => "Stopping…",
        State::Stopped => "Stopped",
        State::Waiting => "Waiting to restart",
        State::Failed => "Problem",
        State::Outside => "Running outside One Click 24",
    }
    .to_string()
}

pub fn players_word(n: usize) -> String {
    match n {
        0 => "No players".into(),
        1 => "1 player".into(),
        n => format!("{n} players"),
    }
}

/// What the account's bot does, under its name on Home.
pub fn bot_line(account: &Account, status: &Status) -> String {
    if account.needs_login {
        return "Sign in again".into();
    }
    let Some(world) = account.active_world.as_deref().and_then(|id| status.world(id)) else { return "Bot shows no world".into() };
    match (account.bot_running, world.state) {
        (true, _) => format!("Bot online · shows {}", world.name),
        (false, State::Running) => format!("Bot connecting · shows {}", world.name),
        _ => format!("Bot waits for {} to start", world.name),
    }
}

pub fn mode_art(mode: &Mode) -> &'static Art {
    match mode {
        Mode::Survival => &HEART,
        Mode::Adventure => &SWORD,
        Mode::Creative | Mode::Unknown => &GRASS,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::config::{Config, WorldConfig};
    use crate::engine::Request;
    use crate::engine::tests::{account, bench, plenty, world};
    use crate::net::fake::FakeHttp;

    fn w(id: &str, account: Option<&str>, state: State) -> World {
        World { id: id.into(), name: format!("World {id}"), version: "1.26.70.3".into(), state, players: vec![], account: account.map(String::from), shown: false, mode: Mode::Survival, picture: None, problem: None, pid: None, port: 19132, tunnel: None, tunnel_ip: None, pending: vec![] }
    }

    fn a(id: &str, gamertag: &str, active: Option<&str>) -> Account {
        Account { id: id.into(), gamertag: gamertag.into(), active_world: active.map(String::from), bot_running: false, needs_login: false, ..Account::default() }
    }

    #[test]
    fn status_parses_the_engine_json() {
        let config = Config {
            worlds: vec![WorldConfig { account: Some("c3".into()), ..world("a1", 19132, true) }, world("b2", 19134, false)],
            accounts: vec![account("c3", Some("a1"))],
            ..Config::default()
        };
        let b = bench(config, &[], plenty, FakeHttp::default());
        b.wait_state("a1", "running", 10);
        let change = crate::engine::WorldAction::SetSettings(vec![("view-distance".into(), "10".into())]);
        assert!(b.engine.handle(Request::World { id: "a1".into(), action: change }).ok);
        let status = Status::from_json(&b.engine.handle(Request::Status).data).unwrap();
        b.engine.shutdown();
        assert_eq!(status.worlds.len(), 2);
        let first = &status.worlds[0];
        assert_eq!((first.id.as_str(), first.name.as_str(), first.version.as_str()), ("a1", "World a1", "1.26.70.3"));
        assert_eq!((first.state, first.account.as_deref(), first.shown, first.mode), (State::Running, Some("c3"), true, Mode::Survival));
        assert_eq!(status.worlds[1].state, State::Stopped);
        assert_eq!(first.pending, ["view-distance"], "waits for a restart");
        assert_eq!(status.accounts[0].gamertag, "Bot c3");
        assert_eq!(status.accounts[0].active_world.as_deref(), Some("a1"));
        assert!(status.awake && !status.several_worlds && !status.standby_warning);
        assert_eq!(status.next_backup.as_deref(), Some("04:00"));
        assert!(Status::from_json(&crate::json::Json::Null).is_err());
    }

    #[test]
    fn sections_put_unowned_worlds_under_local_only() {
        let status = Status {
            worlds: vec![w("a1", Some("c3"), State::Running), w("b2", None, State::Stopped), w("d4", Some("c3"), State::Stopped), w("e5", Some("gone"), State::Stopped)],
            accounts: vec![a("c3", "ServerBot01", Some("a1")), a("f6", "Account 2", None)],
            ..Status::default()
        };
        let found = sections(&status);
        let titles: Vec<&str> = found.iter().map(|s| s.title.as_str()).collect();
        assert_eq!(titles, ["ServerBot01", "Account 2", "Local only"]);
        let ids = |i: usize| found[i].worlds.iter().map(|w| w.id.as_str()).collect::<Vec<_>>();
        assert_eq!((ids(0), ids(1), ids(2)), (vec!["a1", "d4"], vec![], vec!["b2", "e5"]));
        assert!(found[2].account.is_none());
        let owned = Status { worlds: vec![w("a1", Some("c3"), State::Stopped)], accounts: vec![a("c3", "X", None)], ..Status::default() };
        assert_eq!(sections(&owned).len(), 1, "no Local only section without such worlds");
    }

    #[test]
    fn words_match_the_mockup() {
        assert_eq!([players_word(0), players_word(1), players_word(3)], ["No players", "1 player", "3 players"]);
        let words: Vec<String> = [State::Running, State::Starting, State::Stopping, State::Stopped, State::Waiting, State::Failed, State::Outside].iter().map(state_word).collect();
        assert_eq!(words, ["Running", "Starting…", "Stopping…", "Stopped", "Waiting to restart", "Problem", "Running outside One Click 24"]);
        let mut status = Status { worlds: vec![w("a1", Some("c3"), State::Running)], accounts: vec![a("c3", "ServerBot01", Some("a1"))], ..Status::default() };
        status.worlds[0].name = "Mountainvalley".into();
        status.accounts[0].bot_running = true;
        assert_eq!(bot_line(&status.accounts[0], &status), "Bot online · shows Mountainvalley");
        status.accounts[0].bot_running = false;
        assert_eq!(bot_line(&status.accounts[0], &status), "Bot connecting · shows Mountainvalley");
        status.worlds[0].state = State::Stopped;
        assert_eq!(bot_line(&status.accounts[0], &status), "Bot waits for Mountainvalley to start");
        status.accounts[0].active_world = None;
        assert_eq!(bot_line(&status.accounts[0], &status), "Bot shows no world");
        status.accounts[0].needs_login = true;
        assert_eq!(bot_line(&status.accounts[0], &status), "Sign in again");
    }

    #[test]
    fn modes_have_their_icons() {
        use crate::ui::icons::{GRASS, HEART, SWORD};
        assert!(std::ptr::eq(mode_art(&Mode::Survival), &HEART));
        assert!(std::ptr::eq(mode_art(&Mode::Creative), &GRASS));
        assert!(std::ptr::eq(mode_art(&Mode::Adventure), &SWORD));
        assert_eq!([Mode::Survival.word(), Mode::Creative.word(), Mode::Adventure.word()], ["Survival", "Creative", "Adventure"]);
    }
}
