//! Controls the One Click 24 engine from a console.

use oc24::bot::core::BotSettings;
use oc24::engine::helper::{AdminJob, run_admin_args, run_elevated};
use oc24::engine::{Reply, Request, WorldAction};
use oc24::server::layout::world_dir;
use oc24::error::Error;
use oc24::json::Json;
use oc24::server::tunnel::parse_tunnel;
use oc24::win::pipe::{PipeClient, connect, pipe_name};
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::{Duration, Instant};

const USAGE: &str = "Usage:
  oc24cli status
  oc24cli log [<world id>] [-f]                 -f keeps showing new lines
  oc24cli engine start
  oc24cli import <folder> [--name N] [--tunnel host:port]
  oc24cli world new <name> --version <v>
  oc24cli world <id> start [--alone]            --alone stops the world that runs now
  oc24cli world <id> stop|restart|backup|run on|run off|tunnel <host:port|none>
  oc24cli world <id> cmd <text>                for example: allowlist reload
  oc24cli world <id> chat [on]                  the newest messages; on turns on Beta APIs, which the chat needs
  oc24cli world <id> say <text>                 writes to everyone who plays
  oc24cli world <id> end                       end its server left running by an earlier engine
  oc24cli world <id> account <account|none>     move a stopped world to an account
  oc24cli world <id> firewall                  let friends outside reach it (asks Windows)
  oc24cli world <id> rename <name>             a stopped world only
  oc24cli world <id> picture <file>
  oc24cli world <id> clone <name>|delete        delete backs the world up first
  oc24cli world <id> backups|restore <backup>    restore backs the world up first
  oc24cli world <id> metrics                    memory and processor use of the last hour
  oc24cli world <id> settings                   every server.properties key
  oc24cli world <id> set <key> <value>          changes one setting
  oc24cli world <id> rules                      the game rules and the role of new players
  oc24cli world <id> players                    who may join, roles, who was seen or turned away
  oc24cli world <id> allow <xuid> <name> [role] allows a player (role: operator, member, visitor)
  oc24cli world <id> remove-player <xuid>       takes a player out of every list
  oc24cli world <id> extras                     network limits, blocked words, script modules
  oc24cli world <id> words add|remove <word>    changes the blocked words
  oc24cli world <id> module on|off <name>       allows a script module or not
  oc24cli world <id> rule <name> <value>        changes one game rule
  oc24cli world <id> role-default <role>        visitor, member or operator (world stopped)
  oc24cli world <id> daily on|off <HH:MM> <keep> [<folder>|default]
  oc24cli world import <world folder> [--name N] --version <v>
  oc24cli versions                              the installed server versions
  oc24cli find-player <gamertag> [--account ID] the Xbox player's xuid and spelling
  oc24cli account add|list|remove <id>|use <id> <world>
  oc24cli bot <account> [--host-name X|auto] [--world-name Y|auto] [--update-seconds N]
                        [--friends on|off] [--ipv6 on|off] [--hide-old on|off]
  oc24cli autostart on|off
  oc24cli several-worlds on|off                 let more than one world run at once
  oc24cli shutdown";

const FAILED: u8 = 1;
const WRONG_USAGE: u8 = 2;
const NO_ENGINE: u8 = 3;

/// Changes to a bot's settings; `None` keeps the current value.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct BotChange {
    host_name: Option<Option<String>>,
    world_name: Option<Option<String>>,
    update_seconds: Option<u64>,
    friends: Option<bool>,
    ipv6: Option<bool>,
    hide_old: Option<bool>,
}

impl BotChange {
    fn apply(&self, settings: &mut BotSettings) {
        if let Some(name) = &self.host_name {
            settings.host_name.clone_from(name);
        }
        if let Some(name) = &self.world_name {
            settings.world_name.clone_from(name);
        }
        if let Some(seconds) = self.update_seconds {
            settings.update_seconds = seconds;
        }
        if let Some(on) = self.friends {
            settings.accept_friends = on;
        }
        if let Some(on) = self.ipv6 {
            settings.allow_ipv6 = on;
        }
        if let Some(on) = self.hide_old {
            settings.hide_old_sessions = on;
        }
    }
}

#[derive(Debug, PartialEq)]
enum Command {
    Send(Request),
    EngineStart,
    /// Runs the elevated helper from this console, so the Windows prompt shows in front.
    Firewall { id: String },
    Autostart(bool),
    /// Reads the account's settings, changes the named ones and sends them back.
    Bot { id: String, change: BotChange },
    /// Reads the world's blocked words or allowed modules, adds or takes out one, sends them back.
    List { id: String, words: bool, add: bool, item: String },
}

fn on_off(word: Option<&String>) -> Result<bool, String> {
    match word.map(String::as_str) {
        Some("on") => Ok(true),
        Some("off") => Ok(false),
        _ => Err(format!("Write on or off.\n{USAGE}")),
    }
}

fn tunnel(word: Option<&String>) -> Result<String, String> {
    let text = word.ok_or("--tunnel needs host:port after it.")?;
    parse_tunnel(text).map_err(|_| format!("\"{text}\" is not a tunnel address: write host:port with a port from 1 to 65535, like name.tun.ply.gg:40123."))?;
    Ok(text.clone())
}

/// `on 04:00 7 D:\Backups`: the daily backup settings of a world.
fn daily(words: &[String]) -> Result<WorldAction, String> {
    let wrong = || format!("Write: daily on|off <HH:MM> <keep> [<folder>|default]\n{USAGE}");
    let (switch, time, keep, dir) = match words {
        [switch, time, keep] => (switch, time, keep, None),
        [switch, time, keep, dir] => (switch, time, keep, (dir != "default").then(|| dir.clone())),
        _ => return Err(wrong()),
    };
    let (hour, minute) = time.split_once(':').ok_or_else(wrong)?;
    Ok(WorldAction::SetBackup {
        enabled: on_off(Some(switch))?,
        hour: hour.parse().map_err(|_| wrong())?,
        minute: minute.parse().map_err(|_| wrong())?,
        keep: keep.parse().map_err(|_| wrong())?,
        dir,
    })
}

fn no_more(rest: &[String]) -> Result<(), String> {
    match rest.first() {
        Some(extra) => Err(format!("Unexpected word: {extra}\n{USAGE}")),
        None => Ok(()),
    }
}

fn parse_args(args: &[String]) -> Result<Command, String> {
    let Some((command, rest)) = args.split_first() else { return Err(USAGE.into()) };
    let send = |request| Ok(Command::Send(request));
    match command.as_str() {
        "status" => no_more(rest).and_then(|()| send(Request::Status)),
        "log" => {
            let follow = rest.iter().any(|w| w == "-f");
            let words: Vec<&String> = rest.iter().filter(|w| *w != "-f").collect();
            match words.as_slice() {
                [] => send(Request::Log { follow, world: None }),
                [id] if !id.starts_with('-') => send(Request::Log { follow, world: Some((*id).clone()) }),
                _ => Err(format!("log takes a world id and -f.\n{USAGE}")),
            }
        }
        "engine" => match rest {
            [start] if start == "start" => Ok(Command::EngineStart),
            _ => Err(format!("Write: oc24cli engine start\n{USAGE}")),
        },
        "import" => {
            let (source, options) = rest.split_first().ok_or(format!("Write the server folder to import.\n{USAGE}"))?;
            let (mut name, mut tunnel_address) = (None, None);
            let mut options = options.iter();
            while let Some(option) = options.next() {
                match option.as_str() {
                    "--name" => name = Some(options.next().ok_or("--name needs a name after it.")?.clone()),
                    "--tunnel" => tunnel_address = Some(tunnel(options.next())?),
                    other => return Err(format!("Unknown option: {other}\n{USAGE}")),
                }
            }
            // The engine runs in another folder: a relative path means this console's folder.
            let source = std::path::absolute(source).map_or_else(|_| source.clone(), |p| p.to_string_lossy().into_owned());
            send(Request::Import { source, name, tunnel: tunnel_address })
        }
        "world" => match rest {
            [new, name, flag, version] if new == "new" && flag == "--version" => send(Request::NewWorld { name: name.clone(), version: version.clone() }),
            [new, ..] if new == "new" => Err(format!("Write: oc24cli world new <name> --version <v>\n{USAGE}")),
            [import, source, flag, version] if import == "import" && flag == "--version" => send(Request::ImportWorld { source: source.clone(), name: None, version: version.clone() }),
            [import, source, nflag, name, flag, version] if import == "import" && nflag == "--name" && flag == "--version" => {
                send(Request::ImportWorld { source: source.clone(), name: Some(name.clone()), version: version.clone() })
            }
            [import, ..] if import == "import" => Err(format!("Write: oc24cli world import <world folder> [--name N] --version <v>\n{USAGE}")),
            [id, firewall] if firewall == "firewall" => Ok(Command::Firewall { id: id.clone() }),
            [id, words, change, item @ ..] if words == "words" && (change == "add" || change == "remove") && !item.is_empty() => {
                Ok(Command::List { id: id.clone(), words: true, add: change == "add", item: item.join(" ") })
            }
            [id, words, ..] if words == "words" => Err(format!("Write: oc24cli world <id> words add|remove <word>\n{USAGE}")),
            [id, module, on, name] if module == "module" && (on == "on" || on == "off") => Ok(Command::List { id: id.clone(), words: false, add: on == "on", item: name.clone() }),
            [id, module, ..] if module == "module" => Err(format!("Write: oc24cli world <id> module on|off <name>\n{USAGE}")),
            [id, action, words @ ..] => {
                let simple = |action| no_more(words).map(|()| action);
                let action = match action.as_str() {
                    "start" if words.first().is_some_and(|w| w == "--alone") => no_more(&words[1..]).map(|()| WorldAction::StartAlone)?,
                    "start" => simple(WorldAction::Start)?,
                    "stop" => simple(WorldAction::Stop)?,
                    "restart" => simple(WorldAction::Restart)?,
                    "backup" => simple(WorldAction::Backup)?,
                    "end" => simple(WorldAction::End)?,
                    "run" => WorldAction::SetRun(on_off(words.first())?),
                    "tunnel" => match words.first().map(String::as_str) {
                        Some("none") => WorldAction::SetTunnel(None),
                        Some(_) => WorldAction::SetTunnel(Some(tunnel(words.first())?)),
                        None => return Err(format!("Write the tunnel address, or none.\n{USAGE}")),
                    },
                    "account" => match words {
                        [none] if none == "none" => WorldAction::SetAccount(None),
                        [account] => WorldAction::SetAccount(Some(account.clone())),
                        _ => return Err(format!("Write the account id, or none.\n{USAGE}")),
                    },
                    "cmd" if words.is_empty() => return Err(format!("Write the command to send, for example: allowlist reload\n{USAGE}")),
                    "cmd" => WorldAction::Command(words.join(" ")),
                    "chat" if words.first().is_some_and(|w| w == "on") => no_more(&words[1..]).map(|()| WorldAction::TurnOnChat)?,
                    "chat" => simple(WorldAction::Chat)?,
                    "say" => WorldAction::Say(words.join(" ")),
                    "rename" if words.is_empty() => return Err(format!("Write the new name.\n{USAGE}")),
                    "rename" => WorldAction::Rename(words.join(" ")),
                    "delete" => simple(WorldAction::Delete)?,
                    "backups" => simple(WorldAction::Backups)?,
                    "metrics" => simple(WorldAction::Metrics)?,
                    "settings" => simple(WorldAction::Settings)?,
                    "rules" => simple(WorldAction::GameRules)?,
                    "players" => simple(WorldAction::Players)?,
                    "extras" => simple(WorldAction::Extras)?,
                    "allow" => match words {
                        [xuid, name @ ..] if !name.is_empty() => {
                            let role = ["operator", "member", "visitor"].contains(&name[name.len() - 1].to_ascii_lowercase().as_str()) && name.len() > 1;
                            let (name, role) = if role { (&name[..name.len() - 1], Some(name[name.len() - 1].clone())) } else { (name, None) };
                            WorldAction::SetPlayer { xuid: xuid.clone(), name: name.join(" "), allowed: true, ignores_limit: false, role }
                        }
                        _ => return Err(format!("Write the player's xuid and gamertag, like: allow 2533274800000001 Steve Miner operator\n{USAGE}")),
                    },
                    "remove-player" => match words {
                        [xuid] => WorldAction::RemovePlayer(xuid.clone()),
                        _ => return Err(format!("Write the player's xuid.\n{USAGE}")),
                    },
                    "rule" => match words {
                        [name, value] => WorldAction::SetGameRule { name: name.clone(), value: value.clone() },
                        _ => return Err(format!("Write the rule and its value, like: rule keepinventory true\n{USAGE}")),
                    },
                    "role-default" => match words {
                        [role] => WorldAction::SetDefaultRole(role.clone()),
                        _ => return Err(format!("Write visitor, member or operator.\n{USAGE}")),
                    },
                    "set" => match words {
                        [key, value @ ..] if !value.is_empty() => WorldAction::SetSettings(vec![(key.clone(), value.join(" "))]),
                        _ => return Err(format!("Write the setting and its value, like: set view-distance 12\n{USAGE}")),
                    },
                    "restore" => match words {
                        [backup] => WorldAction::Restore(backup.clone()),
                        _ => return Err(format!("Write the backup's name, like 2026-12-15_0400.\n{USAGE}")),
                    },
                    "daily" => daily(words)?,
                    "clone" if words.is_empty() => return Err(format!("Write the copy's name.\n{USAGE}")),
                    "clone" => WorldAction::Clone(words.join(" ")),
                    "picture" => match words {
                        [path] => WorldAction::SetPicture(path.clone()),
                        _ => return Err(format!("Write the picture file, in quotes if it has spaces.\n{USAGE}")),
                    },
                    other => return Err(format!("Unknown world action: {other}\n{USAGE}")),
                };
                send(Request::World { id: id.clone(), action })
            }
            _ => Err(format!("Write the world id and an action.\n{USAGE}")),
        },
        "versions" => no_more(rest).and_then(|()| send(Request::Versions)),
        "find-player" => match rest {
            [] => Err(format!("Write the gamertag.\n{USAGE}")),
            [words @ .., flag, account] if flag == "--account" && !words.is_empty() => send(Request::FindPlayer { gamertag: words.join(" "), account: Some(account.clone()) }),
            words => send(Request::FindPlayer { gamertag: words.join(" "), account: None }),
        },
        "account" => match rest {
            [add] if add == "add" => send(Request::AccountAdd),
            [list] if list == "list" => send(Request::AccountList),
            [remove, id] if remove == "remove" => send(Request::AccountRemove { id: id.clone() }),
            [using, id, world] if using == "use" => send(Request::AccountUse { id: id.clone(), world: world.clone() }),
            [using, ..] if using == "use" => Err(format!("Write: oc24cli account use <account> <world>\n{USAGE}")),
            [other, ..] => Err(format!("Unknown account action: {other}\n{USAGE}")),
            [] => Err(USAGE.into()),
        },
        "bot" => {
            let (id, options) = rest.split_first().ok_or(format!("Write the account id.\n{USAGE}"))?;
            let mut change = BotChange::default();
            let name = |word: Option<&String>| word.map(|w| (w != "auto").then(|| w.clone())).ok_or("A name option needs a name after it, or auto.");
            let mut options = options.iter();
            while let Some(option) = options.next() {
                match option.as_str() {
                    "--host-name" => change.host_name = Some(name(options.next())?),
                    "--world-name" => change.world_name = Some(name(options.next())?),
                    "--update-seconds" => {
                        let seconds = options.next().and_then(|s| s.parse::<u64>().ok()).filter(|s| *s >= 20);
                        change.update_seconds = Some(seconds.ok_or("--update-seconds needs a number of seconds, 20 or more.")?);
                    }
                    "--friends" => change.friends = Some(on_off(options.next())?),
                    "--ipv6" => change.ipv6 = Some(on_off(options.next())?),
                    "--hide-old" => change.hide_old = Some(on_off(options.next())?),
                    other => return Err(format!("Unknown option: {other}\n{USAGE}")),
                }
            }
            if change == BotChange::default() {
                return Err(format!("Name at least one option to change.\n{USAGE}"));
            }
            Ok(Command::Bot { id: id.clone(), change })
        }
        "several-worlds" => match rest {
            [word] => send(Request::SeveralWorlds(on_off(Some(word))?)),
            _ => Err(format!("Write on or off.\n{USAGE}")),
        },
        "autostart" => match rest {
            [word] => Ok(Command::Autostart(on_off(Some(word))?)),
            _ => Err(format!("Write on or off.\n{USAGE}")),
        },
        "shutdown" => no_more(rest).and_then(|()| send(Request::Shutdown)),
        other => Err(format!("Unknown command: {other}\n{USAGE}")),
    }
}

enum Problem {
    NoEngine,
    Failed(String),
}

impl From<Error> for Problem {
    fn from(e: Error) -> Problem {
        Problem::Failed(e.to_string())
    }
}

fn open() -> Result<PipeClient, Problem> {
    match connect(&pipe_name()?) {
        Ok(client) => Ok(client),
        Err(Error::Os { code: 2, .. }) => Err(Problem::NoEngine),
        Err(e) => Err(e.into()),
    }
}

fn ask(client: &mut PipeClient, request: &Request) -> Result<Reply, Problem> {
    client.send_line(&request.to_line())?;
    let line = client.read_line()?.ok_or_else(|| Problem::Failed("The engine closed the connection.".into()))?;
    Ok(Reply::parse(&line)?)
}

fn text<'a>(json: &'a Json, key: &str) -> &'a str {
    json.get(key).and_then(Json::str).unwrap_or("-")
}

fn items(json: &Json, key: &str) -> Vec<Json> {
    match json.get(key) {
        Some(Json::Arr(items)) => items.clone(),
        _ => Vec::new(),
    }
}

fn print_accounts(accounts: &[Json]) {
    if accounts.is_empty() {
        println!("No accounts. Add one with: oc24cli account add");
    }
    for a in accounts {
        let login = if a.get("needs_login").and_then(Json::bool) == Some(true) { "  needs sign-in" } else { "" };
        println!("{:<4} {:<20} bot {:<8} world {}{login}", text(a, "id"), text(a, "gamertag"), text(a, "bot"), text(a, "active_world"));
    }
}

/// Prints what a reply carries beyond its message: status tables, account lists, log lines.
fn print_reply(request: &Request, reply: &Reply) {
    match request {
        Request::Status => {
            let worlds = items(&reply.data, "worlds");
            if worlds.is_empty() {
                println!("No worlds. Import one with: oc24cli import <folder>");
            }
            for w in &worlds {
                let players: Vec<String> = items(w, "players").iter().filter_map(Json::str).map(String::from).collect();
                let port = w.get("port").and_then(Json::i64).unwrap_or(0);
                let speed = if let Some(Json::Num(tps)) = w.get("tps") { format!("   {tps} tps") } else { String::new() };
                println!("{:<4} {:<24} {:<9} port {port:<6} {} players{speed}", text(w, "id"), text(w, "name"), text(w, "state"), players.len());
                if !players.is_empty() {
                    println!("     playing: {}", players.join(", "));
                }
                if let Some(problem) = w.get("problem").and_then(Json::str) {
                    println!("     problem: {problem}");
                }
            }
            println!();
            print_accounts(&items(&reply.data, "accounts"));
        }
        Request::AccountList => print_accounts(match &reply.data {
            Json::Arr(items) => items,
            _ => &[],
        }),
        Request::World { action: WorldAction::Backups, .. } => {
            println!("Backups in {}:", text(&reply.data, "dir"));
            for backup in items(&reply.data, "backups") {
                let bytes = backup.get("bytes").and_then(Json::i64).unwrap_or(0);
                println!("  {}  {} MB", backup.get("name").and_then(Json::str).unwrap_or_default(), bytes / 1_000_000);
            }
        }
        Request::World { action: WorldAction::Settings, .. } => {
            for setting in items(&reply.data, "settings") {
                println!("{}={}", text(&setting, "key"), text(&setting, "value"));
            }
            let pending: Vec<String> = items(&reply.data, "pending").iter().filter_map(Json::str).map(String::from).collect();
            if !pending.is_empty() {
                println!("Waiting for a restart: {}", pending.join(", "));
            }
        }
        Request::World { action: WorldAction::Chat, .. } => {
            for message in items(&reply.data, "messages") {
                let who = if message.get("said").and_then(Json::bool) == Some(true) { format!("<{}> ", text(&message, "name")) } else { String::new() };
                println!("{}  {who}{}", text(&message, "at"), text(&message, "text"));
            }
            println!("Chat: {}", text(&reply.data, "state"));
        }
        Request::FindPlayer { .. } => println!("{} ({})", text(&reply.data, "name"), text(&reply.data, "xuid")),
        Request::World { action: WorldAction::Extras, .. } => {
            match reply.data.get("limits") {
                Some(Json::Arr(limits)) => {
                    for limit in limits {
                        println!("{}: {} packets a second, bucket {}", text(limit, "name"), text(limit, "drain"), limit.get("bucket").and_then(Json::i64).unwrap_or(0));
                    }
                }
                _ => println!("No packetlimitconfig.json."),
            }
            let words = items(&reply.data, "words");
            println!("Blocked words: {}", words.len());
            for module in items(&reply.data, "modules") {
                let on = if module.get("on") == Some(&Json::Bool(true)) { "on" } else { "off" };
                println!("Module {}: {on}", text(&module, "name"));
            }
        }
        Request::World { action: WorldAction::Players, .. } => {
            println!("Allow list: {}", if reply.data.get("allow_list") == Some(&Json::Bool(true)) { "on" } else { "off" });
            for player in items(&reply.data, "players") {
                let flag = |key: &str| player.get(key) == Some(&Json::Bool(true));
                let role = player.get("role").and_then(Json::str).unwrap_or("default role");
                let seen = player.get("seen").and_then(Json::str).map_or(String::new(), |s| format!(", seen {s}"));
                let online = if flag("online") { ", online" } else { "" };
                let allowed = if flag("allowed") { "allowed" } else { "not allowed" };
                println!("  {} ({}): {allowed}, {role}{seen}{online}", text(&player, "name"), text(&player, "xuid"));
            }
            for tried in items(&reply.data, "tried") {
                println!("  Tried to join: {} ({}) at {}", text(&tried, "name"), text(&tried, "xuid"), text(&tried, "at"));
            }
        }
        Request::World { action: WorldAction::GameRules, .. } => {
            for rule in items(&reply.data, "rules") {
                let value = match rule.get("value") {
                    Some(Json::Bool(on)) => on.to_string(),
                    Some(Json::Num(number)) => number.clone(),
                    _ => String::new(),
                };
                println!("{} = {value}", text(&rule, "name"));
            }
            println!("New players are: {}", reply.data.get("default_role").and_then(Json::str).unwrap_or("not set"));
        }
        Request::World { action: WorldAction::Metrics, .. } => {
            let last = |key: &str| items(&reply.data, key).last().and_then(|v| if let Json::Num(t) = v { Some(t.clone()) } else { None }).unwrap_or_else(|| "-".into());
            println!("Memory now: {} MB. Processor now: {} %.", last("memory_mb"), last("cpu"));
        }
        Request::Versions => {
            for version in items(&reply.data, "versions") {
                println!("{}", version.str().unwrap_or_default());
            }
        }
        Request::Log { .. } => {
            for line in items(&reply.data, "lines") {
                println!("{}", line.str().unwrap_or_default());
            }
        }
        _ => println!("{}", reply.message),
    }
    for warning in &reply.warnings {
        println!("Warning: {warning}");
    }
}

fn oc24_exe() -> Result<PathBuf, Problem> {
    let me = std::env::current_exe().map_err(|e| Error::io("finding oc24cli.exe", &e))?;
    Ok(me.with_file_name("oc24.exe"))
}

/// The install folder, as the engine uses it.
fn engine_home(client: &mut PipeClient) -> Result<PathBuf, Problem> {
    let status = ask(client, &Request::Status)?;
    status.data.get("home").and_then(Json::str).map(PathBuf::from).ok_or_else(|| Problem::Failed("The engine did not say where it is installed.".into()))
}

fn firewall_result(id: &str, result: Result<(), Error>) {
    match result {
        Ok(()) => println!("The firewall now lets friends reach this world."),
        Err(e) => println!("Warning: the firewall rule was not added ({e}). Players on your network can join; friends outside cannot until you run: oc24cli world {id} firewall"),
    }
}

/// After a world is made: Windows asks to let its server through the firewall.
fn ask_firewall(reply: &Reply) -> Result<(), Problem> {
    let Some(Json::Arr(words)) = reply.data.get("admin") else { return Ok(()) };
    let args: Vec<String> = words.iter().filter_map(Json::str).map(String::from).collect();
    println!("Windows will now ask to let this world's server through the firewall.");
    firewall_result(text(&reply.data, "id"), run_admin_args(&oc24_exe()?, &args));
    Ok(())
}

fn firewall(id: &str) -> Result<(), Problem> {
    let mut client = open()?;
    let home = engine_home(&mut client)?;
    let exe = world_dir(&home, id).join("bedrock_server.exe");
    if !exe.is_file() {
        return Err(Problem::Failed(format!("There is no world {id}. See the ids with: oc24cli status")));
    }
    firewall_result(id, run_elevated(&oc24_exe()?, &AdminJob::FirewallAllow { exe, name: id.to_string() }, &home));
    Ok(())
}

fn autostart(on: bool) -> Result<(), Problem> {
    let mut client = open()?;
    let home = engine_home(&mut client)?;
    let oc24 = oc24_exe()?;
    println!("Windows will now ask for permission to {} the logon task.", if on { "make" } else { "remove" });
    run_elevated(&oc24, &AdminJob::Autostart { exe: oc24.clone(), on }, &home)?;
    let reply = ask(&mut client, &Request::Autostart(on))?;
    if !reply.ok {
        return Err(Problem::Failed(reply.message));
    }
    println!("{}", reply.message);
    Ok(())
}

fn run_request(request: Request) -> Result<(), Problem> {
    let mut client = open()?;
    let reply = ask(&mut client, &request)?;
    if !reply.ok {
        if let (Request::World { id, .. }, Some(_)) = (&request, reply.data.get("busy")) {
            return Err(Problem::Failed(format!("{}\nUse: oc24cli world {id} start --alone", reply.message)));
        }
        return Err(Problem::Failed(reply.message));
    }
    print_reply(&request, &reply);
    match request {
        Request::Log { follow: true, .. } => {
            while let Some(line) = client.read_line()? {
                // An empty line only says the engine is still there.
                if !line.is_empty() {
                    println!("{line}");
                }
            }
        }
        Request::Import { .. } | Request::NewWorld { .. } | Request::ImportWorld { .. } => ask_firewall(&reply)?,
        Request::AccountAdd => {
            println!("Waiting for the sign-in to finish...");
            let login = text(&reply.data, "login").to_string();
            let done = ask(&mut client, &Request::AccountWait { login })?;
            if !done.ok {
                return Err(Problem::Failed(done.message));
            }
            println!("{}", done.message);
        }
        _ => {}
    }
    Ok(())
}

fn change_bot(id: &str, change: &BotChange) -> Result<(), Problem> {
    let mut client = open()?;
    let list = ask(&mut client, &Request::AccountList)?;
    let Json::Arr(accounts) = &list.data else { return Err(Problem::Failed("The engine sent no account list.".into())) };
    let account = accounts.iter().find(|a| a.get("id").and_then(Json::str) == Some(id));
    let account = account.ok_or_else(|| Problem::Failed(format!("There is no account {id}. See the ids with: oc24cli account list")))?;
    let mut settings = account.get("settings").map(BotSettings::from_json).unwrap_or_default();
    change.apply(&mut settings);
    let reply = ask(&mut client, &Request::BotSettings { id: id.to_string(), settings })?;
    if !reply.ok {
        return Err(Problem::Failed(reply.message));
    }
    println!("{}", reply.message);
    Ok(())
}

fn change_list(id: &str, words: bool, add: bool, item: &str) -> Result<(), Problem> {
    let mut client = open()?;
    let extras = ask(&mut client, &Request::World { id: id.to_string(), action: WorldAction::Extras })?;
    if !extras.ok {
        return Err(Problem::Failed(extras.message));
    }
    let mut list: Vec<String> = if words {
        items(&extras.data, "words").iter().filter_map(Json::str).map(String::from).collect()
    } else {
        items(&extras.data, "modules").iter().filter(|m| m.get("on") == Some(&Json::Bool(true))).filter_map(|m| m.get("name").and_then(Json::str)).map(String::from).collect()
    };
    list.retain(|i| i != item);
    if add {
        list.push(item.to_string());
    }
    let action = if words { WorldAction::SetWords(list) } else { WorldAction::SetModules(list) };
    let reply = ask(&mut client, &Request::World { id: id.to_string(), action })?;
    if !reply.ok {
        return Err(Problem::Failed(reply.message));
    }
    println!("{}", reply.message);
    Ok(())
}

fn engine_start() -> Result<(), Problem> {
    if open().is_ok() {
        println!("The engine is already running.");
        return Ok(());
    }
    let me = std::env::current_exe().map_err(|e| Error::io("finding oc24cli.exe", &e))?;
    let engine = me.with_file_name("oc24.exe");
    std::process::Command::new(&engine)
        .arg("--engine")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map_err(|e| Problem::Failed(format!("{} could not be started: {e}", engine.display())))?;
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(15) {
        if open().is_ok() {
            println!("The engine is running.");
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    Err(Problem::Failed("The engine did not answer within 15 seconds. Look at the logs folder.".into()))
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args_os().skip(1).map(|a| a.to_string_lossy().into_owned()).collect();
    let command = match parse_args(&args) {
        Ok(command) => command,
        Err(message) => {
            eprintln!("{message}");
            return ExitCode::from(WRONG_USAGE);
        }
    };
    let result = match command {
        Command::Send(request) => run_request(request),
        Command::EngineStart => engine_start(),
        Command::Firewall { id } => firewall(&id),
        Command::Autostart(on) => autostart(on),
        Command::Bot { id, change } => change_bot(&id, &change),
        Command::List { id, words, add, item } => change_list(&id, words, add, &item),
    };
    match result {
        Ok(_) => ExitCode::SUCCESS,
        Err(Problem::NoEngine) => {
            eprintln!("The engine is not running. Start it with: oc24cli engine start");
            ExitCode::from(NO_ENGINE)
        }
        Err(Problem::Failed(message)) => {
            eprintln!("{message}");
            ExitCode::from(FAILED)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use oc24::engine::{Request, WorldAction};
    use std::path::Path;

    fn parse(line: &str) -> Result<Command, String> {
        parse_args(&line.split_whitespace().map(String::from).collect::<Vec<_>>())
    }

    fn send(request: Request) -> Result<Command, String> {
        Ok(Command::Send(request))
    }

    fn world(id: &str, action: WorldAction) -> Result<Command, String> {
        send(Request::World { id: id.into(), action })
    }

    #[test]
    fn understands_every_command() {
        assert_eq!(parse("status"), send(Request::Status));
        assert_eq!(parse("log"), send(Request::Log { follow: false, world: None }));
        assert_eq!(parse("log -f"), send(Request::Log { follow: true, world: None }));
        assert_eq!(parse("log a1 -f"), send(Request::Log { follow: true, world: Some("a1".into()) }));
        assert!(parse("log a1 b2").is_err());
        assert_eq!(parse("engine start"), Ok(Command::EngineStart));
        assert_eq!(parse(r"import C:\server"), send(Request::Import { source: r"C:\server".into(), name: None, tunnel: None }));
        assert_eq!(
            parse(r"import C:\server --name Battle --tunnel ab-example.tun.ply.gg:40123"),
            send(Request::Import { source: r"C:\server".into(), name: Some("Battle".into()), tunnel: Some("ab-example.tun.ply.gg:40123".into()) })
        );
        assert_eq!(parse("world new Fresh --version 1.26.70.3"), send(Request::NewWorld { name: "Fresh".into(), version: "1.26.70.3".into() }));
        assert_eq!(parse("world a1 start"), world("a1", WorldAction::Start));
        assert_eq!(parse("world a1 stop"), world("a1", WorldAction::Stop));
        assert_eq!(parse("world a1 restart"), world("a1", WorldAction::Restart));
        assert_eq!(parse("world a1 backup"), world("a1", WorldAction::Backup));
        assert_eq!(parse("world a1 run on"), world("a1", WorldAction::SetRun(true)));
        assert_eq!(parse("world a1 run off"), world("a1", WorldAction::SetRun(false)));
        assert_eq!(parse("world a1 tunnel h.ply.gg:5"), world("a1", WorldAction::SetTunnel(Some("h.ply.gg:5".into()))));
        assert_eq!(parse("world a1 tunnel none"), world("a1", WorldAction::SetTunnel(None)));
        assert_eq!(parse("world a1 cmd allowlist reload"), world("a1", WorldAction::Command("allowlist reload".into())));
        assert_eq!(parse("world a1 account c3"), world("a1", WorldAction::SetAccount(Some("c3".into()))));
        assert_eq!(parse("world a1 account none"), world("a1", WorldAction::SetAccount(None)));
        assert_eq!(parse("world a1 start --alone"), world("a1", WorldAction::StartAlone));
        assert_eq!(parse("world a1 end"), world("a1", WorldAction::End));
        assert_eq!(parse("world a1 rename My World"), world("a1", WorldAction::Rename("My World".into())));
        assert_eq!(parse(r"world a1 picture C:\p.png"), world("a1", WorldAction::SetPicture(r"C:\p.png".into())));
        assert_eq!(parse("versions"), send(Request::Versions));
        assert_eq!(parse("find-player Steve Miner"), send(Request::FindPlayer { gamertag: "Steve Miner".into(), account: None }));
        assert_eq!(parse("find-player Steve Miner --account c3"), send(Request::FindPlayer { gamertag: "Steve Miner".into(), account: Some("c3".into()) }));
        assert!(parse("find-player").is_err());
        assert_eq!(parse("world a1 clone My Copy"), world("a1", WorldAction::Clone("My Copy".into())));
        assert_eq!(parse("world a1 delete"), world("a1", WorldAction::Delete));
        assert_eq!(parse("world a1 backups"), world("a1", WorldAction::Backups));
        assert_eq!(parse("world a1 metrics"), world("a1", WorldAction::Metrics));
        assert_eq!(parse("world a1 settings"), world("a1", WorldAction::Settings));
        assert_eq!(parse("world a1 rules"), world("a1", WorldAction::GameRules));
        assert_eq!(parse("world a1 players"), world("a1", WorldAction::Players));
        assert_eq!(parse("world a1 extras"), world("a1", WorldAction::Extras));
        assert_eq!(parse("world a1 words add very bad"), Ok(Command::List { id: "a1".into(), words: true, add: true, item: "very bad".into() }));
        assert_eq!(parse("world a1 module off @minecraft/server-net"), Ok(Command::List { id: "a1".into(), words: false, add: false, item: "@minecraft/server-net".into() }));
        assert!(parse("world a1 words add").is_err() && parse("world a1 module maybe x").is_err());
        assert_eq!(
            parse("world a1 allow 25 Steve Miner operator"),
            world("a1", WorldAction::SetPlayer { xuid: "25".into(), name: "Steve Miner".into(), allowed: true, ignores_limit: false, role: Some("operator".into()) })
        );
        assert_eq!(parse("world a1 allow 25 Alex Crafter"), world("a1", WorldAction::SetPlayer { xuid: "25".into(), name: "Alex Crafter".into(), allowed: true, ignores_limit: false, role: None }));
        assert_eq!(parse("world a1 remove-player 25"), world("a1", WorldAction::RemovePlayer("25".into())));
        assert!(parse("world a1 allow 25").is_err());
        assert_eq!(parse("world a1 rule pvp false"), world("a1", WorldAction::SetGameRule { name: "pvp".into(), value: "false".into() }));
        assert_eq!(parse("world a1 role-default member"), world("a1", WorldAction::SetDefaultRole("member".into())));
        assert!(parse("world a1 rule pvp").is_err());
        assert_eq!(parse("world a1 set server-name My Server"), world("a1", WorldAction::SetSettings(vec![("server-name".into(), "My Server".into())])));
        assert!(parse("world a1 set view-distance").is_err());
        assert_eq!(parse("world a1 restore 2026-12-15_0400"), world("a1", WorldAction::Restore("2026-12-15_0400".into())));
        assert_eq!(parse(r"world a1 daily on 04:30 7 D:\B"), world("a1", WorldAction::SetBackup { enabled: true, hour: 4, minute: 30, keep: 7, dir: Some(r"D:\B".into()) }));
        assert_eq!(parse("world a1 daily off 4:00 3 default"), world("a1", WorldAction::SetBackup { enabled: false, hour: 4, minute: 0, keep: 3, dir: None }));
        assert!(parse("world a1 daily on 4 3").is_err());
        assert_eq!(parse(r"world import C:\w --version 1.26.70.3"), send(Request::ImportWorld { source: r"C:\w".into(), name: None, version: "1.26.70.3".into() }));
        assert_eq!(parse(r"world import C:\w --name Sky --version 1.26.70.3"), send(Request::ImportWorld { source: r"C:\w".into(), name: Some("Sky".into()), version: "1.26.70.3".into() }));
        assert_eq!(parse("several-worlds on"), send(Request::SeveralWorlds(true)));
        assert_eq!(parse("several-worlds off"), send(Request::SeveralWorlds(false)));
        assert_eq!(parse("account add"), send(Request::AccountAdd));
        assert_eq!(parse("account list"), send(Request::AccountList));
        assert_eq!(parse("account remove c3"), send(Request::AccountRemove { id: "c3".into() }));
        assert_eq!(parse("account use c3 a1"), send(Request::AccountUse { id: "c3".into(), world: "a1".into() }));
        assert_eq!(parse("autostart on"), Ok(Command::Autostart(true)));
        assert_eq!(parse("autostart off"), Ok(Command::Autostart(false)));
        assert_eq!(parse("world a1 firewall"), Ok(Command::Firewall { id: "a1".into() }));
        assert_eq!(parse("shutdown"), send(Request::Shutdown));
    }

    #[test]
    fn bot_options_change_only_what_is_named() {
        assert_eq!(parse("bot c3 --update-seconds 90"), Ok(Command::Bot { id: "c3".into(), change: BotChange { update_seconds: Some(90), ..BotChange::default() } }));
        let all = BotChange {
            host_name: Some(Some("Abu".into())),
            world_name: Some(None),
            update_seconds: Some(20),
            friends: Some(false),
            ipv6: Some(true),
            hide_old: Some(false),
        };
        assert_eq!(parse("bot c3 --host-name Abu --world-name auto --update-seconds 20 --friends off --ipv6 on --hide-old off"), Ok(Command::Bot { id: "c3".into(), change: all.clone() }));
        let mut settings = oc24::bot::core::BotSettings::default();
        all.apply(&mut settings);
        assert_eq!((settings.host_name.as_deref(), settings.world_name.as_deref(), settings.update_seconds), (Some("Abu"), None, 20));
        assert_eq!((settings.accept_friends, settings.allow_ipv6, settings.hide_old_sessions), (false, true, false));
    }

    #[test]
    fn names_with_spaces_stay_whole() {
        let args: Vec<String> = ["world", "new", "My World", "--version", "1.26.70.3"].iter().map(|s| s.to_string()).collect();
        assert_eq!(parse_args(&args), send(Request::NewWorld { name: "My World".into(), version: "1.26.70.3".into() }));
        let args: Vec<String> = ["import", r"C:\mine server\خادم"].iter().map(|s| s.to_string()).collect();
        assert_eq!(parse_args(&args), send(Request::Import { source: r"C:\mine server\خادم".into(), name: None, tunnel: None }));
    }

    #[test]
    fn a_relative_import_folder_becomes_absolute() {
        let Ok(Command::Send(Request::Import { source, .. })) = parse("import my_server") else { panic!() };
        assert!(Path::new(&source).is_absolute() && source.ends_with("my_server"), "{source}");
    }

    #[test]
    fn explains_wrong_usage() {
        for (line, word) in [
            ("", "Usage"),
            ("fly", "fly"),
            (r"import C:\s --tunnel host:0", "port"),
            (r"import C:\s --tunnel host:70000", "port"),
            (r"import C:\s --tunnel host", "port"),
            ("import", "folder"),
            ("world a1 jump", "jump"),
            ("world a1 cmd", "command"),
            ("world a1", "action"),
            ("world a1 run maybe", "on or off"),
            ("world a1 tunnel", "tunnel"),
            ("world new Fresh", "--version"),
            ("account use c3", "world"),
            ("account fly", "fly"),
            ("bot c3", "option"),
            ("bot c3 --update-seconds 5", "20"),
            ("bot c3 --friends yes", "on or off"),
            ("bot c3 --colour red", "--colour"),
            ("autostart", "on or off"),
            ("status now", "now"),
            ("engine stop", "engine"),
        ] {
            let message = parse(line).unwrap_err();
            assert!(message.contains(word), "{line:?}: {message}");
        }
    }
}
