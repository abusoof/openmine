//! `config.json`: the worlds and accounts of this install.

use crate::bot::core::BotSettings;
use crate::error::{Error, Result};
use crate::json::{Json, n, obj, s};
use std::path::{Path, PathBuf};

const FILE: &str = "config.json";
const FIRST_PORT: u16 = 19132;

/// Keys this version does not know, kept so that a save does not lose them.
type Extra = Vec<(String, Json)>;

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Config {
    pub worlds: Vec<WorldConfig>,
    pub accounts: Vec<AccountConfig>,
    pub autostart: bool,
    /// Off: only one world runs on this PC at a time.
    pub several_worlds: bool,
    pub extra: Extra,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct WorldConfig {
    pub id: String,
    pub name: String,
    pub version: String,
    pub port: u16,
    pub port_v6: u16,
    /// The account that shows this world.
    pub account: Option<String>,
    /// `host:port` of a playit UDP tunnel.
    pub tunnel: Option<String>,
    /// The tunnel's last known IPv4.
    pub tunnel_ip: Option<String>,
    /// Start with the engine.
    pub run: bool,
    pub backup: BackupConfig,
    pub extra: Extra,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BackupConfig {
    pub enabled: bool,
    pub hour: u8,
    pub minute: u8,
    pub keep: u32,
    /// `None` means `<home>\backups`.
    pub dir: Option<PathBuf>,
}

impl Default for BackupConfig {
    fn default() -> BackupConfig {
        BackupConfig { enabled: true, hour: 4, minute: 0, keep: 7, dir: None }
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct AccountConfig {
    pub id: String,
    pub gamertag: String,
    pub xuid: String,
    pub active_world: Option<String>,
    pub bot: BotSettings,
    pub extra: Extra,
}

impl Config {
    /// A missing file is an empty config. A broken one is an error, and stays as it is.
    pub fn load(home: &Path) -> Result<Config> {
        let path = home.join(FILE);
        let text = match std::fs::read_to_string(&path) {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Config::default()),
            Err(e) => return Err(Error::io("reading config.json", &e)),
        };
        let json = Json::parse(&text).map_err(|_| Error::Invalid(format!("{} is damaged. Fix it or restore it from a backup.", path.display())))?;
        let Json::Obj(fields) = json else { return Err(Error::Invalid(format!("{} is damaged.", path.display()))) };
        let mut config = Config::default();
        for (key, value) in fields {
            match key.as_str() {
                "worlds" => config.worlds = items(&value).iter().map(WorldConfig::from_json).collect(),
                "accounts" => config.accounts = items(&value).iter().map(AccountConfig::from_json).collect(),
                "autostart" => config.autostart = value.bool().unwrap_or(false),
                "several_worlds" => config.several_worlds = value.bool().unwrap_or(false),
                _ => config.extra.push((key, value)),
            }
        }
        Ok(config)
    }

    pub fn save(&self, home: &Path) -> Result<()> {
        let mut fields = vec![
            ("autostart".to_string(), Json::Bool(self.autostart)),
            ("several_worlds".to_string(), Json::Bool(self.several_worlds)),
            ("worlds".to_string(), Json::Arr(self.worlds.iter().map(WorldConfig::to_json).collect())),
            ("accounts".to_string(), Json::Arr(self.accounts.iter().map(AccountConfig::to_json).collect())),
        ];
        fields.extend(self.extra.iter().cloned());
        write_atomic(&home.join(FILE), Json::Obj(fields).to_string().as_bytes())
    }

    /// 8 hex characters that no world or account uses yet.
    pub fn new_id(&self) -> String {
        loop {
            let bytes = crate::win::crypto::random::<4>().unwrap_or_else(|_| (crate::codec::now_ms() as u32).to_le_bytes());
            let id = crate::codec::hex(&bytes);
            if self.worlds.iter().all(|w| w.id != id) && self.accounts.iter().all(|a| a.id != id) {
                return id;
            }
        }
    }

    /// The first pair of ports, from 19132/19133 up, that no world uses.
    pub fn free_ports(&self) -> (u16, u16) {
        let used = |port: u16| self.worlds.iter().any(|w| w.port == port || w.port_v6 == port);
        let mut port = FIRST_PORT;
        while used(port) || used(port + 1) {
            port += 2;
        }
        (port, port + 1)
    }
}

/// Writes next to the target, then replaces it, so a crash never leaves half a file.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> Result<()> {
    use std::io::Write;
    let mut temporary = path.as_os_str().to_owned();
    temporary.push(".tmp");
    let temporary = PathBuf::from(temporary);
    let write = || {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let mut file = std::fs::File::create(&temporary)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        std::fs::rename(&temporary, path)
    };
    write().map_err(|e| {
        let _ = std::fs::remove_file(&temporary);
        Error::io("saving a file", &e)
    })
}

fn items(json: &Json) -> &[Json] {
    if let Json::Arr(items) = json { items } else { &[] }
}

fn text(json: &Json, key: &str) -> String {
    json.get(key).and_then(Json::str).unwrap_or_default().to_string()
}

fn optional(json: &Json, key: &str) -> Option<String> {
    json.get(key).and_then(Json::str).map(String::from)
}

fn number<T: TryFrom<i64>>(json: &Json, key: &str) -> Option<T> {
    json.get(key).and_then(Json::i64).and_then(|v| T::try_from(v).ok())
}

fn flag(json: &Json, key: &str, default: bool) -> bool {
    json.get(key).and_then(Json::bool).unwrap_or(default)
}

fn option_json(value: &Option<String>) -> Json {
    value.as_ref().map_or(Json::Null, s)
}

/// The fields that this version does not know.
fn extra(json: &Json, known: &[&str]) -> Extra {
    match json {
        Json::Obj(fields) => fields.iter().filter(|(k, _)| !known.contains(&k.as_str())).cloned().collect(),
        _ => Vec::new(),
    }
}

fn with_extra(json: Json, extra: &Extra) -> Json {
    match json {
        Json::Obj(mut fields) => {
            fields.extend(extra.iter().cloned());
            Json::Obj(fields)
        }
        other => other,
    }
}

const WORLD_KEYS: [&str; 10] = ["id", "name", "version", "port", "port_v6", "account", "tunnel", "tunnel_ip", "run", "backup"];

impl WorldConfig {
    fn from_json(json: &Json) -> WorldConfig {
        let backup = json.get("backup").map_or_else(BackupConfig::default, BackupConfig::from_json);
        WorldConfig {
            id: text(json, "id"),
            name: text(json, "name"),
            version: text(json, "version"),
            port: number(json, "port").unwrap_or(FIRST_PORT),
            port_v6: number(json, "port_v6").unwrap_or(FIRST_PORT + 1),
            account: optional(json, "account"),
            tunnel: optional(json, "tunnel"),
            tunnel_ip: optional(json, "tunnel_ip"),
            run: flag(json, "run", false),
            backup,
            extra: extra(json, &WORLD_KEYS),
        }
    }

    fn to_json(&self) -> Json {
        let json = obj(vec![
            ("id", s(&self.id)),
            ("name", s(&self.name)),
            ("version", s(&self.version)),
            ("port", n(self.port)),
            ("port_v6", n(self.port_v6)),
            ("account", option_json(&self.account)),
            ("tunnel", option_json(&self.tunnel)),
            ("tunnel_ip", option_json(&self.tunnel_ip)),
            ("run", Json::Bool(self.run)),
            ("backup", self.backup.to_json()),
        ]);
        with_extra(json, &self.extra)
    }
}

impl BackupConfig {
    fn from_json(json: &Json) -> BackupConfig {
        let default = BackupConfig::default();
        BackupConfig {
            enabled: flag(json, "enabled", default.enabled),
            hour: number(json, "hour").filter(|h| *h < 24).unwrap_or(default.hour),
            minute: number(json, "minute").filter(|m| *m < 60).unwrap_or(default.minute),
            keep: number(json, "keep").filter(|k| *k > 0).unwrap_or(default.keep),
            dir: optional(json, "dir").map(PathBuf::from),
        }
    }

    fn to_json(&self) -> Json {
        obj(vec![
            ("enabled", Json::Bool(self.enabled)),
            ("hour", n(self.hour)),
            ("minute", n(self.minute)),
            ("keep", n(self.keep)),
            ("dir", self.dir.as_ref().map_or(Json::Null, |d| s(d.to_string_lossy()))),
        ])
    }
}

const ACCOUNT_KEYS: [&str; 5] = ["id", "gamertag", "xuid", "active_world", "bot"];

impl AccountConfig {
    fn from_json(json: &Json) -> AccountConfig {
        AccountConfig {
            id: text(json, "id"),
            gamertag: text(json, "gamertag"),
            xuid: text(json, "xuid"),
            active_world: optional(json, "active_world"),
            bot: json.get("bot").map_or_else(BotSettings::default, BotSettings::from_json),
            extra: extra(json, &ACCOUNT_KEYS),
        }
    }

    fn to_json(&self) -> Json {
        let json = obj(vec![
            ("id", s(&self.id)),
            ("gamertag", s(&self.gamertag)),
            ("xuid", s(&self.xuid)),
            ("active_world", option_json(&self.active_world)),
            ("bot", self.bot.to_json()),
        ]);
        with_extra(json, &self.extra)
    }
}

impl BotSettings {
    pub fn from_json(json: &Json) -> BotSettings {
        let default = BotSettings::default();
        BotSettings {
            host_name: optional(json, "host_name"),
            world_name: optional(json, "world_name"),
            update_seconds: number(json, "update_seconds").unwrap_or(default.update_seconds),
            accept_friends: flag(json, "accept_friends", default.accept_friends),
            allow_ipv6: flag(json, "allow_ipv6", default.allow_ipv6),
            hide_old_sessions: flag(json, "hide_old_sessions", default.hide_old_sessions),
        }
    }

    pub fn to_json(&self) -> Json {
        obj(vec![
            ("host_name", option_json(&self.host_name)),
            ("world_name", option_json(&self.world_name)),
            ("update_seconds", n(self.update_seconds)),
            ("accept_friends", Json::Bool(self.accept_friends)),
            ("allow_ipv6", Json::Bool(self.allow_ipv6)),
            ("hide_old_sessions", Json::Bool(self.hide_old_sessions)),
        ])
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::auth::fake::TempDir;

    fn world(id: &str, port: u16) -> WorldConfig {
        WorldConfig { id: id.into(), name: format!("World {id}"), version: "1.26.70.3".into(), port, port_v6: port + 1, ..WorldConfig::default() }
    }

    #[test]
    fn round_trip_keeps_unknown_keys() {
        let dir = TempDir::new();
        std::fs::create_dir_all(&dir.0).unwrap();
        let text = r#"{"future":1,"autostart":true,"worlds":[{"id":"a1","name":"سلام \"x\"","version":"1.26.70.3","port":19132,"port_v6":19133,"tunnel":"h.ply.gg:5","later":[2]}],
            "accounts":[{"id":"b2","gamertag":"Bot","xuid":"25","active_world":"a1","bot":{"host_name":"Host","update_seconds":90}}]}"#;
        std::fs::write(dir.0.join("config.json"), text).unwrap();
        let config = Config::load(&dir.0).unwrap();
        assert!(config.autostart);
        assert_eq!(config.worlds[0].name, "سلام \"x\"");
        assert_eq!(config.worlds[0].tunnel.as_deref(), Some("h.ply.gg:5"));
        assert_eq!(config.worlds[0].backup, BackupConfig::default());
        assert_eq!(config.accounts[0].bot.host_name.as_deref(), Some("Host"));
        assert_eq!(config.accounts[0].bot.update_seconds, 90);
        assert!(config.accounts[0].bot.accept_friends, "missing keys take their default");
        config.save(&dir.0).unwrap();
        let saved = crate::json::Json::parse(&std::fs::read_to_string(dir.0.join("config.json")).unwrap()).unwrap();
        assert_eq!(saved.get("future").and_then(|j| j.i64()), Some(1));
        assert_eq!(saved.path(&["worlds"]).and_then(|w| w.at(0)).and_then(|w| w.get("later")).map(ToString::to_string).as_deref(), Some("[2]"));
        assert_eq!(Config::load(&dir.0).unwrap(), config);
        assert!(!dir.0.join("config.json.tmp").exists());
    }

    #[test]
    fn old_config_has_several_worlds_off() {
        let dir = TempDir::new();
        std::fs::create_dir_all(&dir.0).unwrap();
        std::fs::write(dir.0.join("config.json"), r#"{"autostart":false,"worlds":[],"accounts":[]}"#).unwrap();
        let mut config = Config::load(&dir.0).unwrap();
        assert!(!config.several_worlds);
        config.several_worlds = true;
        config.save(&dir.0).unwrap();
        assert!(Config::load(&dir.0).unwrap().several_worlds);
    }

    #[test]
    fn missing_file_is_an_empty_config() {
        let dir = TempDir::new();
        let config = Config::load(&dir.0).unwrap();
        assert!(config.worlds.is_empty() && config.accounts.is_empty() && !config.autostart);
    }

    #[test]
    fn broken_file_is_an_error_and_is_not_overwritten() {
        let dir = TempDir::new();
        std::fs::create_dir_all(&dir.0).unwrap();
        std::fs::write(dir.0.join("config.json"), "{").unwrap();
        assert!(Config::load(&dir.0).is_err());
        assert_eq!(std::fs::read_to_string(dir.0.join("config.json")).unwrap(), "{");
    }

    #[test]
    fn free_ports_skip_used_ones() {
        let mut config = Config::default();
        assert_eq!(config.free_ports(), (19132, 19133));
        config.worlds = vec![world("a", 19132), world("b", 19136)];
        assert_eq!(config.free_ports(), (19134, 19135));
        config.worlds.push(world("c", 19134));
        assert_eq!(config.free_ports(), (19138, 19139));
    }

    #[test]
    fn ids_are_unique_hex() {
        let mut config = Config::default();
        for _ in 0..50 {
            let id = config.new_id();
            assert!(id.len() == 8 && id.chars().all(|c| c.is_ascii_hexdigit()), "{id}");
            assert!(config.worlds.iter().all(|w| w.id != id));
            config.worlds.push(world(&id, 1));
        }
    }
}
