//! The chat of a world. The server writes no chat log: `chat-logging-enabled` works only in
//! Minecraft Education, and only a script inside the server hears what players write. So the app
//! brings one along: it goes into the world at every start and hands each message to the server's
//! output, where the runner finds it. It is a part of the app and not one of the world's mods, so
//! no page lists it (see [`crate::server::packs::world_packs`]).

use crate::app::config::write_atomic;
use crate::error::{Error, Result};
use crate::json::Json;
use crate::server::nbt::{LevelDat, beta_apis, experiment, read_level_dat, set_beta_apis, write_level_dat};
use crate::server::packs::{Kind, add_to_list, plain};
use crate::server::properties::Properties;
use std::path::Path;

/// The id and the version of the script's pack, as its manifest has them.
pub const PACK: &str = "3c7a1f52-9d0e-4b6b-8a47-5e21c0d9f416";
const VERSION: [u32; 3] = [1, 0, 0];
/// What the script writes in front of its lines.
const MARK: &str = "OC24CHAT ";
/// The most letters a message of the app may have, as many as the game lets a player write.
pub const LONGEST: usize = 512;
/// What the server writes in front of the lines of every script.
const SCRIPTS: &str = "[Scripting] ";

const MANIFEST: &str = include_str!("chat/manifest.json");
const SCRIPT: &str = include_str!("chat/main.js");

/// What the script tells the app.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Heard {
    /// It runs, and hears the chat from now on.
    Ready,
    Said { name: String, text: String },
}

/// What a line of the server's output says about the chat, and that line as a person reads it.
/// `None` for every other line.
pub fn heard(line: &str) -> Option<(Heard, String)> {
    let (stamp, words) = line.split_once(MARK)?;
    let stamp = stamp.strip_suffix(SCRIPTS)?;
    let json = Json::parse(words.trim()).ok()?;
    let text = |key: &str| json.get(key).and_then(Json::str).map(clean);
    if json.get("ready").and_then(Json::bool) == Some(true) {
        return Some((Heard::Ready, format!("{stamp}The chat is on.")));
    }
    let (name, text) = (text("name")?, text("text")?);
    let line = format!("{stamp}<{name}> {text}");
    Some((Heard::Said { name, text }, line))
}

/// One line without Minecraft's color codes.
pub fn clean(text: &str) -> String {
    plain(text).chars().map(|c| if c.is_control() { ' ' } else { c }).collect::<String>().trim().to_string()
}

/// The command that shows `text` to everyone who plays, the way `say` does. It is not `say`,
/// because the server reads its input one byte per letter: only English would arrive whole. JSON
/// writes every other letter in plain ASCII.
pub fn say_command(text: &str) -> String {
    let quoted = Json::Str(format!("[Server] {text}")).to_string();
    let mut ascii = String::with_capacity(quoted.len());
    for unit in quoted.encode_utf16() {
        match u8::try_from(unit) {
            Ok(byte) if byte.is_ascii() => ascii.push(char::from(byte)),
            _ => ascii.push_str(&format!("\\u{unit:04x}")),
        }
    }
    format!("tellraw @a {{\"rawtext\":[{{\"text\":{ascii}}}]}}")
}

/// Whether the script may run in the world with this level.dat. It needs Minecraft's Beta APIs
/// experiment. A world that ever used an experiment loses nothing more by it; in the others it
/// would turn achievements off, so there people decide, on the Chat tab.
pub fn fits(dat: &LevelDat) -> bool {
    beta_apis(dat) || experiment(dat, "experiments_ever_used")
}

/// Puts the script into the world in `level`, if it may run there. Only before a start, while no
/// server runs the world.
pub fn prepare(world_dir: &Path, level: &Path) -> Result<()> {
    let path = level.join("level.dat");
    if !path.is_file() {
        // The world never started.
        return Ok(());
    }
    let bytes = std::fs::read(&path).map_err(|e| Error::io("reading level.dat", &e))?;
    let mut dat = read_level_dat(&bytes)?;
    if !fits(&dat) {
        return Ok(());
    }
    if !beta_apis(&dat) {
        set_beta_apis(&mut dat);
        write_atomic(&path, &write_level_dat(&dat))?;
        let world = world_dir.file_name().unwrap_or_default().to_string_lossy();
        crate::log::line("CHAT", &format!("{world}: turned on Minecraft's Beta APIs experiment, which the chat needs."));
    }
    let [major, minor, patch] = VERSION;
    let folder = level.join(Kind::Behavior.folder()).join(format!("{PACK}_{major}.{minor}.{patch}"));
    std::fs::create_dir_all(folder.join("scripts")).map_err(|e| Error::io("creating the folder of the chat script", &e))?;
    for (name, text) in [("manifest.json", MANIFEST), ("scripts/main.js", SCRIPT)] {
        let file = folder.join(name);
        if std::fs::read(&file).ok().as_deref() != Some(text.as_bytes()) {
            write_atomic(&file, text.as_bytes())?;
        }
    }
    add_to_list(level, Kind::Behavior, PACK, VERSION)?;
    // Scripts reach the server's output only with these.
    let file = world_dir.join("server.properties");
    let mut props = Properties::load(&file)?;
    let silent = props.get("content-log-console-output-enabled") != Some("true");
    let quiet = matches!(props.get("content-log-level"), Some("error" | "warning"));
    if silent {
        props.set("content-log-console-output-enabled", "true");
    }
    if quiet {
        props.set("content-log-level", "info");
    }
    if silent || quiet { props.save(&file) } else { Ok(()) }
}
