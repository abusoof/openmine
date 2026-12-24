//! What a client may ask the engine, and what it answers.

use crate::bot::core::BotSettings;
use crate::json::{Json, n, obj, s};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WorldAction {
    Start,
    Stop,
    Restart,
    Backup,
    Command(String),
    SetRun(bool),
    SetTunnel(Option<String>),
    /// Gives a stopped world to an account, or to nobody (Local only).
    SetAccount(Option<String>),
    /// Stops every other world, then starts this one.
    StartAlone,
    /// Ends a server that runs outside the engine.
    End,
    /// Gives a stopped world a new name, `level-name` and level folder.
    Rename(String),
    /// Makes the picture file at this path the world's picture.
    SetPicture(String),
    /// Copies the world (through a backup) into a new, stopped world with this name.
    Clone(String),
    /// Backs a stopped world up, then removes it. Its backups stay.
    Delete,
    /// The world's backups (newest first), their folder, and its daily backup settings.
    Backups,
    /// Backs the world up as it is, then puts this backup (`2026-12-15_0400`) in its place.
    Restore(String),
    /// The daily backup: on or off, when, how many to keep, and where (`None`: the default).
    SetBackup { enabled: bool, hour: u8, minute: u8, keep: u32, dir: Option<String> },
    /// The world's packs, in order, with what is wrong with them.
    Packs,
    /// The world's mods, one card per install.
    Mods,
    /// Checks and adds a .mcpack, .mcaddon, .mcworld or .zip file.
    InstallMod(String),
    /// Adds a library pack, and the packs that come with it, through the same checks as a file.
    InstallLibrary { kind: String, uuid: String, version: String },
    /// Turns every pack of one card on or off.
    SetMod { card: String, on: bool },
    /// Takes one card's packs out of the world, after a backup.
    UndoMod(String),
    /// Test-loads one card on a hidden copy of the world and says what Minecraft reports.
    CheckMod(String),
    /// Everything people can set on one card, and what they find inside the game.
    ModSettings(String),
    /// Saves looks, `(pack uuid, look)`, and values, `(pack uuid, setting, value)`, of one card.
    SetModSettings { card: String, looks: Vec<(String, String)>, values: Vec<(String, String, Json)> },
    /// Stacks the world's cards in this order, top first, each within its section.
    SetPackOrder(Vec<String>),
    /// Puts a library pack (and the packs it needs) into the world and turns it on.
    AddPack { kind: String, uuid: String, version: String },
    SetPack { kind: String, uuid: String, on: bool },
    MovePack { kind: String, uuid: String, up: bool },
    RemovePack { kind: String, uuid: String },
    /// Turns on the Beta APIs experiment (the world must be stopped).
    BetaApis,
    /// Moves a stopped world to another installed version (never an older one); backs up first.
    SetVersion(String),
    /// Writes the world as a `.mcworld` file at this path, from a fresh backup.
    Export(String),
    /// The server's memory (MB) and processor use (% of the PC) of the last hour, one value per 10 s.
    Metrics,
    /// Every key of the world's `server.properties`, with its type, and the keys waiting for a
    /// restart.
    Settings,
    /// Changes these keys, all or none.
    SetSettings(Vec<(String, String)>),
    /// The game rules saved in `level.dat`, and the role new players get.
    GameRules,
    /// Changes one game rule: with `gamerule` while the world runs, in `level.dat` while it is stopped.
    SetGameRule { name: String, value: String },
    /// The role new players get (visitor, member or operator). Only while the world is stopped.
    SetDefaultRole(String),
    /// Everyone allowed, given a role, or seen; who tried to join; whether the allow list is on.
    Players,
    /// Writes one player's allow-list line and role (`None`: the world's default).
    SetPlayer { xuid: String, name: String, allowed: bool, ignores_limit: bool, role: Option<String> },
    /// Takes the player with this xuid out of every player file.
    RemovePlayer(String),
    /// Network limits, blocked words and script modules.
    Extras,
    /// New drain rate (packets per second) and bucket size of each limit group `Extras` lists.
    SetLimits(Vec<(String, u32)>),
    /// The whole blocked-word list.
    SetWords(Vec<String>),
    /// The whole list of allowed script modules.
    SetModules(Vec<String>),
    /// The newest messages of the world's chat, and whether the world tells them.
    Chat,
    /// Writes one line to everyone who plays.
    Say(String),
    /// Turns on Minecraft's Beta APIs experiment, which the chat needs.
    TurnOnChat,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Request {
    Status,
    /// The last lines of the log, or of one world's server; `follow` keeps sending new ones.
    Log { follow: bool, world: Option<String> },
    Import { source: String, name: Option<String>, tunnel: Option<String> },
    NewWorld { name: String, version: String },
    /// Makes a world of an installed version from a world folder (one with `level.dat`).
    ImportWorld { source: String, name: Option<String>, version: String },
    World { id: String, action: WorldAction },
    /// Starts a sign-in. The reply has the code to type and a `login` id for `AccountWait`.
    AccountAdd,
    /// Waits until that sign-in has finished.
    AccountWait { login: String },
    AccountList,
    AccountRemove { id: String },
    AccountUse { id: String, world: String },
    BotSettings { id: String, settings: BotSettings },
    Autostart(bool),
    /// On: any number of worlds may run at once.
    SeveralWorlds(bool),
    /// The Xbox player with this gamertag, asked with this account's sign-in (`None`: the first).
    FindPlayer { gamertag: String, account: Option<String> },
    /// The installed server versions, newest first.
    Versions,
    /// Whether GitHub has a newer release of the app.
    CheckUpdate,
    /// Downloads and checks the newer release into `downloads\update`.
    DownloadUpdate,
    /// Public IP or CGNAT, and whether the router speaks UPnP.
    NetworkCheck,
    /// Opens a world's port on the router through UPnP.
    OpenPorts { world: String },
    /// Fix join problems: what could stop a friend from joining this world.
    Diagnose { world: String },
    /// What new worlds start with.
    WorldSetup,
    SetWorldSetup(Vec<(String, String)>),
    /// Where backups go when a world has no folder of its own; `None` = the app's folder.
    BackupFolder(Option<String>),
    Modpacks,
    /// A modpack of the packs that are on in a world.
    ModpackFromWorld { name: String, world: String },
    ModpackDelete { name: String },
    ModpackApply { name: String, world: String },
    ModpackExport { name: String, path: String },
    ModpackImport { path: String },
    /// Every pack in the library, with the worlds that hold it.
    Library,
    /// Adds the packs in a `.mcpack`, `.mcaddon`, `.zip` or folder to the library.
    LibraryAdd { path: String },
    LibraryRemove { kind: String, uuid: String, version: String },
    /// Whether new worlds get this pack.
    LibraryDefault { kind: String, uuid: String, version: String, on: bool },
    /// The newest server version and every released one, from the internet.
    OnlineVersions,
    /// Downloads a server version from minecraft.net into `versions/`.
    InstallVersion { version: String },
    /// Saves the person's CurseForge API key (checked first), or removes it.
    StoreKey(Option<String>),
    /// One page of CurseForge results; `section` is mod, texture, shader or map.
    StoreSearch { section: String, query: String, page: u32, sort: String },
    /// Downloads a CurseForge project: a map becomes a world, packs go into the library.
    /// `world` gets a mod or texture pack; a map becomes a new world and needs none.
    StoreInstall { kind: String, id: String, world: String },
    Shutdown,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Reply {
    pub ok: bool,
    pub message: String,
    pub data: Json,
    pub warnings: Vec<String>,
}

impl Reply {
    pub fn done(message: impl Into<String>) -> Reply {
        Reply { ok: true, message: message.into(), data: Json::Null, warnings: Vec::new() }
    }

    pub fn failed(message: impl Into<String>) -> Reply {
        Reply { ok: false, message: message.into(), data: Json::Null, warnings: Vec::new() }
    }

    pub fn with(mut self, data: Json) -> Reply {
        self.data = data;
        self
    }

    pub fn warn(mut self, warnings: Vec<String>) -> Reply {
        self.warnings.extend(warnings);
        self
    }

    pub fn to_json(&self) -> Json {
        obj(vec![
            ("ok", Json::Bool(self.ok)),
            ("message", s(&self.message)),
            ("data", self.data.clone()),
            ("warnings", Json::Arr(self.warnings.iter().map(s).collect())),
        ])
    }
}

impl From<crate::error::Error> for Reply {
    fn from(error: crate::error::Error) -> Reply {
        Reply::failed(error.to_string())
    }
}
use crate::error::{Error, Result};

fn opt(value: &Option<String>) -> Json {
    value.as_ref().map_or(Json::Null, s)
}

impl Request {
    /// One line of JSON, such as `{"request":"world","id":"a1","action":"start"}`.
    pub fn to_line(&self) -> String {
        let named = |name: &str, mut fields: Vec<(&str, Json)>| {
            fields.insert(0, ("request", s(name)));
            obj(fields)
        };
        let json = match self {
            Request::Status => named("status", vec![]),
            Request::Log { follow, world } => named("log", vec![("follow", Json::Bool(*follow)), ("world", opt(world))]),
            Request::Import { source, name, tunnel } => named("import", vec![("source", s(source)), ("name", opt(name)), ("tunnel", opt(tunnel))]),
            Request::NewWorld { name, version } => named("new_world", vec![("name", s(name)), ("version", s(version))]),
            Request::ImportWorld { source, name, version } => named("import_world", vec![("source", s(source)), ("name", opt(name)), ("version", s(version))]),
            Request::World { id, action } => {
                let mut fields = vec![("id", s(id))];
                let (name, extra) = match action {
                    WorldAction::Start => ("start", None),
                    WorldAction::Stop => ("stop", None),
                    WorldAction::Restart => ("restart", None),
                    WorldAction::Backup => ("backup", None),
                    WorldAction::Command(text) => ("command", Some(("text", s(text)))),
                    WorldAction::SetRun(on) => ("set_run", Some(("on", Json::Bool(*on)))),
                    WorldAction::SetTunnel(tunnel) => ("set_tunnel", Some(("tunnel", opt(tunnel)))),
                    WorldAction::SetAccount(account) => ("set_account", Some(("account", opt(account)))),
                    WorldAction::StartAlone => ("start_alone", None),
                    WorldAction::End => ("end", None),
                    WorldAction::Rename(name) => ("rename", Some(("name", s(name)))),
                    WorldAction::SetPicture(path) => ("set_picture", Some(("path", s(path)))),
                    WorldAction::Clone(name) => ("clone", Some(("name", s(name)))),
                    WorldAction::Delete => ("delete", None),
                    WorldAction::Backups => ("backups", None),
                    WorldAction::Metrics => ("metrics", None),
                    WorldAction::Chat => ("chat", None),
                    WorldAction::Say(text) => ("say", Some(("text", s(text)))),
                    WorldAction::TurnOnChat => ("turn_on_chat", None),
                    WorldAction::Settings => ("settings", None),
                    WorldAction::GameRules => ("game_rules", None),
                    WorldAction::SetGameRule { name, value } => {
                        fields.push(("name", s(name)));
                        ("set_game_rule", Some(("value", s(value))))
                    }
                    WorldAction::SetDefaultRole(role) => ("set_default_role", Some(("role", s(role)))),
                    WorldAction::Players => ("players", None),
                    WorldAction::SetPlayer { xuid, name, allowed, ignores_limit, role } => {
                        fields.extend([("xuid", s(xuid)), ("name", s(name)), ("allowed", Json::Bool(*allowed)), ("ignores_limit", Json::Bool(*ignores_limit))]);
                        ("set_player", Some(("role", opt(role))))
                    }
                    WorldAction::RemovePlayer(xuid) => ("remove_player", Some(("xuid", s(xuid)))),
                    WorldAction::Extras => ("extras", None),
                    WorldAction::SetLimits(limits) => {
                        let limits = limits.iter().map(|(drain, bucket)| obj(vec![("drain", s(drain)), ("bucket", n(bucket))])).collect();
                        ("set_limits", Some(("limits", Json::Arr(limits))))
                    }
                    WorldAction::SetWords(words) => ("set_words", Some(("words", Json::Arr(words.iter().map(s).collect())))),
                    WorldAction::SetModules(modules) => ("set_modules", Some(("modules", Json::Arr(modules.iter().map(s).collect())))),
                    WorldAction::SetSettings(changes) => {
                        let changes = changes.iter().map(|(k, v)| obj(vec![("key", s(k)), ("value", s(v))])).collect();
                        ("set_settings", Some(("changes", Json::Arr(changes))))
                    }
                    WorldAction::Restore(backup) => ("restore", Some(("backup", s(backup)))),
                    WorldAction::SetVersion(version) => ("set_version", Some(("version", s(version)))),
                    WorldAction::Packs => ("packs", None),
                    WorldAction::Mods => ("mods", None),
                    WorldAction::InstallMod(path) => ("install_mod", Some(("path", s(path)))),
                    WorldAction::SetMod { card, on } => {
                        fields.push(("card", s(card)));
                        ("set_mod", Some(("on", Json::Bool(*on))))
                    }
                    WorldAction::UndoMod(card) => ("undo_mod", Some(("card", s(card)))),
                    WorldAction::CheckMod(card) => ("check_mod", Some(("card", s(card)))),
                    WorldAction::ModSettings(card) => ("mod_settings", Some(("card", s(card)))),
                    WorldAction::SetModSettings { card, looks, values } => {
                        let looks = looks.iter().map(|(pack, look)| obj(vec![("pack", s(pack)), ("look", s(look))])).collect();
                        let values = values.iter().map(|(pack, name, value)| obj(vec![("pack", s(pack)), ("name", s(name)), ("value", value.clone())])).collect();
                        fields.extend([("card", s(card)), ("looks", Json::Arr(looks))]);
                        ("set_mod_settings", Some(("values", Json::Arr(values))))
                    }
                    WorldAction::SetPackOrder(cards) => ("set_pack_order", Some(("cards", Json::Arr(cards.iter().map(s).collect())))),
                    WorldAction::InstallLibrary { kind, uuid, version } => {
                        fields.extend([("kind", s(kind)), ("uuid", s(uuid))]);
                        ("install_library", Some(("version", s(version))))
                    }
                    WorldAction::AddPack { kind, uuid, version } => {
                        fields.extend([("kind", s(kind)), ("uuid", s(uuid))]);
                        ("add_pack", Some(("version", s(version))))
                    }
                    WorldAction::SetPack { kind, uuid, on } => {
                        fields.extend([("kind", s(kind)), ("uuid", s(uuid))]);
                        ("set_pack", Some(("on", Json::Bool(*on))))
                    }
                    WorldAction::MovePack { kind, uuid, up } => {
                        fields.extend([("kind", s(kind)), ("uuid", s(uuid))]);
                        ("move_pack", Some(("up", Json::Bool(*up))))
                    }
                    WorldAction::RemovePack { kind, uuid } => {
                        fields.push(("kind", s(kind)));
                        ("remove_pack", Some(("uuid", s(uuid))))
                    }
                    WorldAction::BetaApis => ("beta_apis", None),
                    WorldAction::Export(path) => ("export", Some(("path", s(path)))),
                    WorldAction::SetBackup { enabled, hour, minute, keep, dir } => {
                        fields.extend([("enabled", Json::Bool(*enabled)), ("hour", n(hour)), ("minute", n(minute)), ("keep", n(keep)), ("dir", opt(dir))]);
                        ("set_backup", None)
                    }
                };
                fields.push(("action", s(name)));
                fields.extend(extra);
                named("world", fields)
            }
            Request::AccountAdd => named("account_add", vec![]),
            Request::AccountWait { login } => named("account_wait", vec![("login", s(login))]),
            Request::AccountList => named("account_list", vec![]),
            Request::AccountRemove { id } => named("account_remove", vec![("id", s(id))]),
            Request::AccountUse { id, world } => named("account_use", vec![("id", s(id)), ("world", s(world))]),
            Request::BotSettings { id, settings } => named("bot_settings", vec![("id", s(id)), ("settings", settings.to_json())]),
            Request::Autostart(on) => named("autostart", vec![("on", Json::Bool(*on))]),
            Request::SeveralWorlds(on) => named("several_worlds", vec![("on", Json::Bool(*on))]),
            Request::Versions => named("versions", vec![]),
            Request::OnlineVersions => named("online_versions", vec![]),
            Request::Library => named("library", vec![]),
            Request::WorldSetup => named("world_setup", vec![]),
            Request::NetworkCheck => named("network_check", vec![]),
            Request::CheckUpdate => named("check_update", vec![]),
            Request::DownloadUpdate => named("download_update", vec![]),
            Request::OpenPorts { world } => named("open_ports", vec![("world", s(world))]),
            Request::Diagnose { world } => named("diagnose", vec![("world", s(world))]),
            Request::SetWorldSetup(changes) => {
                let changes = changes.iter().map(|(k, v)| obj(vec![("key", s(k)), ("value", s(v))])).collect();
                named("set_world_setup", vec![("changes", Json::Arr(changes))])
            }
            Request::BackupFolder(dir) => named("backup_folder", vec![("dir", opt(dir))]),
            Request::Modpacks => named("modpacks", vec![]),
            Request::ModpackFromWorld { name, world } => named("modpack_from_world", vec![("name", s(name)), ("world", s(world))]),
            Request::ModpackDelete { name } => named("modpack_delete", vec![("name", s(name))]),
            Request::ModpackApply { name, world } => named("modpack_apply", vec![("name", s(name)), ("world", s(world))]),
            Request::ModpackExport { name, path } => named("modpack_export", vec![("name", s(name)), ("path", s(path))]),
            Request::ModpackImport { path } => named("modpack_import", vec![("path", s(path))]),
            Request::LibraryAdd { path } => named("library_add", vec![("path", s(path))]),
            Request::LibraryRemove { kind, uuid, version } => named("library_remove", vec![("kind", s(kind)), ("uuid", s(uuid)), ("version", s(version))]),
            Request::LibraryDefault { kind, uuid, version, on } => named("library_default", vec![("kind", s(kind)), ("uuid", s(uuid)), ("version", s(version)), ("on", Json::Bool(*on))]),
            Request::InstallVersion { version } => named("install_version", vec![("version", s(version))]),
            Request::FindPlayer { gamertag, account } => named("find_player", vec![("gamertag", s(gamertag)), ("account", opt(account))]),
            Request::StoreKey(key) => named("store_key", vec![("key", opt(key))]),
            Request::StoreSearch { section, query, page, sort } => named("store_search", vec![("section", s(section)), ("query", s(query)), ("page", n(page)), ("sort", s(sort))]),
            Request::StoreInstall { kind, id, world } => named("store_install", vec![("kind", s(kind)), ("id", s(id)), ("world", s(world))]),
            Request::Shutdown => named("shutdown", vec![]),
        };
        json.to_string()
    }

    pub fn parse(line: &str) -> Result<Request> {
        let json = Json::parse(line).map_err(|_| Error::Invalid("The request is not JSON.".into()))?;
        let text = |key: &str| json.get(key).and_then(Json::str).map(String::from);
        let need = |key: &str| text(key).ok_or_else(|| Error::Invalid(format!("The request needs \"{key}\".")));
        let flag = |key: &str| json.get(key).and_then(Json::bool).ok_or_else(|| Error::Invalid(format!("The request needs \"{key}\".")));
        let name = need("request")?;
        Ok(match name.as_str() {
            "status" => Request::Status,
            "log" => Request::Log { follow: flag("follow").unwrap_or(false), world: text("world") },
            "import" => Request::Import { source: need("source")?, name: text("name"), tunnel: text("tunnel") },
            "new_world" => Request::NewWorld { name: need("name")?, version: need("version")? },
            "import_world" => Request::ImportWorld { source: need("source")?, name: text("name"), version: need("version")? },
            "world" => {
                let action = match need("action")?.as_str() {
                    "start" => WorldAction::Start,
                    "stop" => WorldAction::Stop,
                    "restart" => WorldAction::Restart,
                    "backup" => WorldAction::Backup,
                    "command" => WorldAction::Command(need("text")?),
                    "set_run" => WorldAction::SetRun(flag("on")?),
                    "set_tunnel" => WorldAction::SetTunnel(text("tunnel")),
                    "set_account" => WorldAction::SetAccount(text("account")),
                    "start_alone" => WorldAction::StartAlone,
                    "end" => WorldAction::End,
                    "rename" => WorldAction::Rename(need("name")?),
                    "set_picture" => WorldAction::SetPicture(need("path")?),
                    "clone" => WorldAction::Clone(need("name")?),
                    "delete" => WorldAction::Delete,
                    "backups" => WorldAction::Backups,
                    "metrics" => WorldAction::Metrics,
                    "chat" => WorldAction::Chat,
                    "say" => WorldAction::Say(need("text")?),
                    "turn_on_chat" => WorldAction::TurnOnChat,
                    "settings" => WorldAction::Settings,
                    "game_rules" => WorldAction::GameRules,
                    "set_game_rule" => WorldAction::SetGameRule { name: need("name")?, value: need("value")? },
                    "set_default_role" => WorldAction::SetDefaultRole(need("role")?),
                    "players" => WorldAction::Players,
                    "set_player" => WorldAction::SetPlayer {
                        xuid: need("xuid")?,
                        name: need("name")?,
                        allowed: flag("allowed")?,
                        ignores_limit: flag("ignores_limit")?,
                        role: text("role"),
                    },
                    "remove_player" => WorldAction::RemovePlayer(need("xuid")?),
                    "extras" => WorldAction::Extras,
                    "set_limits" => {
                        let Some(Json::Arr(limits)) = json.get("limits") else {
                            return Err(Error::Invalid("The request needs \"limits\".".into()));
                        };
                        let pair = |l: &Json| Some((l.get("drain")?.str()?.to_string(), u32::try_from(l.get("bucket")?.i64()?).ok()?));
                        let limits = limits.iter().map(pair).collect::<Option<Vec<_>>>();
                        WorldAction::SetLimits(limits.ok_or_else(|| Error::Invalid("Each limit needs \"drain\" and \"bucket\".".into()))?)
                    }
                    "set_words" | "set_modules" => {
                        let key = if need("action")? == "set_words" { "words" } else { "modules" };
                        let Some(Json::Arr(items)) = json.get(key) else {
                            return Err(Error::Invalid(format!("The request needs \"{key}\".")));
                        };
                        let items = items.iter().map(|i| i.str().map(String::from)).collect::<Option<Vec<_>>>().ok_or_else(|| Error::Invalid(format!("\"{key}\" must be texts.")))?;
                        if key == "words" { WorldAction::SetWords(items) } else { WorldAction::SetModules(items) }
                    }
                    "set_settings" => {
                        let Some(Json::Arr(changes)) = json.get("changes") else {
                            return Err(Error::Invalid("The request needs \"changes\".".into()));
                        };
                        let pair = |c: &Json| Some((c.get("key")?.str()?.to_string(), c.get("value")?.str()?.to_string()));
                        let changes = changes.iter().map(pair).collect::<Option<Vec<_>>>();
                        WorldAction::SetSettings(changes.ok_or_else(|| Error::Invalid("Each change needs \"key\" and \"value\".".into()))?)
                    }
                    "restore" => WorldAction::Restore(need("backup")?),
                    "set_backup" => {
                        let number = |key: &str| json.get(key).and_then(Json::i64).ok_or_else(|| Error::Invalid(format!("The request needs \"{key}\".")));
                        let small = |key: &str| number(key).and_then(|v| u8::try_from(v).map_err(|_| Error::Invalid(format!("\"{key}\" is out of range."))));
                        WorldAction::SetBackup {
                            enabled: flag("enabled")?,
                            hour: small("hour")?,
                            minute: small("minute")?,
                            keep: number("keep").and_then(|v| u32::try_from(v).map_err(|_| Error::Invalid("\"keep\" is out of range.".into())))?,
                            dir: text("dir"),
                        }
                    }
                    "set_version" => WorldAction::SetVersion(need("version")?),
                    "packs" => WorldAction::Packs,
                    "mods" => WorldAction::Mods,
                    "install_mod" => WorldAction::InstallMod(need("path")?),
                    "set_mod" => WorldAction::SetMod { card: need("card")?, on: flag("on")? },
                    "undo_mod" => WorldAction::UndoMod(need("card")?),
                    "check_mod" => WorldAction::CheckMod(need("card")?),
                    "mod_settings" => WorldAction::ModSettings(need("card")?),
                    "set_mod_settings" => {
                        let list = |key: &str| match json.get(key) {
                            Some(Json::Arr(items)) => items.clone(),
                            _ => Vec::new(),
                        };
                        let word = |item: &Json, key: &str| item.get(key).and_then(Json::str).map(String::from);
                        let looks = list("looks").iter().map(|l| Some((word(l, "pack")?, word(l, "look")?))).collect::<Option<Vec<_>>>();
                        let values = list("values").iter().map(|v| Some((word(v, "pack")?, word(v, "name")?, v.get("value")?.clone()))).collect::<Option<Vec<_>>>();
                        let (Some(looks), Some(values)) = (looks, values) else {
                            return Err(Error::Invalid("A look or a value in the request is not complete.".into()));
                        };
                        WorldAction::SetModSettings { card: need("card")?, looks, values }
                    }
                    "set_pack_order" => match json.get("cards") {
                        Some(Json::Arr(cards)) => WorldAction::SetPackOrder(cards.iter().filter_map(Json::str).map(String::from).collect()),
                        _ => return Err(Error::Invalid("The request needs \"cards\".".into())),
                    },
                    "install_library" => WorldAction::InstallLibrary { kind: need("kind")?, uuid: need("uuid")?, version: need("version")? },
                    "add_pack" => WorldAction::AddPack { kind: need("kind")?, uuid: need("uuid")?, version: need("version")? },
                    "set_pack" => WorldAction::SetPack { kind: need("kind")?, uuid: need("uuid")?, on: flag("on")? },
                    "move_pack" => WorldAction::MovePack { kind: need("kind")?, uuid: need("uuid")?, up: flag("up")? },
                    "remove_pack" => WorldAction::RemovePack { kind: need("kind")?, uuid: need("uuid")? },
                    "beta_apis" => WorldAction::BetaApis,
                    "export" => WorldAction::Export(need("path")?),
                    other => return Err(Error::Invalid(format!("Unknown world action \"{other}\"."))),
                };
                Request::World { id: need("id")?, action }
            }
            "account_add" => Request::AccountAdd,
            "account_wait" => Request::AccountWait { login: need("login")? },
            "account_list" => Request::AccountList,
            "account_remove" => Request::AccountRemove { id: need("id")? },
            "account_use" => Request::AccountUse { id: need("id")?, world: need("world")? },
            "bot_settings" => {
                let settings = json.get("settings").ok_or_else(|| Error::Invalid("The request needs \"settings\".".into()))?;
                Request::BotSettings { id: need("id")?, settings: BotSettings::from_json(settings) }
            }
            "autostart" => Request::Autostart(flag("on")?),
            "several_worlds" => Request::SeveralWorlds(flag("on")?),
            "versions" => Request::Versions,
            "online_versions" => Request::OnlineVersions,
            "library" => Request::Library,
            "store_key" => Request::StoreKey(text("key")),
            "store_search" => Request::StoreSearch { section: text("section").unwrap_or_default(), query: text("query").unwrap_or_default(), page: json.get("page").map(|p| p.to_string()).and_then(|p| p.parse().ok()).unwrap_or(0), sort: text("sort").unwrap_or_default() },
            "store_install" => Request::StoreInstall { kind: need("kind")?, id: need("id")?, world: text("world").unwrap_or_default() },
            "world_setup" => Request::WorldSetup,
            "network_check" => Request::NetworkCheck,
            "check_update" => Request::CheckUpdate,
            "download_update" => Request::DownloadUpdate,
            "open_ports" => Request::OpenPorts { world: need("world")? },
            "diagnose" => Request::Diagnose { world: need("world")? },
            "set_world_setup" => {
                let changes = match json.get("changes") {
                    Some(Json::Arr(items)) => items.iter().filter_map(|c| Some((c.get("key")?.str()?.to_string(), c.get("value")?.str()?.to_string()))).collect(),
                    _ => return Err(Error::Invalid("The request needs \"changes\".".into())),
                };
                Request::SetWorldSetup(changes)
            }
            "backup_folder" => Request::BackupFolder(text("dir")),
            "modpacks" => Request::Modpacks,
            "modpack_from_world" => Request::ModpackFromWorld { name: need("name")?, world: need("world")? },
            "modpack_delete" => Request::ModpackDelete { name: need("name")? },
            "modpack_apply" => Request::ModpackApply { name: need("name")?, world: need("world")? },
            "modpack_export" => Request::ModpackExport { name: need("name")?, path: need("path")? },
            "modpack_import" => Request::ModpackImport { path: need("path")? },
            "library_add" => Request::LibraryAdd { path: need("path")? },
            "library_remove" => Request::LibraryRemove { kind: need("kind")?, uuid: need("uuid")?, version: need("version")? },
            "library_default" => Request::LibraryDefault { kind: need("kind")?, uuid: need("uuid")?, version: need("version")?, on: flag("on")? },
            "install_version" => Request::InstallVersion { version: need("version")? },
            "find_player" => Request::FindPlayer { gamertag: need("gamertag")?, account: text("account") },
            "shutdown" => Request::Shutdown,
            other => return Err(Error::Invalid(format!("Unknown request \"{other}\"."))),
        })
    }
}

impl Reply {
    pub fn parse(line: &str) -> Result<Reply> {
        let json = Json::parse(line).map_err(|_| Error::Protocol("the engine's answer is not JSON".into()))?;
        let warnings = match json.get("warnings") {
            Some(Json::Arr(items)) => items.iter().filter_map(Json::str).map(String::from).collect(),
            _ => Vec::new(),
        };
        Ok(Reply {
            ok: json.get("ok").and_then(Json::bool).ok_or_else(|| Error::Protocol("the engine's answer has no \"ok\"".into()))?,
            message: json.get("message").and_then(Json::str).unwrap_or_default().to_string(),
            data: json.get("data").cloned().unwrap_or(Json::Null),
            warnings,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_request_round_trips() {
        let settings = BotSettings { host_name: Some("Host \"A\"".into()), world_name: None, update_seconds: 90, accept_friends: false, allow_ipv6: true, hide_old_sessions: true };
        let all = vec![
            Request::Status,
            Request::Log { follow: true, world: None },
            Request::Log { follow: true, world: Some("a1".into()) },
            Request::Log { follow: false, world: None },
            Request::Import { source: r"C:\mine server\خادم".into(), name: Some("A".into()), tunnel: Some("h.ply.gg:5".into()) },
            Request::Import { source: "x".into(), name: None, tunnel: None },
            Request::NewWorld { name: "New".into(), version: "1.26.70.3".into() },
            Request::World { id: "a1".into(), action: WorldAction::Start },
            Request::World { id: "a1".into(), action: WorldAction::Stop },
            Request::World { id: "a1".into(), action: WorldAction::Restart },
            Request::World { id: "a1".into(), action: WorldAction::Backup },
            Request::World { id: "a1".into(), action: WorldAction::Command("allowlist reload".into()) },
            Request::World { id: "a1".into(), action: WorldAction::SetRun(true) },
            Request::World { id: "a1".into(), action: WorldAction::SetTunnel(None) },
            Request::World { id: "a1".into(), action: WorldAction::SetTunnel(Some("h.ply.gg:5".into())) },
            Request::World { id: "a1".into(), action: WorldAction::SetAccount(Some("c3".into())) },
            Request::World { id: "a1".into(), action: WorldAction::SetAccount(None) },
            Request::World { id: "a1".into(), action: WorldAction::StartAlone },
            Request::World { id: "a1".into(), action: WorldAction::End },
            Request::World { id: "a1".into(), action: WorldAction::Rename("عالم".into()) },
            Request::World { id: "a1".into(), action: WorldAction::SetPicture(r"C:\p\a.png".into()) },
            Request::Versions,
            Request::World { id: "a1".into(), action: WorldAction::Clone("Copy".into()) },
            Request::World { id: "a1".into(), action: WorldAction::Delete },
            Request::World { id: "a1".into(), action: WorldAction::Backups },
            Request::World { id: "a1".into(), action: WorldAction::Metrics },
            Request::World { id: "a1".into(), action: WorldAction::Settings },
            Request::World { id: "a1".into(), action: WorldAction::GameRules },
            Request::World { id: "a1".into(), action: WorldAction::Players },
            Request::World { id: "a1".into(), action: WorldAction::Extras },
            Request::World { id: "a1".into(), action: WorldAction::SetLimits(vec![("0.0013".into(), 1), ("10".into(), 50)]) },
            Request::World { id: "a1".into(), action: WorldAction::SetWords(vec!["a".into(), "عيب".into()]) },
            Request::World { id: "a1".into(), action: WorldAction::SetWords(Vec::new()) },
            Request::World { id: "a1".into(), action: WorldAction::SetModules(vec!["@minecraft/server".into()]) },
            Request::FindPlayer { gamertag: "Steve Miner".into(), account: None },
            Request::FindPlayer { gamertag: "x".into(), account: Some("c3".into()) },
            Request::World { id: "a1".into(), action: WorldAction::SetPlayer { xuid: "25".into(), name: "Steve Miner".into(), allowed: true, ignores_limit: false, role: Some("operator".into()) } },
            Request::World { id: "a1".into(), action: WorldAction::SetPlayer { xuid: "25".into(), name: "A".into(), allowed: false, ignores_limit: true, role: None } },
            Request::World { id: "a1".into(), action: WorldAction::RemovePlayer("25".into()) },
            Request::World { id: "a1".into(), action: WorldAction::SetGameRule { name: "keepinventory".into(), value: "true".into() } },
            Request::World { id: "a1".into(), action: WorldAction::SetDefaultRole("member".into()) },
            Request::World { id: "a1".into(), action: WorldAction::SetSettings(vec![("view-distance".into(), "12".into()), ("server-name".into(), "عالم".into())]) },
            Request::World { id: "a1".into(), action: WorldAction::SetSettings(Vec::new()) },
            Request::World { id: "a1".into(), action: WorldAction::Restore("2026-12-15_0400".into()) },
            Request::World { id: "a1".into(), action: WorldAction::SetBackup { enabled: true, hour: 4, minute: 30, keep: 7, dir: Some(r"D:\B".into()) } },
            Request::World { id: "a1".into(), action: WorldAction::SetBackup { enabled: false, hour: 0, minute: 0, keep: 1, dir: None } },
            Request::ImportWorld { source: r"C:\w".into(), name: None, version: "1.26.70.3".into() },
            Request::ImportWorld { source: r"C:\w".into(), name: Some("N".into()), version: "1.26.70.3".into() },
            Request::SeveralWorlds(true),
            Request::SeveralWorlds(false),
            Request::AccountAdd,
            Request::AccountWait { login: "l1".into() },
            Request::AccountList,
            Request::AccountRemove { id: "c3".into() },
            Request::AccountUse { id: "c3".into(), world: "a1".into() },
            Request::BotSettings { id: "c3".into(), settings },
            Request::Autostart(true),
            Request::Autostart(false),
            Request::Shutdown,
        ];
        for request in all {
            let line = request.to_line();
            assert!(!line.contains('\n'), "{line}");
            assert_eq!(Request::parse(&line).unwrap(), request, "{line}");
        }
    }

    #[test]
    fn bad_requests_are_errors() {
        for bad in ["", "[]", "{}", r#"{"request":"fly"}"#, r#"{"request":"world","id":"a1"}"#, r#"{"request":"world","id":"a1","action":"jump"}"#, r#"{"request":"import"}"#] {
            assert!(Request::parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn replies_round_trip() {
        let reply = Reply::done("Hi").with(obj(vec![("id", s("a1"))])).warn(vec!["careful".into()]);
        assert_eq!(Reply::parse(&reply.to_json().to_string()).unwrap(), reply);
        assert!(Reply::parse("nope").is_err());
    }
}
