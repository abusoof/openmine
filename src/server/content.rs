//! What a downloaded file really is, decided from what is inside it, never from its name, its
//! extension or the store section it came from.
//!
//! Every pack lands in exactly one class. The accepted classes are a closed list; anything that
//! is not one of them is refused with the reason, before the world is touched.

use crate::error::{Error, Result};
use crate::json::{Json, n};
use crate::server::looks::{Contents, Sort};
use crate::server::packs::{Kind, Pack, manifests, parse_version, plain, read_pack, strip_comments, unpack_inner};
use crate::server::seen::{listed, recall};
use std::path::{Path, PathBuf};

/// The classes a server can use.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Class {
    /// A behavior pack without scripts.
    BehaviorData,
    /// A behavior pack with scripts. `beta`: it uses a beta script module, so the world needs
    /// the Beta APIs experiment, and a server update may break it.
    BehaviorScript { beta: bool },
    /// A resource pack, sorted by what it changes: how things look, or only the light.
    Resource(Sort),
}

/// Why a pack cannot go into a world.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Refusal {
    Raytraced,
    LegacyShader,
    Encrypted,
    SkinPack,
    WorldTemplate,
    LegacyModule,
    TooNew(String),
    Malformed(String),
    Unknown,
}

impl Refusal {
    pub fn words(&self, name: &str) -> String {
        match self {
            Refusal::Raytraced => format!("{name} is made for ray tracing (RTX). It only works on a Windows PC with an NVIDIA card, not on Xbox or on a server."),
            Refusal::LegacyShader => format!("{name} is an old-style shader. Minecraft stopped loading these in 2022; it only works on a PC with a modified game."),
            Refusal::Encrypted => format!("{name} is locked Marketplace content. It only works on the account that bought it."),
            Refusal::SkinPack => format!("{name} is a skin pack. Skins belong to a player's own game, not to a server."),
            Refusal::WorldTemplate => format!("{name} is a world template, not a mod. Add it as a new world."),
            Refusal::LegacyModule => format!("{name} is made for a very old Minecraft and uses parts the game no longer has."),
            Refusal::TooNew(v) => format!("{name} needs Minecraft {v} or newer. Update the world's server version first."),
            Refusal::Malformed(why) => format!("{name} is damaged: {why}"),
            Refusal::Unknown => format!("{name} is not a kind of pack a server can use."),
        }
    }
}

/// One pack found in the file.
#[derive(Clone, Debug)]
pub struct Candidate {
    pub name: String,
    pub folder: PathBuf,
    pub class: std::result::Result<Class, Refusal>,
    /// The pack, when it could be read.
    pub pack: Option<Pack>,
    /// The script modules it uses, like `@minecraft/server-ui`.
    pub modules: Vec<String>,
}

/// Everything found in a file.
#[derive(Debug, Default)]
pub struct Inspection {
    pub packs: Vec<Candidate>,
    /// The folder that holds `level.dat`, when the file is a whole world (a map).
    pub world: Option<PathBuf>,
}

fn version_of(json: Option<&Json>) -> Option<[u32; 3]> {
    match json? {
        Json::Arr(items) if items.len() >= 3 => {
            let v: Vec<u32> = items.iter().take(3).map(|i| i.i64().and_then(|x| u32::try_from(x).ok())).collect::<Option<_>>()?;
            Some([v[0], v[1], v[2]])
        }
        Json::Str(text) => parse_version(text.split(['-', '+']).next().unwrap_or(text)),
        _ => None,
    }
}

/// `1.26.70.3` as `[1, 26, 70]`.
pub fn server_version(text: &str) -> Option<[u32; 3]> {
    let parts: Vec<u32> = text.split('.').take(3).map(|p| p.parse().ok()).collect::<Option<_>>()?;
    (parts.len() == 3).then(|| [parts[0], parts[1], parts[2]])
}

/// Whether `dir` holds an old RenderDragon shader (`*.material.bin` under `renderer`).
fn has_legacy_shader(dir: &Path, depth: u32) -> bool {
    let Ok(entries) = std::fs::read_dir(dir) else { return false };
    entries.flatten().any(|e| {
        let path = e.path();
        let name = e.file_name().to_string_lossy().to_ascii_lowercase();
        if path.is_dir() {
            depth > 0 && has_legacy_shader(&path, depth - 1)
        } else {
            name.ends_with(".material.bin")
        }
    })
}

/// Marketplace packs carry a `contents.json` that is encrypted, so it does not read as JSON.
fn is_encrypted(dir: &Path) -> bool {
    match std::fs::read(dir.join("contents.json")) {
        Ok(bytes) => Json::parse(&strip_comments(&String::from_utf8_lossy(&bytes))).is_err(),
        Err(_) => false,
    }
}

/// Puts the pack in `dir` into its one class.
pub fn classify(dir: &Path, server: Option<[u32; 3]>) -> Candidate {
    let fallback = dir.file_name().map_or_else(|| "A pack".to_string(), |n| n.to_string_lossy().into_owned());
    let refuse = |name: String, why: Refusal| Candidate { name, folder: dir.to_path_buf(), class: Err(why), pack: None, modules: Vec::new() };
    let Ok(text) = std::fs::read_to_string(dir.join("manifest.json")) else {
        return refuse(fallback, Refusal::Malformed("its manifest.json cannot be read.".into()));
    };
    let Ok(json) = Json::parse(&strip_comments(&text)) else {
        return refuse(fallback, Refusal::Malformed("its manifest.json is not valid.".into()));
    };
    let raw_name = json.get("header").and_then(|h| h.get("name")).and_then(Json::str).unwrap_or(&fallback).to_string();
    let types: Vec<String> = match json.get("modules") {
        Some(Json::Arr(m)) => m.iter().filter_map(|m| m.get("type").and_then(Json::str)).map(str::to_ascii_lowercase).collect(),
        _ => Vec::new(),
    };
    let has = |t: &str| types.iter().any(|x| x == t);
    if has("skin_pack") {
        return refuse(raw_name, Refusal::SkinPack);
    }
    if has("world_template") {
        return refuse(raw_name, Refusal::WorldTemplate);
    }
    if has("client_data") || has("javascript") {
        return refuse(raw_name, Refusal::LegacyModule);
    }
    let pack = match read_pack(dir) {
        Ok(pack) => pack,
        Err(e) => return refuse(raw_name, Refusal::Malformed(e.to_string())),
    };
    let name = pack.name.clone();
    let refuse = |why: Refusal| Candidate { name: name.clone(), folder: dir.to_path_buf(), class: Err(why), pack: None, modules: Vec::new() };
    if is_encrypted(dir) {
        return refuse(Refusal::Encrypted);
    }
    let engine = version_of(json.get("header").and_then(|h| h.get("min_engine_version")));
    if let (Some(engine), Some(server)) = (engine, server)
        && engine > server
    {
        return refuse(Refusal::TooNew(format!("{}.{}.{}", engine[0], engine[1], engine[2])));
    }
    let capabilities: Vec<String> = match json.get("capabilities") {
        Some(Json::Arr(c)) => c.iter().filter_map(Json::str).map(str::to_ascii_lowercase).collect(),
        _ => Vec::new(),
    };
    let mut modules = Vec::new();
    let mut beta = false;
    if let Some(Json::Arr(deps)) = json.get("dependencies") {
        for dep in deps {
            if let Some(module) = dep.get("module_name").and_then(Json::str) {
                modules.push(module.to_string());
                beta |= dep.get("version").and_then(Json::str).is_some_and(|v| v.contains("beta"));
            }
        }
    }
    let behavior = has("data") || has("script");
    let resource = has("resources");
    let class = match (behavior, resource) {
        (true, false) if has("script") => Ok(Class::BehaviorScript { beta }),
        (true, false) => Ok(Class::BehaviorData),
        (false, true) if capabilities.iter().any(|c| c == "raytraced") => Err(Refusal::Raytraced),
        (false, true) if has_legacy_shader(dir, 4) => Err(Refusal::LegacyShader),
        (false, true) => Ok(Class::Resource(Contents::read(&pack).nature(pack.default_look().map(|look| look.folder.as_str())).sort)),
        _ => Err(Refusal::Unknown),
    };
    match class {
        Ok(class) => Candidate { name, folder: dir.to_path_buf(), class: Ok(class), pack: Some(pack), modules },
        Err(why) => refuse(why),
    }
}

/// The folder holding `level.dat` under `dir`, at most three levels down.
fn find_world(dir: &Path, depth: u32) -> Option<PathBuf> {
    if dir.join("level.dat").is_file() {
        return Some(dir.to_path_buf());
    }
    if depth == 0 {
        return None;
    }
    let entries = crate::server::layout::read_dir(dir).ok()?;
    entries.iter().filter(|e| e.path().is_dir()).find_map(|e| find_world(&e.path(), depth - 1))
}

/// Unpacks `source` (a file or a folder) into `scratch` and says what is inside.
pub fn inspect(source: &Path, scratch: &Path, server: Option<[u32; 3]>) -> Result<Inspection> {
    let root = if source.is_dir() {
        source.to_path_buf()
    } else {
        crate::zip::Zip::open(source).map_err(|_| Error::Invalid("That file is not a Minecraft file (.mcpack, .mcaddon, .mcworld or .zip).".into()))?.extract(scratch, "")?;
        unpack_inner(scratch)?;
        scratch.to_path_buf()
    };
    // A whole world comes first: the packs inside it belong to that world.
    if let Some(world) = find_world(&root, 3) {
        return Ok(Inspection { packs: Vec::new(), world: Some(world) });
    }
    let mut dirs = Vec::new();
    manifests(&root, 5, &mut dirs);
    if dirs.is_empty() {
        return Err(Error::Invalid("Nothing Minecraft can use is in that file: it has no manifest.json and no world.".into()));
    }
    Ok(Inspection { packs: dirs.iter().map(|d| classify(d, server)).collect(), world: None })
}

/// What one install adds to a world, and what the world needs for it.
#[derive(Clone, Debug, Default)]
pub struct Plan {
    pub packs: Vec<Pack>,
    /// Where the world page shows it: `mod`, `texture` or `shader`.
    pub kind: &'static str,
    pub beta: bool,
    pub modules: Vec<String>,
    pub textures: bool,
    /// Packs of the file that were left out, with why. They are not needed by the rest.
    pub skipped: Vec<String>,
}

/// Turns what was found into one install, or refuses it. `in_world` holds the uuids the
/// world already has, which may satisfy a dependency.
pub fn plan(found: &[Candidate], in_world: &[String]) -> Result<Plan> {
    let accepted: Vec<&Candidate> = found.iter().filter(|c| c.class.is_ok()).collect();
    let refused: Vec<&Candidate> = found.iter().filter(|c| c.class.is_err()).collect();
    if accepted.is_empty() {
        let reasons: Vec<String> = refused.iter().map(|c| c.class.as_ref().err().map(|r| r.words(&c.name)).unwrap_or_default()).collect();
        return Err(Error::Invalid(reasons.join(" ")));
    }
    let packs: Vec<Pack> = accepted.iter().filter_map(|c| c.pack.clone()).collect();
    let mut uuids: Vec<String> = packs.iter().map(|p| p.uuid.clone()).collect();
    uuids.sort();
    if uuids.windows(2).any(|w| w[0] == w[1]) {
        return Err(Error::Invalid("The file holds two packs with the same id. It is a broken or repacked copy; get the mod from its maker's page.".into()));
    }
    for pack in &packs {
        for (need, _) in &pack.needs {
            if uuids.contains(need) || in_world.contains(need) {
                continue;
            }
            if let Some(gone) = refused.iter().find(|c| folder_uuid(&c.folder).as_deref() == Some(need.as_str())) {
                let why = gone.class.as_ref().err().map(|r| r.words(&gone.name)).unwrap_or_default();
                return Err(Error::Invalid(format!("{} needs {}, and that part cannot be used: {why}", pack.name, gone.name)));
            }
            return Err(Error::Invalid(format!(
                "{} needs another pack that is not in this file. It is probably one part of a map or of another mod: get the whole map or mod instead.",
                pack.name
            )));
        }
    }
    let classes: Vec<Class> = accepted.iter().filter_map(|c| c.class.clone().ok()).collect();
    let kind = if packs.iter().any(|p| p.kind == Kind::Behavior) {
        "mod"
    } else if classes.iter().all(|c| *c == Class::Resource(Sort::Shader)) {
        Sort::Shader.word()
    } else {
        Sort::Texture.word()
    };
    let mut modules: Vec<String> = accepted.iter().flat_map(|c| c.modules.clone()).collect();
    modules.sort();
    modules.dedup();
    Ok(Plan {
        kind,
        beta: classes.iter().any(|c| matches!(c, Class::BehaviorScript { beta: true })),
        modules,
        textures: packs.iter().any(|p| p.kind == Kind::Resource),
        skipped: refused.iter().map(|c| c.class.as_ref().err().map(|r| r.words(&c.name)).unwrap_or_default()).collect(),
        packs,
    })
}

fn folder_uuid(dir: &Path) -> Option<String> {
    let text = std::fs::read_to_string(dir.join("manifest.json")).ok()?;
    let json = Json::parse(&strip_comments(&text)).ok()?;
    json.get("header")?.get("uuid")?.str().map(str::to_ascii_lowercase)
}

/// How many blocks of its own the behavior pack brings. Where they stand in a world, they turn
/// into unknown blocks when the pack goes.
pub fn own_blocks(pack: &Pack) -> usize {
    let files = listed(&pack.folder.join("blocks")).unwrap_or_default();
    if files.is_empty() {
        return 0;
    }
    let count = recall("blocks", &pack.key(), &files, || {
        let texts: Vec<_> = files.iter().map(|file| std::fs::read(&file.path)).collect();
        let own = texts.iter().flatten().filter(|text| block_name(&String::from_utf8_lossy(text)).is_some_and(|name| !name.starts_with("minecraft:")));
        (n(own.count()), texts.iter().all(|text| text.is_ok()))
    });
    count.i64().and_then(|count| usize::try_from(count).ok()).unwrap_or(0)
}

/// The name a block file gives its block, like `gbl:bushy_oak_leaves`. Found without parsing the
/// JSON: these files can be long, and the name stands near the top.
fn block_name(text: &str) -> Option<String> {
    let rest = &text[text.find("\"minecraft:block\"")?..];
    let rest = rest[rest.find("\"identifier\"")? + "\"identifier\"".len()..].trim_start().strip_prefix(':')?.trim_start().strip_prefix('"')?;
    Some(rest[..rest.find('"')?].to_string())
}

/// Whether a mod is a texture pack at heart, as far as its files tell: all its behavior packs
/// bring is blocks, to give the game's own ones another look. A mod with things to craft, to
/// hold or to meet is more than that.
pub fn is_texture_mod(packs: &[&Pack]) -> bool {
    const PLAY: [&str; 10] = ["recipes", "items", "entities", "functions", "trading", "spawn_rules", "structures", "dimensions", "features", "biomes"];
    let behavior = || packs.iter().filter(|p| p.kind == Kind::Behavior);
    packs.iter().any(|p| p.kind == Kind::Resource) && behavior().any(|p| own_blocks(p) > 0) && !behavior().any(|p| PLAY.iter().any(|folder| p.folder.join(folder).is_dir()))
}

/// A short name for the card of these packs.
pub fn title_of(packs: &[Pack]) -> String {
    packs.iter().find(|p| p.kind == Kind::Behavior).or(packs.first()).map_or_else(|| "Mod".into(), |first| short_title(&first.name))
}

/// The mod's own name, without color codes and without "BP", "RP", "Behavior Pack" and such.
pub fn short_title(full: &str) -> String {
    let full = plain(full);
    let cut: &[&str] = &[" - BP", " - RP", " BP", " RP", " Behavior Pack", " Resource Pack", " Behaviour Pack", " [BP]", " [RP]", " (BP)", " (RP)"];
    let mut name = full.clone();
    for tail in cut {
        if name.to_ascii_lowercase().ends_with(&tail.to_ascii_lowercase()) {
            name.truncate(name.len() - tail.len());
        }
    }
    let name = name.trim().trim_end_matches(['-', ':']).trim().to_string();
    if name.is_empty() { full } else { name }
}
