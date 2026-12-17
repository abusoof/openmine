//! Behavior packs (mods), resource packs and shaders: the library in `library\` and the packs of
//! one world, listed in its `world_behavior_packs.json` / `world_resource_packs.json`.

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

    fn list_file(self) -> &'static str {
        match self {
            Kind::Behavior => "world_behavior_packs.json",
            Kind::Resource => "world_resource_packs.json",
        }
    }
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

/// A name like `pack.name` is a key into `texts/en_US.lang`.
fn translated(dir: &Path, text: &str) -> String {
    if !text.starts_with("pack.") {
        return text.to_string();
    }
    let lang = std::fs::read_to_string(dir.join("texts").join("en_US.lang")).unwrap_or_default();
    lang.lines()
        .find_map(|line| line.strip_prefix(text).and_then(|rest| rest.strip_prefix('=')))
        .map(|v| v.split('\t').next().unwrap_or(v).split("##").next().unwrap_or(v).trim().to_string())
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| text.to_string())
}

/// Reads the pack in `dir` from its `manifest.json`.
pub fn read_pack(dir: &Path) -> Result<Pack> {
    let text = std::fs::read_to_string(dir.join("manifest.json")).map_err(|e| Error::io("reading manifest.json", &e))?;
    let json = Json::parse(&strip_comments(&text)).map_err(|_| Error::Invalid(format!("{} has a broken manifest.json.", dir.display())))?;
    let header = json.get("header").ok_or_else(|| Error::Invalid("manifest.json has no header.".into()))?;
    let uuid = header.get("uuid").and_then(Json::str).map(|u| u.to_ascii_lowercase()).ok_or_else(|| Error::Invalid("manifest.json has no uuid.".into()))?;
    let version = version_of(header.get("version")).ok_or_else(|| Error::Invalid("manifest.json has no version.".into()))?;
    let name = translated(dir, header.get("name").and_then(Json::str).unwrap_or("Pack"));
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
    Ok(Pack { uuid, version, name, description, kind, shader, beta, needs, folder: dir.to_path_buf() })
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
            let pack = match read_pack(&dir) {
                Ok(pack) => pack,
                Err(e) => {
                    crate::log::line("MANAGER", &format!("Skipped a pack in {}: {e}", source.display()));
                    continue;
                }
            };
            let target = library_dir(home, pack.kind).join(pack.key());
            let staging = target.with_extension("tmp");
            let _ = std::fs::remove_dir_all(&staging);
            crate::server::backup::copy_dir(&dir, &staging)?;
            let _ = std::fs::remove_dir_all(&target);
            std::fs::rename(&staging, &target).map_err(|e| Error::io("adding the pack to the library", &e))?;
            added.push(Pack { folder: target, ..pack });
        }
        if added.is_empty() {
            return Err(Error::Invalid("No behavior or resource pack found in that file.".into()));
        }
        if added.len() > 1 {
            let mut groups = read_groups(home);
            let keys: Vec<String> = added.iter().map(Pack::key).collect();
            if !groups.contains(&keys) {
                groups.push(keys);
                let json = Json::Arr(groups.iter().map(|g| Json::Arr(g.iter().map(s).collect())).collect());
                crate::app::config::write_atomic(&groups_path(home), json.to_string().as_bytes())?;
            }
        }
        Ok(added)
    })();
    let _ = std::fs::remove_dir_all(&scratch);
    result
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

pub fn write_list(level: &Path, kind: Kind, list: &[(String, [u32; 3])]) -> Result<()> {
    let items = list.iter().map(|(id, v)| obj(vec![("pack_id", s(id)), ("version", Json::Arr(v.iter().map(n).collect()))])).collect();
    crate::app::config::write_atomic(&list_path(level, kind), Json::Arr(items).to_string().as_bytes())
}

/// The packs that sit in the world's level folder, the ones in its lists first and in order.
pub fn world_packs(level: &Path) -> Vec<WorldPack> {
    let mut result = Vec::new();
    for kind in [Kind::Behavior, Kind::Resource] {
        let here: Vec<Pack> = crate::server::layout::read_dir(&level.join(kind.folder()))
            .unwrap_or_default()
            .into_iter()
            .filter_map(|e| read_pack(&e.path()).ok())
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
    // Another version of the same pack goes: a world holds one.
    for entry in crate::server::layout::read_dir(&level.join(pack.kind.folder())).unwrap_or_default() {
        if read_pack(&entry.path()).is_ok_and(|p| p.uuid == pack.uuid && p.version != pack.version) {
            let _ = std::fs::remove_dir_all(entry.path());
        }
    }
    if !target.join("manifest.json").is_file() {
        link_dir(&pack.folder, &target)?;
    }
    let mut list = read_list(level, pack.kind);
    list.retain(|(id, _)| *id != pack.uuid);
    list.push((pack.uuid.clone(), pack.version));
    write_list(level, pack.kind, &list)
}

fn link_dir(from: &Path, to: &Path) -> Result<()> {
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
    for (i, a) in on.iter().enumerate() {
        if on[..i].iter().any(|b| b.name == a.name && b.uuid != a.uuid) {
            found.push(format!("{} is on twice (two different packs with that name).", a.name));
        }
    }
    found
}
