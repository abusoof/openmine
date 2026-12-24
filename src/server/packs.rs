//! Behavior packs (mods), resource packs and shaders: the library in `library\` and the packs of
//! one world, listed in its `world_behavior_packs.json` / `world_resource_packs.json`. The first
//! pack of a list is the top one: where two packs change the same thing, it wins (measured with
//! BDS 1.26.70.3, which sends players the resource packs in exactly this order).

use crate::error::{Error, Result};
use crate::json::{Json, n, obj, s};
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Behavior,
    Resource,
}

impl Kind {
    pub fn word(self) -> &'static str {
        match self {
            Kind::Behavior => "behavior",
            Kind::Resource => "resource",
        }
    }

    pub fn parse(word: &str) -> Option<Kind> {
        match word {
            "behavior" => Some(Kind::Behavior),
            "resource" => Some(Kind::Resource),
            _ => None,
        }
    }

    /// The folder name BDS reads: `behavior_packs` or `resource_packs`.
    pub fn folder(self) -> &'static str {
        match self {
            Kind::Behavior => "behavior_packs",
            Kind::Resource => "resource_packs",
        }
    }

    pub fn list_file(self) -> &'static str {
        match self {
            Kind::Behavior => "world_behavior_packs.json",
            Kind::Resource => "world_resource_packs.json",
        }
    }
}

/// One of the choices a pack brings (a subpack of its manifest), like a light and a 3D version.
#[derive(Clone, Debug, PartialEq)]
pub struct Look {
    /// The subpack's folder, which the world's list names.
    pub folder: String,
    pub name: String,
    /// What its name says after the first line.
    pub note: String,
    /// `memory_tier`, or `memory_performance_tier` in newer packs: how strong a device it is for.
    pub tier: i64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Pack {
    pub uuid: String,
    pub version: [u32; 3],
    pub name: String,
    pub description: String,
    pub kind: Kind,
    /// A resource pack with the `pbr` or `raytraced` capability.
    pub shader: bool,
    /// Uses beta scripting APIs: the world needs the Beta APIs experiment.
    pub beta: bool,
    /// Packs this one needs: `(uuid, version)`.
    pub needs: Vec<(String, [u32; 3])>,
    /// The pack's own choices, in its order.
    pub looks: Vec<Look>,
    pub folder: PathBuf,
}

impl Pack {
    pub fn version_text(&self) -> String {
        format!("{}.{}.{}", self.version[0], self.version[1], self.version[2])
    }

    /// The folder name in the library and in a world: `<uuid>_<version>`.
    pub fn key(&self) -> String {
        format!("{}_{}", self.uuid, self.version_text())
    }

    /// The look players get when the world names none: the last one of the highest tier.
    pub fn default_look(&self) -> Option<&Look> {
        self.looks.iter().max_by_key(|look| look.tier)
    }

    /// The pack's own picture, when it has one.
    pub fn icon(&self) -> Option<PathBuf> {
        ["pack_icon.png", "pack_icon.jpg", "pack_icon.jpeg"].iter().map(|name| self.folder.join(name)).find(|path| path.is_file())
    }

    pub fn to_json(&self) -> Json {
        obj(vec![
            ("uuid", s(&self.uuid)),
            ("version", s(self.version_text())),
            ("name", s(&self.name)),
            ("description", s(&self.description)),
            ("kind", s(self.kind.word())),
            ("shader", Json::Bool(self.shader)),
            ("beta", Json::Bool(self.beta)),
        ])
    }
}

pub fn parse_version(text: &str) -> Option<[u32; 3]> {
    let parts: Vec<u32> = text.split('.').map(|p| p.parse().ok()).collect::<Option<_>>()?;
    (parts.len() == 3).then(|| [parts[0], parts[1], parts[2]])
}

fn version_of(json: Option<&Json>) -> Option<[u32; 3]> {
    match json? {
        Json::Arr(items) if items.len() == 3 => {
            let v: Vec<u32> = items.iter().map(|i| i.i64().and_then(|x| u32::try_from(x).ok())).collect::<Option<_>>()?;
            Some([v[0], v[1], v[2]])
        }
        Json::Str(text) => parse_version(text),
        _ => None,
    }
}

/// Manifests may carry `//` and `/* */` comments, which JSON does not allow.
pub(crate) fn strip_comments(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.trim_start_matches('\u{feff}').chars().peekable();
    let mut in_string = false;
    while let Some(c) = chars.next() {
        if in_string {
            out.push(c);
            if c == '\\' {
                if let Some(next) = chars.next() {
                    out.push(next);
                }
            } else if c == '"' {
                in_string = false;
            }
            continue;
        }
        match (c, chars.peek()) {
            ('"', _) => {
                in_string = true;
                out.push(c);
            }
            ('/', Some('/')) => {
                for skip in chars.by_ref() {
                    if skip == '\n' {
                        out.push('\n');
                        break;
                    }
                }
            }
            ('/', Some('*')) => {
                chars.next();
                let mut last = ' ';
                for skip in chars.by_ref() {
                    if last == '*' && skip == '/' {
                        break;
                    }
                    last = skip;
                }
            }
            _ => out.push(c),
        }
    }
    out
}

/// The English texts of the pack in `dir`: `(key, words)` in the file's order.
pub(crate) fn texts(dir: &Path) -> Vec<(String, String)> {
    let bytes = std::fs::read(dir.join("texts").join("en_US.lang")).unwrap_or_default();
    String::from_utf8_lossy(&bytes)
        .trim_start_matches('\u{feff}')
        .lines()
        .filter_map(|line| line.split_once('='))
        .map(|(key, words)| (key.trim().to_string(), words.split('\t').next().unwrap_or(words).split("##").next().unwrap_or(words).trim().replace("\\n", "\n")))
        .filter(|(key, words)| !key.is_empty() && !key.starts_with('#') && !words.is_empty())
        .collect()
}

/// A name like `pack.name` is a key into `texts/en_US.lang`. Without Minecraft's color codes.
fn translated(dir: &Path, text: &str) -> String {
    let words = if text.contains(' ') || !text.contains('.') { None } else { texts(dir).into_iter().find(|(key, _)| key == text).map(|(_, words)| words) };
    plain(words.as_deref().unwrap_or(text))
}

/// Reads the pack in `dir` from its `manifest.json`.
pub fn read_pack(dir: &Path) -> Result<Pack> {
    let text = std::fs::read_to_string(dir.join("manifest.json")).map_err(|e| Error::io("reading manifest.json", &e))?;
    let json = Json::parse(&strip_comments(&text)).map_err(|_| Error::Invalid(format!("{} has a broken manifest.json.", dir.display())))?;
    let header = json.get("header").ok_or_else(|| Error::Invalid("manifest.json has no header.".into()))?;
    let uuid = header.get("uuid").and_then(Json::str).map(|u| u.to_ascii_lowercase()).ok_or_else(|| Error::Invalid("manifest.json has no uuid.".into()))?;
    let version = version_of(header.get("version")).ok_or_else(|| Error::Invalid("manifest.json has no version.".into()))?;
    let name = Some(translated(dir, header.get("name").and_then(Json::str).unwrap_or_default())).filter(|n| !n.is_empty()).unwrap_or_else(|| "Pack".into());
    let description = translated(dir, header.get("description").and_then(Json::str).unwrap_or(""));
    let modules = match json.get("modules") {
        Some(Json::Arr(m)) => m.clone(),
        _ => Vec::new(),
    };
    let types: Vec<&str> = modules.iter().filter_map(|m| m.get("type").and_then(Json::str)).collect();
    let kind = if types.iter().any(|t| matches!(*t, "data" | "script" | "javascript" | "client_data")) {
        Kind::Behavior
    } else if types.contains(&"resources") {
        Kind::Resource
    } else {
        return Err(Error::Invalid(format!("{name} is not a behavior or resource pack (a skin or world template?).")));
    };
    let shader = matches!(json.get("capabilities"), Some(Json::Arr(c)) if c.iter().filter_map(Json::str).any(|c| c == "pbr" || c == "raytraced"));
    let mut needs = Vec::new();
    let mut beta = false;
    if let Some(Json::Arr(deps)) = json.get("dependencies") {
        for dep in deps {
            if let (Some(id), Some(v)) = (dep.get("uuid").and_then(Json::str), version_of(dep.get("version"))) {
                needs.push((id.to_ascii_lowercase(), v));
            } else if dep.get("module_name").is_some() && dep.get("version").and_then(Json::str).is_some_and(|v| v.contains("beta")) {
                beta = true;
            }
        }
    }
    let looks = match json.get("subpacks") {
        Some(Json::Arr(items)) => items
            .iter()
            .filter_map(|item| {
                let folder = item.get("folder_name")?.str()?.trim().to_string();
                if folder.is_empty() || folder.contains(['/', '\\']) || folder == "." || folder == ".." {
                    return None;
                }
                let words = item.get("name").and_then(Json::str).map(|n| translated(dir, n)).unwrap_or_default();
                let (name, note) = words.split_once('\n').unwrap_or((words.as_str(), ""));
                let name = if name.trim().is_empty() { folder.clone() } else { name.trim().to_string() };
                let tier = item.get("memory_performance_tier").or_else(|| item.get("memory_tier")).and_then(Json::i64).unwrap_or(0);
                Some(Look { folder, name, note: note.split_whitespace().collect::<Vec<_>>().join(" "), tier })
            })
            .collect(),
        _ => Vec::new(),
    };
    Ok(Pack { uuid, version, name, description, kind, shader, beta, needs, looks, folder: dir.to_path_buf() })
}

/// Without Minecraft's color codes: `§` and the character after it.
pub(crate) fn plain(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if c == '§' {
            chars.next();
        } else {
            out.push(c);
        }
    }
    out.trim().to_string()
}

/// The library folder of one kind.
pub fn library_dir(home: &Path, kind: Kind) -> PathBuf {
    home.join("library").join(kind.word())
}

fn groups_path(home: &Path) -> PathBuf {
    home.join("library").join("groups.json")
}

/// Packs that came in one file, as lists of their keys.
fn read_groups(home: &Path) -> Vec<Vec<String>> {
    match std::fs::read_to_string(groups_path(home)).ok().and_then(|t| Json::parse(&t).ok()) {
        Some(Json::Arr(groups)) => groups
            .iter()
            .filter_map(|g| match g {
                Json::Arr(keys) => Some(keys.iter().filter_map(Json::str).map(String::from).collect()),
                _ => None,
            })
            .collect(),
        _ => Vec::new(),
    }
}

/// A pack's name without the words that only say which half of a mod it is.
pub(crate) fn base_name(name: &str) -> String {
    const HALF: [&str; 12] = ["bp", "rp", "behavior", "behaviour", "resource", "resources", "pack", "packs", "addon", "texture", "textures", "data"];
    let lower = name.to_lowercase();
    lower.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty() && !HALF.contains(w)).collect::<Vec<_>>().join(" ")
}

/// The other parts of the same mod: packs that came in the same file, and the pack of the other
/// kind with the same name and version. Many mods do not declare these in their manifest.
pub fn companions(home: &Path, all: &[Pack], pack: &Pack) -> Vec<Pack> {
    let groups = read_groups(home);
    let base = base_name(&pack.name);
    all.iter()
        .filter(|p| p.uuid != pack.uuid)
        .filter(|p| {
            let same_file = groups.iter().any(|g| g.contains(&p.key()) && g.contains(&pack.key()));
            let same_name = p.kind != pack.kind && p.version == pack.version && !base.is_empty() && base_name(&p.name) == base;
            same_file || same_name
        })
        .cloned()
        .collect()
}

/// Every pack in the library.
pub fn library(home: &Path) -> Vec<Pack> {
    let mut packs = Vec::new();
    for kind in [Kind::Behavior, Kind::Resource] {
        for entry in crate::server::layout::read_dir(&library_dir(home, kind)).unwrap_or_default() {
            if let Ok(pack) = read_pack(&entry.path()) {
                packs.push(pack);
            }
        }
    }
    packs.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()).then(b.version.cmp(&a.version)));
    packs
}

pub fn find(packs: &[Pack], uuid: &str, version: Option<[u32; 3]>) -> Option<Pack> {
    packs.iter().filter(|p| p.uuid == uuid && version.is_none_or(|v| p.version == v)).max_by_key(|p| p.version).cloned()
}

/// Every folder with a `manifest.json` under `dir`, at most four levels down.
pub(crate) fn manifests(dir: &Path, depth: u32, found: &mut Vec<PathBuf>) {
    if dir.join("manifest.json").is_file() {
        found.push(dir.to_path_buf());
        return;
    }
    if depth == 0 {
        return;
    }
    for entry in crate::server::layout::read_dir(dir).unwrap_or_default() {
        if entry.path().is_dir() {
            manifests(&entry.path(), depth - 1, found);
        }
    }
}

/// Unpacks every `.mcpack`/`.zip` inside `dir` in place (an `.mcaddon` holds them), once.
pub(crate) fn unpack_inner(dir: &Path) -> Result<()> {
    for entry in crate::server::layout::read_dir(dir)? {
        let path = entry.path();
        if path.is_dir() {
            unpack_inner(&path)?;
            continue;
        }
        let is_pack = path.extension().is_some_and(|e| ["mcpack", "zip"].iter().any(|x| e.eq_ignore_ascii_case(x)));
        if is_pack {
            let to = path.with_extension("unpacked");
            crate::zip::Zip::open(&path)?.extract(&to, "")?;
        }
    }
    Ok(())
}

/// Adds the packs in a `.mcpack`, `.mcaddon`, `.zip` or folder to the library. A pack already
/// there with the same version is replaced.
pub fn add(home: &Path, source: &Path) -> Result<Vec<Pack>> {
    let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
    let scratch = home.join("downloads").join(format!("pack-{stamp:x}"));
    let _ = std::fs::remove_dir_all(&scratch);
    let result = (|| {
        let root = if source.is_dir() {
            source.to_path_buf()
        } else {
            crate::zip::Zip::open(source)?.extract(&scratch, "")?;
            unpack_inner(&scratch)?;
            scratch.clone()
        };
        let mut dirs = Vec::new();
        manifests(&root, 4, &mut dirs);
        if dirs.is_empty() {
            return Err(Error::Invalid("No pack found: there is no manifest.json inside.".into()));
        }
        let mut added = Vec::new();
        for dir in dirs {
            match read_pack(&dir) {
                Ok(pack) => added.push(shelve(home, &pack, &scratch)?),
                Err(e) => crate::log::line("MANAGER", &format!("Skipped a pack in {}: {e}", source.display())),
            }
        }
        if added.is_empty() {
            return Err(Error::Invalid("No behavior or resource pack found in that file.".into()));
        }
        note_group(home, &added)?;
        Ok(added)
    })();
    let _ = std::fs::remove_dir_all(&scratch);
    result
}

/// Puts packs that were unpacked into `scratch` into the library, and gives them where they stand
/// now. One that could not go there stays where it was.
pub fn shelve_all(home: &Path, packs: Vec<Pack>, scratch: &Path) -> Vec<Pack> {
    let mut shelved = Vec::new();
    let mut now = Vec::new();
    for pack in packs {
        match shelve(home, &pack, scratch) {
            Ok(there) => {
                shelved.push(there.clone());
                now.push(there);
            }
            Err(e) => {
                crate::log::line("MANAGER", &format!("{} could not go into the library: {e}", pack.name));
                now.push(pack);
            }
        }
    }
    if let Err(e) = note_group(home, &shelved) {
        crate::log::line("MANAGER", &format!("The library could not note which packs belong together: {e}"));
    }
    now
}

/// Puts a pack into the library, in place of one with the same version. One that stands in
/// `scratch` moves there: making thousands of small files a second time takes long.
fn shelve(home: &Path, pack: &Pack, scratch: &Path) -> Result<Pack> {
    let target = library_dir(home, pack.kind).join(pack.key());
    let staging = target.with_extension("tmp");
    let _ = std::fs::remove_dir_all(&staging);
    let moved = pack.folder.starts_with(scratch) && std::fs::create_dir_all(library_dir(home, pack.kind)).and_then(|()| move_dir(&pack.folder, &staging)).is_ok();
    if !moved {
        crate::server::backup::copy_dir(&pack.folder, &staging)?;
    }
    let _ = std::fs::remove_dir_all(&target);
    if let Err(e) = move_dir(&staging, &target) {
        if moved {
            let _ = move_dir(&staging, &pack.folder);
        }
        return Err(Error::io("adding the pack to the library", &e));
    }
    Ok(Pack { folder: target, ..pack.clone() })
}

/// Windows refuses to move a folder while a virus scanner still reads a file in it.
fn move_dir(from: &Path, to: &Path) -> std::io::Result<()> {
    for _ in 0..20 {
        match std::fs::rename(from, to) {
            Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => std::thread::sleep(std::time::Duration::from_millis(50)),
            moved => return moved,
        }
    }
    std::fs::rename(from, to)
}

/// Notes that these packs came in one file (see [`companions`]).
fn note_group(home: &Path, packs: &[Pack]) -> Result<()> {
    let keys: Vec<String> = packs.iter().map(Pack::key).collect();
    let mut groups = read_groups(home);
    if keys.len() < 2 || groups.contains(&keys) {
        return Ok(());
    }
    groups.push(keys);
    let json = Json::Arr(groups.iter().map(|g| Json::Arr(g.iter().map(s).collect())).collect());
    crate::app::config::write_atomic(&groups_path(home), json.to_string().as_bytes())
}

/// One pack of a world: on (in the world's list) or off (only its files are there).
#[derive(Clone, Debug, PartialEq)]
pub struct WorldPack {
    pub pack: Pack,
    pub on: bool,
}

fn list_path(level: &Path, kind: Kind) -> PathBuf {
    level.join(kind.list_file())
}

/// The world's list for one kind, in order: `(uuid, version)`.
pub fn read_list(level: &Path, kind: Kind) -> Vec<(String, [u32; 3])> {
    let text = std::fs::read_to_string(list_path(level, kind)).unwrap_or_default();
    match Json::parse(&strip_comments(&text)) {
        Ok(Json::Arr(items)) => items
            .iter()
            .filter_map(|i| Some((i.get("pack_id")?.str()?.to_ascii_lowercase(), version_of(i.get("version"))?)))
            .collect(),
        _ => Vec::new(),
    }
}

/// Keeps the look each pack uses (see [`set_look`]).
pub fn write_list(level: &Path, kind: Kind, list: &[(String, [u32; 3])]) -> Result<()> {
    let chosen = read_subpacks(level, kind);
    let items = list
        .iter()
        .map(|(id, v)| {
            let mut fields = vec![("pack_id", s(id)), ("version", Json::Arr(v.iter().map(n).collect()))];
            if let Some((_, folder)) = chosen.iter().find(|(uuid, _)| uuid == id) {
                fields.push(("subpack", s(folder)));
            }
            obj(fields)
        })
        .collect();
    crate::app::config::write_atomic(&list_path(level, kind), Json::Arr(items).to_string().as_bytes())
}

/// Adds a pack at the end of the world's list and leaves the rest of the list as it is.
pub fn add_to_list(level: &Path, kind: Kind, uuid: &str, version: [u32; 3]) -> Result<()> {
    if read_list(level, kind).contains(&(uuid.to_string(), version)) {
        return Ok(());
    }
    let path = list_path(level, kind);
    let text = match std::fs::read_to_string(&path) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(Error::io("reading the world's list of packs", &e)),
        read => read.unwrap_or_default(),
    };
    let mut items = match Json::parse(&strip_comments(&text)) {
        Ok(Json::Arr(items)) => items,
        _ if text.trim().is_empty() => Vec::new(),
        _ => return Err(Error::Invalid(format!("{} is not a list of packs.", kind.list_file()))),
    };
    items.retain(|item| item.get("pack_id").and_then(Json::str) != Some(uuid));
    items.push(obj(vec![("pack_id", s(uuid)), ("version", Json::Arr(version.iter().map(n).collect()))]));
    crate::app::config::write_atomic(&path, Json::Arr(items).to_string().as_bytes())
}

/// The subpacks picked in the app, by pack uuid. Kept apart from the lists, which lose a pack
/// while it is off, so a pick outlives turning the pack off and on.
const SUBPACKS: &str = "oc24_subpacks.json";

fn read_picked(level: &Path) -> Vec<(String, String)> {
    match std::fs::read_to_string(level.join(SUBPACKS)).ok().and_then(|t| Json::parse(&t).ok()) {
        Some(Json::Obj(fields)) => fields.iter().filter_map(|(uuid, folder)| Some((uuid.to_ascii_lowercase(), folder.str()?.to_string()))).collect(),
        _ => Vec::new(),
    }
}

/// The look of each pack in a world's list: the app's pick, else what the list names.
fn read_subpacks(level: &Path, kind: Kind) -> Vec<(String, String)> {
    let mut chosen = read_picked(level);
    let text = std::fs::read_to_string(list_path(level, kind)).unwrap_or_default();
    if let Ok(Json::Arr(items)) = Json::parse(&strip_comments(&text)) {
        for item in &items {
            if let (Some(uuid), Some(folder)) = (item.get("pack_id").and_then(Json::str), item.get("subpack").and_then(Json::str)) {
                let uuid = uuid.to_ascii_lowercase();
                if !chosen.iter().any(|(u, _)| *u == uuid) {
                    chosen.push((uuid, folder.to_string()));
                }
            }
        }
    }
    chosen
}

/// The look players of this world get: the one the world names, else the pack's default.
pub fn look_of(level: &Path, pack: &Pack) -> Option<Look> {
    let named = read_subpacks(level, pack.kind).into_iter().find(|(uuid, _)| *uuid == pack.uuid).map(|(_, folder)| folder);
    pack.looks.iter().find(|look| Some(&look.folder) == named.as_ref()).or_else(|| pack.default_look()).cloned()
}

/// Makes the world use one of the pack's looks: players get it at the next start.
pub fn set_look(level: &Path, pack: &Pack, folder: &str) -> Result<()> {
    if !pack.looks.iter().any(|look| look.folder == folder) {
        return Err(Error::Invalid(format!("{} has no look called {folder}.", pack.name)));
    }
    let mut picked = read_picked(level);
    picked.retain(|(uuid, _)| *uuid != pack.uuid);
    picked.push((pack.uuid.clone(), folder.to_string()));
    let json = Json::Obj(picked.into_iter().map(|(uuid, folder)| (uuid, s(folder))).collect());
    crate::app::config::write_atomic(&level.join(SUBPACKS), json.to_string().as_bytes())?;
    write_list(level, pack.kind, &read_list(level, pack.kind))
}

/// What a level folder takes at the world's next start, while no server runs it: pack folders
/// that leave (a running server may still send them to players), packs that stop pulling others
/// up (see [`set_order`]) and experiments to turn on or off (a running server writes its own
/// level.dat as it stops).
pub const NEXT_START: &str = "oc24_next_start.json";

#[derive(Default)]
struct NextStart {
    /// `behavior_packs/<folder>` or `resource_packs/<folder>`.
    leaving: Vec<String>,
    /// The uuids of packs whose manifest stops naming the packs they pull up.
    loose: Vec<String>,
    /// Keys of level.dat's `experiments`, like `gametest` (Beta APIs), and on or off.
    experiments: Vec<(String, bool)>,
}

fn read_next_start(level: &Path) -> NextStart {
    let Some(json) = std::fs::read_to_string(level.join(NEXT_START)).ok().and_then(|t| Json::parse(&t).ok()) else {
        return NextStart::default();
    };
    let texts = |key: &str| match json.get(key) {
        Some(Json::Arr(items)) => items.iter().filter_map(Json::str).map(String::from).collect(),
        _ => Vec::new(),
    };
    let experiments = match json.get("experiments") {
        Some(Json::Obj(fields)) => fields.iter().filter_map(|(key, on)| Some((key.clone(), on.bool()?))).collect(),
        _ => Vec::new(),
    };
    NextStart { leaving: texts("leaving"), loose: texts("loose"), experiments }
}

fn write_next_start(level: &Path, next: &NextStart) -> Result<()> {
    let path = level.join(NEXT_START);
    if next.leaving.is_empty() && next.loose.is_empty() && next.experiments.is_empty() {
        return match std::fs::remove_file(&path) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(Error::io("removing a file", &e)),
            _ => Ok(()),
        };
    }
    let experiments = Json::Obj(next.experiments.iter().map(|(key, on)| (key.clone(), Json::Bool(*on))).collect());
    let texts = |list: &[String]| Json::Arr(list.iter().map(s).collect());
    let json = obj(vec![("leaving", texts(&next.leaving)), ("loose", texts(&next.loose)), ("experiments", experiments)]);
    crate::app::config::write_atomic(&path, json.to_string().as_bytes())
}

fn entry_name(kind: Kind, folder: &std::ffi::OsStr) -> String {
    format!("{}/{}", kind.folder(), folder.to_string_lossy())
}

/// Takes a pack out of the world: off now, its folder gone at the next start.
pub fn remove_at_start(level: &Path, pack: &Pack) -> Result<()> {
    set_on(level, pack, false)?;
    let mut next = read_next_start(level);
    if let Some(folder) = pack.folder.file_name() {
        let entry = entry_name(pack.kind, folder);
        if !next.leaving.contains(&entry) {
            next.leaving.push(entry);
        }
    }
    write_next_start(level, &next)
}

/// Turns experiment `key` on or off at the world's next start.
pub fn experiment_at_start(level: &Path, key: &str, on: bool) -> Result<()> {
    let mut next = read_next_start(level);
    next.experiments.retain(|(k, _)| k != key);
    next.experiments.push((key.to_string(), on));
    write_next_start(level, &next)
}

/// What experiment `key` becomes at the next start, if that changes it.
pub fn experiment_waiting(level: &Path, key: &str) -> Option<bool> {
    read_next_start(level).experiments.into_iter().find(|(k, _)| k == key).map(|(_, on)| on)
}

/// Turns Beta APIs on at the world's next start.
pub fn beta_at_start(level: &Path) -> Result<()> {
    experiment_at_start(level, "gametest", true)
}

pub fn beta_waiting(level: &Path) -> bool {
    experiment_waiting(level, "gametest") == Some(true)
}

/// Does what waits for the world's next start. Only while no server runs the world.
pub fn finish_at_start(level: &Path) -> Result<()> {
    let next = read_next_start(level);
    for entry in &next.leaving {
        let Some((kind, name)) = entry.split_once('/') else { continue };
        let known = [Kind::Behavior, Kind::Resource].iter().any(|k| k.folder() == kind);
        if !known || name.is_empty() || name == "." || name == ".." || name.contains(['/', '\\']) {
            continue;
        }
        let folder = level.join(kind).join(name);
        if folder.is_dir() {
            std::fs::remove_dir_all(&folder).map_err(|e| Error::io("removing a pack that left the world", &e))?;
        }
    }
    if !next.experiments.is_empty() && level.join("level.dat").is_file() {
        let path = level.join("level.dat");
        let bytes = std::fs::read(&path).map_err(|e| Error::io("reading level.dat", &e))?;
        let mut dat = crate::server::nbt::read_level_dat(&bytes)?;
        let before = crate::server::nbt::write_level_dat(&dat);
        for (key, on) in &next.experiments {
            crate::server::nbt::set_experiment(&mut dat, key, *on);
        }
        let after = crate::server::nbt::write_level_dat(&dat);
        if after != before {
            crate::app::config::write_atomic(&path, &after)?;
        }
    }
    if !next.loose.is_empty() {
        let packs = world_packs(level);
        for pack in packs.iter().map(|p| &p.pack).filter(|p| next.loose.contains(&p.uuid)) {
            loosen(pack, &packs)?;
        }
    }
    write_next_start(level, &NextStart::default())
}

/// Whether the server moves the pack `need` for `pack`, which depends on it. A behavior pack
/// that names its own resource pack moves nothing.
fn pulls(pack: &Pack, need: &Pack) -> bool {
    pack.uuid != need.uuid && (pack.kind == Kind::Resource || need.kind == Kind::Behavior)
}

/// Takes the packs that `pack` pulls up out of its manifest: they are in the world's lists
/// anyway, and then the lists alone decide the order. Only the world's own copy changes: the new
/// file takes the place of the link, so the library's stays as its maker wrote it.
fn loosen(pack: &Pack, all: &[WorldPack]) -> Result<()> {
    let path = pack.folder.join("manifest.json");
    let text = std::fs::read_to_string(&path).map_err(|e| Error::io("reading manifest.json", &e))?;
    let mut json = Json::parse(&strip_comments(&text)).map_err(|_| Error::Invalid(format!("{} has a broken manifest.json.", pack.name)))?;
    let Json::Obj(fields) = &mut json else { return Ok(()) };
    let pulled = |dep: &Json| {
        let id = dep.get("uuid").and_then(Json::str).map(str::to_ascii_lowercase);
        id.is_some_and(|id| all.iter().any(|p| p.pack.uuid == id && pulls(pack, &p.pack)))
    };
    for (key, value) in fields.iter_mut() {
        if let ("dependencies", Json::Arr(deps)) = (key.as_str(), value) {
            deps.retain(|dep| !pulled(dep));
        }
    }
    fields.retain(|(key, value)| key != "dependencies" || *value != Json::Arr(Vec::new()));
    crate::app::config::write_atomic(&path, json.to_string().as_bytes())
}

/// The packs that sit in the world's level folder, the ones in its lists first and in order.
/// Packs that leave at the next start are not counted, and the chat script never is: it is a
/// part of the app.
pub fn world_packs(level: &Path) -> Vec<WorldPack> {
    let leaving = read_next_start(level).leaving;
    let mut result = Vec::new();
    for kind in [Kind::Behavior, Kind::Resource] {
        let here: Vec<Pack> = crate::server::layout::read_dir(&level.join(kind.folder()))
            .unwrap_or_default()
            .into_iter()
            .filter(|e| !leaving.contains(&entry_name(kind, &e.file_name())))
            .filter_map(|e| read_pack(&e.path()).ok())
            .filter(|pack| pack.uuid != crate::server::chat::PACK)
            .collect();
        let list = read_list(level, kind);
        for (id, v) in &list {
            if let Some(pack) = here.iter().find(|p| p.uuid == *id && p.version == *v).or_else(|| here.iter().find(|p| p.uuid == *id)) {
                result.push(WorldPack { pack: pack.clone(), on: true });
            }
        }
        for pack in here {
            if !list.iter().any(|(id, _)| *id == pack.uuid) {
                result.push(WorldPack { pack, on: false });
            }
        }
    }
    result
}

/// Copies a library pack into the world's level folder (hard links where possible) and turns it on.
pub fn put_in_world(level: &Path, pack: &Pack) -> Result<()> {
    let target = level.join(pack.kind.folder()).join(pack.key());
    // Another copy of the same pack leaves at the next start: a world holds one, and a running
    // server may still send the old one to players. A copy that was leaving and comes back stays.
    let mut next = read_next_start(level);
    let back = entry_name(pack.kind, std::ffi::OsStr::new(&pack.key()));
    next.leaving.retain(|e| *e != back);
    for entry in crate::server::layout::read_dir(&level.join(pack.kind.folder())).unwrap_or_default() {
        let name = entry_name(pack.kind, &entry.file_name());
        if name != back && !next.leaving.contains(&name) && read_pack(&entry.path()).is_ok_and(|p| p.uuid == pack.uuid) {
            next.leaving.push(name);
        }
    }
    write_next_start(level, &next)?;
    if !target.join("manifest.json").is_file() {
        link_dir(&pack.folder, &target)?;
    }
    let mut list = read_list(level, pack.kind);
    list.retain(|(id, _)| *id != pack.uuid);
    list.push((pack.uuid.clone(), pack.version));
    write_list(level, pack.kind, &list)
}

pub(crate) fn link_dir(from: &Path, to: &Path) -> Result<()> {
    std::fs::create_dir_all(to).map_err(|e| Error::io("creating a pack folder", &e))?;
    for entry in crate::server::layout::read_dir(from)? {
        let path = entry.path();
        let target = to.join(entry.file_name());
        if path.is_dir() {
            link_dir(&path, &target)?;
        } else {
            crate::server::layout::hard_link_or_copy(&path, &target)?;
        }
    }
    Ok(())
}

pub fn set_on(level: &Path, pack: &Pack, on: bool) -> Result<()> {
    let mut list = read_list(level, pack.kind);
    list.retain(|(id, _)| *id != pack.uuid);
    if on {
        list.push((pack.uuid.clone(), pack.version));
    }
    write_list(level, pack.kind, &list)
}

/// Moves a pack up (earlier = on top, wins over the ones after it) or down in its list.
pub fn move_pack(level: &Path, pack: &Pack, up: bool) -> Result<()> {
    let mut list = read_list(level, pack.kind);
    let Some(at) = list.iter().position(|(id, _)| *id == pack.uuid) else { return Ok(()) };
    let to = if up { at.checked_sub(1) } else { (at + 1 < list.len()).then_some(at + 1) };
    if let Some(to) = to {
        list.swap(at, to);
        write_list(level, pack.kind, &list)?;
    }
    Ok(())
}

/// Adds a pack to a stack, and right below it the packs of its own kind that it needs.
fn add_to_stack<'a>(pack: &'a Pack, on: &[&'a Pack], loose: &[String], stack: &mut Vec<&'a Pack>) {
    if stack.iter().any(|p| p.uuid == pack.uuid) {
        return;
    }
    stack.push(pack);
    if loose.contains(&pack.uuid) {
        return;
    }
    for (need, _) in &pack.needs {
        if let Some(next) = on.iter().find(|p| p.kind == pack.kind && p.uuid == *need) {
            add_to_stack(next, on, loose, stack);
        }
    }
}

/// The packs of one kind that are on, as the server stacks them, top first: by the world's list,
/// but behavior packs that resource packs need come before all others, and a pack that another
/// one of its kind needs comes up right below that one. Measured on 1.26.70.3.
fn stacked(packs: &[WorldPack], loose: &[String], kind: Kind) -> Vec<String> {
    let on: Vec<&Pack> = packs.iter().filter(|p| p.on).map(|p| &p.pack).collect();
    let mut resources = Vec::new();
    for pack in on.iter().filter(|p| p.kind == Kind::Resource) {
        add_to_stack(pack, &on, loose, &mut resources);
    }
    let mut stack = Vec::new();
    if kind == Kind::Resource {
        stack = resources;
    } else {
        for (need, _) in resources.iter().filter(|p| !loose.contains(&p.uuid)).flat_map(|p| &p.needs) {
            if let Some(pack) = on.iter().find(|p| p.kind == kind && p.uuid == *need) {
                add_to_stack(pack, &on, loose, &mut stack);
            }
        }
        for pack in on.iter().filter(|p| p.kind == kind) {
            add_to_stack(pack, &on, loose, &mut stack);
        }
    }
    stack.into_iter().map(|p| p.uuid.clone()).collect()
}

/// Where every pack of the world stands, top first, also the ones that are off. The lists lose a
/// pack while it is off, and it should come back to its place.
const ORDER: &str = "oc24_order.json";

/// The order as it was noted last (see [`note_order`]).
pub fn noted_order(level: &Path) -> Vec<String> {
    match std::fs::read_to_string(level.join(ORDER)).ok().and_then(|t| Json::parse(&t).ok()) {
        Some(Json::Arr(items)) => items.iter().filter_map(Json::str).map(String::from).collect(),
        _ => Vec::new(),
    }
}

/// Every pack of the world whose place is known, top first, the behavior packs before the resource
/// packs: the ones that are on as the server stacks them, and each one that is off right below the
/// pack it stood below.
pub fn full_order(level: &Path) -> Vec<String> {
    let packs = world_packs(level);
    let loose = read_next_start(level).loose;
    let noted = noted_order(level);
    let mut full = Vec::new();
    for kind in [Kind::Behavior, Kind::Resource] {
        let mut order = stacked(&packs, &loose, kind);
        for (at, id) in noted.iter().enumerate() {
            if !order.contains(id) && packs.iter().any(|p| p.pack.kind == kind && p.pack.uuid == *id) {
                let below = noted[..at].iter().rev().find_map(|above| order.iter().position(|o| o == above));
                order.insert(below.map_or(0, |p| p + 1), id.clone());
            }
        }
        full.extend(order);
    }
    full
}

/// Remembers where every pack stands. Called before one is turned off, replaced or added.
pub fn note_order(level: &Path) -> Result<()> {
    let order = full_order(level);
    if order == noted_order(level) {
        return Ok(());
    }
    write_order(level, &order)
}

fn write_order(level: &Path, order: &[String]) -> Result<()> {
    crate::app::config::write_atomic(&level.join(ORDER), Json::Arr(order.iter().map(s).collect()).to_string().as_bytes())
}

/// Stacks the world's packs in this order, top first, and remembers it for the ones that are off.
/// Where a pack pulls another one up against the order, its manifest stops naming that one at
/// the world's next start.
pub fn set_order(level: &Path, order: &[String]) -> Result<()> {
    let place = |id: &str| order.iter().position(|o| o == id).unwrap_or(order.len());
    for kind in [Kind::Behavior, Kind::Resource] {
        let before = read_list(level, kind);
        let mut list = before.clone();
        list.sort_by_key(|(id, _)| place(id));
        if list != before {
            write_list(level, kind, &list)?;
        }
    }
    write_order(level, order)?;
    let packs = world_packs(level);
    let mut next = read_next_start(level);
    let on = |kind: Kind| packs.iter().filter(move |p| p.on && p.pack.kind == kind).map(|p| &p.pack);
    let obeyed = |kind: Kind| stacked(&packs, &next.loose, kind).iter().eq(on(kind).map(|p| &p.uuid));
    if obeyed(Kind::Behavior) && obeyed(Kind::Resource) {
        return Ok(());
    }
    let pulling = packs.iter().filter(|p| p.on).map(|p| &p.pack).filter(|pack| packs.iter().any(|p| pulls(pack, &p.pack) && pack.needs.iter().any(|(id, _)| *id == p.pack.uuid)));
    next.loose = pulling.map(|p| p.uuid.clone()).collect();
    write_next_start(level, &next)
}

pub fn remove_from_world(level: &Path, pack: &Pack) -> Result<()> {
    set_on(level, pack, false)?;
    std::fs::remove_dir_all(&pack.folder).map_err(|e| Error::io("removing the pack from the world", &e))
}

/// What is wrong with a world's packs, in words.
pub fn problems(packs: &[WorldPack], experiments_on: bool) -> Vec<String> {
    let on: Vec<&Pack> = packs.iter().filter(|p| p.on).map(|p| &p.pack).collect();
    let mut found = Vec::new();
    for pack in &on {
        for (id, v) in &pack.needs {
            if !on.iter().any(|p| p.uuid == *id) {
                let name = packs.iter().find(|p| p.pack.uuid == *id).map_or_else(|| format!("a pack ({id})"), |p| p.pack.name.clone());
                found.push(format!("{} needs {} {}.{}.{}, which is not on.", pack.name, name, v[0], v[1], v[2]));
            }
        }
        if pack.beta && !experiments_on {
            found.push(format!("{} uses beta scripts: turn on the Beta APIs experiment in the world's settings.", pack.name));
        }
    }
    // A mod's behavior pack and its texture pack often share one name: only the same kind counts.
    for (i, a) in on.iter().enumerate() {
        if on[..i].iter().any(|b| b.kind == a.kind && b.name == a.name && b.uuid != a.uuid) {
            found.push(format!("{} is in the world twice (two different packs with that name). Remove one of them below.", a.name));
        }
    }
    found
}
