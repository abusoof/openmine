//! World Setup (what new worlds start with), modpacks, and the default backup folder.

use super::*;
use crate::server::packs::{self as packs_fs, Kind, find, library, parse_version, put_in_world, world_packs};
use crate::server::properties::Properties;
use std::path::PathBuf;

/// The settings World Setup offers, with what a new world has without it.
pub const SETUP_KEYS: [(&str, &str); 8] = [
    ("gamemode", "survival"),
    ("difficulty", "normal"),
    ("allow-cheats", "false"),
    ("max-players", "10"),
    ("allow-list", "true"),
    ("default-player-permission-level", "member"),
    ("view-distance", "10"),
    ("tick-distance", "4"),
];

fn setup_path(home: &Path) -> PathBuf {
    home.join("world_setup.json")
}

/// The saved World Setup values: `(key, value)`.
pub fn read_setup(home: &Path) -> Vec<(String, String)> {
    let saved = std::fs::read_to_string(setup_path(home)).ok().and_then(|t| Json::parse(&t).ok());
    SETUP_KEYS
        .iter()
        .map(|(key, default)| {
            let value = saved.as_ref().and_then(|j| j.get(key)).and_then(Json::str).unwrap_or(default);
            (key.to_string(), value.to_string())
        })
        .collect()
}

/// Puts the World Setup values into a new world's settings.
pub fn apply_setup(home: &Path, props: &mut Properties) {
    for (key, value) in read_setup(home) {
        props.set(&key, &value);
    }
}

fn check_setup(key: &str, value: &str) -> Result<()> {
    let choices: &[&str] = match key {
        "gamemode" => &["survival", "creative", "adventure"],
        "difficulty" => &["peaceful", "easy", "normal", "hard"],
        "allow-cheats" | "allow-list" => &["true", "false"],
        "default-player-permission-level" => &["visitor", "member", "operator"],
        _ => &[],
    };
    let range = match key {
        "max-players" => Some((1, 100)),
        "view-distance" => Some((5, 32)),
        "tick-distance" => Some((4, 12)),
        _ => None,
    };
    let fine = if !choices.is_empty() { choices.contains(&value) } else if let Some((low, high)) = range { value.parse::<u32>().is_ok_and(|v| (low..=high).contains(&v)) } else { false };
    if fine {
        Ok(())
    } else if let Some((low, high)) = range {
        Err(Error::Invalid(format!("{key} must be a number from {low} to {high}.")))
    } else {
        Err(Error::Invalid(format!("{value} is not allowed for {key}.")))
    }
}

fn modpacks_path(home: &Path) -> PathBuf {
    home.join("library").join("modpacks.json")
}

/// A modpack: its name and its packs `(kind, uuid, version)` in order.
#[derive(Clone, Debug)]
struct Modpack {
    name: String,
    packs: Vec<(Kind, String, [u32; 3])>,
}

fn modpack_json(m: &Modpack) -> Json {
    let packs = m.packs.iter().map(|(k, id, v)| obj(vec![("kind", s(k.word())), ("uuid", s(id)), ("version", s(format!("{}.{}.{}", v[0], v[1], v[2])))])).collect();
    obj(vec![("name", s(&m.name)), ("packs", Json::Arr(packs))])
}

fn modpack_of(json: &Json) -> Option<Modpack> {
    let name = json.get("name")?.str()?.to_string();
    let packs = match json.get("packs") {
        Some(Json::Arr(items)) => items
            .iter()
            .filter_map(|p| Some((Kind::parse(p.get("kind")?.str()?)?, p.get("uuid")?.str()?.to_string(), parse_version(p.get("version")?.str()?)?)))
            .collect(),
        _ => Vec::new(),
    };
    Some(Modpack { name, packs })
}

fn read_modpacks(home: &Path) -> Vec<Modpack> {
    match std::fs::read_to_string(modpacks_path(home)).ok().and_then(|t| Json::parse(&t).ok()) {
        Some(Json::Arr(items)) => items.iter().filter_map(modpack_of).collect(),
        _ => Vec::new(),
    }
}

fn write_modpacks(home: &Path, list: &[Modpack]) -> Result<()> {
    std::fs::create_dir_all(home.join("library")).map_err(|e| Error::io("creating the library folder", &e))?;
    crate::app::config::write_atomic(&modpacks_path(home), Json::Arr(list.iter().map(modpack_json).collect()).to_string().as_bytes())
}

fn check_modpack_name(name: &str) -> Result<String> {
    let name = name.trim();
    if name.is_empty() || name.chars().count() > 60 || name.chars().any(|c| c.is_control()) {
        return Err(Error::Invalid("A modpack name is 1 to 60 letters.".into()));
    }
    Ok(name.to_string())
}

impl Inner {
    pub(super) fn world_setup(&self) -> Result<Reply> {
        let values = read_setup(&self.home).into_iter().map(|(k, v)| obj(vec![("key", s(k)), ("value", s(v))])).collect();
        Ok(Reply::done("World Setup").with(obj(vec![("settings", Json::Arr(values))])))
    }

    pub(super) fn set_world_setup(&self, changes: &[(String, String)]) -> Result<Reply> {
        let mut values = read_setup(&self.home);
        for (key, value) in changes {
            let value = value.trim();
            if !SETUP_KEYS.iter().any(|(k, _)| k == key) {
                return Err(Error::Invalid(format!("World Setup has no setting {key}.")));
            }
            check_setup(key, value)?;
            if let Some(slot) = values.iter_mut().find(|(k, _)| k == key) {
                slot.1 = value.to_string();
            }
        }
        let json = obj(values.iter().map(|(k, v)| (k.as_str(), s(v))).collect());
        crate::app::config::write_atomic(&setup_path(&self.home), json.to_string().as_bytes())?;
        Ok(Reply::done("Saved. New worlds start with these settings."))
    }

    pub(super) fn backup_folder(&self, dir: Option<&str>) -> Result<Reply> {
        let file = crate::server::backup::default_root_file(&self.home);
        match dir.map(str::trim).filter(|d| !d.is_empty()) {
            None => {
                let _ = std::fs::remove_file(&file);
                Ok(Reply::done(format!("Backups go to {} unless a world has its own folder.", self.home.join("backups").display())))
            }
            Some(dir) => {
                let path = Path::new(dir);
                if !path.is_absolute() || !path.is_dir() {
                    return Err(Error::Invalid(format!("{dir} is not a folder.")));
                }
                if dir.to_ascii_lowercase().contains("onedrive") {
                    return Err(Error::Invalid("Choose a folder outside OneDrive: it locks files while it syncs.".into()));
                }
                crate::app::config::write_atomic(&file, dir.as_bytes())?;
                Ok(Reply::done(format!("Backups go to {dir} unless a world has its own folder.")))
            }
        }
    }

    pub(super) fn modpacks(&self) -> Result<Reply> {
        let all = library(&self.home);
        let items = read_modpacks(&self.home)
            .iter()
            .map(|m| {
                let names: Vec<Json> = m.packs.iter().map(|(_, id, v)| s(find(&all, id, Some(*v)).map_or_else(|| format!("missing pack {id}"), |p| p.name))).collect();
                obj(vec![("name", s(&m.name)), ("packs", Json::Arr(names))])
            })
            .collect();
        Ok(Reply::done("Modpacks").with(obj(vec![("modpacks", Json::Arr(items))])))
    }

    /// A modpack of the packs that are on in a world. Packs not in the library are added to it.
    pub(super) fn modpack_from_world(&self, name: &str, id: &str) -> Result<Reply> {
        let name = check_modpack_name(name)?;
        let wdir = world_dir(&self.home, id);
        let (_, level) = worlds::level(&wdir)?;
        let on: Vec<_> = world_packs(&wdir.join("worlds").join(level)).into_iter().filter(|p| p.on).map(|p| p.pack).collect();
        if on.is_empty() {
            return Err(Error::Invalid("That world has no packs turned on.".into()));
        }
        let all = library(&self.home);
        for pack in &on {
            if find(&all, &pack.uuid, Some(pack.version)).is_none() {
                packs_fs::add(&self.home, &pack.folder)?;
            }
        }
        let mut list = read_modpacks(&self.home);
        list.retain(|m| m.name != name);
        list.push(Modpack { name: name.clone(), packs: on.iter().map(|p| (p.kind, p.uuid.clone(), p.version)).collect() });
        write_modpacks(&self.home, &list)?;
        Ok(Reply::done(format!("Made the modpack {name} with {} packs.", on.len())))
    }

    pub(super) fn modpack_delete(&self, name: &str) -> Result<Reply> {
        let mut list = read_modpacks(&self.home);
        list.retain(|m| m.name != name);
        write_modpacks(&self.home, &list)?;
        Ok(Reply::done(format!("Deleted the modpack {name}. Its packs stay in the library.")))
    }

    pub(super) fn modpack_apply(&self, name: &str, id: &str, runner: &WorldRunner) -> Result<Reply> {
        let modpack = read_modpacks(&self.home).into_iter().find(|m| m.name == name).ok_or_else(|| Error::Invalid(format!("There is no modpack {name}.")))?;
        let wdir = world_dir(&self.home, id);
        self.world_config(id)?;
        let (_, level) = worlds::level(&wdir)?;
        let level = wdir.join("worlds").join(level);
        std::fs::create_dir_all(&level).map_err(|e| Error::io("creating the world folder", &e))?;
        let all = library(&self.home);
        let mut missing = Vec::new();
        for (kind, uuid, version) in &modpack.packs {
            match find(&all, uuid, Some(*version)).filter(|p| p.kind == *kind) {
                Some(pack) => put_in_world(&level, &pack)?,
                None => missing.push(uuid.clone()),
            }
        }
        let mut reply = self.set_extra(id, runner, "packs", |_| Ok(()))?;
        reply.message = format!("Added the modpack {name}.");
        if !missing.is_empty() {
            reply = reply.warn(vec![format!("{} of its packs are no longer in the library.", missing.len())]);
        }
        Ok(reply)
    }

    /// One file with the modpack and its packs: `modpack.json` and `packs/<kind>/<pack>/…`.
    pub(super) fn modpack_export(&self, name: &str, path: &str) -> Result<Reply> {
        let modpack = read_modpacks(&self.home).into_iter().find(|m| m.name == name).ok_or_else(|| Error::Invalid(format!("There is no modpack {name}.")))?;
        let all = library(&self.home);
        let scratch = self.home.join("downloads").join("modpack-export");
        let _ = std::fs::remove_dir_all(&scratch);
        std::fs::create_dir_all(&scratch).map_err(|e| Error::io("preparing the modpack", &e))?;
        let manifest = scratch.join("modpack.json");
        crate::app::config::write_atomic(&manifest, modpack_json(&modpack).to_string().as_bytes())?;
        let mut files = vec![("modpack.json".to_string(), manifest)];
        for (kind, uuid, version) in &modpack.packs {
            if let Some(pack) = find(&all, uuid, Some(*version)).filter(|p| p.kind == *kind) {
                files.extend(crate::zip::files_under(&pack.folder, &format!("packs/{}/{}/", kind.word(), pack.key()))?);
            }
        }
        let target = PathBuf::from(path);
        let target = if target.extension().is_some_and(|e| e.eq_ignore_ascii_case("ocmodpack")) { target } else { target.with_extension("ocmodpack") };
        let written = crate::zip::write(&target, &files);
        let _ = std::fs::remove_dir_all(&scratch);
        written?;
        Ok(Reply::done(format!("Exported {name} to {}. Some packs do not allow sharing them; check before you send it.", target.display())))
    }

    pub(super) fn modpack_import(&self, path: &str) -> Result<Reply> {
        let scratch = self.home.join("downloads").join("modpack-import");
        let _ = std::fs::remove_dir_all(&scratch);
        let result = (|| {
            crate::zip::Zip::open(Path::new(path))?.extract(&scratch, "")?;
            let text = std::fs::read_to_string(scratch.join("modpack.json")).map_err(|_| Error::Invalid("That file is not a modpack.".into()))?;
            let modpack = Json::parse(&text).ok().as_ref().and_then(modpack_of).ok_or_else(|| Error::Invalid("That file is not a modpack.".into()))?;
            let name = check_modpack_name(&modpack.name)?;
            if scratch.join("packs").is_dir() {
                packs_fs::add(&self.home, &scratch.join("packs"))?;
            }
            let mut list = read_modpacks(&self.home);
            list.retain(|m| m.name != name);
            list.push(Modpack { name: name.clone(), ..modpack });
            write_modpacks(&self.home, &list)?;
            Ok(Reply::done(format!("Imported the modpack {name}.")))
        })();
        let _ = std::fs::remove_dir_all(&scratch);
        result
    }
}
