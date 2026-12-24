//! The engine's status, as the window uses it.

use super::words::{decimal, flag, list, some_text, text, texts};
use oc24::bot::core::BotSettings;
use oc24::json::Json;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Status {
    /// The app's folder.
    pub home: String,
    pub worlds: Vec<WorldInfo>,
    pub accounts: Vec<AccountInfo>,
    pub autostart: bool,
    pub several_worlds: bool,
    /// Where backups go; `None` for the app's own folder.
    pub backup_folder: Option<String>,
    /// This PC uses Modern Standby.
    pub standby: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct WorldInfo {
    pub id: String,
    pub name: String,
    pub version: String,
    /// stopped, starting, running, stopping, waiting, failed or outside.
    pub state: String,
    pub players: Vec<String>,
    /// Who plays now, with their pictures.
    pub online: Vec<Online>,
    pub account: Option<String>,
    pub tunnel: Option<String>,
    /// Its account shows it to friends, once it runs.
    pub shown: bool,
    /// Friends see it in their friends list now.
    pub visible: bool,
    /// Ticks a second; `None` until it has been measured.
    pub tps: Option<f64>,
    pub mode: String,
    pub picture: Option<String>,
    /// What waits for a restart.
    pub pending: Vec<String>,
    pub problem: String,
    /// Why the running world is slow and what to do; empty while it is fast.
    pub slow: String,
}

/// Someone who plays now.
#[derive(Clone, Debug, PartialEq)]
pub struct Online {
    pub xuid: String,
    pub name: String,
    /// The picture's file; `None` when there is none yet.
    pub picture: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct AccountInfo {
    pub id: String,
    pub gamertag: String,
    pub active_world: String,
    pub bot: String,
    pub needs_login: bool,
    pub settings: BotSettings,
}

impl Status {
    pub fn from_json(data: &Json) -> Status {
        Status {
            home: text(data, "home"),
            worlds: list(data, "worlds").iter().map(WorldInfo::from_json).collect(),
            accounts: list(data, "accounts").iter().map(AccountInfo::from_json).collect(),
            autostart: flag(data, "autostart"),
            several_worlds: flag(data, "several_worlds"),
            backup_folder: some_text(data, "backup_folder"),
            standby: flag(data, "standby_warning"),
        }
    }

    pub fn world(&self, id: &str) -> Option<&WorldInfo> {
        self.worlds.iter().find(|w| w.id == id)
    }

    pub fn account(&self, id: &str) -> Option<&AccountInfo> {
        self.accounts.iter().find(|a| a.id == id)
    }
}

impl WorldInfo {
    fn from_json(data: &Json) -> WorldInfo {
        WorldInfo {
            id: text(data, "id"),
            name: text(data, "name"),
            version: text(data, "version"),
            state: text(data, "state"),
            players: texts(data, "players"),
            online: list(data, "online").iter().map(|p| Online { xuid: text(p, "xuid"), name: text(p, "name"), picture: some_text(p, "picture") }).collect(),
            account: some_text(data, "account"),
            tunnel: some_text(data, "tunnel"),
            shown: flag(data, "shown"),
            visible: flag(data, "visible"),
            tps: data.get("tps").filter(|t| **t != Json::Null).map(|t| decimal(Some(t))),
            mode: text(data, "mode"),
            picture: some_text(data, "picture"),
            pending: texts(data, "pending"),
            problem: text(data, "problem"),
            slow: text(data, "slow"),
        }
    }

    pub fn is_running(&self) -> bool {
        self.state == "running"
    }

    pub fn is_stopped(&self) -> bool {
        matches!(self.state.as_str(), "stopped" | "failed")
    }
}

impl AccountInfo {
    fn from_json(data: &Json) -> AccountInfo {
        AccountInfo {
            id: text(data, "id"),
            gamertag: text(data, "gamertag"),
            active_world: text(data, "active_world"),
            bot: text(data, "bot"),
            needs_login: flag(data, "needs_login"),
            settings: BotSettings::from_json(data.get("settings").unwrap_or(&Json::Null)),
        }
    }
}
