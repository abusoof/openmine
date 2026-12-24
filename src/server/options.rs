//! What people can set on a mod besides its looks: the settings its pack declares in the
//! manifest, and the commands and menus its scripts add to the game.
//!
//! Minecraft keeps the values of a behavior pack's settings with the world, in
//! `world_behavior_pack_settings.json`. A game on one device has a page for them and a server has
//! none, so for a server they are set here. The shape of the file was found with BDS 1.26.70.3.
//! One value the server cannot read makes it ignore the whole file, so every value is checked.

use crate::error::{Error, Result};
use crate::json::{Json, n, obj, s};
use crate::server::packs::{Pack, plain, strip_comments, texts};
use crate::server::seen::{listed, recall};
use std::path::Path;

pub const VALUES: &str = "world_behavior_pack_settings.json";
/// Words of the commands that open a mod's own settings.
const SETTING_WORDS: [&str; 5] = ["setting", "config", "option", "preference", "customi"];

/// What one declared setting takes.
#[derive(Clone, Debug, PartialEq)]
pub enum Field {
    /// Nothing: words the maker wants people to read.
    Words,
    Switch { default: bool },
    Slider { min: f64, max: f64, step: f64, default: f64 },
    /// One of the options, each `(name, words)`.
    Choice { options: Vec<(String, String)>, default: String },
    /// Any of the options.
    Choices { options: Vec<(String, String)>, default: Vec<String> },
}

#[derive(Clone, Debug, PartialEq)]
pub struct Setting {
    pub name: String,
    pub text: String,
    pub field: Field,
}

fn number(json: &Json) -> Option<f64> {
    match json {
        Json::Num(digits) => digits.parse().ok().filter(|v: &f64| v.is_finite()),
        _ => None,
    }
}

impl Field {
    fn default(&self) -> Json {
        match self {
            Field::Words => Json::Null,
            Field::Switch { default } => Json::Bool(*default),
            Field::Slider { default, .. } => n(default),
            Field::Choice { default, .. } => s(default),
            Field::Choices { default, .. } => Json::Arr(default.iter().map(s).collect()),
        }
    }

    /// `value` as the server takes it, or `None` when it does not fit.
    fn fit(&self, value: &Json) -> Option<Json> {
        match (self, value) {
            (Field::Switch { .. }, Json::Bool(_)) => Some(value.clone()),
            (Field::Slider { min, max, .. }, _) => number(value).map(|v| n(v.clamp(*min, *max))),
            (Field::Choice { options, .. }, Json::Str(picked)) => options.iter().any(|(name, _)| name == picked).then(|| value.clone()),
            (Field::Choices { options, .. }, Json::Arr(picked)) => {
                let known = options.iter().filter(|(name, _)| picked.iter().any(|p| p.str() == Some(name.as_str()))).map(|(name, _)| s(name));
                Some(Json::Arr(known.collect()))
            }
            _ => None,
        }
    }
}

impl Setting {
    /// For the page: the setting with the value it has in this world.
    pub fn to_json(&self, values: &[(String, Json)]) -> Json {
        let saved = values.iter().find(|(name, _)| *name == self.name).and_then(|(_, v)| self.field.fit(v));
        let pairs = |options: &[(String, String)]| Json::Arr(options.iter().map(|(name, words)| obj(vec![("name", s(name)), ("text", s(words))])).collect());
        let mut fields = vec![("name", s(&self.name)), ("text", s(&self.text)), ("value", saved.unwrap_or_else(|| self.field.default()))];
        match &self.field {
            Field::Words => fields.push(("type", s("words"))),
            Field::Switch { .. } => fields.push(("type", s("switch"))),
            Field::Slider { min, max, step, .. } => fields.extend([("type", s("slider")), ("min", n(min)), ("max", n(max)), ("step", n(step))]),
            Field::Choice { options, .. } => fields.extend([("type", s("choice")), ("options", pairs(options))]),
            Field::Choices { options, .. } => fields.extend([("type", s("choices")), ("options", pairs(options))]),
        }
        obj(fields)
    }
}

/// The English texts of a mod's packs together: a behavior pack often uses keys of its resource pack.
pub fn texts_of<'a>(packs: impl IntoIterator<Item = &'a Pack>) -> Vec<(String, String)> {
    packs.into_iter().flat_map(|pack| texts(&pack.folder)).collect()
}

/// What `text` says: many packs write a key of their texts instead of the words.
fn say(lang: &[(String, String)], text: &str) -> String {
    plain(lang.iter().find(|(key, _)| key == text).map_or(text, |(_, words)| words))
}

/// The settings a pack declares, in its order. Manifests before version 3 cannot have any.
pub fn declared(pack: &Pack, lang: &[(String, String)]) -> Vec<Setting> {
    let text = std::fs::read_to_string(pack.folder.join("manifest.json")).unwrap_or_default();
    let Ok(json) = Json::parse(&strip_comments(&text)) else { return Vec::new() };
    if json.get("format_version").and_then(Json::i64).unwrap_or(0) < 3 {
        return Vec::new();
    }
    match json.get("settings") {
        Some(Json::Arr(items)) => items.iter().filter_map(|item| setting_of(item, lang)).collect(),
        _ => Vec::new(),
    }
}

fn setting_of(item: &Json, lang: &[(String, String)]) -> Option<Setting> {
    let word = |key: &str| item.get(key).and_then(Json::str);
    let options: Vec<(String, String)> = match item.get("options") {
        Some(Json::Arr(list)) => list
            .iter()
            .filter_map(|option| {
                let name = option.get("name")?.str()?;
                Some((name.to_string(), option.get("text").and_then(Json::str).map(|t| say(lang, t)).filter(|t| !t.is_empty()).unwrap_or_else(|| name.to_string())))
            })
            .collect(),
        _ => Vec::new(),
    };
    let field = match word("type")? {
        "label" => Field::Words,
        "toggle" => Field::Switch { default: item.get("default").and_then(Json::bool).unwrap_or(false) },
        "slider" => {
            let at = |key: &str| item.get(key).and_then(number);
            let (min, max) = (at("min")?, at("max")?);
            if min >= max {
                return None;
            }
            Field::Slider { min, max, step: at("step").filter(|v| *v > 0.0).unwrap_or(1.0), default: at("default").unwrap_or(min).clamp(min, max) }
        }
        "dropdown" => {
            let default = word("default").filter(|d| options.iter().any(|(name, _)| name == d)).or(options.first().map(|(name, _)| name.as_str()))?.to_string();
            Field::Choice { options, default }
        }
        "multiselect" => {
            let default = match item.get("defaults") {
                Some(Json::Arr(list)) => list.iter().filter_map(Json::str).filter(|d| options.iter().any(|(name, _)| name == d)).map(String::from).collect(),
                _ => Vec::new(),
            };
            Field::Choices { options, default }
        }
        _ => return None,
    };
    let (name, text) = (word("name").unwrap_or_default().to_string(), say(lang, word("text").unwrap_or_default()));
    match field {
        Field::Words => (!text.is_empty()).then_some(Setting { name: String::new(), text, field }),
        _ => (!name.is_empty()).then(|| Setting { text: if text.is_empty() { name.clone() } else { text }, name, field }),
    }
}

/// The saved values of every pack: `(pack uuid, its (setting, value) pairs)`.
fn read_values(level: &Path) -> Vec<(String, Vec<(String, Json)>)> {
    let Some(json) = std::fs::read_to_string(level.join(VALUES)).ok().and_then(|t| Json::parse(&strip_comments(&t)).ok()) else {
        return Vec::new();
    };
    match json.path(&["minecraft:pack_settings", "settings"]) {
        Some(Json::Arr(packs)) => packs
            .iter()
            .filter_map(|pack| match pack.get("values") {
                Some(Json::Obj(values)) => Some((pack.get("pack_id")?.str()?.to_ascii_lowercase(), values.clone())),
                _ => None,
            })
            .collect(),
        _ => Vec::new(),
    }
}

/// The values this world has for the pack's settings; one that is missing is at its default.
pub fn values(level: &Path, pack: &Pack) -> Vec<(String, Json)> {
    read_values(level).into_iter().find(|(id, _)| *id == pack.uuid).map(|(_, values)| values).unwrap_or_default()
}

/// Saves new values for some of the pack's settings, all or none. The server reads them as it starts.
pub fn set_values(level: &Path, pack: &Pack, settings: &[Setting], changes: &[(String, Json)]) -> Result<()> {
    let mut mine = values(level, pack);
    for (name, value) in changes {
        let setting = settings.iter().find(|s| s.name == *name).ok_or_else(|| Error::Invalid(format!("{} has no setting called {name}.", pack.name)))?;
        let value = setting.field.fit(value).ok_or_else(|| Error::Invalid(format!("\"{}\" does not take that value.", setting.text)))?;
        mine.retain(|(n, _)| n != name);
        // A setting at its default is not written: an update of the mod may bring a better one.
        if value != setting.field.default() {
            mine.push((name.clone(), value));
        }
    }
    let mut all = read_values(level);
    all.retain(|(id, _)| *id != pack.uuid);
    if !mine.is_empty() {
        all.push((pack.uuid.clone(), mine));
    }
    let path = level.join(VALUES);
    if all.is_empty() {
        return match std::fs::remove_file(&path) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(Error::io("removing a file", &e)),
            _ => Ok(()),
        };
    }
    // Lists of choices need the newer shape; without one, older servers can read the file too.
    let lists = all.iter().any(|(_, values)| values.iter().any(|(_, v)| matches!(v, Json::Arr(_))));
    let packs = all.into_iter().map(|(id, values)| obj(vec![("pack_id", s(id)), ("values", Json::Obj(values))])).collect();
    let json = obj(vec![("format_version", s(if lists { "1.26.40" } else { "1.21.100" })), ("minecraft:pack_settings", obj(vec![("settings", Json::Arr(packs))]))]);
    crate::app::config::write_atomic(&path, json.to_string().as_bytes())
}

/// A command the mod's scripts add to the game.
#[derive(Clone, Debug, PartialEq)]
pub struct Command {
    /// With its namespace, like `doublehands:settings`.
    pub name: String,
    pub text: String,
}

impl Command {
    /// Whether it is about the mod's own settings.
    pub fn sets(&self) -> bool {
        let words = format!("{} {}", self.name, self.text).to_lowercase();
        SETTING_WORDS.iter().any(|w| words.contains(w))
    }
}

/// What people find inside the game.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct InGame {
    pub commands: Vec<Command>,
    /// The scripts open windows of their own.
    pub menu: bool,
    /// The scripts listen to `/scriptevent` or to the chat.
    pub listens: bool,
}

impl InGame {
    pub fn is_empty(&self) -> bool {
        self.commands.is_empty() && !self.menu && !self.listens
    }
}

/// Reads the pack's scripts for the commands and menus they add. Only what stands there word for
/// word is told: some makers scramble their scripts, and guessing would tell people wrong things.
pub fn in_game(pack: &Pack, lang: &[(String, String)]) -> InGame {
    read_scripts(pack, lang).0
}

/// Whether people find anything of this pack's own inside the game.
pub fn offers(pack: &Pack) -> bool {
    let scripts = listed(&pack.folder.join("scripts")).unwrap_or_default();
    let read = || {
        let (found, whole) = read_scripts(pack, &[]);
        (Json::Bool(!found.is_empty()), whole)
    };
    !scripts.is_empty() && recall("offers", &pack.key(), &scripts, read).bool().unwrap_or(false)
}

/// What the scripts add, and whether all of them could be read.
fn read_scripts(pack: &Pack, lang: &[(String, String)]) -> (InGame, bool) {
    let mut found = InGame::default();
    let whole = each_script(&pack.folder.join("scripts"), 10, &mut |code| {
        found.menu |= ["ModalFormData", "ActionFormData"].iter().any(|w| code.contains(w));
        found.listens |= ["scriptEventReceive", "chatSend"].iter().any(|w| code.contains(w));
        for command in commands_in(code, lang) {
            if !found.commands.iter().any(|c| c.name == command.name) {
                found.commands.push(command);
            }
        }
    });
    found.commands.sort_by_key(|command| !command.sets());
    (found, whole)
}

/// Gives every script under `dir` to `read`. Whether all of them could be read.
fn each_script(dir: &Path, depth: u32, read: &mut dyn FnMut(&str)) -> bool {
    let mut whole = true;
    for entry in crate::server::layout::read_dir(dir).unwrap_or_default() {
        let path = entry.path();
        if path.is_dir() {
            if depth > 0 {
                whole &= each_script(&path, depth - 1, read);
            }
        } else if path.extension().is_some_and(|e| e.eq_ignore_ascii_case("js")) {
            match std::fs::read(&path) {
                Ok(bytes) => read(&String::from_utf8_lossy(&bytes)),
                Err(_) => whole = false,
            }
        }
    }
    whole
}

/// The commands `code` registers: objects with a `name` like `mod:word` and a `permissionLevel`.
fn commands_in(code: &str, lang: &[(String, String)]) -> Vec<Command> {
    let mut commands = Vec::new();
    for (at, _) in code.match_indices("name") {
        if code[..at].chars().next_back().is_some_and(|c| c.is_alphanumeric() || "_$.".contains(c)) {
            continue;
        }
        let Some(name) = literal_after(&code[at + 4..]) else { continue };
        let Some((space, word)) = name.split_once(':') else { continue };
        let plain_word = |w: &str| !w.is_empty() && w.bytes().all(|b| b.is_ascii_alphanumeric() || b"_-.".contains(&b));
        if !plain_word(space) || !plain_word(word) {
            continue;
        }
        let Some(own) = object_around(code, at).filter(|own| own.contains("permissionLevel")) else { continue };
        let says = own.find("description").and_then(|d| literal_after(&own[d + "description".len()..])).map(|text| say(lang, &text));
        // A scrambled script hides the description, but the mod's texts still have it.
        let tail = format!(".{word}");
        let hidden = || lang.iter().find(|(key, _)| key.ends_with(&tail) && key.contains("command")).map(|(_, words)| plain(words));
        let text = says.or_else(hidden).unwrap_or_default();
        commands.push(Command { text, name });
    }
    commands
}

/// The text a property has, read right after its name: `: "x"`, or `':'x'` when the name is quoted.
fn literal_after(code: &str) -> Option<String> {
    let rest = code.strip_prefix(['"', '\'']).unwrap_or(code).trim_start().strip_prefix(':')?.trim_start();
    let mut chars = rest.chars();
    let quote = chars.next().filter(|c| "\"'`".contains(*c))?;
    let mut text = String::new();
    while text.len() < 400 {
        match chars.next()? {
            c if c == quote => return Some(text),
            '\\' => match chars.next()? {
                'n' | 't' | 'r' => text.push(' '),
                kind @ ('x' | 'u') => {
                    let digits: String = chars.by_ref().take(if kind == 'x' { 2 } else { 4 }).collect();
                    text.push(u32::from_str_radix(&digits, 16).ok().and_then(char::from_u32)?);
                }
                c => text.push(c),
            },
            c => text.push(c),
        }
    }
    None
}

/// The object literal that byte `at` stands in, with its texts whole and without what is nested deeper.
fn object_around(code: &str, at: usize) -> Option<String> {
    const FAR: usize = 6000;
    let bytes = code.as_bytes();
    let mut depth = 0;
    let open = (at.saturating_sub(FAR)..at).rev().find(|i| match bytes[*i] {
        b'}' | b']' | b')' => {
            depth += 1;
            false
        }
        b'{' | b'[' | b'(' if depth == 0 => true,
        b'{' | b'[' | b'(' => {
            depth -= 1;
            false
        }
        _ => false,
    })?;
    if bytes[open] != b'{' {
        return None;
    }
    let mut own = Vec::new();
    let mut depth = 0;
    // The quote of the text the scan is in, and whether the byte before escapes this one.
    let (mut quote, mut escaped) = (None, false);
    for &byte in bytes[open + 1..].iter().take(FAR) {
        if let Some(q) = quote {
            if !escaped && byte == q {
                quote = None;
            }
            escaped = !escaped && byte == b'\\';
        } else {
            match byte {
                b'"' | b'\'' | b'`' => quote = Some(byte),
                b'{' | b'[' | b'(' => {
                    depth += 1;
                    continue;
                }
                b'}' | b']' | b')' if depth == 0 => break,
                b'}' | b']' | b')' => {
                    depth -= 1;
                    continue;
                }
                _ => {}
            }
        }
        if depth == 0 {
            own.push(byte);
        }
    }
    Some(String::from_utf8_lossy(&own).into_owned())
}
